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
async fn an_invisible_step_pauses_without_checking_the_next_step() {
    let doubt = decision_with_next(0.0, 0.0, 1.0, Some((1.0, 0.0, 1.0)));
    let planner = Arc::new(FakeChatModel::from_json(vec![direct_answer(
        "click",
        "First button",
    )]));
    let decider = ScriptedDecider::new(vec![doubt.clone(), doubt, pass()]);
    let mut policy = ReplayPolicy::new(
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
    assert_eq!(target(&paused), "First button");
    let planner_last = last_from_step(&paused, 0.2);
    let step = policy
        .next_step(
            context("same", &ledger, &frame, 2, Some(&planner_last)),
            &recorder,
        )
        .await
        .unwrap();
    assert_eq!(target(&step), "Second button");
    assert_eq!(planner.requests().len(), 1);
    let requests = decider.requests();
    assert_eq!(requests.len(), 3);
    assert!(requests.iter().all(|request| {
        request
            .questions
            .iter()
            .all(|question| !question.name.starts_with("next_") && question.name != "expect")
    }));
}

#[tokio::test]
async fn a_risky_recipe_step_goes_to_the_planner() {
    let planner = Arc::new(FakeChatModel::from_json(vec![
        direct_answer("click", "Send button"),
        direct_answer("done", ""),
    ]));
    let decider = ScriptedDecider::new(Vec::new());
    let mut policy = ReplayPolicy::new(
        decider.clone(),
        Some(recipe("same", vec![recipe_step("Send button", true)])),
        Box::new(DirectPolicy::new(planner.clone())),
    );
    let frame = frame(0);
    let ledger = Ledger::new();
    let recorder = FakeRecorder::default();
    let first = policy
        .next_step(context("same", &ledger, &frame, 0, None), &recorder)
        .await
        .unwrap();
    assert_eq!(target(&first), "Send button");
    assert!(decider.requests().is_empty());
    assert!(recorder.events().iter().any(|event| matches!(
        event,
        agent_types::TraceEvent::Escalation { reason, .. } if reason == "pause: risky_step"
    )));
    let planner_last = last_from_step(&first, 0.2);
    let second = policy
        .next_step(
            context("same", &ledger, &frame, 1, Some(&planner_last)),
            &recorder,
        )
        .await
        .unwrap();
    assert!(matches!(second, Step::Done { .. }));
    assert_eq!(planner.requests().len(), 2);
}

#[tokio::test]
async fn no_screen_change_pauses_then_goes_on() {
    // A step that changed nothing pauses for the planner. When the planner
    // does that step, the recipe is exhausted and the final turn goes live.
    let planner = Arc::new(FakeChatModel::from_json(vec![
        direct_answer("click", "First button"),
        direct_answer("done", ""),
    ]));
    let decider = ScriptedDecider::new(vec![pass(), pass()]);
    let mut policy = ReplayPolicy::new(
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
    let paused = policy
        .next_step(
            context("same", &ledger, &frame, 1, Some(&unchanged)),
            &recorder,
        )
        .await
        .unwrap();
    assert_eq!(target(&paused), "First button");
    assert_eq!(decider.requests().len(), 1);
    let planner_last = last_from_step(&paused, 0.2);
    let after = policy
        .next_step(
            context("same", &ledger, &frame, 2, Some(&planner_last)),
            &recorder,
        )
        .await
        .unwrap();
    assert_eq!(target(&after), "Second button");
    let recipe_last = last_from_step(&after, 0.2);
    let finished = policy
        .next_step(
            context("same", &ledger, &frame, 3, Some(&recipe_last)),
            &recorder,
        )
        .await
        .unwrap();
    assert!(matches!(finished, Step::Done { .. }));
    assert_eq!(planner.requests().len(), 2);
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

// The recipe is used for the same goal only: another goal drops it on the
// first turn, and the white-space rule decides what "same" means.

#[tokio::test]
async fn a_recipe_for_another_goal_is_not_used() {
    // The goal differs: the planner gets the first turn and every turn
    // that follows, the decider is never asked, and the trace carries one
    // other_goal escalation.
    let planner = Arc::new(FakeChatModel::from_json(vec![
        direct_answer("click", "Planner button"),
        direct_answer("done", ""),
    ]));
    let decider = ScriptedDecider::new(Vec::new());
    let mut policy = ReplayPolicy::new(
        decider.clone(),
        Some(recipe(
            "old goal",
            vec![recipe_step("Recipe button", false)],
        )),
        Box::new(DirectPolicy::new(planner.clone())),
    );
    let frame = frame(0);
    let ledger = Ledger::new();
    let recorder = FakeRecorder::default();
    let first = policy
        .next_step(context("new goal", &ledger, &frame, 0, None), &recorder)
        .await
        .unwrap();
    assert_eq!(target(&first), "Planner button");
    assert_eq!(planner.requests().len(), 1);
    assert!(decider.requests().is_empty());
    // The next turn also comes from the planner: the recipe is gone for
    // good, not only for the first turn.
    let last = last_from_step(&first, 0.2);
    let second = policy
        .next_step(
            context("new goal", &ledger, &frame, 1, Some(&last)),
            &recorder,
        )
        .await
        .unwrap();
    assert!(matches!(second, Step::Done { .. }));
    assert_eq!(planner.requests().len(), 2);
    assert!(decider.requests().is_empty());
    let escalations: Vec<(u32, String)> = recorder
        .events()
        .iter()
        .filter_map(|event| match event {
            agent_types::TraceEvent::Escalation { tick, reason } => Some((*tick, reason.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(
        escalations,
        vec![(0, "other_goal".to_string())],
        "exactly one other_goal escalation"
    );
}

#[tokio::test]
async fn the_same_goal_with_other_white_space_runs_the_recipe() {
    // Only white space differs: the recipe runs, with no planner call.
    let planner = Arc::new(FakeChatModel::from_json(vec![direct_answer("done", "")]));
    let decider = ScriptedDecider::new(vec![pass()]);
    let mut policy = ReplayPolicy::new(
        decider.clone(),
        Some(recipe(
            " send  the\treport ",
            vec![recipe_step("Recipe button", false)],
        )),
        Box::new(DirectPolicy::new(planner.clone())),
    );
    let frame = frame(0);
    let ledger = Ledger::new();
    let recorder = FakeRecorder::default();
    let first = policy
        .next_step(
            context("send the report", &ledger, &frame, 0, None),
            &recorder,
        )
        .await
        .unwrap();
    assert_eq!(target(&first), "Recipe button");
    assert!(planner.requests().is_empty());
    assert_eq!(decider.requests().len(), 1);
    assert!(
        !recorder
            .events()
            .iter()
            .any(|event| matches!(event, agent_types::TraceEvent::Escalation { .. })),
        "the same goal needs no escalation"
    );
}

#[tokio::test]
async fn a_risky_step_of_another_goal_recipe_never_runs() {
    // The recipe holds a risky step, but it is for another goal: the step
    // is never carried out and never even checked, the planner decides.
    let planner = Arc::new(FakeChatModel::from_json(vec![direct_answer(
        "click",
        "Planner button",
    )]));
    let decider = ScriptedDecider::new(Vec::new());
    let mut policy = ReplayPolicy::new(
        decider.clone(),
        Some(recipe("old goal", vec![recipe_step("Send button", true)])),
        Box::new(DirectPolicy::new(planner.clone())),
    );
    let frame = frame(0);
    let ledger = Ledger::new();
    let recorder = FakeRecorder::default();
    let first = policy
        .next_step(context("new goal", &ledger, &frame, 0, None), &recorder)
        .await
        .unwrap();
    match first {
        Step::Act { risk, target, .. } => {
            assert!(!risk, "the risky recipe step must not run");
            assert_eq!(target, "Planner button");
        }
        other => panic!("expected the planner's action, got {other:?}"),
    }
    assert!(decider.requests().is_empty());
    assert_eq!(planner.requests().len(), 1);
}
