//! The state machine connecting the planner and the follow-up gate.
//!
//! Every step makes at most one planner call, the same ceiling as the
//! single-model policy, plus at most one decider call; the follow-ups only
//! ever replace planner calls, never add to them, so the split policy is
//! never slower in planner calls than the single-model policy. An
//! alternative spends a tick of its own: the engine runs the alternative
//! action, and the next tick's fresh screenshot is what the follow-up gets
//! checked against again.

use std::time::Duration;

use agent_types::{ModelError, Recorder, TraceEvent};

use crate::policy::{Step, StepContext};

use super::{
    SplitPolicy, decide,
    plan::{PlanState, PlannerOutcome, parse_response},
    planner::PlannerCall,
};

pub(crate) async fn next_step(
    policy: &mut SplitPolicy,
    ctx: StepContext<'_>,
    recorder: &dyn Recorder,
) -> Result<Step, ModelError> {
    let mut drop_reason: Option<String> = None;

    // 1. A user correction invalidates everything the plan decided, the
    //    first action included. A pending plan is aborted here: dropping
    //    it cancels the stream, and nothing of it is parsed or gated. The
    //    goal is restated once, so the next prompt carries the whole goal
    //    instead of leaving the planner to merge it again. A failed
    //    restatement leaves the plan dropped and the goal alone.
    if policy.goal_state.corrected(ctx.ledger) {
        if policy.pending.is_some() || !policy.follow_ups().is_empty() {
            drop_reason = Some("user_correction".into());
        }
        policy.pending = None;
        policy.clear_follow_ups();
        policy
            .goal_state
            .restatement(&*policy.planner, &ctx, recorder)
            .await;
    }

    // 2. The previous step may have left a plan whose first action already
    //    ran while the rest was still streaming. Resolve it now: its
    //    response event is recorded with full latencies, and its follow-ups
    //    are gated on this tick's screenshot like any others. A tail that
    //    fails or does not parse escalates and leaves this step to a
    //    normal planner call.
    if drop_reason.is_none() {
        resolve_pending(policy, ctx.tick, recorder).await;
    }

    // 3. The last action must have done something the decider can see. The
    //    engine only measures a reliable change fraction around a point, so
    //    this gate covers clicks, hovers and scrolls; typing is covered by
    //    the follow-up's own expectation instead. The change decision is
    //    shared with the "Screen changed" wording, so the two cannot
    //    disagree about what counts as a change.
    if drop_reason.is_none() && !policy.follow_ups().is_empty() {
        let stale = match ctx.last {
            None => true,
            Some(last) => {
                let point_action = crate::policy::action_point(&last.action).is_some();
                point_action && !crate::policy::last_action_changed(last)
            }
        };
        if stale {
            drop_reason = Some(if ctx.last.is_none() {
                "previous_action_not_run".into()
            } else {
                "action_changed_nothing".into()
            });
            policy.clear_follow_ups();
        }
    }

    // 4. A risky follow-up is never run: drop it and everything after it so
    //    the planner looks again before anything destructive happens.
    if drop_reason.is_none()
        && policy
            .follow_ups()
            .first()
            .is_some_and(|follow_up| follow_up.risky)
    {
        drop_reason = Some("risky_follow_up".into());
        policy.clear_follow_ups();
    }

    // 5. One batched decider request per follow-up, on the fresh screenshot.
    //    The request also carries the plan's `when` questions, so checking
    //    the alternatives costs no extra call.
    let mut gate = None;
    if drop_reason.is_none()
        && let Some(follow_up) = policy.follow_ups().first().cloned()
    {
        let plan = policy.plan();
        if let Some(plan) = plan {
            match policy
                .decider
                .decide(decide::request(&ctx, &follow_up, plan))
                .await
            {
                Ok(response) => {
                    recorder.record(&TraceEvent::DeciderTick {
                        tick: ctx.tick,
                        answers: response.answers.clone(),
                        latency_ms: duration_millis(response.latency),
                        usage: response.usage,
                    });
                    match decide::interpret(&response, &follow_up, plan, &policy.config) {
                        Ok(gate_answer) => gate = Some(gate_answer),
                        Err(_) => {
                            drop_reason = Some("decider_error".into());
                            policy.clear_follow_ups();
                        }
                    }
                }
                Err(_) => {
                    drop_reason = Some("decider_error".into());
                    policy.clear_follow_ups();
                }
            }
        } else {
            // There is a follow-up, so there is a plan; keep the gate total
            // rather than guessing.
            policy.clear_follow_ups();
            drop_reason = Some("plan_vanished".into());
        }
    }

    match gate {
        Some(decide::Gate::Go { point }) => {
            let follow_up = policy
                .take_first_follow_up()
                .ok_or_else(|| ModelError::BadResponse("follow-up vanished".into()))?;
            let (ran, total) = policy.follow_up_progress();
            let mut step = follow_up.step(point)?;
            // The ledger says in plain words that this action was a
            // follow-up, and which one of the chain it was.
            if let Step::Act { note, .. } = &mut step {
                *note = Some(format!("Follow-up step {ran} of {total}."));
            }
            return Ok(step);
        }
        Some(decide::Gate::Alternative { index, point }) => {
            match policy.take_alternative(index) {
                Some(alternative) => {
                    let mut step = alternative.step(Some(point))?;
                    // The ledger says which alternative ran and why.
                    if let Step::Act { note, .. } = &mut step {
                        *note = Some(format!("Plan alternative: {}.", alternative.when));
                    }
                    return Ok(step);
                }
                None => {
                    // The index came from the same plan; treat a mismatch
                    // as doubt rather than guessing an action.
                    policy.clear_follow_ups();
                    drop_reason = Some("alternative_vanished".into());
                }
            }
        }
        Some(decide::Gate::Stop { reason }) => {
            // Drop the remaining follow-ups before the planner call, so a
            // failed replan can never gate the same follow-up twice.
            policy.clear_follow_ups();
            drop_reason = Some(reason);
        }
        None => {}
    }

    if let Some(reason) = drop_reason {
        recorder.record(&TraceEvent::Escalation {
            tick: ctx.tick,
            reason,
        });
    }
    plan_call(policy, ctx, recorder).await
}

/// One normal planner call on the current screen, replacing any plan. This
/// is the only place the planner is called, so a step can never replan
/// twice. The call streams: when the first action is ready before the rest
/// of the answer, the step returns at once and the tail is kept as a
/// pending plan for the next step.
async fn plan_call(
    policy: &mut SplitPolicy,
    ctx: StepContext<'_>,
    recorder: &dyn Recorder,
) -> Result<Step, ModelError> {
    let goal_now = policy.goal_state.goal_now();
    let call = super::planner::request(&policy.planner, &ctx, goal_now, recorder).await?;
    // The decision is made: these corrections will not trigger another
    // restatement until a new correction arrives.
    policy.goal_state.decided(ctx.ledger);
    match call {
        PlannerCall::Early { step, pending } => {
            // The tail fills the plan at the start of the next step; until
            // then there is nothing to gate.
            policy.plan = None;
            policy.pending = Some(pending);
            Ok(step)
        }
        PlannerCall::Complete(outcome) => match outcome {
            PlannerOutcome::Act {
                step,
                follow_ups,
                alternatives,
            } => {
                let count = alternatives.len();
                policy.plan = Some(PlanState {
                    follow_ups,
                    alternatives,
                    alternative_used: vec![false; count],
                    ran: 0,
                });
                Ok(step)
            }
            PlannerOutcome::Done(message) => {
                policy.plan = None;
                policy.pending = None;
                Ok(Step::Done { message })
            }
            PlannerOutcome::AskUser(question) => {
                policy.plan = None;
                policy.pending = None;
                Ok(Step::AskUser { question })
            }
        },
    }
}

/// Waits for the pending plan's tail, records its response event with full
/// latencies, and parses `then` and `otherwise` into the plan. The first
/// action already ran; the tail only ever adds follow-ups and alternatives,
/// never repeats it.
async fn resolve_pending(policy: &mut SplitPolicy, tick: u32, recorder: &dyn Recorder) {
    let Some(mut pending) = policy.pending.take() else {
        return;
    };
    let response = match pending.task.join().await {
        Ok(Ok(response)) => response,
        Ok(Err(error)) | Err(error) => {
            // The stream broke after the first action ran: no follow-ups,
            // and this step goes back to the planner at once.
            tracing::warn!("the plan tail failed: {error}");
            recorder.record(&TraceEvent::Escalation {
                tick,
                reason: "plan_tail_failed".into(),
            });
            return;
        }
    };
    recorder.record(&TraceEvent::PlannerResponse {
        tick: pending.tick,
        text: response.text.clone(),
        latency_ms: duration_millis(response.latency),
        usage: response.usage,
        action_ready_ms: Some(duration_millis(pending.action_ready)),
        waited_ms: None,
    });
    match parse_response(&response) {
        // The main action already ran; the tail only fills the plan. A
        // tail that parses to done or ask_user contradicts the action that
        // already ran, so it counts as a failed tail.
        Ok(PlannerOutcome::Act {
            follow_ups,
            alternatives,
            ..
        }) => {
            let count = alternatives.len();
            policy.plan = Some(PlanState {
                follow_ups,
                alternatives,
                alternative_used: vec![false; count],
                ran: 0,
            });
        }
        Ok(_) | Err(_) => {
            tracing::warn!("the plan tail did not parse");
            recorder.record(&TraceEvent::Escalation {
                tick,
                reason: "plan_tail_failed".into(),
            });
        }
    }
}

fn duration_millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}
