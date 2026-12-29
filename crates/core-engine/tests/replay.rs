// Test fixtures use unwrap to keep async assertions readable.
#![allow(clippy::unwrap_used)]

mod common;
mod replay_support;

use std::sync::Arc;

use agent_types::Action;
use common::*;
use core_engine::{DirectPolicy, Ledger, Policy, ReplayPolicy, Step};
use replay_support::*;

#[tokio::test]
async fn the_same_goal_runs_the_recipe_and_the_planner_finishes() {
    // The recipe is for the goal, so it runs without any planner call;
    // only the final decision after the last saved step goes live.
    let planner = Arc::new(FakeChatModel::from_json(vec![direct_answer("done", "")]));
    let decider = ScriptedDecider::new(vec![pass()]);
    let mut policy = ReplayPolicy::new(
        decider.clone(),
        Some(recipe("same goal", vec![recipe_step("Button", false)])),
        Box::new(DirectPolicy::new(planner.clone())),
    );
    let frame = frame(0);
    let ledger = Ledger::new();
    let recorder = FakeRecorder::default();
    let first = policy
        .next_step(context("same goal", &ledger, &frame, 0, None), &recorder)
        .await
        .unwrap();
    assert_eq!(target(&first), "Button");
    assert!(planner.requests().is_empty());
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
async fn a_covered_target_pauses_then_goes_on() {
    // A covered target gets one second look, then the planner does the
    // paused step and the exhausted recipe hands the final turn to it.
    let planner = Arc::new(FakeChatModel::from_json(vec![
        direct_answer("click", "Recipe button"),
        direct_answer("done", ""),
    ]));
    let decider = ScriptedDecider::new(vec![covered(), covered()]);
    let mut policy = ReplayPolicy::new(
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
