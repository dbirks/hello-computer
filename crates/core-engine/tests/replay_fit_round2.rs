// Test fixtures use unwrap to keep async assertions readable.
#![allow(clippy::unwrap_used)]

mod common;
mod replay_support;

use std::sync::Arc;

use agent_types::DecisionResponse;
use common::*;
use core_engine::{Ledger, Policy, ReplayPolicy, Step, StepContext, replay::Recipe};
use replay_support::*;
use serde_json::{Value, json};

fn make_policy(
    planner_answers: Vec<Value>,
    decider_answers: Vec<DecisionResponse>,
    recipe: Recipe,
) -> (Arc<FakeChatModel>, Arc<ScriptedDecider>, ReplayPolicy) {
    let planner = Arc::new(FakeChatModel::from_json(planner_answers));
    let decider = ScriptedDecider::new(decider_answers);
    let policy = ReplayPolicy::new(planner.clone(), decider.clone(), Some(recipe));
    (planner, decider, policy)
}

async fn next(policy: &mut ReplayPolicy, ctx: StepContext<'_>, recorder: &FakeRecorder) -> Step {
    policy.next_step(ctx, recorder).await.unwrap()
}

#[tokio::test]
async fn fit_inserts_a_choice_click_before_the_needed_step() {
    let (planner, decider, mut policy) = make_policy(
        vec![json!({
            "usable": true,
            "steps": [
                {"from": 0, "target": "Choice option"},
                {"from": 1, "target": "Next button"}
            ]
        })],
        vec![pass(), pass()],
        recipe("old", vec![recipe_step("Next button", false)]),
    );
    let frame = frame(0);
    let ledger = Ledger::new();
    let recorder = FakeRecorder::default();
    let first = next(
        &mut policy,
        context("new", &ledger, &frame, 0, None),
        &recorder,
    )
    .await;
    assert_eq!(target(&first), "Choice option");
    let last = last_from_step(&first, 0.2);
    let second = next(
        &mut policy,
        context("new", &ledger, &frame, 1, Some(&last)),
        &recorder,
    )
    .await;
    assert_eq!(target(&second), "Next button");
    assert_eq!(planner.requests().len(), 1);
    assert_eq!(decider.requests().len(), 2);
}

#[tokio::test]
async fn fit_rejects_more_than_four_inserted_clicks() {
    let inserted = (0..5)
        .map(|index| json!({"from": 0, "target": format!("Choice {index}")}))
        .collect::<Vec<_>>();
    let (planner, decider, mut policy) = make_policy(
        vec![
            json!({"usable": true, "steps": inserted}),
            direct_answer("done", ""),
        ],
        Vec::new(),
        recipe("old", vec![recipe_step("Next button", false)]),
    );
    let frame = frame(0);
    let ledger = Ledger::new();
    let recorder = FakeRecorder::default();
    let step = next(
        &mut policy,
        context("new", &ledger, &frame, 0, None),
        &recorder,
    )
    .await;
    assert!(matches!(step, Step::Done { .. }));
    assert_eq!(planner.requests().len(), 2);
    assert!(decider.requests().is_empty());
}
