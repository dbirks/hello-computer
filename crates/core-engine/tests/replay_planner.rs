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

async fn next(policy: &mut ReplayPolicy, ctx: StepContext<'_>, recorder: &FakeRecorder) -> Step {
    policy.next_step(ctx, recorder).await.unwrap()
}

#[tokio::test]
async fn a_next_key_step_is_not_asked_about() {
    let key = RecipeStep::new(
        RecipeAction {
            keys: "enter".into(),
            ..RecipeAction::new("key")
        },
        "Search field",
        false,
    );
    let doubt = decision_with_next(0.0, 0.0, 1.0, Some((1.0, 0.0, 0.0)));
    let (planner, decider, mut policy) = make_policy(
        vec![direct_answer("done", "")],
        vec![doubt.clone(), doubt],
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
            action: Action::Wait { .. },
            ..
        }
    ));
    let wait = last_from_step(&step, 0.0);
    let paused = next(
        &mut policy,
        context("same", &ledger, &frame, 1, Some(&wait)),
        &recorder,
    )
    .await;
    assert!(matches!(paused, Step::Done { .. }));
    assert_eq!(planner.requests().len(), 1);
    let requests = decider.requests();
    assert_eq!(requests.len(), 2);
    assert!(
        requests[0]
            .questions
            .iter()
            .all(|question| !question.name.starts_with("next_"))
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
