//! Scripted models and small fixtures shared by delegate integration tests.

use std::{
    collections::{BTreeMap, VecDeque},
    sync::Mutex,
    time::Duration,
};

use agent_types::{
    Action, Answer, Decider, DecisionRequest, DecisionResponse, Effort, Frame, ModelError,
    MouseButton, NormPoint, QuestionKind, Usage,
};
use async_trait::async_trait;
use serde_json::{Value, json};

use crate::common::FakeRecorder;
use core_engine::{LastAction, Ledger, Step, StepContext};

#[derive(Debug)]
pub struct ScriptedDecider {
    results: Mutex<VecDeque<DecisionResponse>>,
    requests: Mutex<Vec<DecisionRequest>>,
}

impl ScriptedDecider {
    pub fn new(results: Vec<DecisionResponse>) -> Self {
        Self {
            results: Mutex::new(results.into()),
            requests: Mutex::new(Vec::new()),
        }
    }

    pub fn requests(&self) -> Vec<DecisionRequest> {
        self.requests.lock().unwrap().clone()
    }
}

#[async_trait]
impl Decider for ScriptedDecider {
    fn name(&self) -> &str {
        "scripted-decider"
    }

    async fn decide(&self, request: DecisionRequest) -> Result<DecisionResponse, ModelError> {
        self.requests.lock().unwrap().push(request);
        self.results
            .lock()
            .unwrap()
            .pop_front()
            .ok_or_else(|| ModelError::BadResponse("no scripted decision".into()))
    }
}

pub fn decision(
    done: f64,
    probabilities: &[(&str, f64)],
    yes: &[(&str, f64)],
    locations: &[(&str, f64)],
) -> DecisionResponse {
    let mut answers = BTreeMap::from([
        ("done".into(), Answer::YesNo { probability: done }),
        (
            "next".into(),
            Answer::Choice {
                choice: probabilities
                    .first()
                    .map_or("none".into(), |(name, _)| (*name).into()),
                confidence: 1.0,
                probabilities: probabilities
                    .iter()
                    .map(|(name, probability)| ((*name).into(), *probability))
                    .collect(),
            },
        ),
    ]);
    for (name, probability) in yes {
        answers.insert(
            (*name).into(),
            Answer::YesNo {
                probability: *probability,
            },
        );
    }
    for (name, confidence) in locations {
        answers.insert(
            (*name).into(),
            Answer::Locate {
                point: NormPoint::new(0.25, 0.75),
                bbox: None,
                confidence: *confidence,
            },
        );
    }
    DecisionResponse {
        answers,
        usage: Usage::default(),
        latency: Duration::ZERO,
    }
}

pub fn next_option_keys(request: &DecisionRequest) -> Vec<String> {
    request
        .questions
        .iter()
        .find(|question| question.name == "next")
        .and_then(|question| match &question.kind {
            QuestionKind::Choice { options } => {
                Some(options.iter().map(|(key, _)| key.clone()).collect())
            }
            _ => None,
        })
        .unwrap_or_default()
}

pub fn valid_first() -> DecisionResponse {
    decision(
        0.0,
        &[("0", 1.0), ("1", 0.0), ("close_popup", 0.0), ("none", 0.0)],
        &[("v0", 1.0), ("v1", 1.0), ("v_close_popup", 1.0)],
        &[("w0", 1.0), ("w1", 1.0), ("w_close_popup", 1.0)],
    )
}

pub fn contract_action(action: &str, target: &str, text: &str, risky: bool) -> String {
    contract_action_flags(action, target, text, risky, false, false)
}

pub fn contract_action_flags(
    action: &str,
    target: &str,
    text: &str,
    risky: bool,
    replace: bool,
    submit: bool,
) -> String {
    let verb = if action == "type" { "fill" } else { action };
    let mut line = String::new();
    if risky {
        line.push('!');
    }
    line.push_str(verb);
    line.push(' ');
    line.push_str(target);
    if verb == "fill" {
        line.push_str(" = ");
        line.push_str(text);
        if replace {
            line.push_str(" >replace");
        }
        if submit {
            line.push_str(" >enter");
        }
    }
    line
}

pub fn subgoal(_objective: &str, done_when: &str, actions: Vec<String>) -> Value {
    json!({"done_when": done_when, "do": actions})
}

pub fn contract(subgoals: Vec<Value>) -> Value {
    json!({"subgoals": subgoals})
}

pub fn direct_answer(action: &str, target: &str, text: &str) -> Value {
    json!({
        "seen": "direct screen",
        "progress": "",
        "action": action,
        "target": target,
        "x": 100,
        "y": 200,
        "text": text,
        "replace": false,
        "submit": false,
        "amount": null,
        "why_risky": "",
        "risky": false
    })
}

pub fn ctx<'a>(
    ledger: &'a Ledger,
    frame: &'a Frame,
    tick: u32,
    last: Option<&'a LastAction>,
) -> StepContext<'a> {
    StepContext {
        goal: "complete the task",
        ledger,
        frame,
        window: None,
        tick,
        last,
        effort: Effort::Low,
        turn_limit: None,
    }
}

pub fn changed_last() -> LastAction {
    LastAction::new(
        Action::Click {
            at: NormPoint::new(0.1, 0.2),
            button: MouseButton::Left,
            count: 1,
        },
        "target",
        0.5,
    )
}

pub fn escalations(recorder: &FakeRecorder) -> Vec<String> {
    recorder
        .events()
        .iter()
        .filter_map(|event| match event {
            agent_types::TraceEvent::Escalation { reason, .. } => Some(reason.clone()),
            _ => None,
        })
        .collect()
}

pub fn fill_text(step: &Step) -> String {
    match step {
        Step::Act {
            action: Action::Fill { text, .. },
            ..
        } => text.clone(),
        other => panic!("expected fill, got {other:?}"),
    }
}

pub fn target(step: &Step) -> String {
    match step {
        Step::Act { target, .. } => target.clone(),
        other => panic!("expected action, got {other:?}"),
    }
}

pub fn point(step: &Step) -> NormPoint {
    match step {
        Step::Act { action, .. } => match core_engine::policy::action_point(action) {
            Some(point) => point,
            None => panic!("action should have a point"),
        },
        other => panic!("expected action, got {other:?}"),
    }
}
