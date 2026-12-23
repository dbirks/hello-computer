//! The planner answer: the DirectPolicy answer plus a short `then` list.

use agent_types::{Action, ChatResponse, KeyCombo, ModelError, MouseButton, NormPoint};
use serde::Deserialize;
use serde_json::Value;

use crate::{direct, ledger::Ledger, policy::Step};

use super::schema::validate_shape;

/// The DirectPolicy prompt, byte for byte, plus the follow-up instructions.
/// A test pins the prefix, so the two prompts cannot drift apart silently.
pub const SYSTEM_PROMPT: &str = r#"You operate a Linux desktop for a user. Each turn you see the goal, what has happened so far, and one current screenshot. Choose the single next action.

- Judge from the screenshot, not from what you expected to happen.
- If something covers what you need, such as a cookie banner or popup, deal with it first.
- Click a text field before typing in it. Typing goes to whatever has focus.
- Some controls appear only when the pointer is over their row or card. Hover to reveal them.
- If an action did not work, try a different way instead of repeating it.
- Use "done" only when the screenshot shows the goal is met. Use "ask_user" only for something only the user can know or decide.
- Mark "risky" when the action sends, deletes, pays for or submits something that is hard to undo.

Coordinates run from 0 to 1000 on both axes, with 0,0 at the top left. Point at the centre of the target.

In `then` you may list up to four follow-up steps that can be done without looking at the screen again; each has one action and one visible target, plus `expect` (what must be visible before doing it), `risky`, and `text` or `amount` when the action needs them. Only list follow-ups you are sure of; clicking a field and then typing into it is a good example. An empty `then` list is fine."#;

/// The planner may never list more follow-ups than this.
pub(crate) const MAX_FOLLOW_UPS: usize = 4;

/// The actions a follow-up may use. `done` and `ask_user` are planner-only:
/// a follow-up runs on a decider check, and only a planner call that saw the
/// current screen may end the run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FollowUpAction {
    Click,
    DoubleClick,
    RightClick,
    Hover,
    Type,
    Key,
    ScrollDown,
    ScrollUp,
    Wait,
}

impl FollowUpAction {
    pub(crate) fn parse(name: &str) -> Option<Self> {
        match name {
            "click" => Some(Self::Click),
            "double_click" => Some(Self::DoubleClick),
            "right_click" => Some(Self::RightClick),
            "hover" => Some(Self::Hover),
            "type" => Some(Self::Type),
            "key" => Some(Self::Key),
            "scroll_down" => Some(Self::ScrollDown),
            "scroll_up" => Some(Self::ScrollUp),
            "wait" => Some(Self::Wait),
            _ => None,
        }
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Click => "click",
            Self::DoubleClick => "double_click",
            Self::RightClick => "right_click",
            Self::Hover => "hover",
            Self::Type => "type",
            Self::Key => "key",
            Self::ScrollDown => "scroll_down",
            Self::ScrollUp => "scroll_up",
            Self::Wait => "wait",
        }
    }

    /// True when the action acts at a point, so the decider must locate the
    /// target and the run clicks at the located point.
    pub(crate) fn uses_point(self) -> bool {
        matches!(
            self,
            Self::Click
                | Self::DoubleClick
                | Self::RightClick
                | Self::Hover
                | Self::ScrollDown
                | Self::ScrollUp
        )
    }

    /// True when the decider should also ask whether the control looks
    /// destructive. Only clicks can send, delete, pay or submit.
    pub(crate) fn is_click(self) -> bool {
        matches!(self, Self::Click | Self::DoubleClick | Self::RightClick)
    }
}

/// One follow-up step the planner is sure about.
#[derive(Debug, Clone)]
pub(crate) struct FollowUp {
    pub action: FollowUpAction,
    pub target: String,
    /// The text to type, validated non-empty.
    pub text: Option<String>,
    /// The parsed key combination, validated at parse time.
    pub key: Option<KeyCombo>,
    /// Scroll notches or wait milliseconds; `None` uses the default.
    pub amount: Option<i64>,
    pub expect: String,
    pub risky: bool,
}

impl FollowUp {
    /// The default scroll amount in notches, matching DirectPolicy's fixed 5.
    const DEFAULT_SCROLL: i32 = 5;
    /// The default wait in milliseconds, matching DirectPolicy's fixed 1000.
    const DEFAULT_WAIT_MS: u64 = 1000;

    /// Builds the action to run. `point` is the decider's located point; the
    /// gate only supplies one for actions that use a point, and this method
    /// errors on any mismatch rather than guessing a coordinate.
    pub(crate) fn step(&self, point: Option<NormPoint>) -> Result<Step, ModelError> {
        let action = match (self.action, point) {
            (FollowUpAction::Click, Some(at)) => Action::Click {
                at,
                button: MouseButton::Left,
                count: 1,
            },
            (FollowUpAction::DoubleClick, Some(at)) => Action::Click {
                at,
                button: MouseButton::Left,
                count: 2,
            },
            (FollowUpAction::RightClick, Some(at)) => Action::Click {
                at,
                button: MouseButton::Right,
                count: 1,
            },
            (FollowUpAction::Hover, Some(at)) => Action::Hover { at },
            (FollowUpAction::ScrollDown, Some(at)) => Action::Scroll {
                at,
                dx: 0,
                dy: self.scroll_amount(),
            },
            (FollowUpAction::ScrollUp, Some(at)) => Action::Scroll {
                at,
                dx: 0,
                dy: -self.scroll_amount(),
            },
            (FollowUpAction::Type, None) => Action::Type {
                // Parse rejected empty text; the fallback keeps this total.
                text: self.text.clone().unwrap_or_default(),
            },
            (FollowUpAction::Key, None) => {
                let combo = self.key.clone().ok_or_else(|| {
                    ModelError::BadResponse("follow-up key action without a key".into())
                })?;
                Action::Press { combo }
            }
            (FollowUpAction::Wait, None) => Action::Wait { ms: self.wait_ms() },
            (action, point) => {
                return Err(ModelError::BadResponse(format!(
                    "follow-up {} got an unusable point {point:?}",
                    action.name()
                )));
            }
        };
        Ok(Step::Act {
            action,
            target: self.target.clone(),
            note: None,
            // A risky follow-up is dropped before it ever reaches this point.
            risk: false,
        })
    }

    fn scroll_amount(&self) -> i32 {
        self.amount
            .and_then(|amount| i32::try_from(amount).ok())
            .filter(|amount| *amount > 0)
            .unwrap_or(Self::DEFAULT_SCROLL)
    }

    fn wait_ms(&self) -> u64 {
        self.amount
            .and_then(|amount| u64::try_from(amount).ok())
            .filter(|ms| *ms > 0)
            .unwrap_or(Self::DEFAULT_WAIT_MS)
    }
}

/// The follow-ups still to run, in planner order.
#[derive(Debug, Default)]
pub(crate) struct PlanState {
    pub follow_ups: Vec<FollowUp>,
}

#[derive(Debug)]
pub(crate) enum PlannerOutcome {
    Act {
        step: Step,
        follow_ups: Vec<FollowUp>,
    },
    Done(String),
    AskUser(String),
}

pub(crate) fn parse_response(response: &ChatResponse) -> Result<PlannerOutcome, ModelError> {
    let value = match &response.json {
        Some(value) => value.clone(),
        None => direct::response_json(&response.text)?,
    };
    validate_shape(&value)?;
    let follow_ups = parse_then(&value)?;
    // DirectPolicy parsing sees the answer without `then`, so the main action
    // is validated exactly as in the single-model policy.
    let mut action_value = value;
    if let Some(object) = action_value.as_object_mut() {
        object.remove("then");
    }
    let step = direct::parse_step_value(&action_value)?;
    Ok(match step {
        Step::Act { .. } => PlannerOutcome::Act { step, follow_ups },
        // done and ask_user end the run, so any follow-ups are dropped.
        Step::Done { message } => PlannerOutcome::Done(message),
        Step::AskUser { question } => PlannerOutcome::AskUser(question),
    })
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ThenItem {
    // Every field is optional here so a prose answer with a null value gets
    // a clear error below instead of a serde type mismatch. The schema
    // requires all six fields for strict servers.
    #[serde(default)]
    action: Option<String>,
    #[serde(default)]
    target: Option<String>,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    amount: Option<i64>,
    #[serde(default)]
    expect: Option<String>,
    #[serde(default)]
    risky: Option<bool>,
}

fn parse_then(value: &Value) -> Result<Vec<FollowUp>, ModelError> {
    let Some(items) = value.get("then").and_then(Value::as_array) else {
        // A strict server sends an empty array; null is accepted as empty.
        return Ok(Vec::new());
    };
    if items.len() > MAX_FOLLOW_UPS {
        return Err(ModelError::BadResponse(format!(
            "planner must return at most {MAX_FOLLOW_UPS} follow-ups"
        )));
    }
    items.iter().map(parse_follow_up).collect()
}

fn parse_follow_up(value: &Value) -> Result<FollowUp, ModelError> {
    let item: ThenItem = serde_json::from_value(value.clone())
        .map_err(|error| ModelError::BadResponse(error.to_string()))?;
    let action_name = item
        .action
        .ok_or_else(|| ModelError::BadResponse("follow-up is missing an action".into()))?;
    let action = FollowUpAction::parse(&action_name).ok_or_else(|| {
        ModelError::BadResponse(format!("unknown follow-up action: {action_name}"))
    })?;
    let expect = item
        .expect
        .filter(|expect| !expect.trim().is_empty())
        .ok_or_else(|| ModelError::BadResponse("follow-up expect cannot be empty".into()))?;
    // A wait has nothing to cover or locate, so it may carry no target; every
    // other action needs one the decider can ask about.
    let target = item.target.unwrap_or_default();
    if action != FollowUpAction::Wait && target.trim().is_empty() {
        return Err(ModelError::BadResponse(
            "follow-up target cannot be empty".into(),
        ));
    }
    let mut key = None;
    if action.uses_text() && item.text.as_ref().is_none_or(|text| text.trim().is_empty()) {
        return Err(ModelError::BadResponse(format!(
            "{} follow-up requires text",
            action.name()
        )));
    }
    if action == FollowUpAction::Key {
        let combo = item
            .text
            .as_deref()
            .map(str::trim)
            .and_then(|text| text.parse::<KeyCombo>().ok())
            .ok_or_else(|| ModelError::BadResponse("invalid follow-up key combo".into()))?;
        key = Some(combo);
    }
    Ok(FollowUp {
        action,
        target,
        text: item.text,
        key,
        amount: item.amount,
        expect,
        // A null risky is malformed, but the decider's destructive question
        // still guards every click, so running it is not a safety hole.
        risky: item.risky.unwrap_or(false),
    })
}

impl FollowUpAction {
    /// True when the action needs the planner's `text`.
    fn uses_text(self) -> bool {
        matches!(self, Self::Type | Self::Key)
    }
}

/// The `UserUpdate:` lines currently in the ledger. Comparing this list with
/// the one seen at the last planner call detects a user correction.
pub(crate) fn user_updates(ledger: &Ledger) -> Vec<String> {
    ledger
        .lines()
        .iter()
        .filter(|line| line.starts_with("UserUpdate:"))
        .cloned()
        .collect()
}
