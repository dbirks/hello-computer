//! One batched, closed-question request for the active waypoint.

use std::collections::BTreeMap;

use agent_types::{
    Answer, DecisionRequest, DecisionResponse, ModelError, NormPoint, Question, QuestionKind,
};

use crate::policy::{Step, StepContext, action_label};

use super::{
    SplitConfig,
    action::{ActionChoice, make_step},
    plan::Waypoint,
};

pub(crate) enum Tick {
    Advance,
    Act(Step),
    Escalate(String),
}

pub(crate) fn request(ctx: &StepContext<'_>, waypoint: &Waypoint) -> DecisionRequest {
    let last = ctx
        .last
        .map(|last| {
            format!(
                "Last action: {} on \"{}\".",
                action_label(&last.action),
                last.target
            )
        })
        .unwrap_or_else(|| "Last action: none.".into());
    let window = ctx
        .window
        .map(|window| format!("Window: {}", window.title))
        .unwrap_or_else(|| "Window: unknown".into());
    let state = format!(
        "Goal: {}\n{window}\n{last}\nActive waypoint: {}\nTarget hint: {}\nExpected outcome: {}",
        ctx.goal, waypoint.intent, waypoint.target_hint, waypoint.expected_outcome
    );
    DecisionRequest {
        image: std::sync::Arc::clone(&ctx.frame.image),
        state,
        questions: vec![
            Question {
                name: "done".into(),
                instructions: "Is the active waypoint already complete?".into(),
                kind: QuestionKind::YesNo {
                    when_true: Some("Its expected outcome is already visible.".into()),
                    when_false: Some("It still needs an action.".into()),
                },
            },
            Question {
                name: "blocker".into(),
                instructions: "Is a popup, dialog or other control covering the target?".into(),
                kind: QuestionKind::YesNo {
                    when_true: Some("Something is covering or blocking it.".into()),
                    when_false: Some("The target is visible and unobstructed.".into()),
                },
            },
            Question {
                name: "next_action".into(),
                instructions: "Choose the next action for this waypoint.".into(),
                kind: QuestionKind::Choice {
                    options: ActionChoice::options(waypoint),
                },
            },
            Question {
                name: "where".into(),
                instructions: "Locate the target described by the active waypoint.".into(),
                kind: QuestionKind::Locate,
            },
            Question {
                name: "destructive".into(),
                instructions: "Does the selected control look destructive or hard to undo?".into(),
                kind: QuestionKind::YesNo {
                    when_true: Some("It sends, deletes, pays for or submits something.".into()),
                    when_false: Some("It is not visibly destructive.".into()),
                },
            },
        ],
    }
}

pub(crate) fn interpret(
    response: &DecisionResponse,
    waypoint: &Waypoint,
    config: &SplitConfig,
) -> Result<Tick, ModelError> {
    let done = probability(&response.answers, &["done", "step_done"])?;
    let blocker = probability(&response.answers, &["blocker", "blocker_present"])?;
    let destructive = probability(&response.answers, &["destructive", "risk"])?;
    let (choice_name, choice_confidence) = choice(&response.answers)?;
    let choice = ActionChoice::parse(&choice_name)
        .ok_or_else(|| ModelError::BadResponse(format!("unknown decider action: {choice_name}")))?;
    if !ActionChoice::choices(waypoint).contains(&choice) {
        return Err(ModelError::BadResponse(format!(
            "decider action {choice_name} is not available for this waypoint"
        )));
    }
    let (point, locate_confidence) = locate(&response.answers)?;
    let risk = waypoint.risky || destructive >= config.risk_threshold;

    if done >= config.done_threshold {
        return Ok(Tick::Advance);
    }
    if blocker >= config.blocker_threshold {
        return Ok(Tick::Escalate("blocker".into()));
    }
    if choice == ActionChoice::Escalate {
        return Ok(Tick::Escalate("escalate".into()));
    }
    // Yes/no values are probabilities, not confidence measurements. Only the
    // explicitly named confidence fields are compared with confidence_threshold.
    if choice_confidence < config.confidence_threshold
        || locate_confidence < config.confidence_threshold
    {
        return Ok(Tick::Escalate("low_confidence".into()));
    }
    make_step(choice, waypoint, point, risk).map(Tick::Act)
}

fn probability(answers: &BTreeMap<String, Answer>, names: &[&str]) -> Result<f64, ModelError> {
    let answer = answer(answers, names)?;
    let Answer::YesNo { probability } = answer else {
        return Err(ModelError::BadResponse(format!(
            "question {} did not return yes/no",
            names[0]
        )));
    };
    unit(*probability, names[0])
}

fn choice(answers: &BTreeMap<String, Answer>) -> Result<(String, f64), ModelError> {
    let answer = answer(answers, &["next_action", "action"])?;
    let Answer::Choice {
        choice, confidence, ..
    } = answer
    else {
        return Err(ModelError::BadResponse(
            "question next_action did not return a choice".into(),
        ));
    };
    Ok((choice.clone(), unit(*confidence, "next_action")?))
}

fn locate(answers: &BTreeMap<String, Answer>) -> Result<(NormPoint, f64), ModelError> {
    let answer = answer(answers, &["where", "locate", "target"])?;
    let Answer::Locate {
        point, confidence, ..
    } = answer
    else {
        return Err(ModelError::BadResponse(
            "question where did not return a location".into(),
        ));
    };
    if !point.x.is_finite() || !point.y.is_finite() {
        return Err(ModelError::BadResponse("location is not finite".into()));
    }
    Ok((*point, unit(*confidence, "where")?))
}

fn answer<'a>(
    answers: &'a BTreeMap<String, Answer>,
    names: &[&str],
) -> Result<&'a Answer, ModelError> {
    names
        .iter()
        .find_map(|name| answers.get(*name))
        .ok_or_else(|| ModelError::BadResponse(format!("missing decider answer: {}", names[0])))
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
