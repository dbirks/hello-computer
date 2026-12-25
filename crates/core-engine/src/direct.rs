//! A policy that asks one multimodal planner for every action.

use std::{fmt, sync::Arc};

use agent_types::{
    Action, ChatModel, ChatPart, ChatRequest, ChatResponse, ChatRole, ChatTurn, Decider, Effort,
    KeyCombo, ModelError, NormPoint, Recorder, TraceEvent, WindowInfo,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::aim;

use crate::{
    circles::{self, CircleMemory, REFUSAL_AFTER},
    engine::goal_now::{GoalState, prompt_zone},
    ledger::Ledger,
    policy::{LastAction, Policy, Step, StepContext, last_action_line, turns_line},
};

/// The planner instructions, as a macro so SplitPolicy can build its own
/// prompt from this exact text with `concat!`: a change here reaches both
/// policies at compile time, and the two cannot drift apart.
#[macro_export]
macro_rules! planner_instructions {
    () => {
        r#"You operate a Linux desktop for a user. Each turn you see the goal, what has happened so far, and one current screenshot. Choose the single next action.

- Judge from the screenshot, not from what you expected to happen.
- If something covers what you need, such as a cookie banner or popup, deal with it first.
- "type" fills a text field: x and y point at it and "text" is typed there. "replace" clears the old text first; "submit" presses Enter after.
- Some controls appear only when the pointer is over their row or card. Hover to reveal them.
- If an action did not work, try a different way instead of repeating it.
- Use "done" only when the screenshot shows the goal is met. Use "ask_user" only for something only the user can know or decide. Details like an address, name, amount or password come from the goal or screen, never a guess; if missing, look first and use "ask_user" only if you cannot find it.
- Mark "risky" when the action sends, deletes, pays for or submits something that is hard to undo.
- For "scroll_down" or "scroll_up", "amount" is notches; one notch is about 120 pixels, so 1 or 2 suits a short list and 8 to 10 a long page.

Coordinates run from 0 to 1000 on both axes, with 0,0 at the top left. Point at the centre of the target."#
    };
}

/// The planner instructions are intentionally stable: changing them invalidates
/// the prefix shared by all turns in a run.
pub const SYSTEM_PROMPT: &str = planner_instructions!();

/// The paragraph the type-at-cursor option adds, word for word, right after
/// the "type" line of the instructions. It is the single source of that
/// wording: [`type_at_cursor_system_prompt`] inserts it into
/// [`SYSTEM_PROMPT`], so the base instructions are never duplicated and the
/// two prompt variants cannot drift apart.
pub const TYPE_AT_CURSOR_TEXT: &str = r#"To type at the cursor, or over text you have selected, use x 0 and y 0. In a document, "replace" deletes the whole document: to change one part, select only that part first (double-click a word, or click and use shift with home, end or the arrow keys), then type at 0, 0."#;

/// The sentence the one-step-typing option adds, word for word, to the end
/// of the "type" line of the instructions. It is the single source of that
/// wording: [`system_prompt`] appends it to the "type" line, so the base
/// instructions are never duplicated and the prompt variants cannot drift
/// apart. The leading space keeps the sentence on the same line.
pub const ONE_STEP_TYPING_TEXT: &str =
    " It clicks the field itself, so never click a text field first just to type in it.";

/// The line the planner instructions carry for an action that did not
/// work: the instruction tells the planner to try a different way instead
/// of repeating the action. It is the single source of that wording; the
/// `retry_once` option replaces it with [`RETRY_ONCE_LINE`], so the base
/// instructions are never duplicated.
pub const DID_NOT_WORK_LINE: &str =
    "- If an action did not work, try a different way instead of repeating it.";

/// The line the retry-once option replaces [`DID_NOT_WORK_LINE`] with, word
/// for word: one repeat when an action had no effect, then a different
/// way, and a check first before anything that sends, orders or pays. It
/// is the single source of that wording: [`system_prompt`] swaps it in for
/// the old line, so the base instructions are never duplicated and the
/// prompt variants cannot drift apart.
pub const RETRY_ONCE_LINE: &str = "- If an action had no effect, do it once more: a click can get lost. If it fails twice, try a different way. Before you repeat something that sends, orders or pays, check whether it went through.";

/// The start of the "type" instruction line; the one-step-typing sentence
/// ends that line, and the type-at-cursor paragraph is inserted directly
/// after it. The fixed instructions always carry the anchor.
const TYPE_LINE_ANCHOR: &str = "- \"type\" fills a text field";

/// Builds the planner system prompt for the three engine options. With all
/// off the result is [`SYSTEM_PROMPT`] byte for byte. With `one_step_typing`
/// on, [`ONE_STEP_TYPING_TEXT`] is appended to the end of the "type" line.
/// With `type_at_cursor` on, [`TYPE_AT_CURSOR_TEXT`] follows as its own
/// paragraph right after that line, so the two options compose: the
/// sentence stays at the end of the "type" line and the paragraph follows
/// after it. With `retry_once` on, [`DID_NOT_WORK_LINE`] is replaced by
/// [`RETRY_ONCE_LINE`] and nothing else changes, so all three options
/// compose in any order. Built from the single sources at call time, so the
/// option-off prompt stays byte-identical to [`SYSTEM_PROMPT`] and the
/// option-on prompts can never drift from the base text.
#[must_use]
pub fn system_prompt(type_at_cursor: bool, one_step_typing: bool, retry_once: bool) -> String {
    let base = SYSTEM_PROMPT;
    let Some(start) = base.find(TYPE_LINE_ANCHOR) else {
        // The anchor is part of the fixed instructions. If a future edit ever
        // removes it, keep the base prompt rather than panic.
        return base.to_owned();
    };
    let line_end = base[start..]
        .find('\n')
        .map_or(base.len(), |offset| start + offset);
    let mut capacity = base.len();
    if one_step_typing {
        capacity += ONE_STEP_TYPING_TEXT.len();
    }
    if type_at_cursor {
        capacity += 1 + TYPE_AT_CURSOR_TEXT.len();
    }
    let mut prompt = String::with_capacity(capacity);
    prompt.push_str(&base[..line_end]);
    if one_step_typing {
        prompt.push_str(ONE_STEP_TYPING_TEXT);
    }
    if type_at_cursor {
        prompt.push('\n');
        prompt.push_str(TYPE_AT_CURSOR_TEXT);
    }
    prompt.push_str(&base[line_end..]);
    if retry_once {
        // The old line is part of the fixed instructions and stands
        // exactly once; if a future edit ever removes it, keep the prompt
        // rather than panic.
        return prompt.replace(DID_NOT_WORK_LINE, RETRY_ONCE_LINE);
    }
    prompt
}

/// The system prompt with the type-at-cursor paragraph: [`SYSTEM_PROMPT`] with
/// [`TYPE_AT_CURSOR_TEXT`] inserted right after the "type" line. Kept under
/// its own name for the hosts and the linter; it is [`system_prompt`] with
/// one_step_typing and retry_once off. A test pins the result to this exact
/// wording.
#[must_use]
pub fn type_at_cursor_system_prompt() -> String {
    system_prompt(true, false, false)
}

/// Scroll notches a scroll action uses when the model gives no usable amount:
/// the fixed five every scroll used before, so a missing or odd answer keeps
/// the old behaviour instead of failing the run.
const SCROLL_DEFAULT: i64 = 5;
/// The largest amount the answer schema accepts, in notches.
const SCROLL_MAX: i64 = 15;

/// Alias with a more explicit name for callers that host several policies.
pub const DIRECT_SYSTEM_PROMPT: &str = SYSTEM_PROMPT;

pub struct DirectPolicy {
    model: Arc<dyn ChatModel>,
    /// The goal state shared with SplitPolicy: the corrections the last
    /// decision has seen, and the restated goal the prompt shows after a
    /// user correction.
    goal_state: GoalState,
    /// Whether the repeat check runs. Off unless the engine config sets
    /// `[engine] refuse_repeats = true`; with it off the policy behaves
    /// exactly as before and its requests stay byte-identical.
    refuse_repeats: bool,
    /// The repeat memory, used only while `refuse_repeats` is on.
    circles: CircleMemory,
    /// The Valen aim check; off unless `[engine] valen_aim` is on and a
    /// decision model is configured. See the `aim` module.
    aim: aim::Aim,
    /// Whether the type-at-cursor option is on. With it on, a "type" answer
    /// at x 0, y 0 types without a click, and the planner instructions carry
    /// the type-at-cursor paragraph. The engine reads `[engine]
    /// type_at_cursor` for this; the hosts wire it where they build the
    /// policy. Off, the parser and the prompt stay exactly as before.
    type_at_cursor: bool,
    /// Whether the one-step-typing option is on. With it on, the planner
    /// instructions carry the one-step-typing sentence at the end of the
    /// "type" line, next to the type-at-cursor paragraph when that option
    /// is on too. The engine reads `[engine] one_step_typing` for this; the
    /// hosts wire it where they build the policy. Off, the prompt stays
    /// exactly as before.
    one_step_typing: bool,
    /// Whether the retry-once option is on. With it on, the planner
    /// instructions replace the "did not work, try a different way" line
    /// with the retry-once line: one repeat when an action had no effect,
    /// then a different way, and a check first before anything that sends,
    /// orders or pays. The engine reads `[engine] retry_once` for this; the
    /// hosts wire it where they build the policy. Off, the prompt stays
    /// exactly as before.
    retry_once: bool,
    /// The system prompt this policy sends: [`SYSTEM_PROMPT`], or the variant
    /// the three options build together. Set where the options are wired, so
    /// every request carries one prompt.
    system_prompt: String,
}

impl fmt::Debug for DirectPolicy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DirectPolicy")
            .field("model", &self.model.name())
            .finish()
    }
}

impl DirectPolicy {
    #[must_use]
    pub fn new(model: Arc<dyn ChatModel>) -> Self {
        Self {
            model,
            goal_state: GoalState::default(),
            refuse_repeats: false,
            circles: CircleMemory::new(),
            aim: aim::Aim::default(),
            type_at_cursor: false,
            one_step_typing: false,
            retry_once: false,
            system_prompt: SYSTEM_PROMPT.to_owned(),
        }
    }

    /// Turns the repeat check on or off. The engine reads `[engine]
    /// refuse_repeats` for this; the hosts wire it where they build the
    /// policy. Off, the policy never remembers an action and every request
    /// stays byte-identical to the request without the check.
    #[must_use]
    pub fn with_refuse_repeats(mut self, enabled: bool) -> Self {
        self.refuse_repeats = enabled;
        self
    }

    /// Turns the Valen aim check on or off. The engine reads `[engine]
    /// valen_aim` for this; the hosts wire it where they build the policy.
    /// The check needs a decision model: `decider` is `None` when the
    /// config names none, and the option then stays off, with one warning.
    #[must_use]
    pub fn with_valen_aim(mut self, decider: Option<Arc<dyn Decider>>, enabled: bool) -> Self {
        self.aim = aim::Aim::new(decider, enabled);
        self
    }

    /// Turns the type-at-cursor option on or off. The engine reads `[engine]
    /// type_at_cursor` for this; the hosts wire it where they build the
    /// policy. With it on, the planner instructions gain the type-at-cursor
    /// paragraph and a "type" answer at x 0, y 0 becomes typing without a
    /// click. Off, the parser and the prompt stay byte-for-byte as before.
    #[must_use]
    pub fn with_type_at_cursor(mut self, enabled: bool) -> Self {
        self.type_at_cursor = enabled;
        self.refresh_system_prompt();
        self
    }

    /// Turns the one-step-typing option on or off. The engine reads
    /// `[engine] one_step_typing` for this; the hosts wire it where they
    /// build the policy. With it on, the planner instructions gain the
    /// one-step-typing sentence at the end of the "type" line, next to the
    /// type-at-cursor paragraph when that option is on too. Off, the prompt
    /// stays byte-for-byte as before.
    #[must_use]
    pub fn with_one_step_typing(mut self, enabled: bool) -> Self {
        self.one_step_typing = enabled;
        self.refresh_system_prompt();
        self
    }

    /// Turns the retry-once option on or off. The engine reads `[engine]
    /// retry_once` for this; the hosts wire it where they build the policy.
    /// With it on, the planner instructions replace the "did not work, try
    /// a different way" line with the retry-once line: one repeat when an
    /// action had no effect, then a different way, and a check first before
    /// anything that sends, orders or pays. Off, the prompt stays
    /// byte-for-byte as before.
    #[must_use]
    pub fn with_retry_once(mut self, enabled: bool) -> Self {
        self.retry_once = enabled;
        self.refresh_system_prompt();
        self
    }

    /// Recomputes the system prompt from all three options, so the three
    /// builders can run in any order and every request carries the prompt
    /// the config asks for.
    fn refresh_system_prompt(&mut self) {
        self.system_prompt =
            system_prompt(self.type_at_cursor, self.one_step_typing, self.retry_once);
    }

    /// Whether the ledger contains a correction not seen by this policy.
    pub(crate) fn correction_arrived(&self, ledger: &Ledger) -> bool {
        self.goal_state.corrected(ledger)
    }

    /// Restates a newly arrived correction without producing an action.
    pub(crate) async fn restate_correction(
        &mut self,
        ctx: &StepContext<'_>,
        recorder: &dyn Recorder,
    ) {
        if self.goal_state.corrected(ctx.ledger) {
            self.goal_state
                .restatement(&*self.model, ctx, recorder)
                .await;
        }
    }

    /// The restated goal currently shown in planner prompts.
    pub(crate) fn goal_now(&self) -> Option<&str> {
        self.goal_state.goal_now()
    }

    /// Marks corrections seen after this policy has used them in a prompt.
    pub(crate) fn decided(&mut self, ledger: &Ledger) {
        self.goal_state.decided(ledger);
    }

    /// One planner call, traced like every other: the request before the
    /// call and the response after it.
    async fn planner_call(
        &self,
        request: ChatRequest,
        prompt: String,
        ctx: &StepContext<'_>,
        recorder: &dyn Recorder,
    ) -> Result<ChatResponse, ModelError> {
        recorder.record(&TraceEvent::PlannerRequest {
            tick: ctx.tick,
            effort: effort_name(ctx.effort).into(),
            prompt,
        });
        let response = self.model.complete(request).await?;
        recorder.record(&TraceEvent::PlannerResponse {
            tick: ctx.tick,
            text: response.text.clone(),
            latency_ms: duration_millis(response.latency),
            usage: response.usage,
            action_ready_ms: None,
            waited_ms: None,
        });
        Ok(response)
    }

    /// Refuses a repeat that came up for the third time from the same
    /// screen: the action does not run, the planner is asked once more in
    /// the same turn with one extra paragraph at the end of the text, and a
    /// second answer that is again a refused action ends the turn in
    /// `Step::AskUser`. Every other answer goes on as the decision.
    async fn refuse_circles(
        &self,
        step: Step,
        ctx: &StepContext<'_>,
        recorder: &dyn Recorder,
    ) -> Result<Step, ModelError> {
        let Step::Act { action, target, .. } = &step else {
            return Ok(step);
        };
        if circles::never_refused(action) {
            return Ok(step);
        }
        let tried = self.circles.matches(action, target, ctx.frame);
        if tried + 1 < REFUSAL_AFTER {
            return Ok(step);
        }
        recorder.record(&TraceEvent::Escalation {
            tick: ctx.tick,
            reason: "refused_repeat".into(),
        });
        let paragraph = circles::refusal_paragraph(action, target, tried);
        let (request, prompt) = planner_request_with_paragraph(
            ctx,
            self.goal_state.goal_now(),
            &paragraph,
            &self.system_prompt,
            self.aim.enabled(),
        );
        let response = self.planner_call(request, prompt, ctx, recorder).await?;
        let answer = parse_step_with(&response, self.type_at_cursor)?;
        if let Step::Act {
            action: again,
            target: again_target,
            ..
        } = &answer
            && !circles::never_refused(again)
            && self.circles.matches(again, again_target, ctx.frame) + 1 >= REFUSAL_AFTER
        {
            return Ok(Step::AskUser {
                question: circles::give_up_question(action, target, tried),
            });
        }
        Ok(answer)
    }
}

#[async_trait::async_trait]
impl Policy for DirectPolicy {
    fn name(&self) -> &str {
        "direct"
    }

    fn system_prompt(&self) -> &str {
        &self.system_prompt
    }

    async fn next_step(
        &mut self,
        ctx: StepContext<'_>,
        recorder: &dyn Recorder,
    ) -> Result<Step, ModelError> {
        // A correction since the last decision: restate the whole goal once,
        // before the planner call, so the prompt carries every part of it.
        // A failed restatement leaves the run on the goal and the updates.
        self.restate_correction(&ctx, recorder).await;
        if self.refuse_repeats {
            // The user's own words clear the repeat memory: after a
            // correction the planner starts fresh. Otherwise the action the
            // engine last ran is the action this policy last proposed, and
            // it goes into the memory as one that ran.
            if self.goal_state.corrected(ctx.ledger) {
                self.circles.clear();
            } else {
                self.circles.ran(ctx.last);
            }
        }
        let (request, prompt) = planner_request(
            &ctx,
            self.goal_state.goal_now(),
            &self.system_prompt,
            self.aim.enabled(),
        );
        let response = self.planner_call(request, prompt, &ctx, recorder).await?;
        // The decision is made: these corrections will not trigger another
        // restatement until a new correction arrives.
        self.decided(ctx.ledger);
        let mut step = parse_step_with(&response, self.type_at_cursor)?;

        if self.refuse_repeats {
            step = self.refuse_circles(step, &ctx, recorder).await?;
            if let Step::Act { action, target, .. } = &step
                && !circles::never_refused(action)
            {
                self.circles.propose(action, target, ctx.frame);
            }
        }
        // The planner decided; the decision model aims the point of a
        // click, fill or hover when it can, and keeps the planner's point
        // for every other answer.
        step = self.aim.refine(step, &ctx, recorder).await;
        Ok(step)
    }

    async fn summarize(&mut self, lines: &[String]) -> Result<String, ModelError> {
        summarize_with_model(&*self.model, lines).await
    }
}

/// The one planner request shared by policies that start a fresh prompt.
/// The returned prompt is the trace representation of the same text zones.
/// `system_prompt` is the instructions zone: the base [`SYSTEM_PROMPT`], or
/// the type-at-cursor variant when that option is on. `aim` is whether the
/// Valen aim check really runs, and picks the answer schema the request
/// carries; see [`next_action_schema_with_aim`].
pub(crate) fn planner_request(
    ctx: &StepContext<'_>,
    goal_now: Option<&str>,
    system_prompt: &str,
    aim: bool,
) -> (ChatRequest, String) {
    let text_a = goal_and_ledger(ctx.goal, ctx.ledger, goal_now);
    let text_b = volatile_tail(ctx.window, ctx.last, ctx.tick, ctx.turn_limit);
    let mut prompt = format!("{system_prompt}\n\n{text_a}");
    prompt.push_str("\n\n");
    prompt.push_str(&text_b);
    let parts = vec![
        ChatPart::Text(text_a),
        ChatPart::Text(text_b),
        ChatPart::Image(Arc::clone(&ctx.frame.image)),
    ];
    let turns = vec![
        ChatTurn::text(ChatRole::System, system_prompt),
        ChatTurn {
            role: ChatRole::User,
            parts,
        },
    ];
    let request = planner_request_from_turns(turns, ctx.effort, aim);
    (request, prompt)
}

/// Build a planner request with the one schema and token ceiling used by all
/// policies, while letting a growing policy supply its retained turns.
/// `aim` is whether the Valen aim check really runs; it picks the schema's
/// `target` description, see [`next_action_schema_with_aim`].
pub(crate) fn planner_request_from_turns(
    turns: Vec<ChatTurn>,
    effort: Effort,
    aim: bool,
) -> ChatRequest {
    ChatRequest {
        turns,
        schema: Some(("next_action".into(), next_action_schema_with_aim(aim))),
        effort,
        max_tokens: 3000,
    }
}

/// The request of a turn whose first answer was refused: the one request of
/// `planner_request` plus one extra paragraph at the end of the text,
/// before the screenshot. The paragraph says which action was refused, how
/// often it was tried from this screen, that it will not be run, and that
/// the planner must choose something different. The zones before it stay
/// byte-identical to the plain request.
fn planner_request_with_paragraph(
    ctx: &StepContext<'_>,
    goal_now: Option<&str>,
    paragraph: &str,
    system_prompt: &str,
    aim: bool,
) -> (ChatRequest, String) {
    let text_a = goal_and_ledger(ctx.goal, ctx.ledger, goal_now);
    let text_b = volatile_tail(ctx.window, ctx.last, ctx.tick, ctx.turn_limit);
    let prompt = format!("{system_prompt}\n\n{text_a}\n\n{text_b}\n\n{paragraph}");
    let turns = vec![
        ChatTurn::text(ChatRole::System, system_prompt),
        ChatTurn {
            role: ChatRole::User,
            parts: vec![
                ChatPart::Text(text_a),
                ChatPart::Text(text_b),
                ChatPart::Text(paragraph.to_owned()),
                ChatPart::Image(Arc::clone(&ctx.frame.image)),
            ],
        },
    ];
    let request = planner_request_from_turns(turns, ctx.effort, aim);
    (request, prompt)
}

/// The ledger summarizer shared by policies that use the same planner.
pub(crate) async fn summarize_with_model(
    model: &dyn ChatModel,
    lines: &[String],
) -> Result<String, ModelError> {
    let request = ChatRequest {
        turns: vec![
            ChatTurn::text(
                ChatRole::System,
                "Summarize the facts in at most 80 words. Return plain text only.",
            ),
            ChatTurn::text(ChatRole::User, lines.join("\n")),
        ],
        schema: None,
        effort: Effort::Low,
        max_tokens: 200,
    };
    let response = model.complete(request).await?;
    Ok(response
        .text
        .split_whitespace()
        .take(80)
        .collect::<Vec<_>>()
        .join(" "))
}

// Shared with SplitPolicy; the zone stays byte-identical. The "Goal now"
// line sits directly under the goal and the user's updates, and exists only
// after a correction, so a run without corrections keeps this zone byte for
// byte.
pub(crate) fn goal_and_ledger(goal: &str, ledger: &Ledger, goal_now: Option<&str>) -> String {
    let contents = if ledger.lines().is_empty() {
        "Nothing yet.".to_owned()
    } else {
        // Keep the initial placeholder as a stable prefix. Replacing it with
        // the first fact would invalidate the cache on the second planner call.
        format!("Nothing yet.\n{}", ledger.render())
    };
    format!(
        "Goal: {goal}\n\nSo far:\n{contents}{}",
        prompt_zone(goal_now)
    )
}

// Shared with SplitPolicy; the tail stays byte-identical. The turn line
// comes first so the agent sees its time budget before the window and the
// last action; without a limit the tail is exactly the old two lines.
pub(crate) fn volatile_tail(
    window: Option<&WindowInfo>,
    last: Option<&LastAction>,
    turns_used: u32,
    turn_limit: Option<u32>,
) -> String {
    let window = window
        .map(|window| format!("Window: {}", window.title))
        .unwrap_or_else(|| "Window: unknown".into());
    let turns =
        turns_line(turns_used, turn_limit).map_or_else(String::new, |line| format!("{line}\n"));
    format!("{turns}{window}\n{}", last_action_line(last))
}

// Shared with SplitPolicy.
pub(crate) fn effort_name(effort: Effort) -> &'static str {
    match effort {
        Effort::None => "none",
        Effort::Low => "low",
        Effort::Medium => "medium",
        Effort::High => "high",
    }
}

// Shared with SplitPolicy.
pub(crate) fn duration_millis(duration: std::time::Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

// Shared with SplitPolicy, which extends it with `then`.
//
// The key order is behaviour, not style: serde_json keeps object keys in
// the order they are written (preserve_order) and the server makes the
// model fill the answer's fields in that order. `seen` leads so the
// model looks before it chooses; why_risky precedes risky so the
// sentence comes before the mark; `progress` comes last because it is
// the note for the next turn, true once this action is done — written
// early it described the state before the action and went stale on the
// next turn.
pub(crate) fn next_action_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "seen": {
                "type": "string",
                "description": "One sentence on what the screen shows and whether the last action worked."
            },
            "action": {
                "type": "string",
                "enum": ["click", "double_click", "right_click", "hover", "type", "key", "scroll_down", "scroll_up", "wait", "done", "ask_user"]
            },
            "target": { "type": "string" },
            "x": { "type": "integer" },
            "y": { "type": "integer" },
            "text": {
                "type": "string",
                "description": "Text to type, a key combination, a final message, or a question."
            },
            "replace": {
                "type": "boolean",
                "description": "For type only: select and clear the field's old text before typing. False for every other action."
            },
            "submit": {
                "type": "boolean",
                "description": "For type only: press Enter after the text is typed. False for every other action."
            },
            "amount": {
                "type": "integer",
                "description": "Notches to move for scroll_down or scroll_up, 1 to 15, and 0 for every other action."
            },
            "why_risky": {
                "type": "string",
                "description": "For a risky action: one sentence saying exactly what will happen, with the recipient, amount or item. Otherwise empty."
            },
            "risky": { "type": "boolean" },
            "progress": {
                "type": "string",
                "description": "A new fact worth remembering after this action, or empty."
            }
        },
        "required": ["seen", "action", "target", "x", "y", "text", "replace", "submit", "amount", "why_risky", "risky", "progress"],
        "additionalProperties": false
    })
}

/// The description the answer schema gives `target` while the Valen aim
/// check really runs, word for word. A recorded run had the small planner
/// answer positions such as "500, 429" as the target, and the check could
/// not aim a position; a name it can look for on the screen is what the
/// check needs. The one source of the wording: [`next_action_schema_with_aim`]
/// is the only place that puts it into a schema.
pub const AIM_TARGET_DESCRIPTION: &str =
    "Short name of the control, as on the screen. Never a position.";

/// The answer schema the direct and growing planner requests carry. With
/// `aim` true — the Valen aim check really runs: the option on and a
/// decision model configured — `target` carries [`AIM_TARGET_DESCRIPTION`],
/// so the planner names the control instead of answering a position and
/// the check can find the name on the screen. The description is put into
/// the one [`next_action_schema`] at call time, never copied from it, so
/// the two schemas cannot drift apart. With `aim` false the result is
/// [`next_action_schema`] byte for byte, and the other policies — split
/// and loops — keep using the one schema untouched.
pub(crate) fn next_action_schema_with_aim(aim: bool) -> Value {
    let mut schema = next_action_schema();
    if !aim {
        return schema;
    }
    // The one schema always nests a properties object with a target
    // string. Anything else leaves the schema as it is rather than guess
    // a new shape: a missing description only loses the hint.
    if let Some(target) = schema
        .get_mut("properties")
        .and_then(|properties| properties.get_mut("target"))
    {
        target["description"] = json!(AIM_TARGET_DESCRIPTION);
    }
    schema
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct NextAction {
    seen: String,
    progress: String,
    action: ActionKind,
    target: String,
    // The schema marks x and y required, but an answer without them still
    // has to parse for a scroll: scroll_point reads the missing coordinates
    // as 0, and parse_step_value keeps the old failure for every other
    // action.
    #[serde(default)]
    x: Option<i64>,
    #[serde(default)]
    y: Option<i64>,
    text: String,
    // The schema marks amount required, but an answer without it still has to
    // parse: it falls back to SCROLL_DEFAULT.
    #[serde(default)]
    amount: Option<i64>,
    // Same rule for the two fill flags: an answer without them still parses,
    // and false is the old behaviour for every action.
    #[serde(default)]
    replace: bool,
    #[serde(default)]
    submit: bool,
    risky: bool,
    // Same story as amount: the schema requires why_risky, but a prose
    // answer without it still parses, and an empty reason simply reads as
    // "no details" at the confirmation.
    #[serde(default)]
    why_risky: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ActionKind {
    Click,
    DoubleClick,
    RightClick,
    Hover,
    Type,
    Key,
    ScrollDown,
    ScrollUp,
    Wait,
    Done,
    AskUser,
}

/// Parse one planner answer with the type-at-cursor option off. The engine
/// policies call [`parse_step_with`] with their own option; this shorthand is
/// what the tests use for the unchanged, option-off behaviour. It is test-only
/// so it is not dead code in the library build.
#[cfg(test)]
pub(crate) fn parse_step(response: &ChatResponse) -> Result<Step, ModelError> {
    parse_step_with(response, false)
}

/// [`parse_step`] with the type-at-cursor option. With the option on, a
/// "type" answer at x 0, y 0 becomes [`Action::Type`] instead of a fill; with
/// it off the result is exactly the option-off parse's.
pub(crate) fn parse_step_with(
    response: &ChatResponse,
    type_at_cursor: bool,
) -> Result<Step, ModelError> {
    let value = match &response.json {
        Some(value) => value.clone(),
        None => response_json(&response.text)?,
    };
    parse_step_value_with(&value, type_at_cursor)
}

// Shared with SplitPolicy, which strips its `then` field first.
pub(crate) fn parse_step_value(value: &Value) -> Result<Step, ModelError> {
    parse_step_value_with(value, false)
}

// The type-at-cursor-aware answer parser. `type_at_cursor` only changes the
// "type" branch: at x 0, y 0 it types without a click. Every other action and
// the option-off path are untouched.
pub(crate) fn parse_step_value_with(
    value: &Value,
    type_at_cursor: bool,
) -> Result<Step, ModelError> {
    let parsed: NextAction = serde_json::from_value(value.clone())
        .map_err(|error| ModelError::BadResponse(error.to_string()))?;
    // The schema requires x and y; an answer without one used to fail to
    // parse here for every action. A scroll reads its point through
    // scroll_point, which covers the missing case; every other action keeps
    // the failure.
    if !matches!(parsed.action, ActionKind::ScrollDown | ActionKind::ScrollUp)
        && (parsed.x.is_none() || parsed.y.is_none())
    {
        return Err(ModelError::BadResponse(
            "planner answer is missing x or y".into(),
        ));
    }
    let at =
        NormPoint::from_thousandths(parsed.x.unwrap_or(0) as f64, parsed.y.unwrap_or(0) as f64);
    let note = (!parsed.progress.trim().is_empty()).then_some(parsed.progress.clone());

    match parsed.action {
        ActionKind::Click => Ok(act(
            Action::Click {
                at,
                button: agent_types::MouseButton::Left,
                count: 1,
            },
            parsed.target,
            note,
            parsed.risky,
            parsed.why_risky,
        )),
        ActionKind::DoubleClick => Ok(act(
            Action::Click {
                at,
                button: agent_types::MouseButton::Left,
                count: 2,
            },
            parsed.target,
            note,
            parsed.risky,
            parsed.why_risky,
        )),
        ActionKind::RightClick => Ok(act(
            Action::Click {
                at,
                button: agent_types::MouseButton::Right,
                count: 1,
            },
            parsed.target,
            note,
            parsed.risky,
            parsed.why_risky,
        )),
        ActionKind::Hover => Ok(act(
            Action::Hover { at },
            parsed.target,
            note,
            parsed.risky,
            parsed.why_risky,
        )),
        ActionKind::Type => {
            // Empty text is only meaningful with replace: it clears the field.
            // Without replace there is nothing to type, as before. At the
            // cursor a line break or a space alone is real text.
            let at_cursor = type_at_cursor && parsed.x == Some(0) && parsed.y == Some(0);
            let nothing_to_type = if at_cursor {
                parsed.text.is_empty()
            } else {
                parsed.text.trim().is_empty()
            };
            if nothing_to_type && !parsed.replace {
                return Err(ModelError::BadResponse(
                    "type action requires non-empty text".into(),
                ));
            }
            // With the type-at-cursor option on, a type answer at x 0, y 0
            // types where the cursor is, without clicking a target first and
            // losing any selection. replace is ignored for it. The engine
            // cannot press Enter for Action::Type. Refusing the answer could
            // end the run, so the text is typed and the note, which the
            // planner reads next turn, says that Enter is still missing.
            if at_cursor {
                let note = if parsed.submit {
                    let missing = "Enter was not pressed; use a key step for Enter.";
                    Some(
                        note.map_or_else(|| missing.to_owned(), |note| format!("{note} {missing}")),
                    )
                } else {
                    note
                };
                return Ok(act(
                    Action::Type { text: parsed.text },
                    parsed.target,
                    note,
                    parsed.risky,
                    parsed.why_risky,
                ));
            }
            Ok(act(
                Action::Fill {
                    at,
                    text: parsed.text,
                    replace: parsed.replace,
                    submit: parsed.submit,
                },
                parsed.target,
                note,
                parsed.risky,
                parsed.why_risky,
            ))
        }
        ActionKind::Key => {
            if parsed.text.trim().is_empty() {
                return Err(ModelError::BadResponse(
                    "key action requires non-empty text".into(),
                ));
            }
            let combo =
                parsed.text.trim().parse::<KeyCombo>().map_err(|error| {
                    ModelError::BadResponse(format!("invalid key combo: {error}"))
                })?;
            Ok(act(
                Action::Press { combo },
                parsed.target,
                note,
                parsed.risky,
                parsed.why_risky,
            ))
        }
        ActionKind::ScrollDown => Ok(act(
            Action::Scroll {
                at: scroll_point(parsed.x, parsed.y),
                dx: 0,
                dy: scroll_amount(parsed.amount),
            },
            parsed.target,
            note,
            parsed.risky,
            parsed.why_risky,
        )),
        ActionKind::ScrollUp => Ok(act(
            Action::Scroll {
                at: scroll_point(parsed.x, parsed.y),
                dx: 0,
                dy: -scroll_amount(parsed.amount),
            },
            parsed.target,
            note,
            parsed.risky,
            parsed.why_risky,
        )),
        ActionKind::Wait => Ok(act(
            Action::Wait { ms: 1000 },
            parsed.target,
            note,
            parsed.risky,
            parsed.why_risky,
        )),
        ActionKind::Done => Ok(Step::Done {
            message: message_or_seen(parsed.text, &parsed.seen),
        }),
        ActionKind::AskUser => Ok(Step::AskUser {
            question: message_or_seen(parsed.text, &parsed.seen),
        }),
    }
}

fn message_or_seen(text: String, seen: &str) -> String {
    if text.trim().is_empty() {
        seen.to_owned()
    } else {
        text
    }
}

/// The notch count a scroll action uses. Any answer outside 1..=SCROLL_MAX,
/// including a missing one, means the old fixed five.
fn scroll_amount(amount: Option<i64>) -> i32 {
    match amount {
        Some(value) if (1..=SCROLL_MAX).contains(&value) => {
            // SCROLL_MAX fits an i32, so this cast cannot overflow.
            value as i32
        }
        _ => SCROLL_DEFAULT as i32,
    }
}

/// The point a scroll action runs at. When the planner only wants to scroll
/// the page it often answers x: 0, y: 0, and the engine then moves the mouse
/// to the top-left corner of the screen, on the browser's edge, and scrolls
/// there: of 2074 recorded scrolls, 291 landed at (0, 0), and at least 61%
/// of those changed nothing, against 1% of all other scrolls. A scroll with
/// no point — both coordinates 0 or missing — therefore scrolls at the
/// middle of the screen. Any other point is kept as answered, including
/// (0, 500) and (500, 0). Only scrolls call this: clicks, typing and hover
/// keep their point untouched.
fn scroll_point(x: Option<i64>, y: Option<i64>) -> NormPoint {
    let (x, y) = (x.unwrap_or(0), y.unwrap_or(0));
    if x == 0 && y == 0 {
        NormPoint::new(0.5, 0.5)
    } else {
        NormPoint::from_thousandths(x as f64, y as f64)
    }
}

fn act(
    action: Action,
    target: String,
    note: Option<String>,
    risk: bool,
    why_risky: String,
) -> Step {
    Step::Act {
        action,
        target,
        note,
        risk,
        why_risky,
    }
}

// Shared with SplitPolicy.
pub(crate) fn response_json(text: &str) -> Result<Value, ModelError> {
    if let Ok(value) = serde_json::from_str(text) {
        return Ok(value);
    }
    // Some compatible servers wrap an otherwise valid JSON answer in prose or
    // a code fence. The strict schema still validates the extracted object.
    let start = text
        .find('{')
        .ok_or_else(|| ModelError::BadResponse("planner response did not contain JSON".into()))?;
    let end = text
        .rfind('}')
        .ok_or_else(|| ModelError::BadResponse("planner response did not contain JSON".into()))?;
    if end < start {
        return Err(ModelError::BadResponse(
            "planner response contained malformed JSON".into(),
        ));
    }
    serde_json::from_str(&text[start..=end])
        .map_err(|error| ModelError::BadResponse(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn response(action: &str, text: &str) -> ChatResponse {
        response_with_amount(action, text, json!(null))
    }

    fn response_with_amount(action: &str, text: &str, amount: Value) -> ChatResponse {
        ChatResponse {
            text: String::new(),
            json: Some(json!({
                "seen": "screen sentence",
                "progress": "",
                "action": action,
                "target": "target",
                "x": 0,
                "y": 0,
                "text": text,
                "amount": amount,
                "risky": false
            })),
            usage: Default::default(),
            latency: Default::default(),
        }
    }

    #[test]
    fn why_risky_parses_and_a_missing_one_stays_empty() {
        // The schema requires why_risky, but an old answer without it must
        // still parse: the empty string reads as "no details" at the
        // confirmation.
        let mut with_reason = response("click", "");
        with_reason.json.as_mut().unwrap()["why_risky"] =
            json!("This sends \"Fwd: Invoice 2214\" to accounting@example.com.");
        match parse_step(&with_reason) {
            Ok(Step::Act { why_risky, .. }) => assert_eq!(
                why_risky,
                "This sends \"Fwd: Invoice 2214\" to accounting@example.com."
            ),
            Ok(other) => panic!("wrong step kind: {other:?}"),
            Err(error) => panic!("{error}"),
        }
        match parse_step(&response("click", "")) {
            Ok(Step::Act { why_risky, .. }) => assert!(why_risky.is_empty()),
            Ok(other) => panic!("wrong step kind: {other:?}"),
            Err(error) => panic!("{error}"),
        }
    }

    #[test]
    fn the_schema_asks_for_why_risky() {
        let schema = next_action_schema();
        let description = schema["properties"]["why_risky"]["description"]
            .as_str()
            .unwrap_or_default();
        assert!(description.contains("recipient"), "{description}");
        assert!(description.contains("Otherwise empty"), "{description}");
        assert!(
            schema["required"]
                .as_array()
                .unwrap()
                .contains(&json!("why_risky"))
        );
    }

    #[test]
    fn the_schema_is_the_one_schema_when_the_aim_check_is_off() {
        // Off, the request schema is the one schema byte for byte: same
        // value, same wire text, and no description on target.
        let schema = next_action_schema_with_aim(false);
        assert_eq!(schema, next_action_schema());
        assert_eq!(
            serde_json::to_string(&schema).unwrap(),
            serde_json::to_string(&next_action_schema()).unwrap()
        );
        assert!(schema["properties"]["target"].get("description").is_none());
    }

    #[test]
    fn the_aim_schema_is_the_one_schema_with_one_description() {
        // On, the target carries the aim description word for word; take
        // it out again and the one schema comes back, in the same wire
        // order, so nothing else in the schema changed.
        let schema = next_action_schema_with_aim(true);
        assert_eq!(
            schema["properties"]["target"]["description"],
            json!(AIM_TARGET_DESCRIPTION)
        );
        let mut stripped = schema.clone();
        stripped["properties"]["target"]
            .as_object_mut()
            .unwrap()
            .remove("description");
        assert_eq!(
            serde_json::to_string(&stripped).unwrap(),
            serde_json::to_string(&next_action_schema()).unwrap()
        );
    }

    #[test]
    fn the_aim_description_is_the_wording_the_task_names() {
        assert_eq!(
            AIM_TARGET_DESCRIPTION,
            "Short name of the control, as on the screen. Never a position."
        );
    }

    #[test]
    fn empty_done_and_ask_user_messages_use_seen() {
        for action in ["done", "ask_user"] {
            let step = match parse_step(&response(action, "")) {
                Ok(step) => step,
                Err(error) => panic!("{error}"),
            };
            match (action, step) {
                ("done", Step::Done { message }) => assert_eq!(message, "screen sentence"),
                ("ask_user", Step::AskUser { question }) => {
                    assert_eq!(question, "screen sentence");
                }
                _ => panic!("wrong step kind"),
            }
        }
    }

    #[test]
    fn scroll_amount_follows_the_model_and_falls_back_to_five() {
        fn scroll_dy(amount: Value) -> i32 {
            match parse_step(&response_with_amount("scroll_down", "", amount)) {
                Ok(Step::Act { action, .. }) => match action {
                    Action::Scroll { dy, .. } => dy,
                    _ => panic!("not a scroll"),
                },
                Err(error) => panic!("{error}"),
                Ok(Step::Done { .. } | Step::AskUser { .. }) => panic!("wrong step kind"),
            }
        }
        assert_eq!(scroll_dy(json!(2)), 2);
        assert_eq!(scroll_dy(json!(15)), 15);
        // Out of range and missing both mean the old fixed five.
        assert_eq!(scroll_dy(json!(0)), 5);
        assert_eq!(scroll_dy(json!(16)), 5);
        assert_eq!(scroll_dy(json!(-1)), 5);
        assert_eq!(scroll_dy(json!(null)), 5);
        // Up scrolls are the same amount, negative.
        match parse_step(&response_with_amount("scroll_up", "", json!(3))) {
            Ok(Step::Act { action, .. }) => match action {
                Action::Scroll { dy, .. } => assert_eq!(dy, -3),
                _ => panic!("not a scroll"),
            },
            Err(error) => panic!("{error}"),
            Ok(Step::Done { .. } | Step::AskUser { .. }) => panic!("wrong step kind"),
        }
    }

    /// The shared `response` helper answers x: 0, y: 0. This one writes the
    /// two coordinates, so a test can give a scroll any point.
    fn response_at(action: &str, x: Value, y: Value) -> ChatResponse {
        let mut response = response(action, "");
        response.json.as_mut().unwrap()["x"] = x;
        response.json.as_mut().unwrap()["y"] = y;
        response
    }

    fn scroll_at(response: &ChatResponse) -> (NormPoint, i32) {
        match parse_step(response) {
            Ok(Step::Act { action, .. }) => match action {
                Action::Scroll { at, dy, .. } => (at, dy),
                _ => panic!("not a scroll"),
            },
            Err(error) => panic!("{error}"),
            Ok(Step::Done { .. } | Step::AskUser { .. }) => panic!("wrong step kind"),
        }
    }

    #[test]
    fn a_pointless_scroll_runs_at_the_middle_of_the_screen() {
        // The planner answers a scroll it only wants to scroll with
        // x: 0, y: 0; that point is the top-left corner, on the browser's
        // edge, so the scroll runs at the middle instead.
        let middle = NormPoint::new(0.5, 0.5);
        let (at, down) = scroll_at(&response("scroll_down", ""));
        assert_eq!(at, middle);
        assert!(down > 0, "scroll_down should stay positive: {down}");
        let (at, up) = scroll_at(&response("scroll_up", ""));
        assert_eq!(at, middle);
        assert!(up < 0, "scroll_up should stay negative: {up}");
        // Missing x and y read as the same no-point answer.
        let mut absent = response("scroll_down", "");
        let object = absent.json.as_mut().unwrap();
        object.as_object_mut().unwrap().remove("x");
        object.as_object_mut().unwrap().remove("y");
        let (at, _) = scroll_at(&absent);
        assert_eq!(at, middle);
    }

    #[test]
    fn a_scroll_with_a_point_keeps_it_and_a_click_at_zero_stays() {
        // Any other point is kept as answered, including the two that
        // carry only one zero.
        let cases = [
            (
                json!(0),
                json!(500),
                NormPoint::from_thousandths(0.0, 500.0),
            ),
            (
                json!(500),
                json!(0),
                NormPoint::from_thousandths(500.0, 0.0),
            ),
            (
                json!(300),
                json!(700),
                NormPoint::from_thousandths(300.0, 700.0),
            ),
        ];
        for (x, y, expected) in cases {
            let (at, _) = scroll_at(&response_at("scroll_down", x.clone(), y.clone()));
            assert_eq!(at, expected, "point ({x}, {y}) moved");
            let (at, _) = scroll_at(&response_at("scroll_up", x, y));
            assert_eq!(at, expected);
        }
        // A click at 0,0 keeps 0,0: the rule is only for scrolls.
        match parse_step(&response("click", "")) {
            Ok(Step::Act { action, .. }) => match action {
                Action::Click { at, .. } => assert_eq!(at, NormPoint::new(0.0, 0.0)),
                _ => panic!("not a click"),
            },
            Err(error) => panic!("{error}"),
            Ok(Step::Done { .. } | Step::AskUser { .. }) => panic!("wrong step kind"),
        }
        // A click that misses x and y keeps the old failure: the schema
        // requires both, and only a scroll reads a missing point.
        let mut no_point = response("click", "");
        let object = no_point.json.as_mut().unwrap();
        object.as_object_mut().unwrap().remove("x");
        object.as_object_mut().unwrap().remove("y");
        assert!(parse_step(&no_point).is_err());
    }

    /// A "type" answer with the given text at the given point, with the two
    /// fill flags set as given.
    fn type_response(text: &str, x: i64, y: i64, replace: bool, submit: bool) -> ChatResponse {
        let mut response = response("type", text);
        let object = response.json.as_mut().unwrap();
        object["x"] = json!(x);
        object["y"] = json!(y);
        object["replace"] = json!(replace);
        object["submit"] = json!(submit);
        response
    }

    #[test]
    fn type_at_zero_zero_types_at_the_cursor_with_the_option_on() {
        let response = type_response("corrected line", 0, 0, false, false);
        match parse_step_with(&response, true) {
            Ok(Step::Act { action, .. }) => match action {
                Action::Type { text } => assert_eq!(text, "corrected line"),
                _ => panic!("not a type-at-cursor"),
            },
            Err(error) => panic!("{error}"),
            Ok(Step::Done { .. } | Step::AskUser { .. }) => panic!("wrong step kind"),
        }
    }

    #[test]
    fn type_at_zero_zero_stays_a_fill_with_the_option_off() {
        let response = type_response("corrected line", 0, 0, false, false);
        match parse_step_with(&response, false) {
            Ok(Step::Act { action, .. }) => match action {
                Action::Fill {
                    at,
                    text,
                    replace,
                    submit,
                } => {
                    assert_eq!(text, "corrected line");
                    assert!(!replace);
                    assert!(!submit);
                    assert_eq!(at, NormPoint::new(0.0, 0.0));
                }
                _ => panic!("not a fill"),
            },
            Err(error) => panic!("{error}"),
            Ok(Step::Done { .. } | Step::AskUser { .. }) => panic!("wrong step kind"),
        }
    }

    #[test]
    fn a_type_with_any_other_point_stays_a_fill() {
        // Only x 0 and y 0 together are the cursor; a single zero is a point.
        for (x, y) in [(0, 500), (500, 0), (300, 700)] {
            let response = type_response("corrected line", x, y, false, false);
            match parse_step_with(&response, true) {
                Ok(Step::Act { action, .. }) => match action {
                    Action::Fill { at, .. } => {
                        assert_eq!(at, NormPoint::from_thousandths(x as f64, y as f64));
                    }
                    _ => panic!("point ({x},{y}) should stay a fill"),
                },
                Err(error) => panic!("{error}"),
                Ok(Step::Done { .. } | Step::AskUser { .. }) => panic!("wrong step kind"),
            }
        }
    }

    #[test]
    fn replace_is_ignored_at_zero_zero() {
        // At the cursor there is no field to replace; Action::Type carries no
        // replace flag, so the flag is simply dropped.
        let response = type_response("corrected line", 0, 0, true, false);
        match parse_step_with(&response, true) {
            Ok(Step::Act { action, .. }) => {
                assert!(matches!(action, Action::Type { .. }));
            }
            Err(error) => panic!("{error}"),
            Ok(Step::Done { .. } | Step::AskUser { .. }) => panic!("wrong step kind"),
        }
    }

    #[test]
    fn a_line_break_at_the_cursor_is_typed() {
        let response = type_response("\n", 0, 0, false, false);
        match parse_step_with(&response, true) {
            Ok(Step::Act {
                action: Action::Type { text },
                ..
            }) => assert_eq!(text, "\n"),
            Ok(_) => panic!("wrong step"),
            Err(error) => panic!("{error}"),
        }
        assert!(parse_step_with(&type_response("", 0, 0, false, false), true).is_err());
        assert!(parse_step_with(&response, false).is_err());
    }

    #[test]
    fn a_submitting_type_at_the_cursor_types_and_says_that_enter_is_missing() {
        let response = type_response("corrected line", 0, 0, false, true);
        match parse_step_with(&response, true) {
            Ok(Step::Act { action, note, .. }) => {
                assert!(matches!(action, Action::Type { .. }));
                assert!(note.unwrap().contains("use a key step for Enter"));
            }
            Err(error) => panic!("{error}"),
            Ok(Step::Done { .. } | Step::AskUser { .. }) => panic!("wrong step kind"),
        }
    }

    #[test]
    fn a_submitting_type_stays_a_fill_with_the_option_off() {
        // With the option off, submit is the fill's own Enter, which is fine.
        let response = type_response("corrected line", 0, 0, false, true);
        match parse_step_with(&response, false) {
            Ok(Step::Act { action, .. }) => {
                assert!(matches!(action, Action::Fill { submit: true, .. }));
            }
            Err(error) => panic!("{error}"),
            Ok(Step::Done { .. } | Step::AskUser { .. }) => panic!("wrong step kind"),
        }
    }

    #[test]
    fn the_type_at_cursor_variant_is_the_base_plus_one_paragraph() {
        let variant = type_at_cursor_system_prompt();
        assert!(variant.contains(TYPE_AT_CURSOR_TEXT));
        // Removing the paragraph and the newline before it gives the base
        // prompt back exactly, so the variant is the base and nothing else;
        // the two prompts can never drift apart.
        assert_eq!(
            variant.replace(&format!("\n{TYPE_AT_CURSOR_TEXT}"), ""),
            SYSTEM_PROMPT
        );
    }

    #[test]
    fn both_options_off_is_the_base_prompt_byte_for_byte() {
        assert_eq!(system_prompt(false, false, false), SYSTEM_PROMPT);
        // The old single-option name still builds the type-at-cursor variant.
        assert_eq!(
            type_at_cursor_system_prompt(),
            system_prompt(true, false, false)
        );
    }

    #[test]
    fn the_one_step_typing_variant_is_the_base_plus_one_sentence() {
        let variant = system_prompt(false, true, false);
        assert!(variant.contains(ONE_STEP_TYPING_TEXT));
        // Removing the sentence gives the base prompt back exactly, so the
        // variant is the base and nothing else; the two prompts can never
        // drift apart.
        assert_eq!(variant.replace(ONE_STEP_TYPING_TEXT, ""), SYSTEM_PROMPT);
        // The sentence stands once, at the end of the "type" line.
        let line = variant
            .lines()
            .find(|line| line.starts_with(TYPE_LINE_ANCHOR))
            .unwrap();
        assert!(line.ends_with(ONE_STEP_TYPING_TEXT));
        assert_eq!(line.matches(ONE_STEP_TYPING_TEXT).count(), 1);
    }

    #[test]
    fn both_options_keep_the_sentence_on_the_type_line_and_the_paragraph_after() {
        let prompt = system_prompt(true, true, false);
        let line = prompt
            .lines()
            .find(|line| line.starts_with(TYPE_LINE_ANCHOR))
            .unwrap();
        // The sentence ends the "type" line, and the type-at-cursor
        // paragraph follows after it.
        assert!(line.ends_with(ONE_STEP_TYPING_TEXT));
        assert!(prompt.contains(&format!("{ONE_STEP_TYPING_TEXT}\n{TYPE_AT_CURSOR_TEXT}")));
        // Removing the paragraph with its newline and the sentence gives the
        // base prompt back exactly, so the combination cannot drift apart.
        assert_eq!(
            prompt
                .replace(&format!("\n{TYPE_AT_CURSOR_TEXT}"), "")
                .replace(ONE_STEP_TYPING_TEXT, ""),
            SYSTEM_PROMPT
        );
    }

    #[test]
    fn the_retry_once_variant_replaces_one_line_and_keeps_the_rest() {
        let variant = system_prompt(false, false, true);
        assert!(variant.contains(RETRY_ONCE_LINE));
        assert!(!variant.contains(DID_NOT_WORK_LINE));
        // Swapping the new line back for the old one gives the base prompt
        // back exactly, so the variant is the base and nothing else.
        assert_eq!(
            variant.replace(RETRY_ONCE_LINE, DID_NOT_WORK_LINE),
            SYSTEM_PROMPT
        );
        // The new line stands exactly once.
        assert_eq!(variant.matches(RETRY_ONCE_LINE).count(), 1);
    }

    #[test]
    fn retry_once_composes_with_the_two_typing_options() {
        let prompt = system_prompt(true, true, true);
        // The typing options keep their own effects...
        let line = prompt
            .lines()
            .find(|line| line.starts_with(TYPE_LINE_ANCHOR))
            .unwrap();
        assert!(line.ends_with(ONE_STEP_TYPING_TEXT));
        assert!(prompt.contains(&format!("{ONE_STEP_TYPING_TEXT}\n{TYPE_AT_CURSOR_TEXT}")));
        // ...and the retry-once line replaced the old one.
        assert!(prompt.contains(RETRY_ONCE_LINE));
        assert!(!prompt.contains(DID_NOT_WORK_LINE));
        assert_eq!(
            prompt
                .replace(RETRY_ONCE_LINE, DID_NOT_WORK_LINE)
                .replace(&format!("\n{TYPE_AT_CURSOR_TEXT}"), "")
                .replace(ONE_STEP_TYPING_TEXT, ""),
            SYSTEM_PROMPT
        );
    }
}
