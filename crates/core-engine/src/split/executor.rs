//! The state machine connecting planning, fast ticks and escalation.

use std::time::Duration;

use agent_types::{Action, Effort, ModelError, Recorder, TraceEvent};

use crate::policy::{Step, StepContext};

use super::{
    SplitPolicy, decide,
    plan::{PlanState, PlannerOutcome, Waypoint, user_updates},
    planner,
};

const MAX_PLANNER_CALLS: usize = 2;

pub(crate) async fn next_step(
    policy: &mut SplitPolicy,
    ctx: StepContext<'_>,
    recorder: &dyn Recorder,
) -> Result<Step, ModelError> {
    let mut planner_calls = 0usize;
    let mut pending: Option<(String, Option<ModelError>)> = None;

    loop {
        if let Some((reason, error)) = pending.take() {
            recorder.record(&TraceEvent::Escalation {
                tick: ctx.tick,
                reason: reason.clone(),
            });
            if planner_calls >= MAX_PLANNER_CALLS {
                return fallback(reason, error);
            }
            planner_calls += 1;
            let active = active_waypoint(policy);
            let active_ref = active.as_ref().map(|(waypoint, index)| (waypoint, *index));
            let outcome = planner::request(
                &policy.planner,
                &ctx,
                recorder,
                Some(&reason),
                false,
                active_ref,
            )
            .await?;
            if let Some(step) = apply_outcome(policy, outcome, &ctx) {
                return Ok(step);
            }
            continue;
        }

        let updates = user_updates(ctx.ledger);
        let correction = match policy.plan.as_ref() {
            Some(plan) => plan.updates != updates,
            None => !policy.last_updates.is_empty() && policy.last_updates != updates,
        };
        if correction {
            pending = Some(("user_correction".into(), None));
            continue;
        }
        let effort_raised = policy
            .plan
            .as_ref()
            .is_some_and(|plan| effort_rank(ctx.effort) > effort_rank(plan.effort));
        if effort_raised {
            pending = Some(("effort_raised".into(), None));
            continue;
        }

        if policy.plan.is_none() {
            if planner_calls >= MAX_PLANNER_CALLS {
                return Ok(ask_user("Please provide a new plan."));
            }
            planner_calls += 1;
            let outcome =
                planner::request(&policy.planner, &ctx, recorder, None, false, None).await?;
            if let Some(step) = apply_outcome(policy, outcome, &ctx) {
                return Ok(step);
            }
            continue;
        }

        if policy.plan.as_ref().is_some_and(|plan| plan.confirm) {
            if planner_calls >= MAX_PLANNER_CALLS {
                return Ok(ask_user("Please confirm whether the goal is complete."));
            }
            planner_calls += 1;
            let active = active_waypoint(policy);
            let active_ref = active.as_ref().map(|(waypoint, index)| (waypoint, *index));
            let outcome =
                planner::request(&policy.planner, &ctx, recorder, None, true, active_ref).await?;
            if let Some(step) = apply_outcome(policy, outcome, &ctx) {
                return Ok(step);
            }
            continue;
        }

        let Some(plan) = policy.plan.as_ref() else {
            continue;
        };
        let Some(waypoint) = plan.waypoints.get(plan.active).cloned() else {
            if let Some(plan) = policy.plan.as_mut() {
                plan.confirm = true;
            }
            continue;
        };
        if plan.ticks >= waypoint.max_ticks {
            pending = Some(("max_ticks".into(), None));
            continue;
        }

        let response = match policy
            .decider
            .decide(decide::request(&ctx, &waypoint))
            .await
        {
            Ok(response) => response,
            Err(error) => {
                pending = Some(("decider_error".into(), Some(error)));
                continue;
            }
        };
        recorder.record(&TraceEvent::DeciderTick {
            tick: ctx.tick,
            answers: response.answers.clone(),
            latency_ms: duration_millis(response.latency),
            usage: response.usage,
        });
        let tick = match decide::interpret(&response, &waypoint, &policy.config) {
            Ok(tick) => tick,
            Err(error) => {
                pending = Some(("decider_error".into(), Some(error)));
                continue;
            }
        };
        match tick {
            decide::Tick::Advance => {
                advance(policy, ctx.effort);
                return Ok(wait_step());
            }
            decide::Tick::Act(step) => {
                if let Some(plan) = policy.plan.as_mut() {
                    plan.ticks = plan.ticks.saturating_add(1);
                    plan.effort = ctx.effort;
                }
                return Ok(step);
            }
            decide::Tick::Escalate(reason) => {
                pending = Some((reason, None));
            }
        }
    }
}

fn active_waypoint(policy: &SplitPolicy) -> Option<(Waypoint, usize)> {
    let plan = policy.plan.as_ref()?;
    let index = if plan.confirm {
        plan.waypoints.len().saturating_sub(1)
    } else {
        plan.active
    };
    plan.waypoints
        .get(index)
        .cloned()
        .map(|waypoint| (waypoint, index))
}

fn apply_outcome(
    policy: &mut SplitPolicy,
    outcome: PlannerOutcome,
    ctx: &StepContext<'_>,
) -> Option<Step> {
    match outcome {
        PlannerOutcome::Plan(waypoints) => {
            policy.last_updates = user_updates(ctx.ledger);
            policy.plan = Some(PlanState::new(waypoints, ctx));
            None
        }
        PlannerOutcome::Done(message) => {
            policy.plan = None;
            policy.last_updates = user_updates(ctx.ledger);
            Some(Step::Done { message })
        }
        PlannerOutcome::AskUser(question) => {
            policy.plan = None;
            policy.last_updates = user_updates(ctx.ledger);
            Some(Step::AskUser { question })
        }
    }
}

fn advance(policy: &mut SplitPolicy, effort: Effort) {
    if let Some(plan) = policy.plan.as_mut() {
        plan.active = plan.active.saturating_add(1);
        plan.ticks = 0;
        plan.effort = effort;
        if plan.active >= plan.waypoints.len() {
            plan.confirm = true;
        }
    }
}

fn wait_step() -> Step {
    // Yield the engine a fresh screenshot before the next waypoint or the
    // planner's final confirmation instead of reusing this tick's image.
    Step::Act {
        action: Action::Wait { ms: 0 },
        target: "advance waypoint".into(),
        note: None,
        risk: false,
    }
}

fn fallback(reason: String, error: Option<ModelError>) -> Result<Step, ModelError> {
    match error {
        Some(error) => Err(error),
        None => Ok(ask_user(&format!("I need your help: {reason}."))),
    }
}

fn ask_user(question: &str) -> Step {
    Step::AskUser {
        question: question.into(),
    }
}

fn effort_rank(effort: Effort) -> u8 {
    match effort {
        Effort::None => 0,
        Effort::Low => 1,
        Effort::Medium => 2,
        Effort::High => 3,
    }
}

fn duration_millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}
