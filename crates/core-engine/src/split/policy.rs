//! Public policy type and the planner-backed summarizer.

use std::{fmt, sync::Arc};

use agent_types::{
    ChatModel, ChatRequest, ChatRole, ChatTurn, Decider, Effort, ModelError, Recorder,
};

use crate::policy::{Policy, Step, StepContext};

use super::{
    SplitConfig, executor,
    plan::{PlanState, SYSTEM_PROMPT},
};

pub struct SplitPolicy {
    pub(crate) planner: Arc<dyn ChatModel>,
    pub(crate) decider: Arc<dyn Decider>,
    pub(crate) config: SplitConfig,
    pub(crate) plan: Option<PlanState>,
    pub(crate) last_updates: Vec<String>,
}

impl fmt::Debug for SplitPolicy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SplitPolicy")
            .field("planner", &self.planner.name())
            .field("decider", &self.decider.name())
            .field("config", &self.config)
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
            last_updates: Vec::new(),
        }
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
