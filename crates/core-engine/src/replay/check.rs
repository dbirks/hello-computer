//! One batched visibility check for the current recipe step.

use std::sync::Arc;

use agent_types::{Answer, DecisionRequest, DecisionResponse, ModelError, NormPoint, Question};

use crate::{
    policy::StepContext,
    split::{SplitConfig, decide},
};

use super::recipe::RecipeStep;

/// Whether the small model has anything it could check about this step: a
/// target to find on the screen. A step without a target, and typing at the
/// cursor, has none; the executor sends those turns to the inner policy and
/// the check never asks about them, not even as the next step.
pub(crate) fn checkable(step: &RecipeStep) -> bool {
    !step.target.trim().is_empty() && step.action.kind != "type_at_cursor"
}

/// Recorded runs: a target this visible, with nothing covering it, is safe
/// to act on even when the located point is less sure than the normal limit.
const CLEAR_SIGHT_VISIBLE: f64 = 0.95;

/// Recorded runs: the least sure located point that still acts on a target
/// that is plainly on screen and uncovered.
const CLEAR_SIGHT_CONFIDENCE: f64 = 0.30;

/// Whether a clearly visible, uncovered target may act on a weak location
/// answer. The caller has already refused a covered target.
fn clear_sight(config: &SplitConfig, visible: f64, blocker: f64, confidence: f64) -> bool {
    visible >= CLEAR_SIGHT_VISIBLE
        && blocker < config.blocker_threshold
        && confidence >= CLEAR_SIGHT_CONFIDENCE
}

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

/// A plainly visible, uncovered target may act on a weaker location answer
/// (the clear-sight rule below). A failed check stops so the planner can look
/// again instead of passing over the recipe step.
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
    if confidence < config.locate_threshold {
        if clear_sight(config, visible, blocker, confidence) {
            return Ok(decide::Gate::Go { point: Some(point) });
        }
        return Ok(decide::Gate::Stop {
            reason: format!("low_location_confidence ({confidence:.2})"),
        });
    }
    Ok(decide::Gate::Go {
        point: current.action.uses_point().then_some(point),
    })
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
