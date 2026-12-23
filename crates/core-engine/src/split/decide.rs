//! One batched, closed-question check for one follow-up.
//!
//! The decider never chooses what to do next; it only confirms that the
//! screen still matches the plan and points at the target.

use std::sync::Arc;

use agent_types::{
    Answer, DecisionRequest, DecisionResponse, ModelError, NormPoint, Question, QuestionKind,
};

use crate::policy::StepContext;

use super::{SplitConfig, plan::FollowUp};

pub(crate) enum Gate {
    /// Every threshold passed; act, at `point` when the action uses one.
    Go { point: Option<NormPoint> },
    /// Doubt: drop the follow-ups and let the planner look again.
    Stop { reason: &'static str },
}

pub(crate) fn request(ctx: &StepContext<'_>, follow_up: &FollowUp) -> DecisionRequest {
    let window = ctx
        .window
        .map(|window| window.title.as_str())
        .unwrap_or("unknown");
    let target_part = if follow_up.target.is_empty() {
        String::new()
    } else {
        format!(" on \"{}\"", follow_up.target)
    };
    let mut state = format!(
        "Goal: {}\nWindow: {}\nFollow-up: {}{target_part}\nExpected before: {}",
        ctx.goal,
        window,
        crate::policy::action_label(&follow_up.action),
        follow_up.expect
    );
    // The loop note reaches the decider too. It belongs to this per-step
    // request only, never to a cached prefix.
    if let Some(note) = ctx.loop_note {
        state.push('\n');
        state.push_str(note);
    }
    let mut questions = vec![Question {
        name: "expect".into(),
        instructions: format!(
            "Before the next step, is this visible on the screen: {}?",
            follow_up.expect
        ),
        kind: QuestionKind::YesNo {
            when_true: Some("It is clearly visible.".into()),
            when_false: Some("It is missing or not yet visible.".into()),
        },
    }];
    // A wait may carry no target, and there is nothing to cover then.
    if !follow_up.target.is_empty() {
        questions.push(Question {
            name: "blocker".into(),
            instructions: format!(
                "Is a popup, dialog or other control covering \"{}\"?",
                follow_up.target
            ),
            kind: QuestionKind::YesNo {
                when_true: Some("Something is covering or blocking it.".into()),
                when_false: Some("The target is visible and unobstructed.".into()),
            },
        });
    }
    if follow_up.uses_point() {
        questions.push(Question {
            name: "where".into(),
            instructions: format!("Find \"{}\" on the screen.", follow_up.target),
            kind: QuestionKind::Locate,
        });
    }
    if follow_up.asks_destructive() {
        questions.push(Question {
            name: "destructive".into(),
            instructions: format!(
                "Does \"{}\" look destructive or hard to undo, such as sending, deleting, paying or submitting?",
                follow_up.target
            ),
            kind: QuestionKind::YesNo {
                when_true: Some("It looks destructive.".into()),
                when_false: Some("It does not look destructive.".into()),
            },
        });
    }
    DecisionRequest {
        image: Arc::clone(&ctx.frame.image),
        state,
        questions,
    }
}

pub(crate) fn interpret(
    response: &DecisionResponse,
    follow_up: &FollowUp,
    config: &SplitConfig,
) -> Result<Gate, ModelError> {
    let expect = probability(response, "expect")?;
    if expect < config.expect_threshold {
        return Ok(Gate::Stop {
            reason: "expectation_not_met",
        });
    }
    // The blocker question is only asked when there is a target to cover.
    if !follow_up.target.is_empty() {
        let blocker = probability(response, "blocker")?;
        if blocker >= config.blocker_threshold {
            return Ok(Gate::Stop { reason: "blocker" });
        }
    }
    if follow_up.asks_destructive() {
        let destructive = probability(response, "destructive")?;
        if destructive >= config.risk_threshold {
            return Ok(Gate::Stop {
                reason: "destructive_control",
            });
        }
    }
    if follow_up.uses_point() {
        let Answer::Locate {
            point, confidence, ..
        } = answer(response, "where")?
        else {
            return Err(ModelError::BadResponse(
                "question where did not return a location".into(),
            ));
        };
        if !point.x.is_finite() || !point.y.is_finite() {
            return Err(ModelError::BadResponse("location is not finite".into()));
        }
        let confidence = unit(*confidence, "where")?;
        if confidence < config.locate_threshold {
            return Ok(Gate::Stop {
                reason: "low_location_confidence",
            });
        }
        return Ok(Gate::Go {
            point: Some(*point),
        });
    }
    Ok(Gate::Go { point: None })
}

fn probability(response: &DecisionResponse, name: &str) -> Result<f64, ModelError> {
    let Answer::YesNo { probability } = answer(response, name)? else {
        return Err(ModelError::BadResponse(format!(
            "question {name} did not return yes/no"
        )));
    };
    unit(*probability, name)
}

fn answer<'a>(response: &'a DecisionResponse, name: &str) -> Result<&'a Answer, ModelError> {
    response
        .answers
        .get(name)
        .ok_or_else(|| ModelError::BadResponse(format!("missing decider answer: {name}")))
}

fn unit(value: f64, name: &str) -> Result<f64, ModelError> {
    if value.is_finite() && (0.0..=1.0).contains(&value) {
        Ok(value)
    } else {
        Err(ModelError::BadResponse(format!(
            "question {name} returned a value outside 0..=1"
        )))
    }
}
