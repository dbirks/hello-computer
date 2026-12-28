//! Closed-question constructors shared by split and replay checks.

use agent_types::{Answer, DecisionResponse, ModelError, Question, QuestionKind};

pub(crate) fn visibility_question(name: &str, target: &str) -> Question {
    Question {
        name: name.into(),
        instructions: format!("Is \"{target}\" visible on the screen?"),
        kind: QuestionKind::YesNo {
            when_true: Some("It is clearly visible.".into()),
            when_false: Some("It is missing or not yet visible.".into()),
        },
    }
}

pub(crate) fn blocker_question(name: &str, target: &str) -> Question {
    Question {
        name: name.into(),
        instructions: format!("Is a popup, dialog or other control covering \"{target}\"?"),
        kind: QuestionKind::YesNo {
            when_true: Some("Something is covering or blocking it.".into()),
            when_false: Some("The target is visible and unobstructed.".into()),
        },
    }
}

pub(crate) fn location_question(name: &str, target: &str) -> Question {
    Question {
        name: name.into(),
        instructions: format!("Find \"{target}\" on the screen."),
        kind: QuestionKind::Locate,
    }
}

pub(crate) fn probability(response: &DecisionResponse, name: &str) -> Result<f64, ModelError> {
    let Answer::YesNo { probability } = answer(response, name)? else {
        return Err(ModelError::BadResponse(format!(
            "question {name} did not return yes/no"
        )));
    };
    unit(*probability, name)
}

pub(crate) fn answer<'a>(
    response: &'a DecisionResponse,
    name: &str,
) -> Result<&'a Answer, ModelError> {
    response
        .answers
        .get(name)
        .ok_or_else(|| ModelError::BadResponse(format!("missing decider answer: {name}")))
}

pub(crate) fn unit(value: f64, name: &str) -> Result<f64, ModelError> {
    if value.is_finite() && (0.0..=1.0).contains(&value) {
        Ok(value)
    } else {
        Err(ModelError::BadResponse(format!(
            "question {name} returned a value outside 0..=1"
        )))
    }
}
