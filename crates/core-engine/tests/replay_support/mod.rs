// Shared fakes and constructors for the replay integration tests.
#![allow(dead_code)]
// Test fixtures use unwrap to keep assertions readable.
#![allow(clippy::unwrap_used)]

use std::{
    collections::{BTreeMap, VecDeque},
    sync::{Arc, Mutex},
    time::Duration,
};

use agent_types::{
    Action, Answer, Decider, DecisionRequest, DecisionResponse, Effort, Frame, ModelError,
    NormPoint, Usage,
};
use async_trait::async_trait;
use core_engine::{
    LastAction, Ledger, Step, StepContext,
    replay::{Recipe, RecipeAction, RecipeStep},
};
use serde_json::{Value, json};

#[derive(Debug)]
pub struct ScriptedDecider {
    results: Mutex<VecDeque<Result<DecisionResponse, ModelError>>>,
    requests: Mutex<Vec<DecisionRequest>>,
}

impl ScriptedDecider {
    pub fn new(responses: Vec<DecisionResponse>) -> Arc<Self> {
        Arc::new(Self {
            results: Mutex::new(responses.into_iter().map(Ok).collect()),
            requests: Mutex::new(Vec::new()),
        })
    }

    pub fn requests(&self) -> Vec<DecisionRequest> {
        self.requests.lock().unwrap().clone()
    }
}

#[async_trait]
impl Decider for ScriptedDecider {
    fn name(&self) -> &str {
        "replay-test-decider"
    }

    async fn decide(&self, request: DecisionRequest) -> Result<DecisionResponse, ModelError> {
        self.requests.lock().unwrap().push(request);
        self.results
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| Err(ModelError::BadResponse("no scripted decision".into())))
    }
}

pub fn decision(visible: f64, blocker: f64, confidence: f64) -> DecisionResponse {
    decision_with_next(visible, blocker, confidence, None)
}

pub fn decision_with_next(
    visible: f64,
    blocker: f64,
    confidence: f64,
    next: Option<(f64, f64, f64)>,
) -> DecisionResponse {
    let mut answers = BTreeMap::from([
        (
            "visible".into(),
            Answer::YesNo {
                probability: visible,
            },
        ),
        (
            "blocker".into(),
            Answer::YesNo {
                probability: blocker,
            },
        ),
        (
            "where".into(),
            Answer::Locate {
                point: NormPoint::new(0.25, 0.75),
                bbox: None,
                confidence,
            },
        ),
    ]);
    if let Some((visible, blocker, confidence)) = next {
        answers.insert(
            "next_visible".into(),
            Answer::YesNo {
                probability: visible,
            },
        );
        answers.insert(
            "next_blocker".into(),
            Answer::YesNo {
                probability: blocker,
            },
        );
        answers.insert(
            "next_where".into(),
            Answer::Locate {
                point: NormPoint::new(0.4, 0.6),
                bbox: None,
                confidence,
            },
        );
    }
    DecisionResponse {
        answers,
        usage: Usage::default(),
        latency: Duration::ZERO,
    }
}

pub fn pass() -> DecisionResponse {
    decision(1.0, 0.0, 1.0)
}

pub fn covered() -> DecisionResponse {
    decision(1.0, 1.0, 1.0)
}

pub fn stop() -> DecisionResponse {
    decision(0.0, 0.0, 1.0)
}

pub fn stop_with_next() -> DecisionResponse {
    decision_with_next(0.0, 0.0, 1.0, Some((0.0, 0.0, 1.0)))
}

pub fn direct_answer(action: &str, target: &str) -> Value {
    json!({
        "seen": "screen", "action": action, "target": target, "x": 0, "y": 0,
        "text": if action == "done" { "finished" } else { "" },
        "replace": false, "submit": false, "amount": 0, "why_risky": "",
        "risky": false, "progress": ""
    })
}

pub fn recipe_step(target: &str, risky: bool) -> RecipeStep {
    RecipeStep::new(RecipeAction::new("click"), target, risky)
}

pub fn recipe(goal: &str, steps: Vec<RecipeStep>) -> Recipe {
    Recipe {
        goal: goal.into(),
        steps,
    }
}

pub fn context<'a>(
    goal: &'a str,
    ledger: &'a Ledger,
    frame: &'a Frame,
    tick: u32,
    last: Option<&'a LastAction>,
) -> StepContext<'a> {
    StepContext {
        goal,
        ledger,
        frame,
        window: None,
        tick,
        last,
        effort: Effort::Low,
        turn_limit: None,
    }
}

pub fn last_action() -> LastAction {
    LastAction::new(
        Action::Click {
            at: NormPoint::new(0.5, 0.5),
            button: agent_types::MouseButton::Left,
            count: 1,
        },
        "previous",
        0.2,
    )
}

pub fn last_from_step(step: &Step, changed: f64) -> LastAction {
    match step {
        Step::Act { action, target, .. } => {
            LastAction::new(action.clone(), target.clone(), changed)
        }
        other => panic!("expected an action, got {other:?}"),
    }
}

pub fn target(step: &Step) -> &str {
    match step {
        Step::Act { target, .. } => target,
        other => panic!("expected an action, got {other:?}"),
    }
}
