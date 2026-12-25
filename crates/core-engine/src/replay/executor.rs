//! The replay state machine: fit, check, act, and fall back to DirectPolicy.

use std::sync::Arc;

use agent_types::{ModelError, Recorder, TraceEvent};

use crate::{
    engine::goal_now,
    policy::{Step, StepContext, last_action_changed},
    split::decide::Gate,
};

use super::{
    check, early, fit, look_ahead, planner_match,
    policy::{PendingPlannerStep, ReplayPolicy, ReplayState},
};

pub(crate) async fn next_step(
    policy: &mut ReplayPolicy,
    ctx: StepContext<'_>,
    recorder: &dyn Recorder,
) -> Result<Step, ModelError> {
    // A fill or typing that was interrupted stopped part way: the step is
    // not finished and the recipe must not treat it as done. When the
    // recipe's own step was the one interrupted, go back to where the
    // recipe stood before it and let the planner take the turn, the way it
    // does after every other planner turn.
    if policy.state.is_some() && !policy.last_step_from_inner && interrupted_last(&ctx) {
        if let Some(state) = policy.state.as_mut()
            && let Some(previous) = state.last_advance_from.take()
        {
            state.next = previous;
        }
        return fallback(policy, ctx, recorder, "interrupted_fill").await;
    }
    // A new decision means the turn went on. The engine only calls
    // action_not_run when a step did not run, so an advance that survived
    // to here was carried out and the way back is forgotten. The step of
    // the turn before was a recipe step unless an inner call set the flag;
    // a fresh decision starts the question again.
    if let Some(state) = policy.state.as_mut() {
        state.last_advance_from = None;
    }
    policy.last_step_from_inner = false;
    if policy.state.is_none() {
        return inner_step(policy, ctx, recorder).await;
    }
    if correction(policy, &ctx) {
        policy.abort_fit();
        return direct_after_drop(policy, ctx, recorder, "user_correction").await;
    }
    resolve_pending(policy, &ctx);
    if policy.state.is_none() {
        return inner_step(policy, ctx, recorder).await;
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
        if policy.fast_fit {
            // The fast start runs the fitting call on its own; neutral
            // leading steps may run while it is in flight.
            early::start(policy, &recipe, &ctx, recorder);
        } else if recipe.goal != ctx.goal {
            match fit::fit(&policy.planner, &recipe, &ctx, recorder).await {
                Ok(Some(fitted)) => {
                    if let Some(state) = policy.state.as_mut() {
                        state.recipe = fitted;
                    }
                }
                Ok(None) => {
                    return direct_after_drop(policy, ctx, recorder, "fit_unusable").await;
                }
                Err(_) => {
                    return direct_after_drop(policy, ctx, recorder, "fit_error").await;
                }
            }
        }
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
                return direct_after_drop(policy, ctx, recorder, reason).await;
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
        hand_over(policy);
        return direct_after_drop(policy, ctx, recorder, "recipe_exhausted").await;
    }
    if unchanged_last(policy.state.as_ref(), &ctx) {
        return fallback(policy, ctx, recorder, "action_changed_nothing").await;
    }

    let current_and_next = policy.state.as_ref().and_then(|state| {
        let current = state.recipe.steps.get(state.next)?.clone();
        let next = state.recipe.steps.get(state.next + 1).cloned();
        Some((current, next))
    });
    let Some((current, next)) = current_and_next else {
        return direct_after_drop(policy, ctx, recorder, "recipe_step_missing").await;
    };
    if current.risky || current.deterministic_risky() {
        return fallback(policy, ctx, recorder, "risky_step").await;
    }
    // The small model has nothing it could check about typing at the
    // cursor, and a step without a target has none at all: both go to the
    // inner policy. Typing at the cursor keeps its own reason.
    if current.action.kind == "type_at_cursor" {
        return fallback(policy, ctx, recorder, "typing_at_cursor").await;
    }
    if current.target.trim().is_empty() {
        return fallback(policy, ctx, recorder, "step_without_target").await;
    }

    let response = match policy
        .decider
        .decide(check::request(&ctx, &current, next.as_ref()))
        .await
    {
        Ok(response) => response,
        Err(error) => {
            tracing::warn!("the recipe check failed: {error}");
            return fallback(policy, ctx, recorder, "decider_error").await;
        }
    };
    recorder.record(&TraceEvent::DeciderTick {
        tick: ctx.tick,
        answers: response.answers.clone(),
        latency_ms: crate::direct::duration_millis(response.latency),
        usage: response.usage,
    });
    let gate = match check::interpret(
        &response,
        &current,
        next.as_ref(),
        &Default::default(),
        policy.look_ahead,
    ) {
        Ok(gate) => gate,
        Err(error) => {
            tracing::warn!("the recipe answer could not be read: {error}");
            return fallback(policy, ctx, recorder, "decider_error").await;
        }
    };
    match gate {
        Gate::Go { point } => {
            let step = match current.step(point) {
                Ok(step) => step,
                Err(_) => return fallback(policy, ctx, recorder, "invalid_recipe_step").await,
            };
            advance(policy, 1);
            mark_prev_skipped(policy, false);
            mark_recipe_step(policy, &ctx);
            Ok(step)
        }
        Gate::Alternative { point, .. } => {
            let Some(next) = next else {
                return fallback(policy, ctx, recorder, "next_step_missing").await;
            };
            if next.risky || next.deterministic_risky() {
                return fallback(policy, ctx, recorder, "risky_step").await;
            }
            let step = match next.step(Some(point)) {
                Ok(step) => step,
                Err(_) => return fallback(policy, ctx, recorder, "invalid_recipe_step").await,
            };
            // The current step was already unnecessary; the following one
            // ran instead, so both are finished.
            advance(policy, 2);
            mark_prev_skipped(policy, true);
            mark_recipe_step(policy, &ctx);
            Ok(step)
        }
        Gate::Stop { reason } => {
            if policy.look_ahead {
                match look_ahead::skip(policy, &ctx, recorder, &response).await {
                    Ok(Some(step)) => {
                        mark_recipe_step(policy, &ctx);
                        return Ok(step);
                    }
                    Ok(None) => {}
                    Err(error) => {
                        tracing::warn!("the look-ahead failed: {error}");
                        return fallback(policy, ctx, recorder, "decider_error").await;
                    }
                }
            }
            fallback(policy, ctx, recorder, &reason).await
        }
    }
}

/// Records whether this turn skipped recipe steps without running them, so
/// a look-ahead never stacks on one before the screen has changed.
fn mark_prev_skipped(policy: &mut ReplayPolicy, skipped: bool) {
    if let Some(state) = policy.state.as_mut() {
        state.prev_skipped = skipped;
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
    let had_policy_action = state.next > 0 || state.planner_streak > 0;
    had_policy_action && ctx.last.is_some_and(|last| !last_action_changed(last))
}

pub(crate) fn advance(policy: &mut ReplayPolicy, amount: usize) {
    if let Some(state) = policy.state.as_mut() {
        // Remember where we stood: if the engine reports the step did not
        // run, action_not_run goes back here instead of losing the step.
        state.last_advance_from = Some(state.next);
        state.next = state.next.saturating_add(amount);
        state.planner_streak = 0;
        state.pending = None;
    }
}

/// Remembers the picture this turn's recipe step was decided on, so the
/// inner policy can see the screen the handover happens on. Only the
/// option-on policy keeps it; a plain run stores nothing.
fn mark_recipe_step(policy: &mut ReplayPolicy, ctx: &StepContext<'_>) {
    if !policy.handover {
        return;
    }
    policy.last_step_from_recipe = true;
    policy.handover_before = Some(Arc::clone(&ctx.frame.image));
}

/// The recipe is finished: when its last step was the turn directly before
/// and the option is on, the inner policy also gets the screen that step was
/// decided on, for its next request. Only the end of the recipe hands over;
/// in the middle of one the extra picture made the runs longer (DECISIONS.md,
/// section 75).
fn hand_over(policy: &mut ReplayPolicy) {
    if policy.handover
        && policy.last_step_from_recipe
        && let Some(before) = policy.handover_before.take()
    {
        policy
            .planner_policy
            .handover(crate::policy::Handover { before });
    }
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

async fn direct_after_drop(
    policy: &mut ReplayPolicy,
    ctx: StepContext<'_>,
    recorder: &dyn Recorder,
    reason: &str,
) -> Result<Step, ModelError> {
    recorder.record(&TraceEvent::Escalation {
        tick: ctx.tick,
        reason: reason.into(),
    });
    policy.state = None;
    inner_step(policy, ctx, recorder).await
}

fn resolve_pending(policy: &mut ReplayPolicy, ctx: &StepContext<'_>) {
    let pending = policy
        .state
        .as_ref()
        .and_then(|state| state.pending.clone());
    let Some(pending) = pending else {
        return;
    };
    let recipe_step = policy
        .state
        .as_ref()
        .and_then(|state| state.recipe.steps.get(pending.index).cloned());
    let confirmed = recipe_step.is_some_and(|step| {
        ctx.tick > pending.tick
            && !refusal_since(&pending, ctx)
            && ctx.last.is_some_and(|last| {
                planner_match::confirmed_last(last, &pending.action, &pending.target, &step)
            })
    });
    let drop_recipe = if let Some(state) = policy.state.as_mut() {
        state.pending = None;
        if confirmed {
            state.next = state.next.max(pending.index.saturating_add(1));
            state.planner_streak = 0;
            false
        } else {
            state.planner_streak = state.planner_streak.saturating_add(1);
            state.planner_streak >= 3
        }
    } else {
        false
    };
    if drop_recipe {
        policy.state = None;
    }
}

fn refusal_since(pending: &PendingPlannerStep, ctx: &StepContext<'_>) -> bool {
    ctx.ledger
        .lines()
        .iter()
        .skip(pending.ledger_len)
        .any(|line| {
            line.starts_with("The user refused:")
                || line.starts_with("Skipped ")
                || line.starts_with("Typing interrupted")
                || line.starts_with("Fill interrupted")
        })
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

fn unmatched(policy: &mut ReplayPolicy) {
    let drop_recipe = if let Some(state) = policy.state.as_mut() {
        state.pending = None;
        state.planner_streak = state.planner_streak.saturating_add(1);
        state.planner_streak >= 3
    } else {
        false
    };
    if drop_recipe {
        policy.state = None;
    }
}

async fn fallback(
    policy: &mut ReplayPolicy,
    ctx: StepContext<'_>,
    recorder: &dyn Recorder,
    reason: &str,
) -> Result<Step, ModelError> {
    mark_prev_skipped(policy, false);
    recorder.record(&TraceEvent::Escalation {
        tick: ctx.tick,
        reason: reason.into(),
    });
    let ledger_len = ctx.ledger.lines().len();
    let tick = ctx.tick;
    let result = inner_step(policy, ctx, recorder).await;
    match result {
        Ok(step) => {
            let matched = match &step {
                Step::Act { action, target, .. } => {
                    let index = policy.state.as_ref().and_then(|state| {
                        planner_match::find_match(action, target, &state.recipe.steps, state.next)
                    });
                    if let Some(index) = index {
                        if let Some(state) = policy.state.as_mut() {
                            state.pending = Some(PendingPlannerStep {
                                index,
                                tick,
                                action: action.clone(),
                                target: target.clone(),
                                ledger_len,
                            });
                        }
                        true
                    } else {
                        false
                    }
                }
                Step::Done { .. } | Step::AskUser { .. } => false,
            };
            if !matched {
                unmatched(policy);
            }
            Ok(step)
        }
        Err(error) => {
            unmatched(policy);
            Err(error)
        }
    }
}
