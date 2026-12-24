//! Public replay policy and its small amount of persistent state.

use std::{fmt, sync::Arc};

use agent_types::{Action, ChatModel, Decider, ModelError, Recorder};

use crate::{
    DirectPolicy,
    policy::{Policy, Step, StepContext},
};

use super::{executor, recipe::Recipe};

#[derive(Clone)]
pub(crate) struct PendingPlannerStep {
    pub index: usize,
    pub tick: u32,
    pub action: Action,
    pub target: String,
    pub ledger_len: usize,
}

pub(crate) struct ReplayState {
    pub recipe: Recipe,
    /// Index of the first step not known to be finished.
    pub next: usize,
    /// The position `next` had before the last `advance`, kept so the
    /// policy can go back when the engine tells it the step did not run.
    /// A normal next turn forgets it: the step was carried out.
    pub last_advance_from: Option<usize>,
    pub fit_attempted: bool,
    pub planner_streak: u32,
    /// A planner action proposed as a saved step, awaiting engine confirmation.
    pub pending: Option<PendingPlannerStep>,
}

pub struct ReplayPolicy {
    pub(crate) planner: Arc<dyn ChatModel>,
    pub(crate) decider: Arc<dyn Decider>,
    pub(crate) direct: DirectPolicy,
    pub(crate) state: Option<ReplayState>,
    /// User updates already handled by the replay policy. DirectPolicy keeps
    /// its own copy for goal restatement after the recipe is dropped.
    pub(crate) updates: Vec<String>,
}

impl ReplayPolicy {
    #[must_use]
    pub fn new(
        planner: Arc<dyn ChatModel>,
        decider: Arc<dyn Decider>,
        recipe: Option<Recipe>,
    ) -> Self {
        let state = recipe.map(|recipe| ReplayState {
            recipe,
            next: 0,
            last_advance_from: None,
            fit_attempted: false,
            planner_streak: 0,
            pending: None,
        });
        Self {
            direct: DirectPolicy::new(Arc::clone(&planner)),
            planner,
            decider,
            state,
            updates: Vec::new(),
        }
    }
}

impl fmt::Debug for ReplayPolicy {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ReplayPolicy")
            .field("planner", &self.planner.name())
            .field("decider", &self.decider.name())
            .field(
                "remaining_steps",
                &self.state.as_ref().map_or(0, |state| {
                    state.recipe.steps.len().saturating_sub(state.next)
                }),
            )
            .finish_non_exhaustive()
    }
}

#[async_trait::async_trait]
impl Policy for ReplayPolicy {
    fn name(&self) -> &str {
        "replay"
    }

    fn system_prompt(&self) -> &str {
        crate::direct::SYSTEM_PROMPT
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

    fn action_not_run(&mut self) {
        // The engine returned a step but did not carry it out: a
        // confirmation skip or a look-again skip. Go back to the position
        // before the last advance so the next turn asks for the same step
        // again. A normal next turn forgets this.
        let Some(state) = self.state.as_mut() else {
            return;
        };
        if let Some(previous) = state.last_advance_from.take() {
            state.next = previous;
        }
    }
}
