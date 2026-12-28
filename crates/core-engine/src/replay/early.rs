//! The fitting call that runs on its own, and the neutral steps that run
//! while it is in flight.

use std::sync::Arc;

use agent_types::{
    ChatModel, ChatRequest, ChatResponse, ChatRole, ChatTurn, Effort, ModelError, Recorder,
    TraceEvent,
};
use tokio::task::JoinHandle;

use crate::{
    direct,
    policy::{Step, StepContext},
    split::decide::Gate,
};

use super::{
    check, executor, fast_fit,
    policy::ReplayPolicy,
    recipe::{Recipe, RecipeStep},
};

/// At most this many leading recipe steps may run while the fitting call is
/// in flight, and only while they are neutral.
pub(crate) const MAX_EARLY_STEPS: usize = 2;

/// What the spawned fitting call hands back: the trace prompt and the
/// planner's answer. The answer is parsed only when it is used.
pub(crate) struct FitOutcome {
    pub prompt: String,
    pub response: ChatResponse,
}

/// Starts the fast fit. The same goal needs no call at all; otherwise the
/// fitting call is spawned and runs while neutral steps may run.
pub(crate) fn start(
    policy: &mut ReplayPolicy,
    recipe: &Recipe,
    ctx: &StepContext<'_>,
    recorder: &dyn Recorder,
) {
    if fast_fit::same_goal(&recipe.goal, ctx.goal) {
        recorder.record(&TraceEvent::Escalation {
            tick: ctx.tick,
            reason: "fit_skipped".into(),
        });
        return;
    }
    let task = spawn(
        Arc::clone(&policy.planner),
        recipe.clone(),
        ctx.goal.to_owned(),
        ctx.effort,
    );
    policy.fit_task = Some(task);
}

/// The fitting call as a spawned task that owns its data, so the policy can
/// do neutral steps while it runs. Aborting the handle stops the call.
pub(crate) fn spawn(
    planner: Arc<dyn ChatModel>,
    recipe: Recipe,
    goal: String,
    effort: Effort,
) -> JoinHandle<Result<FitOutcome, ModelError>> {
    tokio::spawn(async move {
        let (prompt, request) = build_request(&recipe, &goal, effort)?;
        let response = planner.complete(request).await?;
        Ok(FitOutcome { prompt, response })
    })
}

/// The trace prompt and the request for the fitting call. The trace prompt
/// keeps today's shape so the two fit paths are comparable in a trace.
fn build_request(
    recipe: &Recipe,
    new_goal: &str,
    effort: Effort,
) -> Result<(String, ChatRequest), ModelError> {
    let numbered = recipe
        .steps
        .iter()
        .enumerate()
        .map(|(index, step)| {
            // The pictures are for the search in code, not for the planner.
            serde_json::to_string(&step.clone().with_picture(None))
                .map(|json| format!("{}. {json}", index + 1))
                .map_err(|error| ModelError::BadResponse(error.to_string()))
        })
        .collect::<Result<Vec<_>, _>>()?
        .join("\n");
    let user = format!(
        "Old goal: {}\nNew goal: {}\nNumbered old steps:\n{}",
        recipe.goal, new_goal, numbered
    );
    let prompt = format!("{}\n\n{user}", fast_fit::FAST_FIT_PROMPT);
    let request = ChatRequest {
        turns: vec![
            ChatTurn::text(ChatRole::System, fast_fit::FAST_FIT_PROMPT),
            ChatTurn::text(ChatRole::User, user),
        ],
        schema: Some(("recipe_fit".into(), fast_fit::fast_fit_schema())),
        effort,
        // The answer is a short list of changes, not the whole recipe.
        max_tokens: 1000,
    };
    Ok((prompt, request))
}

/// What `settle` decided while the fitting call was in flight.
pub(crate) enum Waiting {
    /// A neutral leading step ran; return it to the engine.
    Step(Step),
    /// The answer arrived and was applied; go on with the normal flow.
    Continue,
    /// The answer broke the recipe, said it does not fit, or touched work
    /// already done; drop the recipe and go on with the direct policy for
    /// this reason.
    Drop(&'static str),
}

/// Runs while the fitting call is in flight: up to `MAX_EARLY_STEPS`
/// neutral leading steps may run first; anything else waits for the answer
/// and applies it.
pub(crate) async fn settle(
    policy: &mut ReplayPolicy,
    ctx: &StepContext<'_>,
    recorder: &dyn Recorder,
) -> Waiting {
    if let Some(step) = try_early_step(policy, ctx, recorder).await {
        return Waiting::Step(step);
    }
    // A check failed or the leading steps are used up: wait for the answer
    // instead of asking the planner.
    let Some(task) = policy.fit_task.as_mut() else {
        return Waiting::Continue;
    };
    // The engine drops this wait on a pause or a takeover and asks again
    // later. The call must still be there then: without its answer the steps
    // of the old goal would run.
    let answer = task.await;
    policy.fit_task = None;
    let executed = policy.state.as_ref().map_or(0, |state| state.next);
    let Ok(Ok(fit)) = answer else {
        return Waiting::Drop("fit_error");
    };
    recorder.record(&TraceEvent::PlannerRequest {
        tick: ctx.tick,
        effort: direct::effort_name(ctx.effort).into(),
        prompt: fit.prompt,
    });
    recorder.record(&TraceEvent::PlannerResponse {
        tick: ctx.tick,
        text: fit.response.text.clone(),
        latency_ms: direct::duration_millis(fit.response.latency),
        usage: fit.response.usage,
        action_ready_ms: None,
        waited_ms: None,
    });
    let Some(value) = fit
        .response
        .json
        .clone()
        .or_else(|| direct::response_json(&fit.response.text).ok())
    else {
        return Waiting::Drop("fit_error");
    };
    let old = match policy.state.as_ref() {
        Some(state) => state.recipe.clone(),
        None => return Waiting::Continue,
    };
    match fast_fit::apply_changes(&old, ctx.goal, &value) {
        Ok(None) => Waiting::Drop("fit_unusable"),
        Err(_) => Waiting::Drop("fit_error"),
        Ok(Some(fitted)) => {
            // The answer parsed in apply_changes, so conflicts cannot fail;
            // a failure drops the recipe as a conflict.
            if fast_fit::conflicts(&value, executed).unwrap_or(true) {
                return Waiting::Drop("fit_conflict");
            }
            if let Some(state) = policy.state.as_mut() {
                state.recipe = fitted;
            }
            if executed > 0 {
                recorder.record(&TraceEvent::Escalation {
                    tick: ctx.tick,
                    reason: "fit_early_steps".into(),
                });
            }
            Waiting::Continue
        }
    }
}

/// Runs one neutral leading step with all of the usual Valen checks while
/// the fitting call is in flight. `None` when any check fails: the caller
/// then waits for the answer instead of asking the planner.
async fn try_early_step(
    policy: &mut ReplayPolicy,
    ctx: &StepContext<'_>,
    recorder: &dyn Recorder,
) -> Option<Step> {
    let state = policy.state.as_ref()?;
    if state.next >= MAX_EARLY_STEPS || state.next >= state.recipe.steps.len() {
        return None;
    }
    let current = state.recipe.steps[state.next].clone();
    let next = state.recipe.steps.get(state.next + 1).cloned();
    let old_goal = state.recipe.goal.clone();
    if !check::checkable(&current) {
        // The small model has nothing it could check about this step, so
        // it never runs early: the turn waits for the fitting answer like
        // any other blocked step.
        return None;
    }
    if current.risky || current.deterministic_risky() || !is_neutral(&current, &old_goal) {
        return None;
    }
    let response = match policy
        .decider
        .decide(check::request(ctx, &current, next.as_ref()))
        .await
    {
        Ok(response) => response,
        Err(_) => return None,
    };
    recorder.record(&TraceEvent::DeciderTick {
        tick: ctx.tick,
        answers: response.answers.clone(),
        latency_ms: direct::duration_millis(response.latency),
        usage: response.usage,
    });
    let Ok(gate) = check::interpret(&response, &current, &Default::default()) else {
        return None;
    };
    let Gate::Go { point } = gate else {
        return None;
    };
    let Ok(step) = current.step(point) else {
        return None;
    };
    executor::advance(policy, 1);
    Some(step)
}

/// A neutral step may run while the fitting call is in flight: not risky, a
/// plain click, and neither its target nor its text shares a word of four or
/// more letters with the old goal. A step that echoes the goal may depend on
/// the fit, so it waits for the answer.
pub(crate) fn is_neutral(step: &RecipeStep, old_goal: &str) -> bool {
    if step.risky || step.deterministic_risky() || step.action.kind != "click" {
        return false;
    }
    let goal_words = words(old_goal);
    let echoes = |text: &str| words(text).iter().any(|word| goal_words.contains(word));
    !echoes(&step.target) && !echoes(&step.action.text)
}

/// Lower-case words of four or more letters.
fn words(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split(|character: char| !character.is_alphanumeric())
        .filter(|word| word.chars().count() >= 4)
        .map(str::to_owned)
        .collect()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::super::{picture::StepPicture, recipe::RecipeAction};
    use super::*;

    #[test]
    fn the_planner_never_gets_the_pictures() {
        let picture = StepPicture {
            width: 1,
            height: 1,
            click_x: 0,
            click_y: 0,
            rows: vec!["a7".into()],
            screen_width: 1280,
            screen_height: 800,
        };
        let step = RecipeStep::new(RecipeAction::new("click"), "Cedar colour", false)
            .with_picture(Some(picture));
        let recipe = Recipe {
            goal: "old".into(),
            steps: vec![step],
        };
        let (prompt, _) = build_request(&recipe, "new", Effort::Low).unwrap();
        assert!(prompt.contains("Cedar colour"));
        assert!(
            !prompt.contains("picture") && !prompt.contains("a7"),
            "{prompt}"
        );
    }
}
