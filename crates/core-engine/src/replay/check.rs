//! One batched visibility check for the current recipe step.

use std::sync::Arc;

use agent_types::{
    Answer, Decider, DecisionRequest, DecisionResponse, ModelError, NormBox, NormPoint, Question,
    Recorder, TraceEvent,
};

use crate::{
    policy::StepContext,
    split::{SplitConfig, decide, decide::Gate},
};

use super::recipe::RecipeStep;

/// Whether the small model has anything it could check about this step: a
/// target to find on the screen. A step without a target, and typing at the
/// cursor, has none; the executor sends those turns to the inner policy and
/// the check never asks about them, not even as the next step.
pub(crate) fn checkable(step: &RecipeStep) -> bool {
    !step.target.trim().is_empty() && step.action.kind != "type_at_cursor"
}

/// Recorded runs: a target at least this visible, with nothing covering it,
/// is safe to act on however weak the located point is. Below it the
/// normal confidence limit stays.
const PLACE_LIMIT_VISIBLE: f64 = 0.80;

/// How a step reads in a prompt: `click on "Send button"`, or just its kind
/// when it has no target, so a targetless step reads `key`, never
/// `key on ""`.
pub(crate) fn describe(step: &RecipeStep) -> String {
    if step.target.trim().is_empty() {
        step.action.kind.clone()
    } else {
        format!("{} on \"{}\"", step.action.kind, step.target)
    }
}

pub(crate) fn request(
    ctx: &StepContext<'_>,
    current: &RecipeStep,
    next: Option<&RecipeStep>,
) -> DecisionRequest {
    let window = ctx
        .window
        .map(|window| window.title.as_str())
        .unwrap_or("unknown");
    // A step the small model has nothing to check reads as no next step.
    let next = next.filter(|step| checkable(step));
    let next_state = next.map_or_else(|| "none".into(), describe);
    let state = format!(
        "Goal: {}\nWindow: {}\nCurrent step: {}\nNext step: {next_state}",
        ctx.goal,
        window,
        describe(current)
    );
    let mut questions = Vec::new();
    add_questions(&mut questions, "", current);
    DecisionRequest {
        image: Arc::clone(&ctx.frame.image),
        state,
        questions,
    }
}

fn add_questions(questions: &mut Vec<Question>, prefix: &str, step: &RecipeStep) {
    let name = |part: &str| format!("{prefix}{part}");
    questions.push(decide::visibility_question(&name("visible"), &step.target));
    questions.push(decide::blocker_question(&name("blocker"), &step.target));
    if step.action.uses_point() {
        questions.push(decide::location_question(&name("where"), &step.target));
    }
}

/// The place limit: a plainly visible, uncovered target may act on any
/// located answer. A failed check stops so the recipe can take a second
/// look instead of passing over the recipe step.
pub(crate) fn interpret(
    response: &DecisionResponse,
    current: &RecipeStep,
    config: &SplitConfig,
) -> Result<decide::Gate, ModelError> {
    let visible = decide::probability(response, "visible")?;
    let blocker = decide::probability(response, "blocker")?;
    if blocker >= config.blocker_threshold {
        return Ok(decide::Gate::Stop {
            reason: format!("blocker ({blocker:.2})"),
        });
    }
    if visible < config.expect_threshold {
        return Ok(decide::Gate::Stop {
            reason: "target_not_visible".into(),
        });
    }
    if !current.action.uses_point() {
        return Ok(decide::Gate::Go { point: None });
    }
    let (point, confidence) = location(response, "where")?;
    if confidence < config.locate_threshold && visible < PLACE_LIMIT_VISIBLE {
        return Ok(decide::Gate::Stop {
            reason: format!("low_location_confidence ({confidence:.2})"),
        });
    }
    Ok(decide::Gate::Go { point: Some(point) })
}

/// Ask once, record the answers, and read the gate in one place. Both the
/// normal recipe turn and the paused recheck use this helper.
pub(crate) async fn response(
    decider: &dyn Decider,
    ctx: &StepContext<'_>,
    recorder: &dyn Recorder,
    current: &RecipeStep,
    next: Option<&RecipeStep>,
) -> Result<(DecisionResponse, Gate), ModelError> {
    let response = match decider.decide(request(ctx, current, next)).await {
        Ok(response) => response,
        Err(error) => {
            tracing::warn!("the recipe check failed: {error}");
            return Err(error);
        }
    };
    recorder.record(&TraceEvent::DeciderTick {
        tick: ctx.tick,
        answers: response.answers.clone(),
        latency_ms: crate::direct::duration_millis(response.latency),
        usage: response.usage,
    });
    let gate = match interpret(&response, current, &Default::default()) {
        Ok(gate) => gate,
        Err(error) => {
            tracing::warn!("the recipe answer could not be read: {error}");
            return Err(error);
        }
    };
    Ok((response, gate))
}

/// The box of the located answer of a response, when the response carries
/// one: the pause keeps it, so the planner's own step can be matched
/// against the place the small model located. Without a box the located
/// point stands for one.
pub(crate) fn located(response: &DecisionResponse) -> Option<NormBox> {
    // A box from a target the small model cannot see is not a place to
    // match the planner's action against.
    if decide::probability(response, "visible").ok()? < 0.5 {
        return None;
    }
    let Answer::Locate { point, bbox, .. } = decide::answer(response, "where").ok()? else {
        return None;
    };
    if !point.x.is_finite() || !point.y.is_finite() {
        return None;
    }
    Some(bbox.unwrap_or_else(|| NormBox::new(point.x, point.y, point.x, point.y)))
}

fn location(response: &DecisionResponse, name: &str) -> Result<(NormPoint, f64), ModelError> {
    let Answer::Locate {
        point, confidence, ..
    } = decide::answer(response, name)?
    else {
        return Err(ModelError::BadResponse(format!(
            "question {name} did not return a location"
        )));
    };
    if !point.x.is_finite() || !point.y.is_finite() {
        return Err(ModelError::BadResponse("location is not finite".into()));
    }
    Ok((*point, decide::unit(*confidence, name)?))
}
