use std::sync::Arc;

use agent_types::{Action, Answer, ChatResponse, Effort, Frame, NormPoint};
use serde_json::{Value, json};

use super::fakes::{FakeDecider, FakePlanner, decision, frame, planner_response};
use crate::{
    Ledger,
    loops::LoopsPolicy,
    policy::{LastAction, Step, StepContext},
};

pub(super) fn yes(probability: f64) -> Answer {
    Answer::YesNo { probability }
}

pub(super) fn locate(confidence: f64) -> Answer {
    Answer::Locate {
        point: NormPoint::new(0.4, 0.6),
        bbox: None,
        confidence,
    }
}

pub(super) fn fill_check(
    visible: f64,
    covered: f64,
    already: f64,
    confidence: f64,
) -> agent_types::DecisionResponse {
    decision(vec![
        ("visible", yes(visible)),
        ("blocker", yes(covered)),
        ("already", yes(already)),
        ("previous", yes(0.95)),
        ("where", locate(confidence)),
    ])
}

pub(super) fn scroll_check(
    visible: f64,
    covered: f64,
    confidence: f64,
) -> agent_types::DecisionResponse {
    decision(vec![
        ("visible", yes(visible)),
        ("blocker", yes(covered)),
        ("where", locate(confidence)),
    ])
}

pub(super) fn fill_form(fields: Vec<(&str, &str)>, risky: bool) -> ChatResponse {
    let fields: Vec<Value> = fields
        .into_iter()
        .map(|(field, text)| json!({"field": field, "text": text}))
        .collect();
    planner_response(json!({
        "action": "fill_form", "target": "form", "risky": risky,
        "fields": fields, "direction": "down", "then_click": false
    }))
}

pub(super) fn scroll_to(
    target: &str,
    direction: &str,
    then_click: bool,
    risky: bool,
) -> ChatResponse {
    planner_response(json!({
        "action": "scroll_to", "target": target, "risky": risky,
        "direction": direction, "then_click": then_click, "fields": []
    }))
}

pub(super) fn done() -> ChatResponse {
    planner_response(json!({
        "seen": "finished", "progress": "", "action": "done", "target": "",
        "x": 0, "y": 0, "text": "finished", "risky": false
    }))
}

pub(super) fn click_response() -> ChatResponse {
    planner_response(json!({
        "seen": "a button", "progress": "clicked", "action": "click", "target": "button",
        "x": 400, "y": 500, "text": "", "risky": false,
        "fields": [], "direction": "down", "then_click": false
    }))
}

pub(super) fn context<'a>(
    ledger: &'a Ledger,
    frame: &'a Frame,
    last: Option<&'a LastAction>,
    tick: u32,
) -> StepContext<'a> {
    StepContext {
        goal: "test goal",
        ledger,
        frame,
        window: None,
        tick,
        last,
        effort: Effort::Low,
        turn_limit: None,
    }
}

pub(super) fn parts(step: &Step) -> (Action, String, Option<String>) {
    match step {
        Step::Act {
            action,
            target,
            note,
            ..
        } => (action.clone(), target.clone(), note.clone()),
        other => panic!("expected an action, got {other:?}"),
    }
}

pub(super) fn last_for(step: &Step, changed: f64) -> LastAction {
    let (action, target, _) = parts(step);
    LastAction::new(action, target, changed)
}

pub(super) fn make_policy(planner: &Arc<FakePlanner>, decider: &Arc<FakeDecider>) -> LoopsPolicy {
    LoopsPolicy::new(planner.clone(), decider.clone(), Default::default())
}

pub(super) fn blank_frame() -> Frame {
    frame()
}
