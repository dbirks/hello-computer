// Test fixtures use unwrap to keep async assertions readable.
#![allow(clippy::unwrap_used)]

mod common;
mod replay_support;

use std::sync::Arc;

use agent_types::{Action, ChatPart};
use common::*;
use core_engine::{DirectPolicy, Ledger, Policy, ReplayPolicy, Step};
use replay_support::*;
use serde_json::json;

#[tokio::test]
async fn happy_path_fits_once_and_finishes_with_a_live_planner_check() {
    let saved = recipe_step("First button", false);
    let planner = Arc::new(FakeChatModel::from_json(vec![
        json!({"usable": true, "change": [], "drop": [], "insert": []}),
        direct_answer("done", ""),
    ]));
    let decider = ScriptedDecider::new(vec![pass()]);
    let mut policy = ReplayPolicy::new(
        planner.clone(),
        decider.clone(),
        Some(recipe("old goal", vec![saved])),
        Box::new(DirectPolicy::new(planner.clone())),
    );
    let frame = frame(0);
    let ledger = Ledger::new();
    let recorder = FakeRecorder::default();
    let first = policy
        .next_step(context("new goal", &ledger, &frame, 0, None), &recorder)
        .await
        .unwrap();
    assert_eq!(target(&first), "First button");
    let last = last_action();
    let second = policy
        .next_step(
            context("new goal", &ledger, &frame, 1, Some(&last)),
            &recorder,
        )
        .await
        .unwrap();
    assert!(matches!(second, Step::Done { .. }));
    assert_eq!(planner.requests().len(), 2);
    assert_eq!(decider.requests().len(), 1);
    let requests = planner.requests();
    assert_eq!(requests[0].schema.as_ref().unwrap().0, "recipe_fit");
    assert!(requests[0].turns.iter().all(|turn| {
        turn.parts
            .iter()
            .all(|part| !matches!(part, ChatPart::Image(_)))
    }));
    assert!(
        recorder
            .events()
            .iter()
            .any(|event| matches!(event, agent_types::TraceEvent::DeciderTick { .. }))
    );
}

#[tokio::test]
async fn equal_goals_skip_the_fit_call() {
    let planner = Arc::new(FakeChatModel::from_json(vec![direct_answer("done", "")]));
    let decider = ScriptedDecider::new(vec![pass()]);
    let mut policy = ReplayPolicy::new(
        planner.clone(),
        decider.clone(),
        Some(recipe("same goal", vec![recipe_step("Button", false)])),
        Box::new(DirectPolicy::new(planner.clone())),
    );
    let frame = frame(0);
    let ledger = Ledger::new();
    let recorder = FakeRecorder::default();
    policy
        .next_step(context("same goal", &ledger, &frame, 0, None), &recorder)
        .await
        .unwrap();
    let last = last_action();
    policy
        .next_step(
            context("same goal", &ledger, &frame, 1, Some(&last)),
            &recorder,
        )
        .await
        .unwrap();
    assert_eq!(planner.requests().len(), 1);
    assert_eq!(
        planner.requests()[0].schema.as_ref().unwrap().0,
        "next_action"
    );
}

#[tokio::test]
async fn an_unusable_fit_falls_back_to_direct() {
    let planner = Arc::new(FakeChatModel::from_json(vec![
        json!({"usable": false}),
        direct_answer("done", ""),
    ]));
    let decider = ScriptedDecider::new(Vec::new());
    let mut policy = ReplayPolicy::new(
        planner.clone(),
        decider.clone(),
        Some(recipe(
            "old window",
            vec![recipe_step("Window button", false)],
        )),
        Box::new(DirectPolicy::new(planner.clone())),
    );
    let frame = frame(0);
    let ledger = Ledger::new();
    let recorder = FakeRecorder::default();
    let step = policy
        .next_step(context("new", &ledger, &frame, 0, None), &recorder)
        .await
        .unwrap();
    assert!(matches!(step, Step::Done { .. }));
    assert_eq!(planner.requests().len(), 2);
    assert!(decider.requests().is_empty());
}

#[tokio::test]
async fn a_covered_target_pauses_then_goes_on() {
    // A covered target gets one second look, then the planner does the
    // paused step and the exhausted recipe hands the final turn to it.
    let planner = Arc::new(FakeChatModel::from_json(vec![
        direct_answer("click", "Recipe button"),
        direct_answer("done", ""),
    ]));
    let decider = ScriptedDecider::new(vec![covered(), covered()]);
    let mut policy = ReplayPolicy::new(
        planner.clone(),
        decider.clone(),
        Some(recipe("same", vec![recipe_step("Recipe button", false)])),
        Box::new(DirectPolicy::new(planner.clone())),
    );
    let frame = frame(0);
    let ledger = Ledger::new();
    let recorder = FakeRecorder::default();
    let first = policy
        .next_step(context("same", &ledger, &frame, 0, None), &recorder)
        .await
        .unwrap();
    assert!(matches!(
        first,
        Step::Act {
            action: Action::Wait { .. },
            ..
        }
    ));
    let wait = last_from_step(&first, 0.0);
    let paused = policy
        .next_step(context("same", &ledger, &frame, 1, Some(&wait)), &recorder)
        .await
        .unwrap();
    assert_eq!(target(&paused), "Recipe button");
    let planner_last = last_from_step(&paused, 0.2);
    let second = policy
        .next_step(
            context("same", &ledger, &frame, 2, Some(&planner_last)),
            &recorder,
        )
        .await
        .unwrap();
    assert!(matches!(second, Step::Done { .. }));
    assert_eq!(planner.requests().len(), 2);
    assert_eq!(decider.requests().len(), 2);
}
