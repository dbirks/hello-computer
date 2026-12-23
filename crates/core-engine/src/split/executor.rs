//! The state machine connecting the planner and the follow-up gate.
//!
//! Every step makes at most one planner call, the same ceiling as the
//! single-model policy, plus at most one decider call; the follow-ups only
//! ever replace planner calls, never add to them, so the split policy is
//! never slower in planner calls than the single-model policy.

use std::time::Duration;

use agent_types::{ModelError, Recorder, TraceEvent};

use crate::policy::{Step, StepContext};

use super::{
    SplitPolicy, decide,
    plan::{PlanState, PlannerOutcome},
    planner,
};

pub(crate) async fn next_step(
    policy: &mut SplitPolicy,
    ctx: StepContext<'_>,
    recorder: &dyn Recorder,
) -> Result<Step, ModelError> {
    let mut drop_reason: Option<String> = None;

    // 1. A user correction invalidates everything the plan decided, and
    //    restates the goal once, so the next prompt carries the whole goal
    //    instead of leaving the planner to merge it again. A failed
    //    restatement leaves the plan dropped and the goal alone.
    if policy.goal_state.corrected(ctx.ledger) {
        if !policy.follow_ups().is_empty() {
            drop_reason = Some("user_correction".into());
        }
        policy.clear_follow_ups();
        policy
            .goal_state
            .restatement(&*policy.planner, &ctx, recorder)
            .await;
    }

    // 2. The last action must have done something the decider can see. The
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

    // 3. A risky follow-up is never run: drop it and everything after it so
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

    // 4. One batched decider request per follow-up, on the fresh screenshot.
    let mut gate = None;
    if drop_reason.is_none()
        && let Some(follow_up) = policy.follow_ups().first().cloned()
    {
        match policy
            .decider
            .decide(decide::request(&ctx, &follow_up))
            .await
        {
            Ok(response) => {
                recorder.record(&TraceEvent::DeciderTick {
                    tick: ctx.tick,
                    answers: response.answers.clone(),
                    latency_ms: duration_millis(response.latency),
                    usage: response.usage,
                });
                match decide::interpret(&response, &follow_up, &policy.config) {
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
    }

    match gate {
        Some(decide::Gate::Go { point }) => {
            let follow_up = policy
                .take_first_follow_up()
                .ok_or_else(|| ModelError::BadResponse("follow-up vanished".into()))?;
            return follow_up.step(point);
        }
        Some(decide::Gate::Stop { reason }) => {
            // Drop the remaining follow-ups before the planner call, so a
            // failed replan can never gate the same follow-up twice.
            policy.clear_follow_ups();
            drop_reason = Some(reason.into());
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

/// One normal planner call on the current screen, replacing any plan. This is
/// the only place the planner is called, so a step can never replan twice.
async fn plan_call(
    policy: &mut SplitPolicy,
    ctx: StepContext<'_>,
    recorder: &dyn Recorder,
) -> Result<Step, ModelError> {
    let goal_now = policy.goal_state.goal_now();
    let outcome = planner::request(&policy.planner, &ctx, goal_now, recorder).await?;
    // The decision is made: these corrections will not trigger another
    // restatement until a new correction arrives.
    policy.goal_state.decided(ctx.ledger);
    match outcome {
        PlannerOutcome::Act { step, follow_ups } => {
            policy.plan = Some(PlanState { follow_ups });
            Ok(step)
        }
        PlannerOutcome::Done(message) => {
            policy.plan = None;
            Ok(Step::Done { message })
        }
        PlannerOutcome::AskUser(question) => {
            policy.plan = None;
            Ok(Step::AskUser { question })
        }
    }
}

fn duration_millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}
