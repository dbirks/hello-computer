//! The state machine connecting the planner and the follow-up gate.
//!
//! Every step makes at most one planner call, the same ceiling as the
//! single-model policy, plus at most one decider call; the follow-ups only
//! ever replace planner calls, never add to them, so the split policy is
//! never slower in planner calls than the single-model policy. A second
//! look and an alternative each spend a tick of their own: the engine runs
//! the wait or the alternative action, and the next tick's fresh screenshot
//! is what the follow-up gets checked against again.

use std::time::Duration;

use agent_types::{Action, ModelError, Recorder, TraceEvent};

use crate::policy::{Step, StepContext};

use super::{
    SplitPolicy, decide,
    plan::{PlanState, PlannerOutcome, user_updates},
    planner,
};

/// The ledger wording for the one second look, carried on the wait step so
/// the planner can read what happened from the ledger alone.
const RECHECK_NOTE: &str =
    "Second look: the plan step was not sure; the screen is checked once more.";

pub(crate) async fn next_step(
    policy: &mut SplitPolicy,
    ctx: StepContext<'_>,
    recorder: &dyn Recorder,
) -> Result<Step, ModelError> {
    let mut drop_reason: Option<String> = None;

    // 1. A user correction invalidates everything the plan decided.
    if user_updates(ctx.ledger) != policy.updates {
        if !policy.follow_ups().is_empty() {
            drop_reason = Some("user_correction".into());
        }
        policy.clear_follow_ups();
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
        Some(decide::Gate::Recheck) => {
            // One second look per follow-up: the engine waits about half a
            // second, settles, and the next tick's fresh screenshot is what
            // the follow-up gets checked against again.
            policy.mark_rechecked();
            let target = policy
                .follow_ups()
                .first()
                .map_or("the screen", |follow_up| follow_up.target.as_str())
                .to_owned();
            return Ok(Step::Act {
                action: Action::Wait {
                    ms: decide::RECHECK_WAIT_MS,
                },
                target,
                note: Some(RECHECK_NOTE.to_owned()),
                risk: false,
                why_risky: String::new(),
            });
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

/// One normal planner call on the current screen, replacing any plan. This is
/// the only place the planner is called, so a step can never replan twice.
async fn plan_call(
    policy: &mut SplitPolicy,
    ctx: StepContext<'_>,
    recorder: &dyn Recorder,
) -> Result<Step, ModelError> {
    let outcome = planner::request(&policy.planner, &ctx, recorder).await?;
    policy.updates = user_updates(ctx.ledger);
    match outcome {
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
                looked_twice: false,
                ran: 0,
            });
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
