// Test fixtures use unwrap to keep async assertions readable.
#![allow(clippy::unwrap_used)]

mod common;
mod replay_support;

use std::sync::Arc;

use agent_types::Action;
use common::*;
use core_engine::{
    DirectPolicy, Ledger, Policy, ReplayPolicy, Step,
    replay::{RecipeAction, RecipeStep},
};
use replay_support::*;
use serde_json::{Value, json};

fn escalations(recorder: &FakeRecorder) -> Vec<String> {
    recorder
        .events()
        .iter()
        .filter_map(|event| match event {
            agent_types::TraceEvent::Escalation { reason, .. } => Some(reason.clone()),
            _ => None,
        })
        .collect()
}

fn key_step(keys: &str, target: &str) -> RecipeStep {
    RecipeStep::new(
        RecipeAction {
            keys: keys.into(),
            ..RecipeAction::new("key")
        },
        target,
        false,
    )
}

fn typed_step(text: &str, target: &str) -> RecipeStep {
    RecipeStep::new(
        RecipeAction {
            text: text.into(),
            ..RecipeAction::new("type_at_cursor")
        },
        target,
        false,
    )
}

/// The planner answer for a key press: the combo lives in "text".
fn key_answer(keys: &str) -> Value {
    json!({
        "seen": "screen", "action": "key", "target": "", "text": keys,
        "x": 0, "y": 0, "replace": false, "submit": false, "amount": 0,
        "why_risky": "", "risky": false, "progress": ""
    })
}

/// The planner answer for typing at the cursor: a type answer at x 0, y 0
/// with the option on types where the cursor is.
fn cursor_type_answer(text: &str) -> Value {
    json!({
        "seen": "screen", "action": "type", "target": "", "text": text,
        "x": 0, "y": 0, "replace": false, "submit": false, "amount": 0,
        "why_risky": "", "risky": false, "progress": ""
    })
}

async fn next(
    policy: &mut ReplayPolicy,
    ctx: core_engine::StepContext<'_>,
    recorder: &FakeRecorder,
) -> Step {
    policy.next_step(ctx, recorder).await.unwrap()
}

#[tokio::test]
async fn a_step_without_a_target_goes_to_the_inner_policy_and_the_recipe_goes_on() {
    let planner = Arc::new(FakeChatModel::from_json(vec![
        key_answer("ctrl+s"),
        direct_answer("done", ""),
    ]));
    // The decider is asked once: about the click step the recipe goes on
    // to after the inner policy did the key press.
    let decider = ScriptedDecider::new(vec![pass()]);
    let mut policy = ReplayPolicy::new(
        planner.clone(),
        decider.clone(),
        Some(recipe(
            "same",
            vec![key_step("ctrl+s", ""), recipe_step("Next button", false)],
        )),
        Box::new(DirectPolicy::new(planner.clone())),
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
    // The small model was never asked: a key press has no target to check.
    assert!(decider.requests().is_empty());
    assert!(matches!(
        first,
        Step::Act {
            action: Action::Press { .. },
            ..
        }
    ));
    assert!(
        escalations(&recorder).contains(&"step_without_target".to_string()),
        "{:?}",
        escalations(&recorder)
    );
    // The inner policy did the saved step, so the recipe goes on at it.
    let last = last_from_step(&first, 0.2);
    let second = next(
        &mut policy,
        context("same", &ledger, &frame, 1, Some(&last)),
        &recorder,
    )
    .await;
    assert_eq!(target(&second), "Next button");
    assert_eq!(decider.requests().len(), 1);
}

#[tokio::test]
async fn typing_at_the_cursor_goes_to_the_inner_policy_and_the_recipe_goes_on() {
    let planner = Arc::new(FakeChatModel::from_json(vec![
        cursor_type_answer("hello"),
        direct_answer("done", ""),
    ]));
    // The decider is asked once: about the click step the recipe goes on
    // to after the inner policy typed at the cursor.
    let decider = ScriptedDecider::new(vec![pass()]);
    let mut policy = ReplayPolicy::new(
        planner.clone(),
        decider.clone(),
        Some(recipe(
            "same",
            vec![typed_step("hello", ""), recipe_step("Next button", false)],
        )),
        Box::new(DirectPolicy::new(planner.clone()).with_type_at_cursor(true)),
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
    // The small model was never asked: there is no target to locate.
    assert!(decider.requests().is_empty());
    match &first {
        Step::Act {
            action: Action::Type { text },
            ..
        } => assert_eq!(text, "hello"),
        other => panic!("expected typing at the cursor, got {other:?}"),
    }
    assert!(
        escalations(&recorder).contains(&"typing_at_cursor".to_string()),
        "{:?}",
        escalations(&recorder)
    );
    let last = last_from_step(&first, 0.2);
    let second = next(
        &mut policy,
        context("same", &ledger, &frame, 1, Some(&last)),
        &recorder,
    )
    .await;
    assert_eq!(target(&second), "Next button");
    assert_eq!(decider.requests().len(), 1);
}

#[tokio::test]
async fn a_targetless_step_as_the_next_step_is_never_asked_about() {
    for (label, following) in [
        ("a key press without a target", key_step("enter", "")),
        ("typing at the cursor", typed_step("hello", "")),
    ] {
        let planner = Arc::new(FakeChatModel::from_json(vec![direct_answer("done", "")]));
        let decider = ScriptedDecider::new(vec![stop()]);
        let mut policy = ReplayPolicy::new(
            planner.clone(),
            decider.clone(),
            Some(recipe(
                "same",
                vec![recipe_step("First button", false), following],
            )),
            Box::new(DirectPolicy::new(planner.clone())),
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
        // The current click failed its check, but {label} was neither asked
        // about nor skipped to: the request reads "none".
        assert!(matches!(step, Step::Done { .. }), "{label}");
        let request = &decider.requests()[0];
        assert!(
            request.state.ends_with("Next step: none"),
            "{label}: {}",
            request.state
        );
        assert!(
            request
                .questions
                .iter()
                .all(|question| !question.name.starts_with("next_")),
            "{label}: {:?}",
            request.questions
        );
        // The current step was still asked about.
        assert!(
            request
                .questions
                .iter()
                .any(|question| question.name == "visible"),
            "{label}"
        );
    }
}
