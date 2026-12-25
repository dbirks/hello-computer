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
use serde_json::{Value, json};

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

fn fill_step(target: &str, text: &str) -> RecipeStep {
    RecipeStep::new(
        RecipeAction {
            text: text.into(),
            ..RecipeAction::new("fill")
        },
        target,
        false,
    )
}

fn fill_answer(target: &str, text: &str) -> Value {
    json!({
        "seen": "screen", "action": "type", "target": target, "x": 0, "y": 0,
        "text": text, "replace": false, "submit": false, "amount": 0,
        "why_risky": "", "risky": false, "progress": ""
    })
}

#[tokio::test]
async fn planner_fill_with_overlapping_target_advances_past_saved_fill() {
    let (planner, decider, mut policy) = make_policy(
        vec![fill_answer("message body", "planner draft")],
        vec![stop_with_next(), pass()],
        recipe(
            "same",
            vec![
                fill_step("reply message body", "saved draft"),
                fill_step("Next field", "next draft"),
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
    assert_eq!(target(&first), "message body");
    let last = last_from_step(&first, 0.2);
    let second = next(
        &mut policy,
        context("same", &ledger, &frame, 1, Some(&last)),
        &recorder,
    )
    .await;
    assert_eq!(target(&second), "Next field");
    assert_eq!(planner.requests().len(), 1);
    assert_eq!(decider.requests().len(), 2);
}

#[tokio::test]
async fn same_fill_text_matches_even_with_an_unrelated_target() {
    let (planner, decider, mut policy) = make_policy(
        vec![fill_answer("Unrelated", "same draft")],
        vec![stop_with_next(), pass()],
        recipe(
            "same",
            vec![
                fill_step("reply message body", "same draft"),
                fill_step("Next field", "next draft"),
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
    assert_eq!(target(&first), "Unrelated");
    let last = last_from_step(&first, 0.2);
    let second = next(
        &mut policy,
        context("same", &ledger, &frame, 1, Some(&last)),
        &recorder,
    )
    .await;
    assert_eq!(target(&second), "Next field");
    assert_eq!(planner.requests().len(), 1);
    assert_eq!(decider.requests().len(), 2);
}
