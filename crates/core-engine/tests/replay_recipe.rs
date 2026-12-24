// Test fixtures use unwrap to keep trace assertions readable.
#![allow(clippy::unwrap_used)]

use std::{fs, path::PathBuf};

use agent_types::{Action, MouseButton, NormPoint, TraceEvent, Usage};
use core_engine::replay::{Recipe, RecipeError};

fn planner(tick: u32, risky: bool) -> TraceEvent {
    TraceEvent::PlannerResponse {
        tick,
        text: serde_json::json!({"risky": risky}).to_string(),
        latency_ms: 1,
        usage: Usage::default(),
        action_ready_ms: None,
        waited_ms: None,
    }
}

fn action(tick: u32, action: Action, target: &str) -> TraceEvent {
    TraceEvent::ActionExec {
        tick,
        action,
        target: target.into(),
        took_ms: 1,
    }
}

fn trace() -> Vec<TraceEvent> {
    vec![
        TraceEvent::RunStarted {
            goal: "old goal".into(),
            policy: "direct".into(),
        },
        planner(0, false),
        action(
            0,
            Action::Click {
                at: NormPoint::new(0.1, 0.2),
                button: MouseButton::Left,
                count: 1,
            },
            "First button",
        ),
        TraceEvent::ScreenDiff {
            tick: 0,
            changed: 0.2,
        },
        planner(1, true),
        action(
            1,
            Action::Fill {
                at: NormPoint::new(0.3, 0.4),
                text: "hello".into(),
                replace: true,
                submit: false,
            },
            "Text field",
        ),
        TraceEvent::ScreenDiff {
            tick: 1,
            changed: 0.3,
        },
        planner(2, false),
        action(2, Action::Wait { ms: 1000 }, "wait"),
        TraceEvent::ScreenDiff {
            tick: 2,
            changed: 0.5,
        },
        planner(3, false),
        action(
            3,
            Action::Click {
                at: NormPoint::new(0.5, 0.5),
                button: MouseButton::Left,
                count: 1,
            },
            "No change button",
        ),
        TraceEvent::ScreenDiff {
            tick: 3,
            changed: 0.0,
        },
        TraceEvent::OracleResult {
            passed: true,
            detail: "passed".into(),
        },
    ]
}

fn write_trace(events: &[TraceEvent]) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("trace.jsonl");
    let text = events
        .iter()
        .map(|event| serde_json::to_string(event).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    fs::write(&path, text).unwrap();
    (dir, path)
}

#[test]
fn from_trace_drops_waits_and_unchanged_steps_and_strips_coordinates() {
    let (_dir, path) = write_trace(&trace());
    let recipe = Recipe::from_trace(&path).unwrap();
    assert_eq!(recipe.goal, "old goal");
    assert_eq!(recipe.steps.len(), 2);
    assert_eq!(recipe.steps[0].action.kind, "click");
    assert!(!recipe.steps[0].risky);
    assert_eq!(recipe.steps[1].action.kind, "fill");
    assert!(recipe.steps[1].risky);
    let json = serde_json::to_string(&recipe).unwrap();
    assert!(!json.contains("\"at\""));
    assert!(!json.contains("\"x\""));
    assert!(!json.contains("\"y\""));
}

#[test]
fn followup_risk_comes_from_an_earlier_planner_answer() {
    let mut events = trace();
    events[1] = TraceEvent::PlannerResponse {
        tick: 0,
        text: serde_json::json!({
            "action": "click", "target": "First button", "risky": false,
            "then": [{
                "action": "fill", "target": "Text field", "text": "hello",
                "replace": true, "submit": false, "risky": true
            }]
        })
        .to_string(),
        latency_ms: 1,
        usage: Usage::default(),
        action_ready_ms: None,
        waited_ms: None,
    };
    events.remove(4);
    let (_dir, path) = write_trace(&events);
    let recipe = Recipe::from_trace(&path).unwrap();
    assert!(recipe.steps[1].risky);
}

#[test]
fn from_trace_rejects_a_failed_run() {
    let mut events = trace();
    events.pop();
    events.push(TraceEvent::OracleResult {
        passed: false,
        detail: "failed".into(),
    });
    let (_dir, path) = write_trace(&events);
    assert!(matches!(
        Recipe::from_trace(&path),
        Err(RecipeError::NotPassed)
    ));
}
