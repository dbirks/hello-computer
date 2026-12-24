//! Interprets one Valen answer without executing anything.

use std::collections::BTreeMap;

use agent_types::{Answer, DecisionResponse, ModelError, NormPoint};

use crate::{safety, split::decide as split_decide};

use super::{
    DelegateConfig,
    decide::Check,
    state::{Choice, ContractState},
};

#[derive(Debug)]
pub(crate) enum Decision {
    Done,
    Act {
        choice: Choice,
        point: Option<NormPoint>,
    },
    Rescue {
        reason: String,
        choice: Option<Choice>,
    },
}

pub(crate) fn interpret(
    response: &DecisionResponse,
    check: &Check,
    state: &ContractState,
    config: &DelegateConfig,
) -> Result<Decision, ModelError> {
    if split_decide::probability(response, "done")? >= config.done_threshold {
        return Ok(Decision::Done);
    }
    let Answer::Choice { probabilities, .. } = split_decide::answer(response, "next")? else {
        return Err(ModelError::BadResponse(
            "question next did not return a choice".into(),
        ));
    };
    if let Some(choice) = repeated_done_choice(probabilities, check, state) {
        return Ok(Decision::Rescue {
            reason: "repeat_option".into(),
            choice: Some(choice),
        });
    }

    // none is not multiplied by a v answer. Every other choice is weighted
    // by its own answer before the complete distribution is normalized.
    let mut scores = Vec::with_capacity(check.choices.len());
    let mut total = 0.0;
    for choice in &check.choices {
        let probability = split_decide::unit(
            probabilities.get(&choice.key).copied().unwrap_or(0.0),
            &format!("next.{}", choice.key),
        )?;
        let multiplier = if choice.choice == Choice::None {
            1.0
        } else {
            split_decide::probability(response, &choice.v_name)?
        };
        let score = probability * multiplier;
        total += score;
        scores.push((choice, score));
    }
    if !total.is_finite() || total <= 0.0 {
        return Ok(Decision::Rescue {
            reason: "low_confidence".into(),
            choice: None,
        });
    }
    let mut best = 0;
    for index in 1..scores.len() {
        if scores[index].1 > scores[best].1 {
            best = index;
        }
    }
    let (choice, score) = scores[best];
    let probability = score / total;
    if choice.choice == Choice::None {
        return Ok(Decision::Rescue {
            reason: "none".into(),
            choice: None,
        });
    }

    if let Choice::Action(index) = choice.choice
        && let Some(action) = state
            .current_subgoal()
            .and_then(|subgoal| subgoal.actions.get(index))
        && (action.risky || safety::is_risky(&action.target, &action.action))
    {
        return Ok(Decision::Rescue {
            reason: "risky_option".into(),
            choice: Some(choice.choice),
        });
    }
    if probability < config.action_threshold {
        return Ok(Decision::Rescue {
            reason: "low_confidence".into(),
            choice: Some(choice.choice),
        });
    }

    let point = if choice.uses_point {
        let Answer::Locate {
            point, confidence, ..
        } = split_decide::answer(response, &choice.w_name)?
        else {
            return Err(ModelError::BadResponse(format!(
                "question {} did not return a location",
                choice.w_name
            )));
        };
        if !point.x.is_finite() || !point.y.is_finite() {
            return Err(ModelError::BadResponse("location is not finite".into()));
        }
        let confidence = split_decide::unit(*confidence, &choice.w_name)?;
        if confidence < config.locate_threshold {
            return Ok(Decision::Rescue {
                reason: "low_location".into(),
                choice: Some(choice.choice),
            });
        }
        Some(*point)
    } else {
        None
    };
    Ok(Decision::Act {
        choice: choice.choice,
        point,
    })
}

/// A done action is no longer a valid next choice. If the decider nevertheless
/// gives it the strongest probability, treat that as a repeat rather than
/// silently discarding the answer and calling it low confidence.
fn repeated_done_choice(
    probabilities: &BTreeMap<String, f64>,
    check: &Check,
    state: &ContractState,
) -> Option<Choice> {
    let subgoal = state.current_subgoal()?;
    let remaining = state.remaining();
    let available_max = check.choices.iter().fold(0.0_f64, |maximum, choice| {
        let probability = probabilities.get(&choice.key).copied().unwrap_or(0.0);
        if probability.is_finite() {
            maximum.max(probability)
        } else {
            maximum
        }
    });
    for index in 0..subgoal.actions.len() {
        let choice = Choice::Action(index);
        if remaining.contains(&index) || !state.is_attempted(choice) {
            continue;
        }
        let probability = probabilities
            .get(&index.to_string())
            .copied()
            .unwrap_or(0.0);
        if probability > 0.0 && probability >= available_max {
            return Some(choice);
        }
    }
    None
}
