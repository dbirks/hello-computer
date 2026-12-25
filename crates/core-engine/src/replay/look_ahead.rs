//! Look-ahead skips: when the current recipe step fails its check, one more
//! batched question set asks about the next few steps, and the first one
//! that is clearly on screen runs instead. This is `[engine]
//! replay_look_ahead`.

use std::sync::Arc;

use agent_types::{
    Answer, DecisionRequest, DecisionResponse, ModelError, NormPoint, Recorder, TraceEvent,
};

use crate::{
    policy::{Step, StepContext, last_action_changed},
    split::{SplitConfig, decide},
};

use super::{check, executor, policy::ReplayPolicy, recipe::RecipeStep};

/// Recorded runs: a target this visible, with nothing covering it, is safe
/// to act on even when the located point is less sure than the normal limit.
const CLEAR_SIGHT_VISIBLE: f64 = 0.95;

/// Recorded runs: the least sure located point that still acts on a target
/// that is plainly on screen and uncovered.
const CLEAR_SIGHT_CONFIDENCE: f64 = 0.30;

/// Recorded runs: a look-ahead candidate must be at least this visible to
/// run out of turn.
const LOOK_AHEAD_VISIBLE: f64 = 0.95;

/// How many steps after the current one a look-ahead considers at most.
const LOOK_AHEAD_STEPS: usize = 3;

/// Whether a clearly visible, uncovered target may act on a weak location
/// answer. The caller has already refused a covered target.
pub(crate) fn clear_sight(
    config: &SplitConfig,
    visible: f64,
    blocker: f64,
    confidence: f64,
) -> bool {
    visible >= CLEAR_SIGHT_VISIBLE
        && blocker < config.blocker_threshold
        && confidence >= CLEAR_SIGHT_CONFIDENCE
}

/// Tries one look-ahead skip for the current step, which the caller knows
/// to be safe but not to have passed its check. Records a `decider_tick`
/// for the second question set and an `escalation` named `looked_ahead`
/// when a step is skipped. `None` when nothing may be skipped to, so the
/// caller hands over to the planner with its own reason.
pub(crate) async fn skip(
    policy: &mut ReplayPolicy,
    ctx: &StepContext<'_>,
    recorder: &dyn Recorder,
    first: &DecisionResponse,
) -> Result<Option<Step>, ModelError> {
    let decider = Arc::clone(&policy.decider);
    let steps: Vec<RecipeStep> = match policy.state.as_ref() {
        Some(state) => state
            .recipe
            .steps
            .iter()
            .skip(state.next)
            .take(1 + LOOK_AHEAD_STEPS)
            .cloned()
            .collect(),
        None => return Ok(None),
    };
    // A second skip may not stack on the first one until an action has
    // changed the screen in between.
    if policy
        .state
        .as_ref()
        .is_some_and(|state| state.prev_skipped)
        && !ctx.last.is_some_and(last_action_changed)
    {
        return Ok(None);
    }
    let Some(current) = steps.first() else {
        return Ok(None);
    };
    let following = &steps[1..];
    // Every skip runs past the current step, so it has to be a plain one.
    if !is_plain(current) {
        return Ok(None);
    }
    let config = SplitConfig::default();
    // Only a target that is not on the screen may be passed over. One that is
    // covered, or visible but hard to pin down, is still needed: the planner
    // has to deal with it.
    let gone = |value: Option<f64>, limit: f64| value.is_some_and(|value| value < limit);
    if !gone(
        option_probability(first, "visible")?,
        config.expect_threshold,
    ) || !gone(
        option_probability(first, "blocker")?,
        config.blocker_threshold,
    ) {
        return Ok(None);
    }
    let Some(first_step) = following.first() else {
        return Ok(None);
    };
    if first_step.risky || first_step.deterministic_risky() {
        return Ok(None);
    }
    // A step the small model has nothing to check is never skipped to; the
    // first check never asked about it either.
    if !check::checkable(first_step) {
        return Ok(None);
    }
    // The first check already asked about this step; its `next_` answers
    // decide it, so it is never asked about a second time.
    if let Some(point) = strict_point(first, "next_", first_step, &config)? {
        return take(policy, recorder, ctx, first_step, point, 1);
    }
    // Only the steps beyond it need the second question set, and only
    // while every step before a candidate is plain. A step the small model
    // has nothing to check ends the window: it is never asked about and
    // never skipped over, and neither are the steps behind it.
    if following.len() < 2 || !is_plain(first_step) {
        return Ok(None);
    }
    let rest: Vec<&RecipeStep> = following[1..]
        .iter()
        .take_while(|step| check::checkable(step))
        .collect();
    let response = decider.decide(request(ctx, current, &rest)).await?;
    recorder.record(&TraceEvent::DeciderTick {
        tick: ctx.tick,
        answers: response.answers.clone(),
        latency_ms: crate::direct::duration_millis(response.latency),
        usage: response.usage,
    });
    for (index, step) in rest.iter().enumerate() {
        let offset = index + 2;
        if step.risky || step.deterministic_risky() {
            return Ok(None);
        }
        if let Some(point) = strict_point(&response, &format!("s{offset}_"), step, &config)? {
            return take(policy, recorder, ctx, step, point, offset);
        }
        // A step that is not plain cannot be skipped over, and none of
        // the steps behind it can run either.
        if !is_plain(step) {
            return Ok(None);
        }
    }
    Ok(None)
}

/// Records the skip, moves the state past the skipped steps and builds the
/// step to run. `skipped` counts the current step and every step before
/// the candidate, all of which stay unrun.
fn take(
    policy: &mut ReplayPolicy,
    recorder: &dyn Recorder,
    ctx: &StepContext<'_>,
    step: &RecipeStep,
    point: NormPoint,
    skipped: usize,
) -> Result<Option<Step>, ModelError> {
    let Ok(step) = step.step(Some(point)) else {
        return Ok(None);
    };
    recorder.record(&TraceEvent::Escalation {
        tick: ctx.tick,
        reason: format!("looked_ahead ({skipped})"),
    });
    executor::advance(policy, skipped + 1);
    if let Some(state) = policy.state.as_mut() {
        state.prev_skipped = true;
    }
    Ok(Some(step))
}

/// The second question set: visible, blocker and location for each step
/// beyond the one the first check already answered as `next_`.
fn request(ctx: &StepContext<'_>, current: &RecipeStep, rest: &[&RecipeStep]) -> DecisionRequest {
    let window = ctx
        .window
        .map(|window| window.title.as_str())
        .unwrap_or("unknown");
    let ahead = rest
        .iter()
        .enumerate()
        .map(|(index, step)| format!("s{}: {}", index + 2, check::describe(step)))
        .collect::<Vec<_>>()
        .join("\n");
    let state = format!(
        "Goal: {}\nWindow: {}\nCurrent step: {}\nLooking ahead:\n{ahead}",
        ctx.goal,
        window,
        check::describe(current)
    );
    let mut questions = Vec::new();
    for (index, step) in rest.iter().enumerate() {
        let prefix = format!("s{}_", index + 2);
        questions.push(decide::visibility_question(
            &format!("{prefix}visible"),
            &step.target,
        ));
        questions.push(decide::blocker_question(
            &format!("{prefix}blocker"),
            &step.target,
        ));
        if step.action.uses_point() {
            questions.push(decide::location_question(
                &format!("{prefix}where"),
                &step.target,
            ));
        }
    }
    DecisionRequest {
        image: Arc::clone(&ctx.frame.image),
        state,
        questions,
    }
}

/// A step a look-ahead may skip over: a plain pointer action. Anything
/// that types, fills or presses a key must run on its turn.
fn is_plain(step: &RecipeStep) -> bool {
    matches!(
        step.action.kind.as_str(),
        "click"
            | "double_click"
            | "hover"
            | "scroll_down"
            | "scroll_up"
            | "scroll_left"
            | "scroll_right"
    )
}

/// The located point of a candidate, or `None` when it fails a strict
/// limit: not visible enough, covered, or located less surely than the
/// normal limit. A step that needs no point passes without one and carries
/// the placeholder point `check::skip_or_stop` uses for key presses.
fn strict_point(
    response: &DecisionResponse,
    prefix: &str,
    step: &RecipeStep,
    config: &SplitConfig,
) -> Result<Option<NormPoint>, ModelError> {
    let visible = option_probability(response, &format!("{prefix}visible"))?;
    if !visible.is_some_and(|value| value >= LOOK_AHEAD_VISIBLE) {
        return Ok(None);
    }
    let blocker = option_probability(response, &format!("{prefix}blocker"))?;
    if !blocker.is_some_and(|value| value < config.blocker_threshold) {
        return Ok(None);
    }
    if !step.action.uses_point() {
        return Ok(Some(NormPoint::new(0.5, 0.5)));
    }
    let Some((point, confidence)) = option_location(response, &format!("{prefix}where"))? else {
        return Ok(None);
    };
    if confidence < config.locate_threshold {
        return Ok(None);
    }
    Ok(Some(point))
}

/// A yes/no probability, or `None` when the decider did not answer the
/// question at all.
fn option_probability(response: &DecisionResponse, name: &str) -> Result<Option<f64>, ModelError> {
    match response.answers.get(name) {
        Some(Answer::YesNo { probability }) => Ok(Some(decide::unit(*probability, name)?)),
        Some(_) => Err(ModelError::BadResponse(format!(
            "question {name} did not return yes/no"
        ))),
        None => Ok(None),
    }
}

/// A located point and its confidence, or `None` when the question was not
/// answered.
fn option_location(
    response: &DecisionResponse,
    name: &str,
) -> Result<Option<(NormPoint, f64)>, ModelError> {
    match response.answers.get(name) {
        Some(Answer::Locate {
            point, confidence, ..
        }) => {
            if !point.x.is_finite() || !point.y.is_finite() {
                return Err(ModelError::BadResponse("location is not finite".into()));
            }
            Ok(Some((*point, decide::unit(*confidence, name)?)))
        }
        Some(_) => Err(ModelError::BadResponse(format!(
            "question {name} did not return a location"
        ))),
        None => Ok(None),
    }
}
