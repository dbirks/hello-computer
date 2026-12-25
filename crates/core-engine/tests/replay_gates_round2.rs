// Test fixtures use unwrap to keep async assertions readable.
#![allow(clippy::unwrap_used)]

mod common;
mod replay_support;

use std::sync::Arc;

use agent_types::DecisionResponse;
use common::*;
use core_engine::{
    DirectPolicy, Ledger, Policy, ReplayPolicy, Step, StepContext,
    replay::{Recipe, RecipeAction, RecipeStep},
};
use replay_support::*;
use serde_json::Value;

fn make_policy(
    planner_answers: Vec<Value>,
    decider_answers: Vec<DecisionResponse>,
    recipe: Recipe,
) -> (Arc<FakeChatModel>, Arc<ScriptedDecider>, ReplayPolicy) {
    let planner = Arc::new(FakeChatModel::from_json(planner_answers));
    let decider = ScriptedDecider::new(decider_answers);
    let policy = ReplayPolicy::new(
        planner.clone(),
        decider.clone(),
        Some(recipe),
        Box::new(DirectPolicy::new(planner.clone())),
    );
    (planner, decider, policy)
}

async fn next(policy: &mut ReplayPolicy, ctx: StepContext<'_>, recorder: &FakeRecorder) -> Step {
    policy.next_step(ctx, recorder).await.unwrap()
}

fn clicks(targets: &[&str]) -> Vec<RecipeStep> {
    targets
        .iter()
        .map(|target| recipe_step(target, false))
        .collect()
}

#[tokio::test]
async fn low_location_on_click_goes_to_the_planner() {
    let (planner, decider, mut policy) = make_policy(
        vec![direct_answer("done", "")],
        vec![decision_with_next(0.96, 0.0, 0.02, Some((0.94, 0.0, 0.99)))],
        recipe("same", clicks(&["Current button", "Next button"])),
    );
    let frame = frame(0);
    let ledger = Ledger::new();
    let recorder = FakeRecorder::default();
    let step = next(
        &mut policy,
        context("same", &ledger, &frame, 0, None),
        &recorder,
    )
    .await;
    assert!(matches!(step, Step::Done { .. }));
    assert_eq!(planner.requests().len(), 1);
    assert_eq!(decider.requests().len(), 1);
}

#[tokio::test]
async fn low_location_on_fill_does_not_skip_to_the_next_step() {
    let fill = RecipeStep::new(
        RecipeAction {
            text: "hello".into(),
            ..RecipeAction::new("fill")
        },
        "Current field",
        false,
    );
    let (planner, decider, mut policy) = make_policy(
        vec![direct_answer("done", "")],
        vec![decision_with_next(0.96, 0.0, 0.02, Some((0.94, 0.0, 0.99)))],
        recipe("same", vec![fill, recipe_step("Next button", false)]),
    );
    let frame = frame(0);
    let ledger = Ledger::new();
    let recorder = FakeRecorder::default();
    let step = next(
        &mut policy,
        context("same", &ledger, &frame, 0, None),
        &recorder,
    )
    .await;
    assert!(matches!(step, Step::Done { .. }));
    assert_eq!(planner.requests().len(), 1);
    assert_eq!(decider.requests().len(), 1);
}

#[tokio::test]
async fn invisible_fill_does_not_skip_to_the_next_step() {
    let fill = RecipeStep::new(
        RecipeAction {
            text: "hello".into(),
            ..RecipeAction::new("fill")
        },
        "Current field",
        false,
    );
    let (planner, decider, mut policy) = make_policy(
        vec![direct_answer("done", "")],
        vec![decision_with_next(0.0, 0.0, 1.0, Some((1.0, 0.0, 1.0)))],
        recipe("same", vec![fill, recipe_step("Next button", false)]),
    );
    let frame = frame(0);
    let ledger = Ledger::new();
    let recorder = FakeRecorder::default();
    let step = next(
        &mut policy,
        context("same", &ledger, &frame, 0, None),
        &recorder,
    )
    .await;
    assert!(matches!(step, Step::Done { .. }));
    assert_eq!(planner.requests().len(), 1);
    assert_eq!(decider.requests().len(), 1);
}

#[tokio::test]
async fn planner_click_can_complete_a_double_click_recipe_step() {
    let double = RecipeStep::new(RecipeAction::new("double_click"), "Row", false);
    let (planner, decider, mut policy) = make_policy(
        vec![direct_answer("click", "Row")],
        vec![stop_with_next(), pass()],
        recipe("same", vec![double, recipe_step("Next button", false)]),
    );
    let frame = frame(0);
    let ledger = Ledger::new();
    let recorder = FakeRecorder::default();
    let first = next(
        &mut policy,
        context("same", &ledger, &frame, 0, None),
        &recorder,
    )
    .await;
    let last = last_from_step(&first, 0.2);
    let second = next(
        &mut policy,
        context("same", &ledger, &frame, 1, Some(&last)),
        &recorder,
    )
    .await;
    assert_eq!(target(&second), "Next button");
    assert_eq!(planner.requests().len(), 1);
    assert_eq!(decider.requests().len(), 2);
}
