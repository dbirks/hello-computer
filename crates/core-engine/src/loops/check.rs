//! Batched decision-model questions for one loop step.

use agent_types::{Answer, DecisionRequest, DecisionResponse, NormPoint, Question, QuestionKind};

use crate::{
    policy::StepContext,
    split::questions::{
        answer, blocker_question, location_question, probability, unit, visibility_question,
    },
};

use super::{
    LoopsConfig,
    state::{Field, ScrollLoop},
};

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Stop {
    pub reason: String,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum FillDecision {
    AlreadyCorrect,
    Fill(NormPoint),
    Scroll,
    Stop(Stop),
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ScrollDecision {
    Click(NormPoint),
    Scroll,
    Stop(Stop),
}

pub(crate) fn fill_request(ctx: &StepContext<'_>, field: &Field) -> DecisionRequest {
    DecisionRequest {
        image: std::sync::Arc::clone(&ctx.frame.image),
        state: format!(
            "Goal: {}\nLoop: fill one form field\nField: {}\nKnown text: {}",
            ctx.goal, field.field, field.text
        ),
        questions: vec![
            visibility_question("visible", &field.field),
            blocker_question("blocker", &field.field),
            Question {
                name: "already".into(),
                instructions: format!(
                    "Does \"{}\" already show the text \"{}\"?",
                    field.field, field.text
                ),
                kind: QuestionKind::YesNo {
                    when_true: Some("It already shows exactly that text.".into()),
                    when_false: Some("It does not already show that text.".into()),
                },
            },
            location_question("where", &field.field),
        ],
    }
}

pub(crate) fn scroll_request(ctx: &StepContext<'_>, scroll: &ScrollLoop) -> DecisionRequest {
    DecisionRequest {
        image: std::sync::Arc::clone(&ctx.frame.image),
        state: format!(
            "Goal: {}\nLoop: scroll {} to find \"{}\"",
            ctx.goal,
            match scroll.direction {
                super::state::Direction::Down => "down",
                super::state::Direction::Up => "up",
            },
            scroll.target
        ),
        questions: vec![
            visibility_question("visible", &scroll.target),
            blocker_question("blocker", &scroll.target),
            location_question("where", &scroll.target),
        ],
    }
}

pub(crate) fn interpret_fill(response: &DecisionResponse, config: &LoopsConfig) -> FillDecision {
    match fill_inner(response, config) {
        Ok(decision) => decision,
        Err(stop) => FillDecision::Stop(stop),
    }
}

fn fill_inner(response: &DecisionResponse, config: &LoopsConfig) -> Result<FillDecision, Stop> {
    let visible = visibility_probability(response)?;
    let covered = blocker_probability(response)?;
    if covered >= config.blocker_threshold {
        return Err(stop("covered", "a popup or control covers the field"));
    }
    match visibility(visible, config.expect_threshold) {
        Visibility::Unsure => Err(stop(
            "unsure",
            "the decision model was unsure about visibility",
        )),
        Visibility::NotVisible => Ok(FillDecision::Scroll),
        Visibility::Visible => {
            let already = probability_or_stop(response, "already")?;
            if already >= config.expect_threshold {
                return Ok(FillDecision::AlreadyCorrect);
            }
            if already >= 1.0 - config.expect_threshold {
                return Err(stop(
                    "unsure",
                    "the decision model was unsure about the field text",
                ));
            }
            Ok(FillDecision::Fill(locate(
                response,
                "where",
                config.locate_threshold,
            )?))
        }
    }
}

pub(crate) fn interpret_scroll(
    response: &DecisionResponse,
    config: &LoopsConfig,
) -> ScrollDecision {
    match scroll_inner(response, config) {
        Ok(decision) => decision,
        Err(stop) => ScrollDecision::Stop(stop),
    }
}

fn scroll_inner(response: &DecisionResponse, config: &LoopsConfig) -> Result<ScrollDecision, Stop> {
    let visible = visibility_probability(response)?;
    let covered = blocker_probability(response)?;
    if covered >= config.blocker_threshold {
        return Err(stop("covered", "a popup or control covers the target"));
    }
    match visibility(visible, config.expect_threshold) {
        Visibility::Unsure => Err(stop(
            "unsure",
            "the decision model was unsure about visibility",
        )),
        Visibility::NotVisible => Ok(ScrollDecision::Scroll),
        Visibility::Visible => Ok(ScrollDecision::Click(locate(
            response,
            "where",
            config.locate_threshold,
        )?)),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Visibility {
    Visible,
    NotVisible,
    Unsure,
}

fn visibility(value: f64, threshold: f64) -> Visibility {
    if value >= threshold {
        Visibility::Visible
    } else if value < 1.0 - threshold {
        Visibility::NotVisible
    } else {
        Visibility::Unsure
    }
}

fn visibility_probability(response: &DecisionResponse) -> Result<f64, Stop> {
    let name = if response.answers.contains_key("visible") {
        "visible"
    } else {
        "expect"
    };
    probability_or_stop(response, name)
}

fn blocker_probability(response: &DecisionResponse) -> Result<f64, Stop> {
    let name = if response.answers.contains_key("blocker") {
        "blocker"
    } else {
        // Accept the prose wording as a fallback for compatible deciders;
        // split and replay use the canonical blocker name.
        "covered"
    };
    probability_or_stop(response, name)
}

fn probability_or_stop(response: &DecisionResponse, name: &str) -> Result<f64, Stop> {
    probability(response, name).map_err(|_| {
        stop(
            "decider_error",
            format!("decision answer {name} was invalid"),
        )
    })
}

fn locate(response: &DecisionResponse, name: &str, threshold: f64) -> Result<NormPoint, Stop> {
    let Answer::Locate {
        point, confidence, ..
    } = answer(response, name).map_err(|_| {
        stop(
            "decider_error",
            format!("decision answer {name} was invalid"),
        )
    })?
    else {
        return Err(stop(
            "decider_error",
            format!("decision answer {name} was not a location"),
        ));
    };
    let confidence = unit(*confidence, name).map_err(|_| {
        stop(
            "decider_error",
            format!("decision confidence {name} was invalid"),
        )
    })?;
    if !point.x.is_finite()
        || !point.y.is_finite()
        || !(0.0..=1.0).contains(&point.x)
        || !(0.0..=1.0).contains(&point.y)
    {
        return Err(stop(
            "decider_error",
            format!("decision location {name} was invalid"),
        ));
    }
    if confidence < threshold {
        return Err(stop(
            "unsure",
            "the decision model could not locate the target",
        ));
    }
    Ok(*point)
}

fn stop(reason: &str, detail: impl Into<String>) -> Stop {
    Stop {
        reason: reason.into(),
        detail: detail.into(),
    }
}
