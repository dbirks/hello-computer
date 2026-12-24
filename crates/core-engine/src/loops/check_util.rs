//! Probability and location interpretation shared by loop checks.

use agent_types::{Answer, DecisionResponse, NormPoint};

use crate::split::questions::{answer, probability, unit};

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Stop {
    pub reason: String,
    pub detail: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Visibility {
    Visible,
    NotVisible,
    Unsure,
}

pub(crate) fn visibility(value: f64, threshold: f64) -> Visibility {
    if value >= threshold {
        Visibility::Visible
    } else if value < 1.0 - threshold {
        Visibility::NotVisible
    } else {
        Visibility::Unsure
    }
}

pub(crate) fn visibility_probability(response: &DecisionResponse) -> Result<f64, Stop> {
    let name = if response.answers.contains_key("visible") {
        "visible"
    } else {
        "expect"
    };
    probability_or_stop(response, name)
}

pub(crate) fn blocker_probability(response: &DecisionResponse) -> Result<f64, Stop> {
    let name = if response.answers.contains_key("blocker") {
        "blocker"
    } else {
        // Accept the prose wording as a fallback for compatible deciders;
        // split and replay use the canonical blocker name.
        "covered"
    };
    probability_or_stop(response, name)
}

pub(crate) fn probability_or_stop(response: &DecisionResponse, name: &str) -> Result<f64, Stop> {
    probability(response, name).map_err(|_| {
        stop(
            "decider_error",
            format!("decision answer {name} was invalid"),
        )
    })
}

pub(crate) fn locate(
    response: &DecisionResponse,
    name: &str,
    threshold: f64,
    target: &str,
) -> Result<NormPoint, Stop> {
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
        return Err(stop("unsure", format!("could not locate {target}")));
    }
    Ok(*point)
}

pub(crate) fn stop(reason: &str, detail: impl Into<String>) -> Stop {
    Stop {
        reason: reason.into(),
        detail: detail.into(),
    }
}
