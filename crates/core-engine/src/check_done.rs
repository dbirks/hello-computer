//! One extra question before the growing policy ends a run as done.
//!
//! A "done" answer often hides a part of the goal the run never reached:
//! the user corrected the goal mid-run, or the goal holds several parts
//! joined by "and", "then" or a number word, and the planner stopped after
//! the last one it did. With `[engine] check_done = true`, a done answer on
//! such a goal is not returned yet. The policy appends the answer that
//! stands — the planner's own, or the senior's when its answer is the one
//! kept — and one user message, [`CHECK_DONE_MESSAGE`], with no new
//! picture, and asks again with the same schema and effort. When the
//! senior's answer stands the question rides on a fresh request with one
//! picture, never on the growing conversation, like every other senior
//! call. The second answer counts: a done ends the run, any other step is
//! carried out as usual, and the conversation goes on from there, including
//! both extra messages.
//!
//! At most [`MAX_CHECKS`] checks happen per run; after that done is taken
//! as it is. A failed call or an unreadable second answer leaves the first
//! done standing, so the check never fails the run. A correction that
//! arrives while the extra call runs is handled by the engine as always:
//! the whole decision is dropped and made again on the updated ledger.
//!
//! The bench reads the escalation reason through [`is_done_checked_reason`]
//! to keep it out of the escalation score: like the recipe hint, this is a
//! safety net over the planner's own answer, not an escalation to another
//! model. The tests live in `crates/core-engine/tests/check_done.rs`.

use agent_types::{ChatModel, ChatResponse, ChatRole, ChatTurn, Recorder, TraceEvent};

use crate::{
    direct,
    growing::prompt_from_turns,
    policy::{Step, StepContext},
};

/// The most done checks one run makes. After this many, a done answer ends
/// the run as it is, with no extra call.
pub const MAX_CHECKS: usize = 2;

/// The one user message of the extra call, word for word. It rides after
/// the planner's own done answer, with no new picture, and asks the planner
/// to walk the goal part by part before the run ends.
pub const CHECK_DONE_MESSAGE: &str = "Before the task ends: go through the goal part by part, with the \
    user's later changes. For each part, which step above or what on the \
    screenshot shows that it is done? A change to one part leaves the \
    other parts as they were. If a part is missing, choose the next \
    action for it now. If every part is done, answer \"done\" again with \
    the final message.";

/// Every reason the done check records starts with this prefix; the bench
/// reads it through [`is_done_checked_reason`] to keep it out of the
/// escalation score.
const REASON_PREFIX: &str = "done_checked";

/// True for the reasons the done check records. They trace one extra
/// question over the planner's own done answer; they are not an escalation
/// to another model, so the bench keeps them out of the escalation score.
#[must_use]
pub fn is_done_checked_reason(reason: &str) -> bool {
    reason.starts_with(REASON_PREFIX)
}

/// The reason when the second answer is done again: the run ends on it.
#[must_use]
pub fn confirmed_reason() -> String {
    format!("{REASON_PREFIX} (confirmed)")
}

/// The reason when the second answer carries on with another step.
#[must_use]
pub fn went_on_reason() -> String {
    format!("{REASON_PREFIX} (went on)")
}

/// The reason when the extra call failed or its answer could not be read.
#[must_use]
pub fn no_answer_reason() -> String {
    format!("{REASON_PREFIX} (no answer)")
}

/// The words that mark a goal with several parts, as whole words of the
/// lower-case goal. The number words run from "two" to "ten"; digits do not
/// count, so "read the 2 stories" reads as one part.
const PART_WORDS: [&str; 16] = [
    "and", "then", "also", "both", "all", "each", "every", "two", "three", "four", "five", "six",
    "seven", "eight", "nine", "ten",
];

/// How a quote opens, and the character that closes it.
const QUOTES: [(char, char); 4] = [
    ('"', '"'),
    ('\'', '\''),
    ('\u{201c}', '\u{201d}'),
    ('\u{2018}', '\u{2019}'),
];

/// Whether the goal holds several parts, so a done answer deserves one
/// more question before the run ends. True when the user has corrected the
/// run at all — a correction is a later part by definition — or when the
/// goal itself, lower case and without quoted text, holds a comma, a
/// semicolon, or one of the [`PART_WORDS`] as a whole word. Quoted text
/// does not count: a word inside "…", "…" or '…' is a name or a quote, not
/// part of the goal's structure.
#[must_use]
pub fn has_parts(goal: &str, corrected: bool) -> bool {
    if corrected {
        return true;
    }
    let text = strip_quotes(goal).to_lowercase();
    if text.contains([',', ';']) {
        return true;
    }
    text.split(|ch: char| !ch.is_alphanumeric())
        .any(|word| PART_WORDS.contains(&word))
}

/// The goal with every quoted span removed. A quote opens after a space, or
/// at the very start of the goal, and closes before a space, before
/// punctuation, or at the very end. A quote that never closes is kept as
/// plain text: one question too many costs less than one too few.
fn strip_quotes(goal: &str) -> String {
    let mut kept = String::with_capacity(goal.len());
    let mut rest = goal;
    let mut previous: Option<char> = None;
    while let Some(ch) = rest.chars().next() {
        let after = &rest[ch.len_utf8()..];
        if let Some(end) = quote_end(ch, after, previous) {
            // A space keeps the words on both sides of the quote apart.
            kept.push(' ');
            rest = &after[end..];
            previous = Some(' ');
        } else {
            kept.push(ch);
            rest = after;
            previous = Some(ch);
        }
    }
    kept
}

/// When `ch` opens a quote, the byte offset in `after` just behind the
/// character that closes it.
fn quote_end(ch: char, after: &str, previous: Option<char>) -> Option<usize> {
    let (_, close) = QUOTES.into_iter().find(|(open, _)| *open == ch)?;
    if previous.is_some_and(|previous| !previous.is_whitespace()) {
        return None;
    }
    after
        .match_indices(close)
        .map(|(index, text)| index + text.len())
        .find(|end| closes_quote(after[*end..].chars().next()))
}

/// Whether the text after a quote character ends the quote: it closes
/// before a space, before punctuation, or at the very end.
fn closes_quote(next: Option<char>) -> bool {
    next.is_none_or(|next| next.is_whitespace() || next.is_ascii_punctuation())
}

/// Ask once more before a done run ends: append the answer that stands and
/// [`CHECK_DONE_MESSAGE`] — with no new picture — and ask again with the
/// same schema and effort. `turns` are the turns of the conversation the
/// commit grows from: the request the first answer came from. `ask_base`
/// are the turns the question is asked on: the same conversation for the
/// planner's own check, the fresh request of the policy when the senior's
/// answer stands, so the senior never sees the growing conversation.
/// The extra call is traced like any other, on the same tick. The second
/// answer counts:
///
/// - a `done` ends the run on it, with the reason [`confirmed_reason`];
/// - any other step is carried out as usual, and the conversation keeps
///   both extra messages, with the reason [`went_on_reason`];
/// - a failed call or an unreadable answer leaves the first `step`
///   standing, with the reason [`no_answer_reason`]: the check never fails
///   the run.
///
/// Returns the step the run goes on with, and the conversation the policy
/// commits afterwards. A terminal outcome keeps the plain commit; only the
/// went-on outcome adds the answer, the question and the second answer as
/// three more messages.
#[allow(clippy::too_many_arguments)] // the commit's turns and the ask's turns, the answer that stands, the first step and the run plumbing
pub(crate) async fn confirm(
    model: &dyn ChatModel,
    ctx: &StepContext<'_>,
    turns: Vec<ChatTurn>,
    ask_base: Vec<ChatTurn>,
    aim: bool,
    answer: &ChatResponse,
    first: Step,
    type_at_cursor: bool,
    recorder: &dyn Recorder,
) -> (Step, Vec<ChatTurn>) {
    // The plain commit: what the conversation would hold without the check.
    let mut plain = turns;
    plain.push(ChatTurn::text(ChatRole::Assistant, answer.text.clone()));
    // The question rides after the answer that stands, with no new picture:
    // the check reads the same screen the done answer was made on. It rides
    // on `ask_base`, the conversation the planner answers on, or the fresh
    // request of the senior when its answer stands.
    let mut asked = ask_base;
    asked.push(ChatTurn::text(ChatRole::Assistant, answer.text.clone()));
    asked.push(ChatTurn::text(ChatRole::User, CHECK_DONE_MESSAGE));

    let request = direct::planner_request_from_turns(asked.clone(), ctx.effort, aim);
    recorder.record(&TraceEvent::PlannerRequest {
        tick: ctx.tick,
        effort: direct::effort_name(ctx.effort).into(),
        prompt: prompt_from_turns(&request.turns),
    });
    let second = match model.complete(request).await {
        Ok(second) => second,
        Err(_error) => {
            // A failed check must not fail the run: the first done stands.
            recorder.record(&TraceEvent::Escalation {
                tick: ctx.tick,
                reason: no_answer_reason(),
            });
            return (first, plain);
        }
    };
    recorder.record(&TraceEvent::PlannerResponse {
        tick: ctx.tick,
        text: second.text.clone(),
        latency_ms: direct::duration_millis(second.latency),
        usage: second.usage,
        action_ready_ms: None,
        waited_ms: None,
    });
    match direct::parse_step_with(&second, type_at_cursor) {
        Ok(checked @ Step::Done { .. }) => {
            recorder.record(&TraceEvent::Escalation {
                tick: ctx.tick,
                reason: confirmed_reason(),
            });
            (checked, plain)
        }
        Ok(step) => {
            recorder.record(&TraceEvent::Escalation {
                tick: ctx.tick,
                reason: went_on_reason(),
            });
            // The conversation keeps the answer, the question and the
            // second answer, in that order. It grows from the commit base,
            // so the planner's own conversation stays the prefix of it.
            let mut conversation = plain;
            conversation.push(ChatTurn::text(ChatRole::User, CHECK_DONE_MESSAGE));
            conversation.push(ChatTurn::text(ChatRole::Assistant, second.text));
            (step, conversation)
        }
        Err(_error) => {
            // An answer the policy cannot read leaves the first done
            // standing; the run must not end as failed over the check.
            recorder.record(&TraceEvent::Escalation {
                tick: ctx.tick,
                reason: no_answer_reason(),
            });
            (first, plain)
        }
    }
}
