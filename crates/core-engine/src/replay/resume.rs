//! Resume the recipe after its pause, or take one second look.

use agent_types::{Action, ModelError, NormBox, Recorder, TraceEvent};

use crate::{
    policy::{Step, StepContext},
    split::decide::Gate,
};

use super::super::{
    check,
    pause::{self, Pause},
    policy::ReplayPolicy,
    recipe::RecipeStep,
};
use super::{advance, end_recipe, hand_over, inner_step, mark_recipe_step, run_recipe_step};

/// The wait of one second look: the engine takes a fresh picture after it,
/// and the same recipe step is checked again.
const SECOND_LOOK_WAIT_MS: u64 = 500;

/// The most planner turns inside one pause. After four in a row the recipe
/// ends for good: it has lost the place.
const MAX_PLANNER_TURNS: u32 = 4;

/// The turn after a pause: look at what the planner did and decide where
/// the recipe goes on. The recipe only ever goes on at the paused step or
/// the one right after it; it never jumps to a later step.
pub(super) async fn resume_pause(
    policy: &mut ReplayPolicy,
    ctx: StepContext<'_>,
    recorder: &dyn Recorder,
) -> Result<Step, ModelError> {
    // Read what the pause needs, then decide with the state no longer
    // borrowed.
    let resume = policy.state.as_ref().and_then(|state| {
        state.pause.as_ref().and_then(|pause_item| {
            state.recipe.steps.get(pause_item.step).map(|paused| {
                (
                    pause_item.step,
                    pause_item.reason.clone(),
                    pause_item.located,
                    pause_item.planner_step_unrun,
                    paused.clone(),
                )
            })
        })
    });
    let Some((step, reason, located, unrun, paused)) = resume else {
        // No pause any more: the normal recipe turn.
        return run_recipe_step(policy, ctx, recorder).await;
    };
    if unrun {
        if let Some(state) = policy.state.as_mut()
            && let Some(pause_item) = state.pause.as_mut()
        {
            pause_item.planner_step_unrun = false;
        }
        // The planner's step did not run: the recipe does not move; the
        // planner takes this turn again.
        return planner_turn(policy, ctx, recorder, &reason, None).await;
    }
    let Some(last) = ctx.last else {
        // Nothing ran: the planner takes the turn again.
        return planner_turn(policy, ctx, recorder, &reason, None).await;
    };
    if pause::did_paused_step(last, &paused, located.as_ref()) {
        // The planner did the paused step itself: the recipe goes on with
        // the step after it. This move has no way back: the step ran
        // through the planner, so a later step that does not run must not
        // send the recipe back to a step already done.
        if let Some(state) = policy.state.as_mut() {
            state.next = step.saturating_add(1);
            state.pause = None;
            state.second_look = false;
        }
        return run_recipe_step(policy, ctx, recorder).await;
    }
    let later = policy
        .state
        .as_ref()
        .and_then(|state| pause::did_later_step(&state.recipe.steps, step, last));
    if let Some(done) = later {
        // The planner did a step a little further on: the ones before it
        // were not needed this time, and the recipe goes on after it.
        recorder.record(&TraceEvent::Escalation {
            tick: ctx.tick,
            reason: format!("followed_planner (+{})", done - step),
        });
        if let Some(state) = policy.state.as_mut() {
            state.next = done.saturating_add(1);
            state.pause = None;
            state.second_look = false;
        }
        return run_recipe_step(policy, ctx, recorder).await;
    }
    // The planner did something in between: the paused step stays. The
    // check asks about it again, unless the step is one the check never
    // runs on.
    if check_reason(&reason) {
        return recheck_paused(policy, ctx, recorder).await;
    }
    planner_turn(policy, ctx, recorder, &reason, None).await
}

/// Whether the pause reason comes from a check the recipe can run again:
/// a doubt of the check, or a step that changed nothing. The other
/// reasons (risky, typing at the cursor, no target) are steps the check
/// never runs on, so the planner takes the turn again directly.
fn check_reason(reason: &str) -> bool {
    reason.starts_with("blocker")
        || reason == "target_not_visible"
        || reason.starts_with("low_location_confidence")
        || reason == "action_changed_nothing"
}

/// The check asks about the paused step again after the planner did
/// something in between. There is no second second look: when the check
/// still doubts, the planner takes the next turn directly.
async fn recheck_paused(
    policy: &mut ReplayPolicy,
    ctx: StepContext<'_>,
    recorder: &dyn Recorder,
) -> Result<Step, ModelError> {
    let Some((current, next)) = current_and_next(policy) else {
        return end_recipe(policy, ctx, recorder, "recipe_step_missing").await;
    };
    let (response, gate) = match check::response(
        policy.decider.as_ref(),
        &ctx,
        recorder,
        &current,
        next.as_ref(),
    )
    .await
    {
        Ok(value) => value,
        Err(_) => return decider_error(policy, ctx, recorder).await,
    };
    if let Some(state) = policy.state.as_mut() {
        state.decider_errors = 0;
    }
    match gate {
        Gate::Go { point } => {
            let step = match current.step(point) {
                Ok(step) => step,
                Err(_) => {
                    return end_recipe(policy, ctx, recorder, "invalid_recipe_step").await;
                }
            };
            // The paused step ran from the recipe: the pause is over.
            if let Some(state) = policy.state.as_mut() {
                state.pause = None;
                state.second_look = false;
            }
            advance(policy, 1);
            mark_recipe_step(policy, &ctx);
            Ok(step)
        }
        Gate::Alternative { .. } => end_recipe(policy, ctx, recorder, "unexpected_answer").await,
        Gate::Stop { reason } => {
            let located = check::located(&response);
            planner_turn(policy, ctx, recorder, &reason, located).await
        }
    }
}

/// The planner takes another turn inside the pause: the pause escalation
/// is recorded again with the current reason. After the fourth planner
/// turn in a row the recipe ends for good: it has lost the place.
async fn planner_turn(
    policy: &mut ReplayPolicy,
    ctx: StepContext<'_>,
    recorder: &dyn Recorder,
    reason: &str,
    located: Option<NormBox>,
) -> Result<Step, ModelError> {
    let spent = policy.state.as_mut().is_some_and(|state| {
        let Some(pause_item) = state.pause.as_mut() else {
            return false;
        };
        if pause_item.planner_turns >= MAX_PLANNER_TURNS {
            return true;
        }
        pause_item.planner_turns += 1;
        pause_item.reason = reason.to_owned();
        if located.is_some() {
            pause_item.located = located;
        }
        false
    });
    if spent {
        return end_recipe(policy, ctx, recorder, "lost_the_place").await;
    }
    recorder.record(&TraceEvent::Escalation {
        tick: ctx.tick,
        reason: format!("pause: {reason}"),
    });
    inner_step(policy, ctx, recorder).await
}

/// One second look: the check doubts the step, so the recipe waits about
/// 500 ms and the engine takes a fresh picture; the same step is checked
/// again on the next turn. At most one second look per recipe step; the
/// escalation keeps the reason the doubt came from.
pub(super) async fn second_look(
    policy: &mut ReplayPolicy,
    ctx: StepContext<'_>,
    recorder: &dyn Recorder,
    reason: &str,
    current: &RecipeStep,
) -> Result<Step, ModelError> {
    recorder.record(&TraceEvent::Escalation {
        tick: ctx.tick,
        reason: format!("second_look ({reason})"),
    });
    if let Some(state) = policy.state.as_mut() {
        state.second_look = true;
    }
    mark_recipe_step(policy, &ctx);
    Ok(Step::Act {
        action: Action::Wait {
            ms: SECOND_LOOK_WAIT_MS,
        },
        target: current.target.clone(),
        note: None,
        risk: false,
        why_risky: String::new(),
    })
}

/// A decider failure or an unreadable answer: the first one in a row gets
/// the same second look as a doubt; the second one in a row ends the
/// recipe for good.
pub(super) async fn decider_error(
    policy: &mut ReplayPolicy,
    ctx: StepContext<'_>,
    recorder: &dyn Recorder,
) -> Result<Step, ModelError> {
    let Some(current) = policy
        .state
        .as_ref()
        .and_then(|state| state.recipe.steps.get(state.next).cloned())
    else {
        return inner_step(policy, ctx, recorder).await;
    };
    if let Some(state) = policy.state.as_mut() {
        state.decider_errors = state.decider_errors.saturating_add(1);
    }
    if policy
        .state
        .as_ref()
        .is_some_and(|state| state.decider_errors >= 2)
    {
        return end_recipe(policy, ctx, recorder, "decider_error").await;
    }
    second_look(policy, ctx, recorder, "decider_error", &current).await
}

/// The recipe pauses: the escalation carries the reason, the inner policy
/// takes this turn with the handover of today, and the state stays, so the
/// recipe can go on when the planner's step is understood.
pub(super) async fn pause(
    policy: &mut ReplayPolicy,
    ctx: StepContext<'_>,
    recorder: &dyn Recorder,
    reason: &str,
    located: Option<NormBox>,
) -> Result<Step, ModelError> {
    recorder.record(&TraceEvent::Escalation {
        tick: ctx.tick,
        reason: format!("pause: {reason}"),
    });
    let Some(state) = policy.state.as_mut() else {
        hand_over(policy);
        return inner_step(policy, ctx, recorder).await;
    };
    let step = state.next;
    state.pause = Some(Pause {
        step,
        reason: reason.to_owned(),
        located,
        planner_turns: 1,
        planner_step_unrun: false,
    });
    hand_over(policy);
    inner_step(policy, ctx, recorder).await
}

pub(super) fn current_and_next(policy: &ReplayPolicy) -> Option<(RecipeStep, Option<RecipeStep>)> {
    let state = policy.state.as_ref()?;
    let current = state.recipe.steps.get(state.next)?.clone();
    let next = state.recipe.steps.get(state.next + 1).cloned();
    Some((current, next))
}
