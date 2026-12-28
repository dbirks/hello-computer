//! Public replay policy and its small amount of persistent state.

use std::{fmt, sync::Arc};

use agent_types::{ChatModel, Decider, ModelError, Recorder};
use image::RgbImage;
use tokio::task::JoinHandle;

use crate::policy::{Policy, Step, StepContext};

use super::{early, executor, pause::Pause, recipe::Recipe, tools::ToolLibrary};

pub(crate) struct ReplayState {
    pub recipe: Recipe,
    /// Index of the first step not known to be finished.
    pub next: usize,
    /// The position `next` had before the last `advance`, kept so the
    /// policy can go back when the engine tells it the step did not run.
    /// A normal next turn forgets it: the step was carried out.
    pub last_advance_from: Option<usize>,
    pub fit_attempted: bool,
    /// Whether the step at `next` already had its one second look. The
    /// recipe gives a step that doubts at most one second look, then the
    /// planner takes the turn.
    pub second_look: bool,
    /// Decider failures or unreadable answers in a row. Two in a row end
    /// the recipe; the first one in a row gets a second look.
    pub decider_errors: u32,
    /// The pause, while the planner takes the turns of the recipe. The
    /// recipe keeps its state through the pause and goes on at the paused
    /// step or the one right after it.
    pub pause: Option<Pause>,
}

pub struct ReplayPolicy {
    pub(crate) planner: Arc<dyn ChatModel>,
    pub(crate) decider: Arc<dyn Decider>,
    /// The policy that answers whenever the recipe does not: the planner
    /// questions mid-recipe, the final decision after the recipe ran out,
    /// and every turn after a drop. `ReplayPolicy::new` takes it as its
    /// growing partner, built by the hosts with the same code that builds
    /// the growing policy, so every growing option applies to it.
    pub(crate) planner_policy: Box<dyn Policy>,
    pub(crate) state: Option<ReplayState>,
    /// User updates already handled by the replay policy. The inner policy
    /// keeps its own copy for goal restatement after the recipe is dropped.
    pub(crate) updates: Vec<String>,
    /// The spawned fitting call of the fast start, while it runs.
    pub(crate) fit_task: Option<JoinHandle<Result<early::FitOutcome, ModelError>>>,
    /// Whether the step the engine got last came from the inner policy.
    /// The engine reports a step that did not run through
    /// [`Policy::action_not_run`]; that report must reach the inner policy
    /// when it proposed the step, and only then.
    pub(crate) last_step_from_inner: bool,
    /// The picture the last recipe step was decided on, kept while the next
    /// turn hands it over to the inner policy.
    pub(crate) handover_before: Option<Arc<RgbImage>>,
    /// Whether the step the engine got last was a recipe step that this
    /// policy itself returned. Only that step can be handed over; a step
    /// that did not run or an inner step clears it.
    pub(crate) last_step_from_recipe: bool,
    /// The saved stretches the planner may call by name. When the inner
    /// policy answers `use_tool`, the steps of the tool are filled and
    /// become the recipe of this policy. Without a library the answer is
    /// refused and the planner takes the next turn.
    pub(crate) tools: Option<Arc<ToolLibrary>>,
}

impl ReplayPolicy {
    #[must_use]
    pub fn new(
        planner: Arc<dyn ChatModel>,
        decider: Arc<dyn Decider>,
        recipe: Option<Recipe>,
        planner_policy: Box<dyn Policy>,
    ) -> Self {
        let state = recipe.map(|recipe| ReplayState {
            recipe,
            next: 0,
            last_advance_from: None,
            fit_attempted: false,
            second_look: false,
            decider_errors: 0,
            pause: None,
        });
        Self {
            planner_policy,
            planner,
            decider,
            state,
            updates: Vec::new(),
            fit_task: None,
            last_step_from_inner: false,
            handover_before: None,
            last_step_from_recipe: false,
            tools: None,
        }
    }

    /// Gives the policy the saved stretches the planner may call by name.
    /// A policy built without a recipe can still get one this way: when
    /// the inner policy answers `use_tool`, the filled steps become the
    /// recipe of this policy. The hosts wire it where they build the
    /// policy, with the same library the inner growing policy carries for
    /// its prompt and schema.
    #[must_use]
    pub fn with_tools(mut self, tools: Option<Arc<ToolLibrary>>) -> Self {
        self.tools = tools;
        self
    }

    /// Stops the running fitting call, for example after a user correction.
    pub(crate) fn abort_fit(&mut self) {
        if let Some(task) = self.fit_task.take() {
            task.abort();
        }
    }

    /// The report a pause needs when the planner's step did not run or was
    /// refused: the recipe stays where it is.
    fn note_planner_step_unrun(&mut self) {
        let Some(state) = self.state.as_mut() else {
            return;
        };
        let Some(pause) = state.pause.as_mut() else {
            return;
        };
        pause.planner_step_unrun = true;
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

    fn expected_next(&self) -> Option<crate::replay::picture::StepPicture> {
        // A step the planner proposed last: the recipe does not know what
        // comes next, so there is no button to look for.
        if self.last_step_from_inner {
            return None;
        }
        let state = self.state.as_ref()?;
        // A paused recipe waits for the planner: no step of its own is next.
        if state.pause.is_some() {
            return None;
        }
        let current = state.recipe.steps.get(state.next)?;
        // A risky step waits for the confirmation, so its button must not
        // end the wait of the step before it.
        if current.risky || current.deterministic_risky() {
            return None;
        }
        current.picture.clone()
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
        // proposed the step it must hear about the skip.
        if self.last_step_from_inner {
            self.planner_policy.action_not_run();
            // A planner step that did not run must not move the recipe:
            // the pause remembers the report, and the next turn gives the
            // planner the turn again.
            self.note_planner_step_unrun();
        }
        // The step did not run: there is nothing to hand over, and the
        // recipe goes back so the next turn proposes the same step again.
        self.last_step_from_recipe = false;
        self.handover_before = None;
        let Some(state) = self.state.as_mut() else {
            return;
        };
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
        if self.last_step_from_inner {
            // The inner policy proposed this step, so it hears the refusal.
            self.planner_policy.action_refused();
            // A refused planner step does not move the recipe either: the
            // pause remembers the refusal and the next turn gives the
            // planner the turn again.
            self.note_planner_step_unrun();
            return;
        }
        // A refused step of the recipe itself is spent: the recipe ends
        // here, with the handover of the picture the step was decided on,
        // and the planner takes the turns that follow with the refusal on
        // the ledger.
        executor::hand_over(self);
        self.last_step_from_recipe = false;
        self.handover_before = None;
        self.state = None;
    }
}
