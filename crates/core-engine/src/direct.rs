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
    policy::{LastAction, Policy, Step, StepContext, action_label},
};

/// The planner instructions are intentionally stable: changing them invalidates
/// the prefix shared by all turns in a run.
pub const SYSTEM_PROMPT: &str = r#"You operate a Linux desktop for a user. Each turn you see the goal, what has happened so far, and one current screenshot. Choose the single next action.

- Judge from the screenshot, not from what you expected to happen.
- If something covers what you need, such as a cookie banner or popup, deal with it first.
- Click a text field before typing in it. Typing goes to whatever has focus.
- Some controls appear only when the pointer is over their row or card. Hover to reveal them.
- If an action did not work, try a different way instead of repeating it.
- Use "done" only when the screenshot shows the goal is met. Use "ask_user" only for something only the user can know or decide.
- Mark "risky" when the action sends, deletes, pays for or submits something that is hard to undo.

Coordinates run from 0 to 1000 on both axes, with 0,0 at the top left. Point at the centre of the target."#;

/// Alias with a more explicit name for callers that host several policies.
pub const DIRECT_SYSTEM_PROMPT: &str = SYSTEM_PROMPT;

/// Use the engine's refined change fraction rather than re-interpreting pixels.
pub(crate) fn screen_changed(last: &LastAction) -> bool {
    last.changed >= 0.001
}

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

fn goal_and_ledger(goal: &str, ledger: &Ledger) -> String {
    let contents = if ledger.lines().is_empty() {
        "Nothing yet.".to_owned()
    } else {
        // Keep the initial placeholder as a stable prefix. Replacing it with
        // the first fact would invalidate the cache on the second planner call.
        format!("Nothing yet.\n{}", ledger.render())
    };
    format!("Goal: {goal}\n\nSo far:\n{contents}")
}

fn volatile_tail(window: Option<&WindowInfo>, last: Option<&LastAction>) -> String {
    let window = window
        .map(|window| format!("Window: {}", window.title))
        .unwrap_or_else(|| "Window: unknown".into());
    let last = last
        .map(|last| {
            let changed = if screen_changed(last) { "yes" } else { "no" };
            format!(
                "Last action: {} on \"{}\". Screen changed: {changed} ({:.3}).",
                action_label(&last.action),
                last.target,
                last.changed
            )
        })
        .unwrap_or_else(|| "Last action: none. Screen changed: not applicable.".into());
    format!("{window}\n{last}")
}

fn effort_name(effort: Effort) -> &'static str {
    match effort {
        Effort::None => "none",
        Effort::Low => "low",
        Effort::Medium => "medium",
        Effort::High => "high",
    }
}

fn duration_millis(duration: std::time::Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

fn next_action_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "seen": {
                "type": "string",
                "description": "One sentence on what the screen shows and whether the last action worked."
            },
            "progress": {
                "type": "string",
                "description": "A new fact worth remembering, or empty."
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
            "risky": { "type": "boolean" }
        },
        "required": ["seen", "progress", "action", "target", "x", "y", "text", "risky"],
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
    x: i64,
    y: i64,
    text: String,
    risky: bool,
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
    let parsed: NextAction = serde_json::from_value(value)
        .map_err(|error| ModelError::BadResponse(error.to_string()))?;
    let at = NormPoint::from_thousandths(parsed.x as f64, parsed.y as f64);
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
        )),
        ActionKind::Hover => Ok(act(Action::Hover { at }, parsed.target, note, parsed.risky)),
        ActionKind::Type => {
            if parsed.text.trim().is_empty() {
                return Err(ModelError::BadResponse(
                    "type action requires non-empty text".into(),
                ));
            }
            Ok(act(
                Action::Type { text: parsed.text },
                parsed.target,
                note,
                parsed.risky,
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
            ))
        }
        ActionKind::ScrollDown => Ok(act(
            Action::Scroll { at, dx: 0, dy: 5 },
            parsed.target,
            note,
            parsed.risky,
        )),
        ActionKind::ScrollUp => Ok(act(
            Action::Scroll { at, dx: 0, dy: -5 },
            parsed.target,
            note,
            parsed.risky,
        )),
        ActionKind::Wait => Ok(act(
            Action::Wait { ms: 1000 },
            parsed.target,
            note,
            parsed.risky,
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

fn act(action: Action, target: String, note: Option<String>, risk: bool) -> Step {
    Step::Act {
        action,
        target,
        note,
        risk,
    }
}

fn response_json(text: &str) -> Result<Value, ModelError> {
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
                "risky": false
            })),
            usage: Default::default(),
            latency: Default::default(),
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
}
