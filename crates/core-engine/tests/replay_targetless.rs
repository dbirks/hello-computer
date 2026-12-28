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
async fn a_step_without_a_target_pauses_for_the_planner() {
    let planner = Arc::new(FakeChatModel::from_json(vec![key_answer("ctrl+s")]));
    // The decider is not asked about a key press, it has no target:
    // the recipe pauses and the planner takes the turn.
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
    assert!(decider.requests().is_empty());
    assert!(matches!(
        first,
        Step::Act {
            action: Action::Press { .. },
            ..
        }
    ));
    assert!(
        escalations(&recorder).contains(&"pause: step_without_target".to_string()),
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
    // The planner did what was saved, so the recipe goes on by itself.
    assert_eq!(target(&second), "Next button");
    assert_eq!(planner.requests().len(), 1);
    assert_eq!(decider.requests().len(), 1);
}

#[tokio::test]
async fn typing_at_the_cursor_pauses_for_the_planner() {
    let planner = Arc::new(FakeChatModel::from_json(vec![cursor_type_answer("hello")]));
    // The decider is not asked about it, there is no target to find: the
    // recipe pauses and the planner takes the turn.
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
    assert!(decider.requests().is_empty());
    match &first {
        Step::Act {
            action: Action::Type { text },
            ..
        } => assert_eq!(text, "hello"),
        other => panic!("expected typing at the cursor, got {other:?}"),
    }
    assert!(
        escalations(&recorder).contains(&"pause: typing_at_cursor".to_string()),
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
    // The planner did what was saved, so the recipe goes on by itself.
    assert_eq!(target(&second), "Next button");
    assert_eq!(planner.requests().len(), 1);
    assert_eq!(decider.requests().len(), 1);
}

#[tokio::test]
async fn a_targetless_step_as_the_next_step_is_never_asked_about() {
    for (label, following) in [
        ("a key press without a target", key_step("enter", "")),
        ("typing at the cursor", typed_step("hello", "")),
    ] {
        let planner = Arc::new(FakeChatModel::from_json(vec![direct_answer("done", "")]));
        let decider = ScriptedDecider::new(vec![stop(), stop()]);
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
        // The current click gets a second look, but {label} was neither
        // asked about nor skipped to: the request reads "none".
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
        assert!(matches!(paused, Step::Done { .. }), "{label}");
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
        assert_eq!(planner.requests().len(), 1, "{label}");
        assert_eq!(decider.requests().len(), 2, "{label}");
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
