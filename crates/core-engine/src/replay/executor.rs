//! The replay state machine: fit, check, act, and end for good at the
//! first doubt. The recipe is a head start: the first time the planner has
//! to take a turn, the recipe ends and every later turn goes to the inner
//! policy.

use std::sync::Arc;

use agent_types::{ModelError, Recorder, TraceEvent};

use crate::{
    engine::goal_now,
    policy::{Step, StepContext, last_action_changed},
    split::decide::Gate,
};

use super::{
    check, early,
    policy::{ReplayPolicy, ReplayState},
};

pub(crate) async fn next_step(
    policy: &mut ReplayPolicy,
    ctx: StepContext<'_>,
    recorder: &dyn Recorder,
) -> Result<Step, ModelError> {
    // A fill or typing that was interrupted stopped part way: the step is
    // not finished and the recipe is not trusted with the turn after it.
    // The recipe ends here and the planner takes the turns that follow.
    if policy.state.is_some() && !policy.last_step_from_inner && interrupted_last(&ctx) {
        return end_recipe(policy, ctx, recorder, "interrupted_fill").await;
    }
    // A new decision means the turn went on. The engine only calls
    // action_not_run when a step did not run, so an advance that survived
    // to here was carried out and the way back is forgotten.
    if let Some(state) = policy.state.as_mut() {
        state.last_advance_from = None;
    }
    policy.last_step_from_inner = false;
    if policy.state.is_none() {
        return inner_step(policy, ctx, recorder).await;
    }
    if correction(policy, &ctx) {
        return end_recipe(policy, ctx, recorder, "user_correction").await;
    }
    if policy
        .state
        .as_ref()
        .is_some_and(|state| !state.fit_attempted)
    {
        let recipe = policy.state.as_ref().map(|state| state.recipe.clone());
        let Some(recipe) = recipe else {
            return inner_step(policy, ctx, recorder).await;
        };
        if let Some(state) = policy.state.as_mut() {
            state.fit_attempted = true;
        }
        // The fitting call runs on its own; neutral leading steps may run
        // while it is in flight.
        early::start(policy, &recipe, &ctx, recorder);
    }
    // While the fast fitting call runs, up to two neutral leading steps may
    // already run; anything else waits for the answer before going on.
    if policy.fit_task.is_some() {
        match early::settle(policy, &ctx, recorder).await {
            early::Waiting::Step(step) => {
                mark_recipe_step(policy, &ctx);
                return Ok(step);
            }
            early::Waiting::Continue => {}
            early::Waiting::Drop(reason) => {
                return end_recipe(policy, ctx, recorder, reason).await;
            }
        }
    }
    if policy
        .state
        .as_ref()
        .is_some_and(|state| state.next >= state.recipe.steps.len())
    {
        // The recipe never supplies Done. The live planner makes the final
        // decision after every saved step has run or been skipped.
        return end_recipe(policy, ctx, recorder, "recipe_exhausted").await;
    }
    if unchanged_last(policy.state.as_ref(), &ctx) {
        return end_recipe(policy, ctx, recorder, "action_changed_nothing").await;
    }

    let current_and_next = policy.state.as_ref().and_then(|state| {
        let current = state.recipe.steps.get(state.next)?.clone();
        let next = state.recipe.steps.get(state.next + 1).cloned();
        Some((current, next))
    });
    let Some((current, next)) = current_and_next else {
        return end_recipe(policy, ctx, recorder, "recipe_step_missing").await;
    };
    if current.risky || current.deterministic_risky() {
        return end_recipe(policy, ctx, recorder, "risky_step").await;
    }
    // The small model has nothing it could check about typing at the
    // cursor, and a step without a target has none at all: both end the
    // recipe. Typing at the cursor keeps its own reason.
    if current.action.kind == "type_at_cursor" {
        return end_recipe(policy, ctx, recorder, "typing_at_cursor").await;
    }
    if current.target.trim().is_empty() {
        return end_recipe(policy, ctx, recorder, "step_without_target").await;
    }

    let response = match policy
        .decider
        .decide(check::request(&ctx, &current, next.as_ref()))
        .await
    {
        Ok(response) => response,
        Err(error) => {
            tracing::warn!("the recipe check failed: {error}");
            return end_recipe(policy, ctx, recorder, "decider_error").await;
        }
    };
    recorder.record(&TraceEvent::DeciderTick {
        tick: ctx.tick,
        answers: response.answers.clone(),
        latency_ms: crate::direct::duration_millis(response.latency),
        usage: response.usage,
    });
    let gate = match check::interpret(&response, &current, &Default::default()) {
        Ok(gate) => gate,
        Err(error) => {
            tracing::warn!("the recipe answer could not be read: {error}");
            return end_recipe(policy, ctx, recorder, "decider_error").await;
        }
    };
    match gate {
        Gate::Go { point } => {
            let step = match current.step(point) {
                Ok(step) => step,
                Err(_) => {
                    return end_recipe(policy, ctx, recorder, "invalid_recipe_step").await;
                }
            };
            advance(policy, 1);
            mark_recipe_step(policy, &ctx);
            Ok(step)
        }
        Gate::Alternative { .. } => end_recipe(policy, ctx, recorder, "unexpected_answer").await,
        Gate::Stop { reason } => end_recipe(policy, ctx, recorder, &reason).await,
    }
}

fn correction(policy: &mut ReplayPolicy, ctx: &StepContext<'_>) -> bool {
    let updates = goal_now::user_updates(ctx.ledger);
    if updates == policy.updates {
        return false;
    }
    policy.updates = updates;
    true
}

fn unchanged_last(state: Option<&ReplayState>, ctx: &StepContext<'_>) -> bool {
    let Some(state) = state else {
        return false;
    };
    if state.next == 0 {
        return false;
    }
    // The step of the turn before is the one at `next - 1`: it ran and the
    // index moved past it. A step the saved run changed nothing on, and the
    // engine did not call a small change, is expected to change nothing
    // again: the recipe goes on with the next step instead of ending.
    let ran_last = &state.recipe.steps[state.next - 1];
    !ran_last.quiet && ctx.last.is_some_and(|last| !last_action_changed(last))
}

pub(crate) fn advance(policy: &mut ReplayPolicy, amount: usize) {
    if let Some(state) = policy.state.as_mut() {
        // Remember where we stood: if the engine reports the step did not
        // run, action_not_run goes back here instead of losing the step.
        state.last_advance_from = Some(state.next);
        state.next = state.next.saturating_add(amount);
    }
}

/// Remembers the picture this turn's recipe step was decided on, so the
/// inner policy can see the screen the handover happens on.
fn mark_recipe_step(policy: &mut ReplayPolicy, ctx: &StepContext<'_>) {
    policy.last_step_from_recipe = true;
    policy.handover_before = Some(Arc::clone(&ctx.frame.image));
}

/// The recipe is finished and the inner policy takes the turn: when the
/// turn directly before was a recipe step, it also gets the screen that
/// step was decided on, for its next request. This happens at every end of
/// the recipe, whatever the reason was.
pub(crate) fn hand_over(policy: &mut ReplayPolicy) {
    if policy.last_step_from_recipe
        && let Some(before) = policy.handover_before.take()
    {
        policy
            .planner_policy
            .handover(crate::policy::Handover { before });
    }
}

/// The recipe ends for good: the escalation reason goes to the trace, the
/// handover happens when the turn directly before was a recipe step, and
/// the inner policy takes this turn and every turn that follows.
async fn end_recipe(
    policy: &mut ReplayPolicy,
    ctx: StepContext<'_>,
    recorder: &dyn Recorder,
    reason: &str,
) -> Result<Step, ModelError> {
    recorder.record(&TraceEvent::Escalation {
        tick: ctx.tick,
        reason: reason.into(),
    });
    policy.abort_fit();
    hand_over(policy);
    policy.state = None;
    inner_step(policy, ctx, recorder).await
}

/// Asks the inner policy for the turn's step and remembers that the step
/// came from there, so an `action_not_run` report of the engine reaches the
/// inner policy when it proposed the step that did not run.
async fn inner_step(
    policy: &mut ReplayPolicy,
    ctx: StepContext<'_>,
    recorder: &dyn Recorder,
) -> Result<Step, ModelError> {
    // After an inner step there is no recipe step left to hand over.
    policy.last_step_from_recipe = false;
    policy.handover_before = None;
    let step = policy.planner_policy.next_step(ctx, recorder).await?;
    policy.last_step_from_inner = true;
    Ok(step)
}

/// Whether the most recent ledger line says a fill or typing stopped part
/// way. `record_turn` writes one of these lines for an interrupted action
/// and returns right after, so the line is the last word on the action
/// before this turn. The wording is the exact one the recipient check and
/// the ledger already use.
fn interrupted_last(ctx: &StepContext) -> bool {
    ctx.ledger.lines().last().is_some_and(|line| {
        line.starts_with("Fill interrupted") || line.starts_with("Typing interrupted")
    })
}
