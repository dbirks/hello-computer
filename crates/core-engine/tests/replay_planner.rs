// Test fixtures use unwrap to keep async assertions readable.
#![allow(clippy::unwrap_used)]

mod common;
mod replay_support;

use std::sync::Arc;

use agent_types::{Action, DecisionResponse};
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

fn clicks(targets: &[&str]) -> Vec<RecipeStep> {
    targets
        .iter()
        .map(|target| recipe_step(target, false))
        .collect()
}

async fn next(policy: &mut ReplayPolicy, ctx: StepContext<'_>, recorder: &FakeRecorder) -> Step {
    policy.next_step(ctx, recorder).await.unwrap()
}

#[tokio::test]
async fn planner_current_step_advances_to_the_following_recipe_step() {
    let (planner, decider, mut policy) = make_policy(
        vec![direct_answer("click", "Add to cart")],
        vec![stop_with_next(), pass()],
        recipe("same", clicks(&["Add to cart button", "Next button"])),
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
    assert_eq!(target(&first), "Add to cart");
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

#[tokio::test]
async fn planner_step_after_current_skips_earlier_recipe_steps() {
    let (planner, decider, mut policy) = make_policy(
        vec![direct_answer("click", "Second")],
        vec![stop_with_next(), pass()],
        recipe("same", clicks(&["First", "Second", "Third"])),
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
    assert_eq!(target(&second), "Third");
    assert_eq!(planner.requests().len(), 1);
    assert_eq!(decider.requests().len(), 2);
}

#[tokio::test]
async fn unrelated_planner_step_leaves_the_recipe_on_its_step() {
    let (planner, decider, mut policy) = make_policy(
        vec![direct_answer("click", "Unrelated")],
        vec![stop_with_next(), pass()],
        recipe("same", clicks(&["First", "Second"])),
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
    assert_eq!(target(&second), "First");
    assert_eq!(planner.requests().len(), 1);
    assert_eq!(decider.requests().len(), 2);
}

#[tokio::test]
async fn risky_step_done_by_planner_is_not_asked_again() {
    let (planner, decider, mut policy) = make_policy(
        vec![direct_answer("click", "Place order")],
        vec![pass()],
        recipe(
            "same",
            vec![
                recipe_step("Place order button", true),
                recipe_step("Following button", false),
            ],
        ),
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
    assert_eq!(target(&second), "Following button");
    assert_eq!(planner.requests().len(), 1);
    assert_eq!(decider.requests().len(), 1);
}

#[tokio::test]
async fn rejected_risky_step_remains_open() {
    let (planner, decider, mut policy) = make_policy(
        vec![
            direct_answer("click", "Place order"),
            direct_answer("click", "Planner retry"),
        ],
        vec![pass()],
        recipe(
            "same",
            vec![
                recipe_step("Place order button", true),
                recipe_step("Following button", false),
            ],
        ),
    );
    let frame = frame(0);
    let mut ledger = Ledger::new();
    let recorder = FakeRecorder::default();
    let first = next(
        &mut policy,
        context("same", &ledger, &frame, 0, None),
        &recorder,
    )
    .await;
    ledger.push("The user refused: click \"Place order\"");
    let last = last_from_step(&first, 0.2);
    let second = next(
        &mut policy,
        context("same", &ledger, &frame, 1, Some(&last)),
        &recorder,
    )
    .await;
    assert_eq!(target(&second), "Planner retry");
    assert_eq!(planner.requests().len(), 2);
    assert!(decider.requests().is_empty());
}

#[tokio::test]
async fn key_alternative_does_not_require_a_next_location() {
    let key = RecipeStep::new(
        RecipeAction {
            keys: "enter".into(),
            ..RecipeAction::new("key")
        },
        "Search field",
        false,
    );
    let (planner, decider, mut policy) = make_policy(
        Vec::new(),
        vec![decision_with_next(0.0, 0.0, 1.0, Some((1.0, 0.0, 0.0)))],
        recipe("same", vec![recipe_step("First button", false), key]),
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
    assert!(matches!(
        step,
        Step::Act {
            action: Action::Press { .. },
            ..
        }
    ));
    assert!(planner.requests().is_empty());
    let requests = decider.requests();
    assert!(
        requests[0]
            .questions
            .iter()
            .all(|question| question.name != "next_where")
    );
}

#[tokio::test]
async fn key_press_does_not_require_a_location() {
    let key = RecipeStep::new(
        RecipeAction {
            keys: "enter".into(),
            ..RecipeAction::new("key")
        },
        "Search field",
        false,
    );
    let (planner, decider, mut policy) = make_policy(
        Vec::new(),
        vec![decision(1.0, 0.0, 0.0)],
        recipe("same", vec![key]),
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
    assert!(matches!(
        step,
        Step::Act {
            action: Action::Press { .. },
            ..
        }
    ));
    assert!(planner.requests().is_empty());
    let requests = decider.requests();
    assert_eq!(requests.len(), 1);
    assert!(
        requests[0]
            .questions
            .iter()
            .all(|question| question.name != "where")
    );
}
