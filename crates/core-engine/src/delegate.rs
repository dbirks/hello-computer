//! A planner-written delegation contract executed by a fast decider.

use std::{fmt, sync::Arc};

use agent_types::{ChatModel, Decider, ModelError, Recorder};

use crate::{
    direct::DirectPolicy,
    policy::{Policy, Step, StepContext},
};

mod contract;
mod decide;
mod executor;
mod interpret;
mod parse;
mod planner;
mod planner_match;
mod rescue;
mod schema;
mod state;

pub use contract::SYSTEM_PROMPT;

/// Every threshold and numeric limit used by the delegation state machine.
#[derive(Debug, Clone, PartialEq)]
pub struct DelegateConfig {
    /// Maximum number of subgoals in one planner contract.
    pub max_subgoals: usize,
    /// Maximum number of likely actions in one subgoal.
    pub max_options: usize,
    /// Maximum actions taken while one subgoal is active.
    pub max_actions: usize,
    /// Maximum executions of one scroll option in a subgoal.
    pub max_scroll_uses: usize,
    /// Word ceiling for done_when and target.
    pub max_words: usize,
    /// Maximum done checks in one step, including the first check.
    pub max_done_reasks: usize,
    /// Maximum planner contracts requested during one run.
    pub max_contracts: usize,
    /// Maximum consecutive DirectPolicy rescues before requesting a contract.
    pub max_consecutive_rescues: usize,
    /// Probability that done_when is visible before advancing.
    pub done_threshold: f64,
    /// Minimum normalized probability for an action or close_popup.
    pub action_threshold: f64,
    /// Minimum confidence for a located action target.
    pub locate_threshold: f64,
}

impl Default for DelegateConfig {
    fn default() -> Self {
        Self {
            max_subgoals: 5,
            max_options: 6,
            max_actions: 8,
            max_scroll_uses: 3,
            max_words: 10,
            max_done_reasks: 2,
            max_contracts: 3,
            max_consecutive_rescues: 3,
            done_threshold: 0.80,
            action_threshold: 0.70,
            locate_threshold: 0.60,
        }
    }
}

/// Holds the current contract and the small amount of control state needed
/// between engine turns. The direct policy is also the rescue and review
/// policy; its goal-restatement state is shared with delegation.
pub struct DelegatePolicy {
    pub(crate) planner: Arc<dyn ChatModel>,
    pub(crate) decider: Arc<dyn Decider>,
    pub(crate) direct: DirectPolicy,
    pub(crate) config: DelegateConfig,
    pub(crate) contract: Option<state::ContractState>,
    pub(crate) contracts_used: usize,
    pub(crate) consecutive_rescues: usize,
    pub(crate) direct_to_end: bool,
    pub(crate) review: bool,
    pub(crate) last_contract_action: bool,
}

impl fmt::Debug for DelegatePolicy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DelegatePolicy")
            .field("planner", &self.planner.name())
            .field("decider", &self.decider.name())
            .field("config", &self.config)
            .field("contracts_used", &self.contracts_used)
            .field("direct_to_end", &self.direct_to_end)
            .finish_non_exhaustive()
    }
}

impl DelegatePolicy {
    #[must_use]
    pub fn new(
        planner: Arc<dyn ChatModel>,
        decider: Arc<dyn Decider>,
        config: DelegateConfig,
    ) -> Self {
        Self {
            direct: DirectPolicy::new(Arc::clone(&planner)),
            planner,
            decider,
            config,
            contract: None,
            contracts_used: 0,
            consecutive_rescues: 0,
            direct_to_end: false,
            review: false,
            last_contract_action: false,
        }
    }
}

#[async_trait::async_trait]
impl Policy for DelegatePolicy {
    fn name(&self) -> &str {
        "delegate"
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
        self.direct.summarize(lines).await
    }
}
