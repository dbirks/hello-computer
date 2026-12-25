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

/// A trace of a run that ended with `outcome`, with an optional oracle
/// result before the end. One action with a screen change, so the recipe
/// keeps one step.
fn finished_trace(outcome: &str, oracle: Option<bool>) -> Vec<TraceEvent> {
    let mut events = vec![
        TraceEvent::RunStarted {
            goal: "finished goal".into(),
            policy: "direct".into(),
        },
        action(
            0,
            Action::Click {
                at: NormPoint::new(0.1, 0.2),
                button: MouseButton::Left,
                count: 1,
            },
            "Only button",
        ),
        TraceEvent::ScreenDiff {
            tick: 0,
            changed: 0.2,
        },
    ];
    if let Some(passed) = oracle {
        events.push(TraceEvent::OracleResult {
            passed,
            detail: "checked".into(),
        });
    }
    events.push(TraceEvent::RunFinished {
        outcome: outcome.into(),
        message: "end".into(),
    });
    events
}

#[test]
fn from_finished_trace_accepts_a_done_run_without_an_oracle() {
    let (_dir, path) = write_trace(&finished_trace("done", None));
    let recipe = Recipe::from_finished_trace(&path).unwrap();
    assert_eq!(recipe.goal, "finished goal");
    assert_eq!(recipe.steps.len(), 1);
}

#[test]
fn from_finished_trace_refuses_failed_needs_user_and_cancelled_runs() {
    for outcome in ["failed", "needs_user", "cancelled"] {
        let (_dir, path) = write_trace(&finished_trace(outcome, None));
        assert!(
            matches!(
                Recipe::from_finished_trace(&path),
                Err(RecipeError::RunNotFinished)
            ),
            "a {outcome} run must be refused"
        );
    }
}

#[test]
fn from_finished_trace_refuses_a_run_with_no_end_recorded() {
    let mut events = finished_trace("done", None);
    events.pop();
    let (_dir, path) = write_trace(&events);
    assert!(matches!(
        Recipe::from_finished_trace(&path),
        Err(RecipeError::RunNotFinished)
    ));
}

#[test]
fn from_finished_trace_refuses_an_oracle_that_failed() {
    let (_dir, path) = write_trace(&finished_trace("done", Some(false)));
    assert!(matches!(
        Recipe::from_finished_trace(&path),
        Err(RecipeError::NotPassed)
    ));
}

#[test]
fn from_finished_trace_accepts_a_passed_oracle() {
    let (_dir, path) = write_trace(&finished_trace("done", Some(true)));
    let recipe = Recipe::from_finished_trace(&path).unwrap();
    assert_eq!(recipe.steps.len(), 1);
}

#[test]
fn from_finished_trace_refuses_a_run_that_used_a_recipe() {
    let mut events = finished_trace("done", None);
    events[0] = TraceEvent::RunStarted {
        goal: "finished goal".into(),
        policy: "replay".into(),
    };
    let (_dir, path) = write_trace(&events);
    assert!(matches!(
        Recipe::from_finished_trace(&path),
        Err(RecipeError::MadeWithRecipe)
    ));
}

#[test]
fn a_key_press_without_a_target_makes_a_recipe() {
    // A third of the passed desktop runs used to be refused because the key
    // press has no target. Now it saves as a step without one.
    let events = vec![
        TraceEvent::RunStarted {
            goal: "save the file".into(),
            policy: "direct".into(),
        },
        action(
            0,
            Action::Press {
                combo: "ctrl+s".parse().unwrap(),
            },
            "",
        ),
        TraceEvent::ScreenDiff {
            tick: 0,
            changed: 0.2,
        },
        TraceEvent::OracleResult {
            passed: true,
            detail: "passed".into(),
        },
    ];
    let (_dir, path) = write_trace(&events);
    let recipe = Recipe::from_trace(&path).unwrap();
    assert_eq!(recipe.steps.len(), 1);
    assert_eq!(recipe.steps[0].action.kind, "key");
    assert_eq!(recipe.steps[0].target, "");
    assert_eq!(recipe.steps[0].action.keys, "ctrl+s");
}

#[test]
fn typing_at_the_cursor_in_a_trace_saves_its_own_kind() {
    let events = vec![
        TraceEvent::RunStarted {
            goal: "write a line".into(),
            policy: "direct".into(),
        },
        action(
            0,
            Action::Type {
                text: "hello".into(),
            },
            "",
        ),
        TraceEvent::ScreenDiff {
            tick: 0,
            changed: 0.2,
        },
        TraceEvent::OracleResult {
            passed: true,
            detail: "passed".into(),
        },
    ];
    let (_dir, path) = write_trace(&events);
    let recipe = Recipe::from_trace(&path).unwrap();
    assert_eq!(recipe.steps.len(), 1);
    assert_eq!(recipe.steps[0].action.kind, "type_at_cursor");
    assert_eq!(recipe.steps[0].action.text, "hello");
    assert_eq!(recipe.steps[0].target, "");
    // The saved recipe reads back the same action through JSON.
    let json = serde_json::to_string(&recipe).unwrap();
    let parsed: Recipe = serde_json::from_str(&json).unwrap();
    assert_eq!(parsed, recipe);
}

fn click(tick: u32, target: &str) -> TraceEvent {
    action(
        tick,
        Action::Click {
            at: NormPoint::new(0.5, 0.5),
            button: MouseButton::Left,
            count: 1,
        },
        target,
    )
}

fn press(tick: u32, combo: &str) -> TraceEvent {
    action(
        tick,
        Action::Press {
            combo: combo.parse().unwrap(),
        },
        "",
    )
}

#[test]
fn steps_after_the_first_user_update_are_not_saved() {
    // The step after the correction served the corrected goal, not the one
    // the recipe is saved under, so only the step before it is kept.
    let events = vec![
        TraceEvent::RunStarted {
            goal: "old goal".into(),
            policy: "direct".into(),
        },
        click(0, "First button"),
        TraceEvent::ScreenDiff {
            tick: 0,
            changed: 0.2,
        },
        TraceEvent::UserUpdate {
            text: "actually click the second one".into(),
        },
        click(1, "Second button"),
        TraceEvent::ScreenDiff {
            tick: 1,
            changed: 0.2,
        },
        TraceEvent::OracleResult {
            passed: true,
            detail: "passed".into(),
        },
    ];
    let (_dir, path) = write_trace(&events);
    let recipe = Recipe::from_trace(&path).unwrap();
    assert_eq!(recipe.steps.len(), 1);
    assert_eq!(recipe.steps[0].target, "First button");
}

#[test]
fn a_run_with_only_steps_after_a_correction_is_refused() {
    // Nothing is left once the corrected-goal steps are dropped, so the run
    // ends with the error for a run without usable steps.
    let events = vec![
        TraceEvent::RunStarted {
            goal: "old goal".into(),
            policy: "direct".into(),
        },
        TraceEvent::UserUpdate {
            text: "do something else".into(),
        },
        click(0, "Only button"),
        TraceEvent::ScreenDiff {
            tick: 0,
            changed: 0.2,
        },
        TraceEvent::OracleResult {
            passed: true,
            detail: "passed".into(),
        },
    ];
    let (_dir, path) = write_trace(&events);
    assert!(matches!(
        Recipe::from_trace(&path),
        Err(RecipeError::NoUsableSteps)
    ));
}

#[test]
fn key_combos_and_home_end_are_kept_without_a_screen_change() {
    // Copying, selecting and moving to the end show nothing on screen, but
    // the keys are still useful steps. A plain key with no change is still
    // dropped.
    let events = vec![
        TraceEvent::RunStarted {
            goal: "copy the text".into(),
            policy: "direct".into(),
        },
        press(0, "ctrl+a"),
        TraceEvent::ScreenDiff {
            tick: 0,
            changed: 0.0,
        },
        press(1, "ctrl+c"),
        TraceEvent::ScreenDiff {
            tick: 1,
            changed: 0.0,
        },
        press(2, "end"),
        TraceEvent::ScreenDiff {
            tick: 2,
            changed: 0.0,
        },
        press(3, "a"),
        TraceEvent::ScreenDiff {
            tick: 3,
            changed: 0.0,
        },
        TraceEvent::OracleResult {
            passed: true,
            detail: "passed".into(),
        },
    ];
    let (_dir, path) = write_trace(&events);
    let recipe = Recipe::from_trace(&path).unwrap();
    assert_eq!(recipe.steps.len(), 3);
}

#[test]
fn an_interrupted_fill_is_not_saved() {
    // The engine traced the fill and the ledger line but the run stopped
    // part way, so there is no ScreenDiff; the fill is not a usable step.
    let events = vec![
        TraceEvent::RunStarted {
            goal: "type a message".into(),
            policy: "direct".into(),
        },
        action(
            0,
            Action::Fill {
                at: NormPoint::new(0.3, 0.4),
                text: "hello".into(),
                replace: false,
                submit: false,
            },
            "Message field",
        ),
        TraceEvent::Ledger {
            tick: 0,
            line: "Fill interrupted: clicked the field; typed 3 of 5 characters.".into(),
        },
        click(1, "Next button"),
        TraceEvent::ScreenDiff {
            tick: 1,
            changed: 0.2,
        },
        TraceEvent::OracleResult {
            passed: true,
            detail: "passed".into(),
        },
    ];
    let (_dir, path) = write_trace(&events);
    let recipe = Recipe::from_trace(&path).unwrap();
    assert_eq!(recipe.steps.len(), 1);
    assert_eq!(recipe.steps[0].action.kind, "click");
}

#[test]
fn an_interrupted_typing_is_not_saved() {
    // The only action was an interrupted typing, so nothing is left to save.
    let events = vec![
        TraceEvent::RunStarted {
            goal: "write a line".into(),
            policy: "direct".into(),
        },
        action(
            0,
            Action::Type {
                text: "hello".into(),
            },
            "",
        ),
        TraceEvent::Ledger {
            tick: 0,
            line: "Typing interrupted after 2 of 5 characters.".into(),
        },
        TraceEvent::OracleResult {
            passed: true,
            detail: "passed".into(),
        },
    ];
    let (_dir, path) = write_trace(&events);
    assert!(matches!(
        Recipe::from_trace(&path),
        Err(RecipeError::NoUsableSteps)
    ));
}

#[test]
fn a_click_with_a_small_change_is_kept() {
    // A like heart changes less than a thousandth of the screen. The engine
    // calls that a small change, not "Screen unchanged.", so it is a step.
    let click = |tick, target: &str| {
        action(
            tick,
            Action::Click {
                at: NormPoint::new(0.5, 0.5),
                button: MouseButton::Left,
                count: 1,
            },
            target,
        )
    };
    let did = |tick, target: &str, wording: &str| TraceEvent::Ledger {
        tick,
        line: format!("Did: click \"{target}\". {wording}"),
    };
    let diff = |tick, changed| TraceEvent::ScreenDiff { tick, changed };
    let events = vec![
        TraceEvent::RunStarted {
            goal: "like the song".into(),
            policy: "direct".into(),
        },
        click(0, "Like heart"),
        diff(0, 0.0008),
        did(0, "Like heart", "Small change."),
        click(1, "Dead spot"),
        diff(1, 0.0),
        did(1, "Dead spot", "Screen unchanged."),
        TraceEvent::OracleResult {
            passed: true,
            detail: "passed".into(),
        },
    ];
    let (_dir, path) = write_trace(&events);
    let recipe = Recipe::from_trace(&path).unwrap();
    let targets: Vec<_> = recipe
        .steps
        .iter()
        .map(|step| step.target.as_str())
        .collect();
    assert_eq!(targets, ["Like heart"]);
}
