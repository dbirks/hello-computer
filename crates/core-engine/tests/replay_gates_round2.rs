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

fn clicks(targets: &[&str]) -> Vec<RecipeStep> {
    targets
        .iter()
        .map(|target| recipe_step(target, false))
        .collect()
}

/// A doubt gets one wait, then the planner does the paused step, and the
/// recipe checks and runs the following saved step.
async fn doubt_pause_and_go_on(
    policy: &mut ReplayPolicy,
    ledger: &Ledger,
    frame: &agent_types::Frame,
    recorder: &FakeRecorder,
) -> Step {
    let first = next(policy, context("same", ledger, frame, 0, None), recorder).await;
    assert!(matches!(
        first,
        Step::Act {
            action: Action::Wait { .. },
            ..
        }
    ));
    let wait = last_from_step(&first, 0.0);
    let paused = next(
        policy,
        context("same", ledger, frame, 1, Some(&wait)),
        recorder,
    )
    .await;
    let planner_last = last_from_step(&paused, 0.2);
    next(
        policy,
        context("same", ledger, frame, 2, Some(&planner_last)),
        recorder,
    )
    .await
}

#[tokio::test]
async fn low_location_on_click_goes_to_the_planner() {
    let doubt = decision_with_next(0.79, 0.0, 0.02, Some((0.94, 0.0, 0.99)));
    let (planner, decider, mut policy) = make_policy(
        vec![direct_answer("click", "Current button")],
        vec![doubt.clone(), doubt, pass()],
        recipe("same", clicks(&["Current button", "Next button"])),
    );
    let frame = frame(0);
    let ledger = Ledger::new();
    let recorder = FakeRecorder::default();
    let step = doubt_pause_and_go_on(&mut policy, &ledger, &frame, &recorder).await;
    assert_eq!(target(&step), "Next button");
    assert_eq!(planner.requests().len(), 1);
    assert_eq!(decider.requests().len(), 3);
}

#[tokio::test]
async fn low_location_on_fill_pauses_then_goes_on() {
    let fill = RecipeStep::new(
        RecipeAction {
            text: "hello".into(),
            ..RecipeAction::new("fill")
        },
        "Current field",
        false,
    );
    let doubt = decision_with_next(0.79, 0.0, 0.02, Some((0.94, 0.0, 0.99)));
    let mut planner_answer = direct_answer("type", "Current field");
    planner_answer["text"] = json!("hello");
    planner_answer["x"] = json!(250);
    planner_answer["y"] = json!(750);
    let (planner, decider, mut policy) = make_policy(
        vec![planner_answer],
        vec![doubt.clone(), doubt, pass()],
        recipe("same", vec![fill, recipe_step("Next button", false)]),
    );
    let frame = frame(0);
    let ledger = Ledger::new();
    let recorder = FakeRecorder::default();
    let step = doubt_pause_and_go_on(&mut policy, &ledger, &frame, &recorder).await;
    assert_eq!(target(&step), "Next button");
    assert_eq!(planner.requests().len(), 1);
    assert_eq!(decider.requests().len(), 3);
}

#[tokio::test]
async fn invisible_fill_pauses_then_goes_on() {
    let fill = RecipeStep::new(
        RecipeAction {
            text: "hello".into(),
            ..RecipeAction::new("fill")
        },
        "Current field",
        false,
    );
    let doubt = decision_with_next(0.0, 0.0, 1.0, Some((1.0, 0.0, 1.0)));
    let mut planner_answer = direct_answer("type", "Current field");
    planner_answer["text"] = json!("hello");
    planner_answer["x"] = json!(250);
    planner_answer["y"] = json!(750);
    let (planner, decider, mut policy) = make_policy(
        vec![planner_answer],
        vec![doubt.clone(), doubt, pass()],
        recipe("same", vec![fill, recipe_step("Next button", false)]),
    );
    let frame = frame(0);
    let ledger = Ledger::new();
    let recorder = FakeRecorder::default();
    let step = doubt_pause_and_go_on(&mut policy, &ledger, &frame, &recorder).await;
    assert_eq!(target(&step), "Next button");
    assert_eq!(planner.requests().len(), 1);
    assert_eq!(decider.requests().len(), 3);
}
