//! Public replay policy and its small amount of persistent state.

use std::{fmt, sync::Arc};

use agent_types::{Action, ChatModel, Decider, ModelError, Recorder};
use tokio::task::JoinHandle;

use crate::{
    DirectPolicy,
    policy::{Policy, Step, StepContext},
};

use super::{early, executor, recipe::Recipe};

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
    /// The previous turn skipped recipe steps without running them. A
    /// look-ahead must not stack on that skip until an action has changed
    /// the screen in between.
    pub prev_skipped: bool,
}

pub struct ReplayPolicy {
    pub(crate) planner: Arc<dyn ChatModel>,
    pub(crate) decider: Arc<dyn Decider>,
    pub(crate) direct: DirectPolicy,
    pub(crate) state: Option<ReplayState>,
    /// User updates already handled by the replay policy. DirectPolicy keeps
    /// its own copy for goal restatement after the recipe is dropped.
    pub(crate) updates: Vec<String>,
    /// `[engine] replay_fast_fit`: the cheaper start of `replay::early`.
    pub(crate) fast_fit: bool,
    /// `[engine] replay_look_ahead`: the skip of `replay::look_ahead`.
    pub(crate) look_ahead: bool,
    /// The spawned fitting call of the fast start, while it runs.
    pub(crate) fit_task: Option<JoinHandle<Result<early::FitOutcome, ModelError>>>,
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
            prev_skipped: false,
        });
        Self {
            direct: DirectPolicy::new(Arc::clone(&planner)),
            planner,
            decider,
            state,
            updates: Vec::new(),
            fast_fit: false,
            look_ahead: false,
            fit_task: None,
        }
    }

    /// Turns the cheaper replay start on or off. `[engine]
    /// replay_fast_fit` sets this where the hosts build the policy.
    #[must_use]
    pub fn with_fast_fit(mut self, enabled: bool) -> Self {
        self.fast_fit = enabled;
        self
    }

    /// Turns the look-ahead skip on or off. `[engine] replay_look_ahead`
    /// sets this where the hosts build the policy.
    #[must_use]
    pub fn with_look_ahead(mut self, enabled: bool) -> Self {
        self.look_ahead = enabled;
        self
    }

    /// Stops the running fitting call, for example after a user correction.
    pub(crate) fn abort_fit(&mut self) {
        if let Some(task) = self.fit_task.take() {
            task.abort();
        }
    }
}

impl Drop for ReplayPolicy {
    fn drop(&mut self) {
        // The fitting call owns a planner clone; without this it would keep
        // running after the policy is gone.
        self.abort_fit();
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
