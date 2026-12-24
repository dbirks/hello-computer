//! A policy that asks the planner once per answer, lets code run the steps
//! queued for the same screen, and checks an announced end with the decider.
//!
//! Part A (`[engine] ahead_steps`) runs a `then` list of up to three
//! further steps without another planner call, after code checks each one
//! against the screen. Part B (`[engine] ahead_end`) ends the run as done
//! only when the decision model confirms the announced `proof`. Any doubt
//! drops the queue or the announcement and asks the planner as usual.

use std::{fmt, sync::Arc};

use agent_types::{
    Action, ChatModel, ChatPart, ChatRequest, ChatRole, ChatTurn, Decider, ModelError, Recorder,
    TraceEvent,
};
use image::RgbImage;
use serde_json::Value;

use crate::{
    direct,
    engine::goal_now::GoalState,
    policy::{Policy, Step, StepContext},
};

mod end;
mod prompt;
mod queue;

pub use prompt::SYSTEM_PROMPT;

#[cfg(test)]
mod tests;

/// The two switches of the ahead policy, from `[engine]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AheadConfig {
    /// Part A: run queued steps without a planner call between them.
    pub steps: bool,
    /// Part B: check the announced end with the decision model. Needs a
    /// decider; without one part B is off.
    pub end: bool,
}

impl Default for AheadConfig {
    fn default() -> Self {
        Self {
            steps: true,
            end: true,
        }
    }
}

pub struct AheadPolicy {
    model: Arc<dyn ChatModel>,
    /// The decision model for the announced end; `None` turns part B off.
    decider: Option<Arc<dyn Decider>>,
    steps: bool,
    end: bool,
    prompt: String,
    schema: Value,
    /// The goal state shared with DirectPolicy: corrections and the
    /// restated goal, so a corrected run behaves exactly as in direct.
    goal_state: GoalState,
    /// The steps the last planner answer queued, in order.
    queue: Vec<queue::QueuedStep>,
    /// How many steps that answer queued, for the ledger note.
    queue_total: usize,
    /// The screenshot the last planner answer was made on; the queued
    /// steps are checked against it.
    planned: Option<Arc<RgbImage>>,
    /// The ledger length when the queue was built; lines after it are
    /// checked for refusals, skips and interruptions.
    queue_ledger_len: usize,
    /// The action and target the last answer returned, so the run can
    /// check the engine ran exactly what was proposed.
    returned: Option<(Action, String)>,
    /// The announced end waiting for its check: the proof text.
    pending_end: Option<String>,
}

impl fmt::Debug for AheadPolicy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AheadPolicy")
            .field("model", &self.model.name())
            .field("steps", &self.steps)
            .field("end", &self.end)
            .field("queued", &self.queue.len())
            .finish()
    }
}

impl AheadPolicy {
    /// Builds the policy. Part B needs a decision model: without one it is
    /// off, and the prompt does not ask for the proof.
    #[must_use]
    pub fn new(
        model: Arc<dyn ChatModel>,
        decider: Option<Arc<dyn Decider>>,
        config: AheadConfig,
    ) -> Self {
        let end = config.end && decider.is_some();
        let steps = config.steps;
        Self {
            model,
            decider,
            steps,
            end,
            prompt: prompt::build_prompt(steps, end),
            schema: prompt::build_schema(steps, end),
            goal_state: GoalState::default(),
            queue: Vec::new(),
            queue_total: 0,
            planned: None,
            queue_ledger_len: 0,
            returned: None,
            pending_end: None,
        }
    }
}

#[async_trait::async_trait]
impl Policy for AheadPolicy {
    fn name(&self) -> &str {
        "ahead"
    }

    fn system_prompt(&self) -> &str {
        &self.prompt
    }

    async fn next_step(
        &mut self,
        ctx: StepContext<'_>,
        recorder: &dyn Recorder,
    ) -> Result<Step, ModelError> {
        // A correction since the last decision: everything queued was
        // decided on the old goal, so it goes, and the goal is restated
        // once before the planner call, as in the direct policy.
        if self.goal_state.corrected(ctx.ledger) {
            if !self.queue.is_empty() {
                recorder.record(&TraceEvent::Escalation {
                    tick: ctx.tick,
                    reason: "ahead_dropped (user_correction)".into(),
                });
            }
            self.pending_end = None;
            self.drop_queue();
            self.goal_state
                .restatement(&*self.model, &ctx, recorder)
                .await;
        }

        // Part B: the queue is empty, so the step the proof described has
        // run and the screen has settled. One batched decision-model call
        // decides whether the run really ends here; a proof that was not
        // seen, or a check that failed, falls through and asks the planner
        // as usual. When that step was refused, skipped or stopped part way,
        // there is nothing to check.
        let last_step_ran =
            self.returned
                .as_ref()
                .zip(ctx.last)
                .is_some_and(|((action, target), last)| {
                    last.action == *action && last.target == *target
                });
        if self.queue.is_empty()
            && let Some(proof) = self.pending_end.take()
            && last_step_ran
            && let Some(message) = end::check(self.decider.as_ref(), &proof, &ctx, recorder).await
        {
            recorder.record(&TraceEvent::Escalation {
                tick: ctx.tick,
                reason: "end_seen".into(),
            });
            return Ok(Step::Done { message });
        }

        // Part A: the queue may still run. Code checks its head against
        // the screen before anything runs; any failure drops the whole
        // queue, the announcement with it, and the planner is asked as
        // usual.
        if !self.queue.is_empty() {
            match queue::check(&queue::CheckInput {
                returned: self
                    .returned
                    .as_ref()
                    .map(|(action, target)| (action, target.as_str())),
                last: ctx.last,
                planned: self.planned.as_deref(),
                now: &ctx.frame.image,
                queued: &self.queue[0],
                ledger: ctx.ledger,
                ledger_len: self.queue_ledger_len,
            }) {
                queue::Check::Run => {
                    recorder.record(&TraceEvent::Escalation {
                        tick: ctx.tick,
                        reason: "ahead_used".into(),
                    });
                    let ran = self.queue_total - self.queue.len() + 1;
                    let mut step = self.queue.remove(0).step;
                    if let Step::Act { note, .. } = &mut step {
                        *note = Some(format!("Queued step {ran} of {}.", self.queue_total));
                    }
                    self.remember(&step);
                    return Ok(step);
                }
                queue::Check::Drop(reason) => {
                    recorder.record(&TraceEvent::Escalation {
                        tick: ctx.tick,
                        reason: format!("ahead_dropped ({reason})"),
                    });
                    // The queued steps are gone; with them the step the
                    // proof described, which never ran.
                    self.pending_end = None;
                    self.drop_queue();
                }
            }
        }

        // The planner call, as in the direct policy: corrections already
        // restated, and the decision marked once the answer arrives.
        let answer = self.planner_call(&ctx, recorder).await?;
        self.goal_state.decided(ctx.ledger);
        self.drop_queue();
        self.planned = match answer.step {
            Step::Act { .. } => {
                self.queue_total = answer.queue.len();
                self.queue = answer.queue;
                self.queue_ledger_len = ctx.ledger.lines().len();
                self.pending_end = answer.proof;
                Some(Arc::clone(&ctx.frame.image))
            }
            Step::Done { .. } | Step::AskUser { .. } => {
                self.pending_end = None;
                None
            }
        };
        self.remember(&answer.step);
        Ok(answer.step)
    }

    async fn summarize(&mut self, lines: &[String]) -> Result<String, ModelError> {
        direct::summarize_with_model(&*self.model, lines).await
    }
}

impl AheadPolicy {
    /// One planner call, traced like every other: the request before the
    /// call and the response after it, with the ahead schema.
    async fn planner_call(
        &self,
        ctx: &StepContext<'_>,
        recorder: &dyn Recorder,
    ) -> Result<prompt::Answer, ModelError> {
        let text_a = direct::goal_and_ledger(ctx.goal, ctx.ledger, self.goal_state.goal_now());
        let text_b = direct::volatile_tail(ctx.window, ctx.last, ctx.tick, ctx.turn_limit);
        let prompt = format!("{}\n\n{text_a}\n\n{text_b}", self.prompt);
        let request = ChatRequest {
            turns: vec![
                ChatTurn::text(ChatRole::System, self.prompt.clone()),
                ChatTurn {
                    role: ChatRole::User,
                    parts: vec![
                        ChatPart::Text(text_a),
                        ChatPart::Text(text_b),
                        ChatPart::Image(Arc::clone(&ctx.frame.image)),
                    ],
                },
            ],
            schema: Some(("next_action".into(), self.schema.clone())),
            effort: ctx.effort,
            max_tokens: 3000,
        };
        recorder.record(&TraceEvent::PlannerRequest {
            tick: ctx.tick,
            effort: direct::effort_name(ctx.effort).into(),
            prompt,
        });
        let response = self.model.complete(request).await?;
        recorder.record(&TraceEvent::PlannerResponse {
            tick: ctx.tick,
            text: response.text.clone(),
            latency_ms: direct::duration_millis(response.latency),
            usage: response.usage,
            action_ready_ms: None,
            waited_ms: None,
        });
        prompt::parse_answer(&response, self.steps, self.end)
    }

    /// Remembers what this policy returned, so the next turn can check the
    /// engine ran exactly that action on exactly that target.
    fn remember(&mut self, step: &Step) {
        self.returned = match step {
            Step::Act { action, target, .. } => Some((action.clone(), target.clone())),
            Step::Done { .. } | Step::AskUser { .. } => None,
        };
    }

    /// Clears the queue and everything built on it.
    fn drop_queue(&mut self) {
        self.queue.clear();
        self.queue_total = 0;
        self.planned = None;
    }
}
