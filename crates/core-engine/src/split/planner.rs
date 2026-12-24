//! The planner request, streamed: the first action runs as soon as it is
//! ready, while the rest of the answer keeps arriving in the background.

use std::{
    fmt,
    future::Future,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
    time::{Duration, Instant},
};

use agent_types::{
    ChatModel, ChatPart, ChatRequest, ChatResponse, ChatRole, ChatTurn, ModelError, Recorder,
    TraceEvent,
};
use tokio::sync::watch;
use tokio::task::JoinHandle;

use crate::{direct, policy::Step};

use super::{
    plan::{PlannerOutcome, SYSTEM_PROMPT, parse_answer, parse_response},
    prefix::first_action,
    schema::planner_schema,
};

/// What one planner call produced.
pub(crate) enum PlannerCall {
    /// The first action is ready to run and the rest of the answer is
    /// still arriving. The task that carries the tail is kept as a pending
    /// plan; the next step resolves it before gating any follow-up.
    Early { step: Step, pending: PendingPlan },
    /// The full answer is here, parsed.
    Complete(PlannerOutcome),
}

/// The tail of a plan whose first action already ran.
pub(crate) struct PendingPlan {
    /// The task that is still streaming the rest of the answer.
    pub(crate) task: PlanTask,
    /// The tick of the planner request the task answers.
    pub(crate) tick: u32,
    /// Time from the request start until the first action was ready, for
    /// the response event's `action_ready_ms`.
    pub(crate) action_ready: Duration,
}

/// The streaming planner task, wrapped so it cannot outlive its plan:
/// dropping it aborts the stream. A plan nobody will read — a dropped
/// policy, a user correction, a step that gave up — must not keep running,
/// and nothing of an aborted plan may run later.
pub(crate) struct PlanTask {
    handle: Option<JoinHandle<Result<ChatResponse, ModelError>>>,
}

impl fmt::Debug for PlanTask {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The handle's own debug says nothing a reader needs, and the
        // answer inside it may be long.
        formatter.write_str("PlanTask { .. }")
    }
}

impl PlanTask {
    fn new(handle: JoinHandle<Result<ChatResponse, ModelError>>) -> Self {
        Self {
            handle: Some(handle),
        }
    }

    /// Waits for the task. The handle is taken out first, so the drop
    /// abort cannot fire on a task that was awaited to its end.
    pub(crate) async fn join(&mut self) -> Result<Result<ChatResponse, ModelError>, ModelError> {
        let Some(handle) = self.handle.take() else {
            return Err(ModelError::Transport(
                "the planner task was already taken".into(),
            ));
        };
        handle
            .await
            .map_err(|error| ModelError::Transport(format!("the planner task ended: {error}")))
    }
}

impl Drop for PlanTask {
    fn drop(&mut self) {
        if let Some(handle) = self.handle.take() {
            handle.abort();
        }
    }
}

/// Polls the plan task inside `tokio::select!`. A task that was already
/// awaited or aborted resolves at once with a transport error, which no
/// caller can mistake for an answer.
struct Joining<'a>(&'a mut PlanTask);

impl Future for Joining<'_> {
    type Output = Result<Result<ChatResponse, ModelError>, ModelError>;

    fn poll(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Self::Output> {
        let Some(handle) = self.get_mut().0.handle.as_mut() else {
            return Poll::Ready(Err(ModelError::Transport(
                "the planner task was already taken".into(),
            )));
        };
        Pin::new(handle)
            .poll(context)
            .map_err(|error| ModelError::Transport(format!("the planner task ended: {error}")))
    }
}

/// One planner call, streamed: the first action is returned as soon as
/// the answer has it, and the rest keeps arriving in a spawned task.
/// Callers must make at most one of these per step, so the split policy
/// can never be slower in planner calls than the single-model policy.
pub(crate) async fn request(
    planner: &Arc<dyn ChatModel>,
    ctx: &crate::policy::StepContext<'_>,
    goal_now: Option<&str>,
    recorder: &dyn Recorder,
) -> Result<PlannerCall, ModelError> {
    let text_a = direct::goal_and_ledger(ctx.goal, ctx.ledger, goal_now);
    let text_b = direct::volatile_tail(ctx.window, ctx.last, ctx.tick, ctx.turn_limit);
    let prompt = format!("{SYSTEM_PROMPT}\n\n{text_a}\n\n{text_b}");
    recorder.record(&TraceEvent::PlannerRequest {
        tick: ctx.tick,
        effort: direct::effort_name(ctx.effort).into(),
        prompt,
    });

    let request = ChatRequest {
        turns: vec![
            ChatTurn::text(ChatRole::System, SYSTEM_PROMPT),
            ChatTurn {
                role: ChatRole::User,
                parts: vec![
                    ChatPart::Text(text_a),
                    ChatPart::Text(text_b),
                    ChatPart::Image(Arc::clone(&ctx.frame.image)),
                ],
            },
        ],
        schema: Some(("next_action".into(), planner_schema())),
        effort: ctx.effort,
        max_tokens: 3000,
    };
    let started = Instant::now();
    let (partial, mut answers) = watch::channel(String::new());
    let planner = Arc::clone(planner);
    let mut task = PlanTask::new(tokio::spawn(async move {
        planner.complete_streaming(request, partial).await
    }));
    loop {
        tokio::select! {
            biased;
            // The task ending wins over a watch update: once the whole
            // answer is here, the normal parser handles it and nothing is
            // left pending.
            finished = Joining(&mut task) => {
                let response = match finished {
                    Ok(Ok(response)) => response,
                    Ok(Err(error)) | Err(error) => return Err(error),
                };
                record_response(recorder, ctx.tick, &response, None);
                return Ok(PlannerCall::Complete(parse_response(&response)?));
            }
            changed = answers.changed() => {
                if changed.is_err() {
                    // The sender is gone with the task: the loop runs once
                    // more and the branch above resolves the task.
                    continue;
                }
                let text = answers.borrow_and_update().clone();
                let Some(value) = first_action(&text) else {
                    continue;
                };
                let ready = started.elapsed();
                match parse_answer(value) {
                    Ok(PlannerOutcome::Act { step, .. }) => {
                        return Ok(PlannerCall::Early {
                            step,
                            pending: PendingPlan {
                                task,
                                tick: ctx.tick,
                                action_ready: ready,
                            },
                        });
                    }
                    // done and ask_user are short answers: wait for the
                    // full one so the trace still gets the response event,
                    // and nothing is left pending. The run waited for the
                    // whole answer, so no early action is timed.
                    Ok(outcome @ (PlannerOutcome::Done(_) | PlannerOutcome::AskUser(_))) => {
                        let response = match task.join().await {
                            Ok(Ok(response)) => response,
                            Ok(Err(error)) | Err(error) => return Err(error),
                        };
                        record_response(recorder, ctx.tick, &response, None);
                        return Ok(PlannerCall::Complete(outcome));
                    }
                    Err(error) => {
                        // The prefix did not parse: the answer is broken
                        // and the task may still be streaming. Dropping
                        // the wrapper aborts it.
                        drop(task);
                        return Err(error);
                    }
                }
            }
        }
    }
}

/// Records the planner's response event. `action_ready` is set only when
/// the run acted on the first action before the rest of the answer
/// arrived.
fn record_response(
    recorder: &dyn Recorder,
    tick: u32,
    response: &ChatResponse,
    action_ready: Option<Duration>,
) {
    recorder.record(&TraceEvent::PlannerResponse {
        tick,
        text: response.text.clone(),
        latency_ms: direct::duration_millis(response.latency),
        usage: response.usage,
        action_ready_ms: action_ready.map(direct::duration_millis),
        waited_ms: None,
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    /// A dropped plan task aborts the stream: a plan nobody will read must
    /// not keep running, and nothing of an aborted plan may run later.
    #[tokio::test]
    async fn dropping_a_plan_task_aborts_the_stream() {
        let started = Arc::new(AtomicBool::new(false));
        let finished = Arc::new(AtomicBool::new(false));
        let (sender, receiver) = watch::channel(String::new());
        let task = PlanTask::new(tokio::spawn({
            let started = Arc::clone(&started);
            let finished = Arc::clone(&finished);
            let mut receiver = receiver;
            async move {
                started.store(true, Ordering::SeqCst);
                // A watch value that never arrives: the task parks here.
                let _ = receiver.changed().await;
                finished.store(true, Ordering::SeqCst);
                Ok(ChatResponse {
                    text: String::new(),
                    json: None,
                    usage: agent_types::Usage::default(),
                    latency: Duration::ZERO,
                })
            }
        }));
        // Let the task start, then drop the wrapper: the stream aborts.
        for _ in 0..10 {
            tokio::task::yield_now().await;
        }
        assert!(started.load(Ordering::SeqCst));
        drop(task);
        // Waking the parked watch cannot revive an aborted task.
        sender.send_modify(|text| text.push('x'));
        for _ in 0..10 {
            tokio::task::yield_now().await;
        }
        assert!(!finished.load(Ordering::SeqCst));
    }
}
