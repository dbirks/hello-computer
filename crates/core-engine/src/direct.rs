//! A policy that asks one multimodal planner for every action.

use std::{fmt, sync::Arc};

use agent_types::{
    Action, ChatModel, ChatPart, ChatRequest, ChatResponse, ChatRole, ChatTurn, Effort, KeyCombo,
    ModelError, NormPoint, Recorder, TraceEvent, WindowInfo,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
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
- "type" fills a text field: point at it and "text" is typed there. "replace" clears the old text first; "submit" presses Enter after.
- Some controls appear only when the pointer is over their row or card. Hover to reveal them.
- If an action did not work, try a different way instead of repeating it.
- Use "done" only when the screenshot shows the goal is met. Use "ask_user" only when something only the user can know or decide is missing; look for details like an address, name, amount or password in the goal or screen first, never guess them, and ask only if you cannot find them.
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
    /// The goal state shared with SplitPolicy: the corrections the last
    /// decision has seen, and the restated goal the prompt shows after a
    /// user correction.
    goal_state: GoalState,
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
        }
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
        // A correction since the last decision: restate the whole goal once,
        // before the planner call, so the prompt carries every part of it.
        // A failed restatement leaves the run on the goal and the updates.
        if self.goal_state.corrected(ctx.ledger) {
            self.goal_state
                .restatement(&*self.model, &ctx, recorder)
                .await;
        }
        let text_a = goal_and_ledger(ctx.goal, ctx.ledger, self.goal_state.goal_now());
        let text_b = volatile_tail(ctx.window, ctx.last, ctx.tick, ctx.turn_limit);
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
        // The decision is made: these corrections will not trigger another
        // restatement until a new correction arrives.
        self.goal_state.decided(ctx.ledger);
        recorder.record(&TraceEvent::PlannerResponse {
            tick: ctx.tick,
            text: response.text.clone(),
            latency_ms: duration_millis(response.latency),
            usage: response.usage,
            action_ready_ms: None,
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
//
// `seen`, `action`, `target`, `x`, `y`, `progress` and `risky` stay
// required. Experiment 10 left `progress` and `x`/`y` out and the model
// stopped writing the note and sent risky clicks without a point, so
// requiring them keeps the agent's memory and its aim. `text`, `replace`,
// `submit`, `amount` and `why_risky` apply to some actions only, so the
// schema leaves them out and the parser reads a missing one as today's
// neutral value. A risky action without `why_risky` still parses as risky,
// so the engine asks for the confirmation with its generic text; a point
// action without x or y is an error in the parser, never (0, 0).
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
                "description": "Only for type, key, done or ask_user: text to type, a key combination, a final message, or a question. Leave out otherwise."
            },
            "replace": {
                "type": "boolean",
                "description": "For type only: select and clear the field's old text before typing. Leave out for every other action."
            },
            "submit": {
                "type": "boolean",
                "description": "For type only: press Enter after the text is typed. Leave out for every other action."
            },
            "amount": {
                "type": "integer",
                "description": "Only for scroll_down or scroll_up: notches to move, 1 to 15. Leave out otherwise."
            },
            "why_risky": {
                "type": "string",
                "description": "Only for a risky action: one sentence saying exactly what will happen, with the recipient, amount or item. Leave out otherwise."
            },
            "risky": { "type": "boolean" },
            "progress": {
                "type": "string",
                "description": "A new fact worth remembering after this action, or empty."
            }
        },
        "required": ["seen", "action", "target", "x", "y", "progress", "risky"],
        "additionalProperties": false
    })
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct NextAction {
    seen: String,
    progress: String,
    action: ActionKind,
    target: String,
    // The schema requires x and y on every answer. The parser still reads
    // them as optional, so a point action missing one reports the error
    // below; it never falls back to (0, 0), which would click the top-left
    // corner.
    #[serde(default)]
    x: Option<i64>,
    #[serde(default)]
    y: Option<i64>,
    // A missing text reads as empty, which the type and key checks below
    // already reject for the actions that need one.
    #[serde(default)]
    text: String,
    // The schema leaves the fill flags out for every action but type:
    // false is the old behaviour for every action.
    #[serde(default)]
    replace: bool,
    #[serde(default)]
    submit: bool,
    // An answer without amount still parses: it falls back to SCROLL_DEFAULT.
    #[serde(default)]
    amount: Option<i64>,
    risky: bool,
    // The schema leaves why_risky out for every action but a risky one, and
    // a risky answer without it still parses as risky, so the engine asks
    // for the confirmation with its generic text.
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
    // The point only exists when the answer carries both coordinates; the
    // actions that need one error out below instead of guessing (0, 0).
    let at = match (parsed.x, parsed.y) {
        (Some(x), Some(y)) => Some(NormPoint::from_thousandths(x as f64, y as f64)),
        _ => None,
    };
    let note = (!parsed.progress.trim().is_empty()).then_some(parsed.progress.clone());

    match parsed.action {
        ActionKind::Click => Ok(act(
            Action::Click {
                at: point_at(at)?,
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
                at: point_at(at)?,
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
                at: point_at(at)?,
                button: agent_types::MouseButton::Right,
                count: 1,
            },
            parsed.target,
            note,
            parsed.risky,
            parsed.why_risky,
        )),
        ActionKind::Hover => Ok(act(
            Action::Hover { at: point_at(at)? },
            parsed.target,
            note,
            parsed.risky,
            parsed.why_risky,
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
                    at: point_at(at)?,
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
                at: point_at(at)?,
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
                at: point_at(at)?,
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

/// The coordinate a point action needs. An answer without both x and y is
/// an error: a guessed (0, 0) would act on the top-left corner, so the
/// parser never fills one in.
fn point_at(at: Option<NormPoint>) -> Result<NormPoint, ModelError> {
    at.ok_or_else(|| ModelError::BadResponse("action requires x and y coordinates".into()))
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
        // The schema leaves why_risky out for every action but a risky
        // one, and an answer without it still parses: the empty string
        // reads as "no details" at the confirmation.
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
    fn the_schema_requires_the_fields_every_answer_carries() {
        let schema = next_action_schema();
        let required = schema["required"].as_array().unwrap();
        let required: Vec<&str> = required
            .iter()
            .map(|value| value.as_str().unwrap_or_default())
            .collect();
        // Every answer carries these seven; the fill fields (text, replace,
        // submit, amount, why_risky) apply to some actions only and stay
        // optional so the model can leave them out.
        assert_eq!(
            required,
            ["seen", "action", "target", "x", "y", "progress", "risky"]
        );
        let why_risky = schema["properties"]["why_risky"]["description"]
            .as_str()
            .unwrap_or_default();
        assert!(why_risky.contains("recipient"), "{why_risky}");
        assert!(why_risky.contains("Leave out otherwise"), "{why_risky}");
        let seen = schema["properties"]["seen"]["description"]
            .as_str()
            .unwrap_or_default();
        assert!(seen.contains("One sentence"), "{seen}");
        let progress = schema["properties"]["progress"]["description"]
            .as_str()
            .unwrap_or_default();
        assert!(progress.contains("worth remembering"), "{progress}");
    }

    #[test]
    fn a_risky_action_without_why_risky_stays_risky() {
        // SAFETY: a risky action with no reason sentence must still reach
        // the confirmation, which then shows its generic text; the missing
        // field may never skip it.
        let mut value = response("click", "");
        value.json.as_mut().unwrap()["risky"] = json!(true);
        value
            .json
            .as_mut()
            .unwrap()
            .as_object_mut()
            .unwrap()
            .remove("why_risky");
        match parse_step(&value) {
            Ok(Step::Act {
                risk, why_risky, ..
            }) => {
                assert!(risk, "a risky answer must stay risky");
                assert!(why_risky.is_empty());
            }
            Ok(other) => panic!("wrong step kind: {other:?}"),
            Err(error) => panic!("{error}"),
        }
    }

    #[test]
    fn a_click_without_coordinates_is_an_error() {
        // SAFETY: a click without x or y is an error, never (0, 0): the
        // parser may not guess a point. Same for every other point action.
        for action in [
            "click",
            "double_click",
            "right_click",
            "hover",
            "type",
            "scroll_down",
        ] {
            for missing in ["x", "y", "both"] {
                let mut value = response(action, "text");
                let object = value.json.as_mut().unwrap().as_object_mut().unwrap();
                match missing {
                    "x" => {
                        object.remove("x");
                    }
                    "y" => {
                        object.remove("y");
                    }
                    _ => {
                        object.remove("x");
                        object.remove("y");
                    }
                }
                let result = parse_step(&value);
                assert!(
                    matches!(result, Err(ModelError::BadResponse(_))),
                    "{action} without {missing} must be a bad response, got {result:?}"
                );
            }
        }
    }

    #[test]
    fn optional_fields_read_as_their_neutral_values() {
        // An answer that carries only the required fields parses: an empty
        // note, no fill flags, no reason sentence.
        let value = json!({
            "seen": "screen sentence",
            "progress": "",
            "action": "click",
            "target": "target",
            "x": 100,
            "y": 200,
            "risky": false
        });
        let step = parse_step_value(&value).unwrap_or_else(|error| panic!("{error}"));
        assert_eq!(
            step,
            Step::Act {
                action: Action::Click {
                    at: NormPoint::from_thousandths(100.0, 200.0),
                    button: agent_types::MouseButton::Left,
                    count: 1,
                },
                target: "target".into(),
                note: None,
                risk: false,
                why_risky: String::new(),
            }
        );
        // An empty progress is no note; a present one still is.
        let value = json!({
            "seen": "screen sentence",
            "action": "wait",
            "target": "target",
            "risky": false,
            "progress": "a fact"
        });
        match parse_step_value(&value) {
            Ok(Step::Act { note, .. }) => assert_eq!(note.as_deref(), Some("a fact")),
            Ok(other) => panic!("wrong step kind: {other:?}"),
            Err(error) => panic!("{error}"),
        }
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
}
