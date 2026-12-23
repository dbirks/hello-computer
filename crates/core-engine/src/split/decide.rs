//! One batched, closed-question check for one follow-up.
//!
//! The decider never chooses what to do next; it only confirms that the
//! screen still matches the plan, points at the target, and answers the
//! plan's `when` questions about what could block it.

use std::sync::Arc;

use agent_types::{
    Answer, DecisionRequest, DecisionResponse, ModelError, NormPoint, Question, QuestionKind,
};

use crate::{policy::StepContext, safety::is_risky};

use super::{SplitConfig, plan::FollowUp, plan::PlanState};

/// A short wait before the one second look: the screen often needs a moment
/// after the previous action before the expectation is visible.
pub(crate) const RECHECK_WAIT_MS: u64 = 500;

/// Below this probability a second look cannot change the answer, so the
/// wait is skipped and the chain stops or takes an alternative at once.
pub(crate) const RECHECK_MINIMUM: f64 = 0.1;

pub(crate) enum Gate {
    /// Every threshold passed; act, at `point` when the action uses one.
    Go { point: Option<NormPoint> },
    /// Doubt about the expectation or the location: wait about half a
    /// second, take a fresh screenshot and ask once more, one time per
    /// follow-up. The engine runs the wait as an action, so the second
    /// check happens on the next tick's fresh screenshot.
    Recheck,
    /// The check failed but a matching alternative is on screen: carry it
    /// out once, then check the expected step again.
    Alternative { index: usize, point: NormPoint },
    /// Doubt with no way on: drop the follow-ups and let the planner look
    /// again. The reason says what failed, with the probability.
    Stop { reason: String },
}

pub(crate) fn request(
    ctx: &StepContext<'_>,
    follow_up: &FollowUp,
    plan: &PlanState,
) -> DecisionRequest {
    let window = ctx
        .window
        .map(|window| window.title.as_str())
        .unwrap_or("unknown");
    let target_part = if follow_up.target.is_empty() {
        String::new()
    } else {
        format!(" on \"{}\"", follow_up.target)
    };
    let state = format!(
        "Goal: {}\nWindow: {}\nFollow-up: {}{target_part}\nExpected before: {}",
        ctx.goal,
        window,
        crate::policy::action_label(&follow_up.action),
        follow_up.expect
    );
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
    // The alternatives ride in the same request, so checking them costs no
    // extra call. An alternative already carried out is not asked again.
    for (index, alternative) in plan.alternatives.iter().enumerate() {
        if plan.alternative_used.get(index).copied().unwrap_or(true) {
            continue;
        }
        questions.push(Question {
            name: alternative_name(index, "when"),
            instructions: format!(
                "Before the next step, is this visible on the screen: {}?",
                alternative.when
            ),
            kind: QuestionKind::YesNo {
                when_true: Some("It is clearly visible.".into()),
                when_false: Some("It is missing or not yet visible.".into()),
            },
        });
        questions.push(Question {
            name: alternative_name(index, "where"),
            instructions: format!("Find \"{}\" on the screen.", alternative.target),
            kind: QuestionKind::Locate,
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
    plan: &PlanState,
    config: &SplitConfig,
) -> Result<Gate, ModelError> {
    let expect = probability(response, "expect")?;
    if expect < config.expect_threshold {
        // An alternative the plan foresaw costs no wait at all, so it is
        // tried before the second look ever happens.
        let scan = scan_alternatives(response, plan, config)?;
        if let Some(gate) = scan.found {
            return Ok(gate);
        }
        // Nothing the plan foresaw matches: the expectation is the weak
        // part of a chain, so doubt about it gets one second look before
        // the chain gives up.
        if expect >= RECHECK_MINIMUM && !plan.looked_twice {
            return Ok(Gate::Recheck);
        }
        return Ok(Gate::Stop {
            reason: stop_reason(
                format!("expectation_not_met ({expect:.2})"),
                scan.refused_risky,
            ),
        });
    }
    // The blocker question is only asked when there is a target to cover.
    if !follow_up.target.is_empty() {
        let blocker = probability(response, "blocker")?;
        if blocker >= config.blocker_threshold {
            let scan = scan_alternatives(response, plan, config)?;
            if let Some(gate) = scan.found {
                return Ok(gate);
            }
            return Ok(Gate::Stop {
                reason: stop_reason(format!("blocker ({blocker:.2})"), scan.refused_risky),
            });
        }
    }
    if follow_up.asks_destructive() {
        let destructive = probability(response, "destructive")?;
        if destructive >= config.risk_threshold {
            // Safety first: a destructive-looking control goes straight
            // back to the planner, never to an alternative or a second look.
            return Ok(Gate::Stop {
                reason: format!("destructive_control ({destructive:.2})"),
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
            // As with the expectation: an alternative the plan foresaw
            // comes first, and the second look only follows when none
            // matches.
            let scan = scan_alternatives(response, plan, config)?;
            if let Some(gate) = scan.found {
                return Ok(gate);
            }
            if confidence >= RECHECK_MINIMUM && !plan.looked_twice {
                return Ok(Gate::Recheck);
            }
            return Ok(Gate::Stop {
                reason: stop_reason(
                    format!("low_location_confidence ({confidence:.2})"),
                    scan.refused_risky,
                ),
            });
        }
        return Ok(Gate::Go {
            point: Some(*point),
        });
    }
    Ok(Gate::Go { point: None })
}

/// What a scan for a matching plan alternative found: the gate to carry
/// out when there is a match, and whether a matching alternative was
/// refused for being risky, which the stop reason should mention.
struct AlternativeScan {
    found: Option<Gate>,
    refused_risky: bool,
}

/// Looks for a plan alternative that matches: its `when` at the alternative
/// threshold and its target located at least as well as the follow-up's own
/// target. The engine's own rule for risky targets applies here too, so a
/// risky alternative is refused, never carried out.
fn scan_alternatives(
    response: &DecisionResponse,
    plan: &PlanState,
    config: &SplitConfig,
) -> Result<AlternativeScan, ModelError> {
    let mut refused_risky = false;
    for (index, alternative) in plan.alternatives.iter().enumerate() {
        if plan.alternative_used.get(index).copied().unwrap_or(true) {
            continue;
        }
        let when = probability(response, &alternative_name(index, "when"))?;
        if when < config.alternative_threshold {
            continue;
        }
        let where_name = alternative_name(index, "where");
        let Answer::Locate {
            point, confidence, ..
        } = answer(response, &where_name)?
        else {
            return Err(ModelError::BadResponse(format!(
                "question {where_name} did not return a location"
            )));
        };
        if !point.x.is_finite() || !point.y.is_finite() {
            return Err(ModelError::BadResponse("location is not finite".into()));
        }
        let confidence = unit(*confidence, &where_name)?;
        if confidence < config.locate_threshold {
            continue;
        }
        if is_risky(&alternative.target, &alternative.action) {
            refused_risky = true;
            continue;
        }
        return Ok(AlternativeScan {
            found: Some(Gate::Alternative {
                index,
                point: *point,
            }),
            refused_risky,
        });
    }
    Ok(AlternativeScan {
        found: None,
        refused_risky,
    })
}

/// The stop reason, with the refusal note when a matching alternative was
/// refused for being risky.
fn stop_reason(reason: String, refused_risky: bool) -> String {
    if refused_risky {
        format!("{reason}; the matching alternative was risky and was refused")
    } else {
        reason
    }
}

fn alternative_name(index: usize, part: &str) -> String {
    format!("alt{index}_{part}")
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
