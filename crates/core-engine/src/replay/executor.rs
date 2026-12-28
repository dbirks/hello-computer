//! The replay state machine: fit, check, act, and the pause when the
//! recipe doubts. The recipe is a head start: a doubt gives the planner one
//! turn, and the recipe goes on at the paused step, or right after the
//! saved step the planner really did.

use std::{collections::BTreeMap, future::Future, pin::Pin, sync::Arc};

use agent_types::{Action, ModelError, Recorder, TraceEvent};

use crate::{
    engine::goal_now,
    policy::{Step, StepContext, last_action_changed},
    split::decide::Gate,
};

use super::{
    check, early,
    policy::{ReplayPolicy, ReplayState},
    recipe::Recipe,
};

#[path = "go.rs"]
mod go;
#[path = "resume.rs"]
mod resume;

use go::{found_by_picture, go};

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
    // An active pause is resolved before anything else: the recipe looks
    // at what the planner did and decides whether it goes on.
    if policy
        .state
        .as_ref()
        .is_some_and(|state| state.pause.is_some())
    {
        return resume::resume_pause(policy, ctx, recorder).await;
    }
    run_recipe_step(policy, ctx, recorder).await
}

/// The normal recipe turn: fit, the unchanged check, the step checks, and
/// the decider. A doubt here becomes a second look or a pause, never an
/// end on its own.
pub(super) async fn run_recipe_step(
    policy: &mut ReplayPolicy,
    ctx: StepContext<'_>,
    recorder: &dyn Recorder,
) -> Result<Step, ModelError> {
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
        return resume::pause(policy, ctx, recorder, "action_changed_nothing", None).await;
    }

    let Some((current, next)) = resume::current_and_next(policy) else {
        return end_recipe(policy, ctx, recorder, "recipe_step_missing").await;
    };
    // The steps the small model may not do itself: the planner does them
    // and the recipe pauses until its step is understood.
    if current.risky || current.deterministic_risky() {
        return resume::pause(policy, ctx, recorder, "risky_step", None).await;
    }
    if current.action.kind == "type_at_cursor" {
        return resume::pause(policy, ctx, recorder, "typing_at_cursor", None).await;
    }
    if current.target.trim().is_empty() {
        return resume::pause(policy, ctx, recorder, "step_without_target", None).await;
    }

    if let Some(point) = found_by_picture(&current, &ctx, recorder) {
        return go(policy, ctx, recorder, &current, Some(point)).await;
    }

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
        Err(_) => return resume::decider_error(policy, ctx, recorder).await,
    };
    if let Some(state) = policy.state.as_mut() {
        state.decider_errors = 0;
    }
    match gate {
        Gate::Go { point } => go(policy, ctx, recorder, &current, point).await,
        Gate::Alternative { .. } => end_recipe(policy, ctx, recorder, "unexpected_answer").await,
        Gate::Stop { reason } => {
            // The box of the located answer travels with the doubt, so a
            // later pause can match the planner's step against it.
            let located = check::located(&response);
            if policy.state.as_ref().is_some_and(|state| state.second_look) {
                // The second look also says stop: the planner takes this
                // turn and the recipe waits for it.
                return resume::pause(policy, ctx, recorder, &reason, located).await;
            }
            resume::second_look(policy, ctx, recorder, &reason, &current).await
        }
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
    // A wait changes nothing by design: it is the second look's own step,
    // and it must not read as "the last action changed nothing".
    if ctx
        .last
        .is_some_and(|last| matches!(last.action, Action::Wait { .. }))
    {
        return false;
    }
    // The step of the turn before is the one at `next - 1`: it ran and the
    // index moved past it. A step the saved run changed nothing on, and the
    // engine did not call a small change, is expected to change nothing
    // again: the recipe pauses instead of ending.
    let ran_last = &state.recipe.steps[state.next - 1];
    !ran_last.quiet && ctx.last.is_some_and(|last| !last_action_changed(last))
}

pub(crate) fn advance(policy: &mut ReplayPolicy, amount: usize) {
    if let Some(state) = policy.state.as_mut() {
        // Remember where we stood: if the engine reports the step did not
        // run, action_not_run goes back here instead of losing the step.
        state.last_advance_from = Some(state.next);
        state.next = state.next.saturating_add(amount);
        state.second_look = false;
    }
}

/// Remembers the picture this turn's recipe step was decided on, so the
/// inner policy can see the screen the handover happens on.
pub(super) fn mark_recipe_step(policy: &mut ReplayPolicy, ctx: &StepContext<'_>) {
    policy.last_step_from_recipe = true;
    policy.handover_before = Some(Arc::clone(&ctx.frame.image));
}

/// The recipe is finished and the inner policy takes the turn: when the
/// turn directly before was a recipe step, it also gets the screen that
/// step was decided on, for its next request. This happens at every end of
/// the recipe, whatever the reason was, and at a pause (`over` false).
pub(crate) fn hand_over(policy: &mut ReplayPolicy, over: bool) {
    if policy.last_step_from_recipe
        && let Some(before) = policy.handover_before.take()
    {
        policy
            .planner_policy
            .handover(crate::policy::Handover { before, over });
    }
}

/// The recipe ends for good: the escalation reason goes to the trace, the
/// handover happens when the turn directly before was a recipe step, and
/// the inner policy takes this turn and every turn that follows.
pub(super) async fn end_recipe(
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
    hand_over(policy, true);
    policy.state = None;
    inner_step(policy, ctx, recorder).await
}

/// Asks the inner policy for the turn's step and remembers that the step
/// came from there, so an `action_not_run` report of the engine reaches the
/// inner policy when it proposed the step that did not run.
pub(super) async fn inner_step(
    policy: &mut ReplayPolicy,
    ctx: StepContext<'_>,
    recorder: &dyn Recorder,
) -> Result<Step, ModelError> {
    // After an inner step there is no recipe step left to hand over.
    policy.last_step_from_recipe = false;
    policy.handover_before = None;
    // The context is only references and small values; the clone lets the
    // tool branch below carry the same context into the recipe machinery.
    let step = policy
        .planner_policy
        .next_step(ctx.clone(), recorder)
        .await?;
    // A tool call is not a step the engine can carry out: the steps of
    // the tool are filled and become the recipe of this policy, and the
    // first of them runs in this same turn.
    if let Step::UseTool { name, values } = step {
        return tool_call(policy, ctx, recorder, &name, &values).await;
    }
    policy.last_step_from_inner = true;
    Ok(step)
}

/// The planner called a saved stretch by name. The steps are filled and
/// become the recipe of this policy, with the fit already attempted so
/// nothing rewrites them, and the first of them runs in this same turn,
/// exactly as a recipe step: picture, the small model, or a pause when
/// the check doubts. A policy built without a recipe gets one this way.
pub(super) fn tool_call<'a>(
    policy: &'a mut ReplayPolicy,
    ctx: StepContext<'a>,
    recorder: &'a dyn Recorder,
    name: &'a str,
    values: &'a BTreeMap<String, String>,
) -> Pin<Box<dyn Future<Output = Result<Step, ModelError>> + Send + 'a>> {
    // The boxed future ends the recursion the compiler cannot see: a tool
    // call runs a recipe step, a recipe step can pause or end and ask the
    // inner policy, and that can answer another tool call.
    Box::pin(async move {
        let Some(library) = policy.tools.as_ref() else {
            return tool_refused(ctx, recorder, "the policy has no tool library".to_owned()).await;
        };
        let Some(tool) = library.tool(name) else {
            return tool_refused(ctx, recorder, format!("unknown tool {name}")).await;
        };
        let steps = match tool.fill(values) {
            Ok(steps) => steps,
            Err(reason) => return tool_refused(ctx, recorder, reason).await,
        };
        recorder.record(&TraceEvent::Escalation {
            tick: ctx.tick,
            reason: format!("tool: {name}"),
        });
        // The planner has read everything the user said so far. Only a new
        // message ends the stretch.
        policy.updates = goal_now::user_updates(ctx.ledger);
        policy.state = Some(ReplayState {
            recipe: Recipe {
                goal: ctx.goal.to_owned(),
                steps,
            },
            next: 0,
            last_advance_from: None,
            // The steps come from the planner's own call; a fit call would
            // only rewrite what the planner already chose.
            fit_attempted: true,
            second_look: false,
            decider_errors: 0,
            pause: None,
        });
        run_recipe_step(policy, ctx, recorder).await
    })
}

/// The tool call does not fit: the reason goes to the trace, and the turn
/// is a short wait whose target carries the reason. The engine's ledger
/// line for the wait lets the planner read why the call did not run, and
/// the next turn gives the planner the turn again.
async fn tool_refused(
    ctx: StepContext<'_>,
    recorder: &dyn Recorder,
    reason: String,
) -> Result<Step, ModelError> {
    recorder.record(&TraceEvent::Escalation {
        tick: ctx.tick,
        reason: format!("tool_refused: {reason}"),
    });
    Ok(Step::Act {
        action: Action::Wait { ms: 100 },
        target: reason,
        note: None,
        risk: false,
        why_risky: String::new(),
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
