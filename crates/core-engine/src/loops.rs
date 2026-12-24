//! Planner-selected loops executed one checked action per engine step.

use std::{fmt, sync::Arc};

use agent_types::{ChatModel, Decider, ModelError, Recorder};

use crate::{
    DirectPolicy,
    policy::{Policy, Step, StepContext},
    split::SplitConfig,
};

mod check;
mod executor;
mod fill;
mod planner;
mod runtime;
mod schema;
mod scroll;
mod state;

#[cfg(test)]
mod tests;

/// The DirectPolicy prompt plus five general loop instructions.
pub const LOOPS_SYSTEM_PROMPT: &str = concat!(
    crate::planner_instructions!(),
    "\n\nYou may choose fill_form for two to eight fields visible now or a short scroll away in one form; code fills one checked field per step.",
    "\nYou may choose scroll_to with a target and direction; code scrolls until it finds the target.",
    "\nFor scroll_to, then_click clicks a visible target; otherwise it returns control to you.",
    "\nUse only text from the goal or screen; loops never submit a form.",
    "\nWhen a loop hands back, choose the next action from the current screenshot."
);

pub const SYSTEM_PROMPT: &str = LOOPS_SYSTEM_PROMPT;

/// All loop limits and decision thresholds live here. The three confidence
/// thresholds start with exactly the values used by SplitPolicy.
#[derive(Debug, Clone, PartialEq)]
pub struct LoopsConfig {
    pub expect_threshold: f64,
    pub blocker_threshold: f64,
    pub locate_threshold: f64,
    pub min_fields: usize,
    pub max_fields: usize,
    pub field_scroll_notches: i32,
    pub max_field_scrolls: u32,
    pub target_scroll_notches: i32,
    pub max_target_scrolls: u32,
}

impl Default for LoopsConfig {
    fn default() -> Self {
        let split = SplitConfig::default();
        Self {
            expect_threshold: split.expect_threshold,
            blocker_threshold: split.blocker_threshold,
            locate_threshold: split.locate_threshold,
            min_fields: 2,
            max_fields: 8,
            field_scroll_notches: 3,
            max_field_scrolls: 2,
            target_scroll_notches: 5,
            max_target_scrolls: 8,
        }
    }
}

pub struct LoopsPolicy {
    pub(crate) planner: Arc<dyn ChatModel>,
    pub(crate) direct: DirectPolicy,
    pub(crate) decider: Arc<dyn Decider>,
    pub(crate) config: LoopsConfig,
    pub(crate) active: Option<state::LoopState>,
    /// A hand-back summary is attached to the next planned action's ledger
    /// note, so the history says what the loop accomplished or could not do.
    pub(crate) pending_history: Option<String>,
    /// Whether this engine step has already made a planner request. A
    /// hand-back after that request yields a no-op tick instead of making a
    /// second planner call in the same step.
    pub(crate) planner_called: bool,
}

impl LoopsPolicy {
    #[must_use]
    pub fn new(
        planner: Arc<dyn ChatModel>,
        decider: Arc<dyn Decider>,
        config: LoopsConfig,
    ) -> Self {
        Self {
            direct: DirectPolicy::new(Arc::clone(&planner)),
            planner,
            decider,
            config,
            active: None,
            pending_history: None,
            planner_called: false,
        }
    }
}

impl fmt::Debug for LoopsPolicy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LoopsPolicy")
            .field("planner", &self.planner.name())
            .field("decider", &self.decider.name())
            .field("config", &self.config)
            .field("active", &self.active)
            .finish_non_exhaustive()
    }
}

#[async_trait::async_trait]
impl Policy for LoopsPolicy {
    fn name(&self) -> &str {
        "loops"
    }

    fn system_prompt(&self) -> &str {
        LOOPS_SYSTEM_PROMPT
    }

    async fn next_step(
        &mut self,
        ctx: StepContext<'_>,
        recorder: &dyn Recorder,
    ) -> Result<Step, ModelError> {
        executor::next_step(self, ctx, recorder).await
    }

    async fn summarize(&mut self, lines: &[String]) -> Result<String, ModelError> {
        self.direct.summarize(lines).await
    }
}
