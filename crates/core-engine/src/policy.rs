//! The policy boundary used by the engine.

use agent_types::{Action, Effort, Frame, ModelError, NormPoint, Recorder, WindowInfo};
use async_trait::async_trait;

use crate::ledger::Ledger;

/// The previous action and the amount of the screen it changed.
#[derive(Debug, Clone, PartialEq)]
pub struct LastAction {
    pub action: Action,
    pub target: String,
    pub changed: f64,
}

impl LastAction {
    #[must_use]
    pub fn new(action: Action, target: impl Into<String>, changed: f64) -> Self {
        Self {
            action,
            target: target.into(),
            changed,
        }
    }
}

/// Everything a policy needs for one decision. The references deliberately do
/// not include a clock or a run identifier: those would break prompt prefixes.
#[derive(Debug)]
pub struct StepContext<'a> {
    pub goal: &'a str,
    pub ledger: &'a Ledger,
    pub frame: &'a Frame,
    pub window: Option<&'a WindowInfo>,
    pub tick: u32,
    pub last: Option<&'a LastAction>,
    pub effort: Effort,
}

/// A decision made by a policy.
#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    Act {
        action: Action,
        target: String,
        note: Option<String>,
        risk: bool,
    },
    Done {
        message: String,
    },
    AskUser {
        question: String,
    },
}

#[async_trait]
pub trait Policy: Send {
    fn name(&self) -> &str;
    fn system_prompt(&self) -> &str;

    async fn next_step(
        &mut self,
        ctx: StepContext<'_>,
        recorder: &dyn Recorder,
    ) -> Result<Step, ModelError>;

    async fn summarize(&mut self, lines: &[String]) -> Result<String, ModelError>;
}

/// A short human-readable action name for prompts, banners and ledger lines.
#[must_use]
pub fn action_label(action: &Action) -> String {
    match action {
        Action::Click { button, count, .. } => match (button, count) {
            (agent_types::MouseButton::Left, 2) => "double click".into(),
            (agent_types::MouseButton::Right, _) => "right click".into(),
            _ => "click".into(),
        },
        Action::Hover { .. } => "hover".into(),
        Action::Type { .. } => "type".into(),
        Action::Press { .. } => "key".into(),
        Action::Scroll { dy, .. } => {
            if *dy < 0 {
                "scroll up".into()
            } else {
                "scroll down".into()
            }
        }
        Action::Wait { .. } => "wait".into(),
    }
}

/// The point associated with an action, when it has one.
#[must_use]
pub fn action_point(action: &Action) -> Option<NormPoint> {
    match action {
        Action::Click { at, .. } | Action::Hover { at } | Action::Scroll { at, .. } => Some(*at),
        Action::Type { .. } | Action::Press { .. } | Action::Wait { .. } => None,
    }
}
