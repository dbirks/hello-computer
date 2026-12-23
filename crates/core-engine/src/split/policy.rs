//! Public policy type and the planner-backed summarizer.

use std::{fmt, sync::Arc};

use agent_types::{
    ChatModel, ChatRequest, ChatRole, ChatTurn, Decider, Effort, ModelError, Recorder,
};

use crate::{
    engine::goal_now::GoalState,
    policy::{Policy, Step, StepContext},
};

use super::{
    SplitConfig, executor,
    plan::{Alternative, FollowUp, PlanState, SYSTEM_PROMPT},
    planner::PendingPlan,
};

pub struct SplitPolicy {
    pub(crate) planner: Arc<dyn ChatModel>,
    pub(crate) decider: Arc<dyn Decider>,
    pub(crate) config: SplitConfig,
    pub(crate) plan: Option<PlanState>,
    /// The plan whose first action already ran while the rest of the
    /// answer was still streaming. The next step resolves it — or aborts
    /// it, if a user correction or a dropped policy ends the run — before
    /// gating any follow-up.
    pub(crate) pending: Option<PendingPlan>,
    /// The goal state shared with DirectPolicy: the `UserUpdate:` lines seen
    /// at the last planner decision, and the restated goal the prompt shows
    /// after a user correction. A new line means the user corrected the run,
    /// so the follow-ups are stale and the goal is restated.
    pub(crate) goal_state: GoalState,
}

impl fmt::Debug for SplitPolicy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SplitPolicy")
            .field("planner", &self.planner.name())
            .field("decider", &self.decider.name())
            .field("config", &self.config)
            .field(
                "follow_ups",
                &self.plan.as_ref().map_or(0, |plan| plan.follow_ups.len()),
            )
            .finish_non_exhaustive()
    }
}

impl SplitPolicy {
    #[must_use]
    pub fn new(
        planner: Arc<dyn ChatModel>,
        decider: Arc<dyn Decider>,
        config: SplitConfig,
    ) -> Self {
        Self {
            planner,
            decider,
            config,
            plan: None,
            pending: None,
            goal_state: GoalState::default(),
        }
    }

    pub(crate) fn follow_ups(&self) -> &[FollowUp] {
        self.plan
            .as_ref()
            .map_or(&[], |plan| plan.follow_ups.as_slice())
    }

    pub(crate) fn plan(&self) -> Option<&PlanState> {
        self.plan.as_ref()
    }

    pub(crate) fn clear_follow_ups(&mut self) {
        if let Some(plan) = self.plan.as_mut() {
            plan.follow_ups.clear();
        }
    }

    pub(crate) fn take_first_follow_up(&mut self) -> Option<FollowUp> {
        self.plan.as_mut().and_then(|plan| {
            if plan.follow_ups.is_empty() {
                None
            } else {
                // The count feeds the ledger wording.
                plan.ran += 1;
                Some(plan.follow_ups.remove(0))
            }
        })
    }

    /// Follow-ups run so far and the total the plan started with, for the
    /// ledger line that names which follow-up ran.
    pub(crate) fn follow_up_progress(&self) -> (usize, usize) {
        self.plan
            .as_ref()
            .map_or((0, 0), |plan| (plan.ran, plan.ran + plan.follow_ups.len()))
    }

    /// Marks an alternative as carried out and returns it, so a later check
    /// can never repeat the same alternative.
    pub(crate) fn take_alternative(&mut self, index: usize) -> Option<Alternative> {
        let plan = self.plan.as_mut()?;
        let alternative = plan.alternatives.get(index).cloned()?;
        if let Some(used) = plan.alternative_used.get_mut(index) {
            *used = true;
        }
        Some(alternative)
    }
}

#[async_trait::async_trait]
impl Policy for SplitPolicy {
    fn name(&self) -> &str {
        "split"
    }

    fn system_prompt(&self) -> &str {
        SYSTEM_PROMPT
    }

    async fn next_step(
        &mut self,
        ctx: StepContext<'_>,
        recorder: &dyn Recorder,
    ) -> Result<Step, ModelError> {
        executor::next_step(self, ctx, recorder).await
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
        let response = self.planner.complete(request).await?;
        Ok(response
            .text
            .split_whitespace()
            .take(80)
            .collect::<Vec<_>>()
            .join(" "))
    }
}
