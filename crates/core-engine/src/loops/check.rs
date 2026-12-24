//! Batched decision-model questions for one loop step.

use agent_types::{DecisionRequest, DecisionResponse, NormPoint, Question, QuestionKind};

use crate::{
    policy::StepContext,
    split::questions::{blocker_question, location_question, visibility_question},
};

use super::{
    LoopsConfig,
    check_util::{
        Visibility, blocker_probability, locate, probability_or_stop, stop, visibility,
        visibility_probability,
    },
    state::{Field, ScrollLoop},
};

pub(crate) use super::check_util::Stop;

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

pub(crate) fn fill_request(
    ctx: &StepContext<'_>,
    field: &Field,
    previous: Option<&Field>,
) -> DecisionRequest {
    let name = field.decision_name();
    let mut questions = vec![
        visibility_question("visible", &name),
        blocker_question("blocker", &name),
        Question {
            name: "already".into(),
            instructions: format!("Does \"{name}\" already show the text \"{}\"?", field.text),
            kind: QuestionKind::YesNo {
                when_true: Some("It already shows exactly that text.".into()),
                when_false: Some("It does not already show that text.".into()),
            },
        },
    ];
    if let Some(previous) = previous {
        questions.push(Question {
            name: "previous".into(),
            instructions: format!(
                "Does \"{}\" now show the text \"{}\"?",
                previous.decision_name(),
                previous.text
            ),
            kind: QuestionKind::YesNo {
                when_true: Some("The previous field still shows its text.".into()),
                when_false: Some("The previous field does not show its text.".into()),
            },
        });
    }
    questions.push(location_question("where", &name));
    DecisionRequest {
        image: std::sync::Arc::clone(&ctx.frame.image),
        state: format!(
            "Goal: {}\nLoop: fill one form field\nField: {}\nKnown text: {}",
            ctx.goal, name, field.text
        ),
        questions,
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

pub(crate) fn interpret_fill(
    response: &DecisionResponse,
    config: &LoopsConfig,
    field: &Field,
    previous: Option<&Field>,
) -> FillDecision {
    match fill_inner(response, config, field, previous) {
        Ok(decision) => decision,
        Err(stop) => FillDecision::Stop(stop),
    }
}

fn fill_inner(
    response: &DecisionResponse,
    config: &LoopsConfig,
    field: &Field,
    previous: Option<&Field>,
) -> Result<FillDecision, Stop> {
    let visible = visibility_probability(response)?;
    let covered = blocker_probability(response)?;
    if covered >= config.blocker_threshold {
        return Err(stop("covered", "a popup or control covers the field"));
    }
    if let Some(previous) = previous {
        let shows_text = probability_or_stop(response, "previous")?;
        if shows_text < config.previous_text_threshold {
            return Err(stop(
                "previous_text",
                format!(
                    "previous field {} does not show its text",
                    previous.decision_name()
                ),
            ));
        }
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
            let locate_threshold = if visible >= config.fill_strong_visible_threshold {
                config.fill_soft_locate_threshold
            } else {
                config.locate_threshold
            };
            Ok(FillDecision::Fill(locate(
                response,
                "where",
                locate_threshold,
                &field.decision_name(),
            )?))
        }
    }
}

pub(crate) fn interpret_scroll(
    response: &DecisionResponse,
    config: &LoopsConfig,
    target: &str,
) -> ScrollDecision {
    match scroll_inner(response, config, target) {
        Ok(decision) => decision,
        Err(stop) => ScrollDecision::Stop(stop),
    }
}

fn scroll_inner(
    response: &DecisionResponse,
    config: &LoopsConfig,
    target: &str,
) -> Result<ScrollDecision, Stop> {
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
            target,
        )?)),
    }
}
