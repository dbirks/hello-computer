//! Public replay policy and its small amount of persistent state.

use std::{fmt, sync::Arc};

use agent_types::{Action, ChatModel, Decider, ModelError, Recorder};
use image::RgbImage;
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
    /// The policy that answers whenever the recipe does not: the planner
    /// questions mid-recipe, the final decision after the recipe ran out,
    /// and every turn after a drop. `ReplayPolicy::new` fills it with a
    /// `DirectPolicy`; [`ReplayPolicy::with_planner_policy`] replaces it,
    /// so `[engine] replay_growing` can hand over to a growing policy.
    pub(crate) planner_policy: Box<dyn Policy>,
    pub(crate) state: Option<ReplayState>,
    /// User updates already handled by the replay policy. The inner policy
    /// keeps its own copy for goal restatement after the recipe is dropped.
    pub(crate) updates: Vec<String>,
    /// `[engine] replay_fast_fit`: the cheaper start of `replay::early`.
    pub(crate) fast_fit: bool,
    /// `[engine] replay_look_ahead`: the skip of `replay::look_ahead`.
    pub(crate) look_ahead: bool,
    /// The spawned fitting call of the fast start, while it runs.
    pub(crate) fit_task: Option<JoinHandle<Result<early::FitOutcome, ModelError>>>,
    /// Whether the step the engine got last came from the inner policy.
    /// The engine reports a step that did not run through
    /// [`Policy::action_not_run`]; that report must reach the inner policy
    /// when it proposed the step, and only then.
    pub(crate) last_step_from_inner: bool,
    /// `[engine] replay_handover`: hand the picture the last recipe step
    /// was decided on to the inner policy when it takes a turn.
    pub(crate) handover: bool,
    /// The picture the last recipe step was decided on, kept while the next
    /// turn may still hand it over to the inner policy.
    pub(crate) handover_before: Option<Arc<RgbImage>>,
    /// Whether the step the engine got last was a recipe step that this
    /// policy itself returned. Only that step can be handed over; a step
    /// that did not run or an inner step clears it.
    pub(crate) last_step_from_recipe: bool,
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
            planner_policy: Box::new(DirectPolicy::new(Arc::clone(&planner))),
            planner,
            decider,
            state,
            updates: Vec::new(),
            fast_fit: false,
            look_ahead: false,
            fit_task: None,
            last_step_from_inner: false,
            handover: false,
            handover_before: None,
            last_step_from_recipe: false,
        }
    }

    /// Replaces the policy that answers whenever the recipe does not.
    /// `[engine] replay_growing` sets this where the hosts build the
    /// policy: with the option on the inner policy is a growing one, built
    /// by the same code that builds the growing policy, so the handover
    /// keeps its conversation. Without a replacement the inner policy is a
    /// `DirectPolicy`, as before.
    #[must_use]
    pub fn with_planner_policy(mut self, policy: Box<dyn Policy>) -> Self {
        self.planner_policy = policy;
        self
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

    /// Turns the recipe handover on or off. `[engine] replay_handover`
    /// sets this where the hosts build the policy. With it on, when the
    /// inner policy takes a turn right after a recipe step that was
    /// carried out, it hears about the screen that step was decided on.
    #[must_use]
    pub fn with_handover(mut self, enabled: bool) -> Self {
        self.handover = enabled;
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
        // The instructions belong to the policy that answers the turns the
        // recipe does not: with a growing inner policy they carry the
        // option variants the inner policy built.
        self.planner_policy.system_prompt()
    }

    async fn next_step(
        &mut self,
        ctx: StepContext<'_>,
        recorder: &dyn Recorder,
    ) -> Result<Step, ModelError> {
        executor::next_step(self, ctx, recorder).await
    }

    async fn summarize(&mut self, lines: &[String]) -> Result<String, ModelError> {
        // The ledger compaction belongs to the inner policy: a growing one
        // must know its ledger changed so its next request starts afresh.
        self.planner_policy.summarize(lines).await
    }

    fn action_not_run(&mut self) {
        // The engine returned a step but did not carry it out: a
        // confirmation skip or a look-again skip. When the inner policy
        // proposed the step it must hear about the skip, so it can go back
        // like the recipe does below.
        if self.last_step_from_inner {
            self.planner_policy.action_not_run();
        }
        // The step did not run: there is nothing to hand over, and the
        // recipe goes back so the next turn proposes the same step again.
        self.last_step_from_recipe = false;
        self.handover_before = None;
        let Some(state) = self.state.as_mut() else {
            return;
        };
        // The pending planner match that awaited the engine's
        // confirmation is dropped with the step: an older action that
        // ran cannot confirm it and count the skipped click as done.
        state.pending = None;
        // Go back to the position before the last advance so the next turn
        // asks for the same step again. A normal next turn forgets this.
        if let Some(previous) = state.last_advance_from.take() {
            state.next = previous;
        }
    }

    fn action_refused(&mut self) {
        // The step was refused: the recipient check refused a bare send,
        // or the user said no to the confirmation. A refused step is not
        // tried again. A look-again skip comes through action_not_run and
        // keeps the step.
        self.last_step_from_recipe = false;
        self.handover_before = None;
        if self.last_step_from_inner {
            // The inner policy proposed this step, so it hears the refusal
            // and the recipe goes on the way action_not_run treats it:
            // the recipe does not end and the next turn asks for the same
            // step again.
            self.planner_policy.action_refused();
            let Some(state) = self.state.as_mut() else {
                return;
            };
            state.pending = None;
            if let Some(previous) = state.last_advance_from.take() {
                state.next = previous;
            }
            return;
        }
        // A refused step of the recipe itself is spent: the recipe ends
        // here, and the planner takes the turns that follow with the
        // refusal on the ledger.
        self.state = None;
    }
}
