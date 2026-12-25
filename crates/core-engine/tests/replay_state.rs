// Test fixtures use unwrap to keep async assertions readable.
#![allow(clippy::unwrap_used)]

mod common;
mod replay_support;

use std::sync::Arc;

use agent_types::ChatPart;
use common::*;
use core_engine::{DirectPolicy, Ledger, Policy, ReplayPolicy, Step};
use replay_support::*;
use serde_json::json;

#[tokio::test]
async fn an_invisible_step_goes_to_the_planner_without_checking_the_next_step() {
    let planner = Arc::new(FakeChatModel::from_json(vec![direct_answer("done", "")]));
    let decider = ScriptedDecider::new(vec![decision_with_next(
        0.0,
        0.0,
        1.0,
        Some((1.0, 0.0, 1.0)),
    )]);
    let mut policy = ReplayPolicy::new(
        planner.clone(),
        decider.clone(),
        Some(recipe(
            "same",
            vec![
                recipe_step("First button", false),
                recipe_step("Second button", false),
            ],
        )),
        Box::new(DirectPolicy::new(planner.clone())),
    );
    let frame = frame(0);
    let ledger = Ledger::new();
    let recorder = FakeRecorder::default();
    let step = policy
        .next_step(context("same", &ledger, &frame, 0, None), &recorder)
        .await
        .unwrap();
    assert!(matches!(step, Step::Done { .. }));
    assert_eq!(planner.requests().len(), 1);
    let requests = decider.requests();
    assert_eq!(requests.len(), 1);
    assert!(
        requests[0]
            .questions
            .iter()
            .all(|question| !question.name.starts_with("next_"))
    );
    assert!(
        requests[0]
            .questions
            .iter()
            .all(|question| question.name != "expect")
    );
}

#[tokio::test]
async fn a_risky_recipe_step_goes_to_the_planner() {
    let planner = Arc::new(FakeChatModel::from_json(vec![direct_answer("done", "")]));
    let decider = ScriptedDecider::new(Vec::new());
    let mut policy = ReplayPolicy::new(
        planner.clone(),
        decider.clone(),
        Some(recipe("same", vec![recipe_step("Send button", true)])),
        Box::new(DirectPolicy::new(planner.clone())),
    );
    let frame = frame(0);
    let ledger = Ledger::new();
    let recorder = FakeRecorder::default();
    let step = policy
        .next_step(context("same", &ledger, &frame, 0, None), &recorder)
        .await
        .unwrap();
    assert!(matches!(step, Step::Done { .. }));
    assert_eq!(planner.requests().len(), 1);
    assert!(decider.requests().is_empty());
    assert!(recorder.events().iter().any(|event| matches!(
        event,
        agent_types::TraceEvent::Escalation { reason, .. } if reason == "risky_step"
    )));
}

#[tokio::test]
async fn three_planner_steps_in_a_row_drop_the_recipe() {
    let planner = Arc::new(FakeChatModel::from_json(vec![
        direct_answer("click", "Planner one"),
        direct_answer("click", "Planner two"),
        direct_answer("click", "Planner three"),
        direct_answer("done", ""),
    ]));
    let decider = ScriptedDecider::new(vec![stop(), stop(), stop()]);
    let mut policy = ReplayPolicy::new(
        planner.clone(),
        decider.clone(),
        Some(recipe("same", vec![recipe_step("Recipe button", false)])),
        Box::new(DirectPolicy::new(planner.clone())),
    );
    let frame = frame(0);
    let ledger = Ledger::new();
    let recorder = FakeRecorder::default();
    for tick in 0..3 {
        let last = last_action();
        policy
            .next_step(
                context("same", &ledger, &frame, tick, Some(&last)),
                &recorder,
            )
            .await
            .unwrap();
    }
    let last = last_action();
    let final_step = policy
        .next_step(context("same", &ledger, &frame, 3, Some(&last)), &recorder)
        .await
        .unwrap();
    assert!(matches!(final_step, Step::Done { .. }));
    assert_eq!(planner.requests().len(), 4);
    assert_eq!(decider.requests().len(), 3);
}

#[tokio::test]
async fn no_screen_change_falls_back_and_retries_the_unfinished_step() {
    let planner = Arc::new(FakeChatModel::from_json(vec![direct_answer(
        "click",
        "Planner button",
    )]));
    let decider = ScriptedDecider::new(vec![pass(), pass()]);
    let mut policy = ReplayPolicy::new(
        planner.clone(),
        decider.clone(),
        Some(recipe(
            "same",
            vec![
                recipe_step("First button", false),
                recipe_step("Second button", false),
            ],
        )),
        Box::new(DirectPolicy::new(planner.clone())),
    );
    let frame = frame(0);
    let ledger = Ledger::new();
    let recorder = FakeRecorder::default();
    let first = policy
        .next_step(context("same", &ledger, &frame, 0, None), &recorder)
        .await
        .unwrap();
    assert_eq!(target(&first), "First button");
    let mut unchanged = last_action();
    unchanged.changed = 0.0;
    let fallback = policy
        .next_step(
            context("same", &ledger, &frame, 1, Some(&unchanged)),
            &recorder,
        )
        .await
        .unwrap();
    assert_eq!(target(&fallback), "Planner button");
    assert_eq!(decider.requests().len(), 1);
    let changed = last_action();
    let resumed = policy
        .next_step(
            context("same", &ledger, &frame, 2, Some(&changed)),
            &recorder,
        )
        .await
        .unwrap();
    assert_eq!(target(&resumed), "Second button");
    assert_eq!(planner.requests().len(), 1);
    assert_eq!(decider.requests().len(), 2);
}

#[tokio::test]
async fn a_user_correction_drops_replay_and_restates_the_goal() {
    let planner = Arc::new(FakeChatModel::from_json(vec![
        json!({"goal": "corrected goal"}),
        direct_answer("done", ""),
    ]));
    let decider = ScriptedDecider::new(Vec::new());
    let mut policy = ReplayPolicy::new(
        planner.clone(),
        decider.clone(),
        Some(recipe("same", vec![recipe_step("Recipe button", false)])),
        Box::new(DirectPolicy::new(planner.clone())),
    );
    let frame = frame(0);
    let mut ledger = Ledger::new();
    ledger.push("UserUpdate: use the corrected goal");
    let recorder = FakeRecorder::default();
    let step = policy
        .next_step(context("same", &ledger, &frame, 0, None), &recorder)
        .await
        .unwrap();
    assert!(matches!(step, Step::Done { .. }));
    assert_eq!(planner.requests().len(), 2);
    assert!(decider.requests().is_empty());
    let requests = planner.requests();
    assert_eq!(requests[0].schema.as_ref().unwrap().0, "goal");
    match &requests[1].turns[1].parts[0] {
        ChatPart::Text(text) => assert!(text.contains("Goal now: corrected goal")),
        other => panic!("expected prompt text, got {other:?}"),
    }
}
