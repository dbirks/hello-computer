//! A policy that asks one multimodal planner for every action.

use std::{fmt, sync::Arc};

use agent_types::{
    Action, ChatModel, ChatPart, ChatRequest, ChatResponse, ChatRole, ChatTurn, Effort, KeyCombo,
    ModelError, NormPoint, Recorder, TraceEvent, WindowInfo,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    ledger::Ledger,
    policy::{LastAction, Policy, Step, StepContext, last_action_line},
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
- "left" lists the parts of the goal, including the user's changes, that are not done yet. Use "done" only when "left" is empty and the screenshot shows the goal is met. Use "ask_user" only for something only the user can know or decide. Details like an address, name, amount or password come from the goal or screen, never a guess; if missing, look first and use "ask_user" only if you cannot find it.
- Mark "risky" when the action sends, deletes, pays for or submits something that is hard to undo.
- For "scroll_down" or "scroll_up", "amount" is notches; one notch is about 120 pixels, so 1 or 2 suits a short list and 8 to 10 a long page.

Coordinates run from 0 to 1000 on both axes, with 0,0 at the top left. Point at the centre of the target."#
    };
}

/// The planner instructions are intentionally stable: changing them invalidates
/// the prefix shared by all turns in a run.
pub const SYSTEM_PROMPT: &str = planner_instructions!();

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
        Self { model }
    }
}

#[async_trait::async_trait]
impl Policy for DirectPolicy {
    fn name(&self) -> &str {
        "direct"
    }

    fn system_prompt(&self) -> &str {
        SYSTEM_PROMPT
    }

    async fn next_step(
        &mut self,
        ctx: StepContext<'_>,
        recorder: &dyn Recorder,
    ) -> Result<Step, ModelError> {
        let text_a = goal_and_ledger(ctx.goal, ctx.ledger);
        let text_b = volatile_tail(ctx.window, ctx.last);
        let prompt = format!("{SYSTEM_PROMPT}\n\n{text_a}\n\n{text_b}");
        recorder.record(&TraceEvent::PlannerRequest {
            tick: ctx.tick,
            effort: effort_name(ctx.effort).into(),
            prompt,
        });

        let request = ChatRequest {
            turns: vec![
                ChatTurn::text(ChatRole::System, SYSTEM_PROMPT),
                ChatTurn {
                    role: ChatRole::User,
                    parts: vec![
                        ChatPart::Text(text_a),
                        ChatPart::Text(text_b),
                        ChatPart::Image(Arc::clone(&ctx.frame.image)),
                    ],
                },
            ],
            schema: Some(("next_action".into(), next_action_schema())),
            effort: ctx.effort,
            max_tokens: 3000,
        };
        let response = self.model.complete(request).await?;
        recorder.record(&TraceEvent::PlannerResponse {
            tick: ctx.tick,
            text: response.text.clone(),
            latency_ms: duration_millis(response.latency),
            usage: response.usage,
        });
        parse_step(&response)
    }

    async fn summarize(&mut self, lines: &[String]) -> Result<String, ModelError> {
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
        let response = self.model.complete(request).await?;
        Ok(response
            .text
            .split_whitespace()
            .take(80)
            .collect::<Vec<_>>()
            .join(" "))
    }
}

// Shared with SplitPolicy; the zone stays byte-identical.
pub(crate) fn goal_and_ledger(goal: &str, ledger: &Ledger) -> String {
    let contents = if ledger.lines().is_empty() {
        "Nothing yet.".to_owned()
    } else {
        // Keep the initial placeholder as a stable prefix. Replacing it with
        // the first fact would invalidate the cache on the second planner call.
        format!("Nothing yet.\n{}", ledger.render())
    };
    format!("Goal: {goal}\n\nSo far:\n{contents}")
}

// Shared with SplitPolicy; the tail stays byte-identical.
pub(crate) fn volatile_tail(window: Option<&WindowInfo>, last: Option<&LastAction>) -> String {
    let window = window
        .map(|window| format!("Window: {}", window.title))
        .unwrap_or_else(|| "Window: unknown".into());
    format!("{}\n{}", window, last_action_line(last))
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
            // Right after seen and before the action: the model writes what
            // is still left of the whole goal before it chooses, so it
            // cannot forget a part of it.
            "left": {
                "type": "string",
                "description": "The parts of the goal that are still not done, a few words each. Empty when everything is done."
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
        "required": ["seen", "left", "action", "target", "x", "y", "text", "replace", "submit", "amount", "why_risky", "risky", "progress"],
        "additionalProperties": false
    })
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct NextAction {
    // The schema requires left, but an answer without it still has to
    // parse: an older server or a different model simply has nothing to
    // say about what is left, and empty is the old behaviour.
    #[serde(default)]
    left: String,
    seen: String,
    progress: String,
    action: ActionKind,
    target: String,
    x: i64,
    y: i64,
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

fn parse_step(response: &ChatResponse) -> Result<Step, ModelError> {
    let value = match &response.json {
        Some(value) => value.clone(),
        None => response_json(&response.text)?,
    };
    parse_step_value(&value)
}

// Shared with SplitPolicy, which strips its `then` field first.
pub(crate) fn parse_step_value(value: &Value) -> Result<Step, ModelError> {
    let parsed: NextAction = serde_json::from_value(value.clone())
        .map_err(|error| ModelError::BadResponse(error.to_string()))?;
    let at = NormPoint::from_thousandths(parsed.x as f64, parsed.y as f64);
    let note = (!parsed.progress.trim().is_empty()).then_some(parsed.progress.clone());
    let left = left_text(&parsed.left);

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
            left,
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
            left,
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
            left,
        )),
        ActionKind::Hover => Ok(act(
            Action::Hover { at },
            parsed.target,
            note,
            parsed.risky,
            parsed.why_risky,
            left,
        )),
        ActionKind::Type => {
            // Empty text is only meaningful with replace: it clears the field.
            // Without replace there is nothing to type, as before.
            if parsed.text.trim().is_empty() && !parsed.replace {
                return Err(ModelError::BadResponse(
                    "type action requires non-empty text".into(),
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
                left,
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
                left,
            ))
        }
        ActionKind::ScrollDown => Ok(act(
            Action::Scroll {
                at,
                dx: 0,
                dy: scroll_amount(parsed.amount),
            },
            parsed.target,
            note,
            parsed.risky,
            parsed.why_risky,
            left,
        )),
        ActionKind::ScrollUp => Ok(act(
            Action::Scroll {
                at,
                dx: 0,
                dy: -scroll_amount(parsed.amount),
            },
            parsed.target,
            note,
            parsed.risky,
            parsed.why_risky,
            left,
        )),
        ActionKind::Wait => Ok(act(
            Action::Wait { ms: 1000 },
            parsed.target,
            note,
            parsed.risky,
            parsed.why_risky,
            left,
        )),
        ActionKind::Done => Ok(Step::Done {
            message: message_or_seen(parsed.text, &parsed.seen),
            left,
        }),
        ActionKind::AskUser => Ok(Step::AskUser {
            question: message_or_seen(parsed.text, &parsed.seen),
            left,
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

fn act(
    action: Action,
    target: String,
    note: Option<String>,
    risk: bool,
    why_risky: String,
    left: String,
) -> Step {
    Step::Act {
        action,
        target,
        note,
        risk,
        why_risky,
        left,
    }
}

/// Words that fill `left` without saying anything: the model has nothing
/// left, so it answers with a filler. They count as empty, so a `done`
/// answer is not held open by them. Compared after trimming, lowercasing
/// and stripping trailing punctuation, so "None." matches too.
const EMPTY_LEFT_WORDS: [&str; 9] = [
    "none",
    "nothing",
    "n/a",
    "na",
    "nil",
    "no",
    "-",
    "not applicable",
    "empty",
];

/// The `left` text the step carries: trimmed, and a filler word reads as
/// empty. Everything else stays in the model's own words, however odd;
/// the engine bounds and records it, and the third `done` with anything
/// left is accepted, so a model that fills the field badly cannot loop.
fn left_text(raw: &str) -> String {
    let trimmed = raw.trim();
    let lowered = trimmed.to_lowercase();
    let bare = lowered.trim_end_matches(['.', ',', '!', '?', ':']).trim();
    if EMPTY_LEFT_WORDS.contains(&bare) {
        return String::new();
    }
    trimmed.to_owned()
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

    fn response_with_left(action: &str, text: &str, left: Value) -> ChatResponse {
        let mut response = response(action, text);
        response.json.as_mut().unwrap()["left"] = left;
        response
    }

    #[test]
    fn left_travels_with_the_step_and_filler_words_read_as_empty() {
        match parse_step(&response_with_left("click", "", json!("part A, part B"))) {
            Ok(Step::Act { left, .. }) => assert_eq!(left, "part A, part B"),
            Ok(other) => panic!("wrong step kind: {other:?}"),
            Err(error) => panic!("{error}"),
        }
        match parse_step(&response_with_left(
            "done",
            "finished",
            json!("send the report"),
        )) {
            Ok(Step::Done { message, left }) => {
                assert_eq!(message, "finished");
                assert_eq!(left, "send the report");
            }
            Ok(other) => panic!("wrong step kind: {other:?}"),
            Err(error) => panic!("{error}"),
        }
        // A filler word says "nothing is left", so it reads as empty and a
        // done is not held open by it. Case and trailing punctuation do not
        // matter.
        for filler in [
            "none",
            "Nothing",
            "n/a",
            "N/A.",
            "na",
            "nil",
            "no",
            "-",
            "not applicable",
            "empty",
            "  ",
        ] {
            match parse_step(&response_with_left("done", "finished", json!(filler))) {
                Ok(Step::Done { left, .. }) => assert_eq!(left, "", "filler {filler:?}"),
                Ok(other) => panic!("wrong step kind: {other:?}"),
                Err(error) => panic!("{error}"),
            }
        }
        // A real part of the goal that happens to start with such a word is
        // kept as it is.
        match parse_step(&response_with_left(
            "click",
            "",
            json!("none of the fields filled"),
        )) {
            Ok(Step::Act { left, .. }) => assert_eq!(left, "none of the fields filled"),
            Ok(other) => panic!("wrong step kind: {other:?}"),
            Err(error) => panic!("{error}"),
        }
    }

    #[test]
    fn a_missing_left_field_still_parses_and_reads_as_empty() {
        // The schema requires left, but an older server or a different model
        // may omit it: the answer parses and the run keeps its old behaviour.
        match parse_step(&response("done", "finished")) {
            Ok(Step::Done { message, left }) => {
                assert_eq!(message, "finished");
                assert!(left.is_empty());
            }
            Ok(other) => panic!("wrong step kind: {other:?}"),
            Err(error) => panic!("{error}"),
        }
        match parse_step(&response("click", "")) {
            Ok(Step::Act { left, .. }) => assert!(left.is_empty()),
            Ok(other) => panic!("wrong step kind: {other:?}"),
            Err(error) => panic!("{error}"),
        }
    }

    #[test]
    fn the_schema_puts_left_right_after_seen_and_before_action() {
        let schema = next_action_schema();
        let left = &schema["properties"]["left"];
        assert_eq!(left["type"], "string");
        let description = left["description"].as_str().unwrap_or_default();
        assert!(description.contains("not done"), "{description}");
        assert!(
            description.contains("Empty when everything is done"),
            "{description}"
        );
        let required = schema["required"].as_array().unwrap();
        // Right after seen and before the action fields: the model writes
        // what is left of the whole goal before it chooses.
        assert_eq!(required[0], json!("seen"));
        assert_eq!(required[1], json!("left"));
        assert_eq!(required[2], json!("action"));
        // And the written property order agrees: left follows seen.
        let properties = schema["properties"].as_object().unwrap();
        let written: Vec<&str> = properties.keys().map(String::as_str).collect();
        let seen_at = written.iter().position(|name| *name == "seen").unwrap();
        assert_eq!(written[seen_at + 1], "left");
        assert_eq!(
            written.iter().position(|name| *name == "action"),
            Some(seen_at + 2)
        );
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
    fn empty_done_and_ask_user_messages_use_seen() {
        for action in ["done", "ask_user"] {
            let step = match parse_step(&response(action, "")) {
                Ok(step) => step,
                Err(error) => panic!("{error}"),
            };
            match (action, step) {
                ("done", Step::Done { message, .. }) => assert_eq!(message, "screen sentence"),
                ("ask_user", Step::AskUser { question, .. }) => {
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
}
