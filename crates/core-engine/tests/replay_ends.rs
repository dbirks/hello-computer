// The recipe is a head start: the first doubt ends it for good and the
// planner takes every turn that follows.
#![allow(clippy::unwrap_used)]

mod common;
mod replay_support;

use std::sync::Arc;

use agent_types::{ChatPart, DecisionResponse, TraceEvent};
use common::*;
use core_engine::{
    DirectPolicy, GrowingPolicy, Ledger, Policy, ReplayPolicy, Step, replay::RecipeStep,
};
use replay_support::*;
use serde_json::Value;

/// The sentence a handover request carries, exact as in `growing.rs`.
const HANDOVER_BEFORE: &str = "The last steps came from a saved recipe of a run that finished such a task. Nobody has checked yet whether the last one took effect. The screen just before it:";

fn clicks(targets: &[&str]) -> Vec<RecipeStep> {
    targets
        .iter()
        .map(|target| recipe_step(target, false))
        .collect()
}

fn three_planner_answers() -> Vec<Value> {
    vec![
        direct_answer("click", "Planner one"),
        direct_answer("click", "Planner two"),
        direct_answer("done", ""),
    ]
}

fn direct_policy(
    planner_answers: Vec<Value>,
    decider_answers: Vec<DecisionResponse>,
    steps: Vec<RecipeStep>,
) -> (Arc<FakeChatModel>, Arc<ScriptedDecider>, ReplayPolicy) {
    let planner = Arc::new(FakeChatModel::from_json(planner_answers));
    let decider = ScriptedDecider::new(decider_answers);
    let policy = ReplayPolicy::new(
        planner.clone(),
        decider.clone(),
        Some(recipe("same", steps)),
        Box::new(DirectPolicy::new(planner.clone())),
    );
    (planner, decider, policy)
}

fn escalations(recorder: &FakeRecorder) -> Vec<String> {
    recorder
        .events()
        .iter()
        .filter_map(|event| match event {
            TraceEvent::Escalation { reason, .. } => Some(reason.clone()),
            _ => None,
        })
        .collect()
}

/// The planner takes the doubt turn and the two turns after it, every
/// later answer comes from the planner, and the decider is never asked
/// again. The trace keeps the reason the recipe ended with.
async fn the_planner_keeps_the_turns(
    policy: &mut ReplayPolicy,
    planner: &Arc<FakeChatModel>,
    decider: &Arc<ScriptedDecider>,
    decider_calls: usize,
    reason: Option<&str>,
    recorder: &FakeRecorder,
) {
    let ledger = Ledger::new();
    for tick in 1..3u32 {
        let last = last_action();
        let step = policy
            .next_step(
                context("same", &ledger, &frame(0), tick, Some(&last)),
                recorder,
            )
            .await
            .unwrap();
        assert!(
            matches!(step, Step::Act { .. } | Step::Done { .. }),
            "{step:?}"
        );
    }
    assert_eq!(decider.requests().len(), decider_calls);
    assert_eq!(planner.requests().len(), 3);
    if let Some(reason) = reason {
        assert!(
            escalations(recorder).contains(&reason.to_string()),
            "the trace must keep the reason: {:?}",
            escalations(recorder)
        );
    }
}

#[tokio::test]
async fn a_target_that_is_not_visible_ends_the_recipe() {
    let (planner, decider, mut policy) = direct_policy(
        three_planner_answers(),
        vec![stop()],
        clicks(&["First button", "Second button"]),
    );
    let recorder = FakeRecorder::default();
    let ledger = Ledger::new();
    let step = policy
        .next_step(context("same", &ledger, &frame(0), 0, None), &recorder)
        .await
        .unwrap();
    assert!(matches!(step, Step::Act { .. }), "{step:?}");
    the_planner_keeps_the_turns(
        &mut policy,
        &planner,
        &decider,
        1,
        Some("target_not_visible"),
        &recorder,
    )
    .await;
}

#[tokio::test]
async fn a_covered_target_ends_the_recipe() {
    let (planner, decider, mut policy) = direct_policy(
        three_planner_answers(),
        vec![covered()],
        clicks(&["First button", "Second button"]),
    );
    let recorder = FakeRecorder::default();
    let ledger = Ledger::new();
    let step = policy
        .next_step(context("same", &ledger, &frame(0), 0, None), &recorder)
        .await
        .unwrap();
    assert!(matches!(step, Step::Act { .. }), "{step:?}");
    the_planner_keeps_the_turns(
        &mut policy,
        &planner,
        &decider,
        1,
        Some("blocker (1.00)"),
        &recorder,
    )
    .await;
}

#[tokio::test]
async fn a_step_that_cannot_be_located_ends_the_recipe() {
    // Visible and uncovered, but its place is unsure: not the clear-sight
    // case, so the recipe ends.
    let (planner, decider, mut policy) = direct_policy(
        three_planner_answers(),
        vec![decision(1.0, 0.0, 0.0)],
        clicks(&["First button", "Second button"]),
    );
    let recorder = FakeRecorder::default();
    let ledger = Ledger::new();
    let step = policy
        .next_step(context("same", &ledger, &frame(0), 0, None), &recorder)
        .await
        .unwrap();
    assert!(matches!(step, Step::Act { .. }), "{step:?}");
    the_planner_keeps_the_turns(
        &mut policy,
        &planner,
        &decider,
        1,
        Some("low_location_confidence (0.00)"),
        &recorder,
    )
    .await;
}

#[tokio::test]
async fn a_risky_step_ends_the_recipe() {
    let (planner, decider, mut policy) = direct_policy(
        three_planner_answers(),
        Vec::new(),
        vec![
            recipe_step("Send button", true),
            recipe_step("Next button", false),
        ],
    );
    let recorder = FakeRecorder::default();
    let ledger = Ledger::new();
    let step = policy
        .next_step(context("same", &ledger, &frame(0), 0, None), &recorder)
        .await
        .unwrap();
    assert!(matches!(step, Step::Act { .. }), "{step:?}");
    // The decider was never asked: the risky step ends the recipe before
    // the check.
    the_planner_keeps_the_turns(
        &mut policy,
        &planner,
        &decider,
        0,
        Some("risky_step"),
        &recorder,
    )
    .await;
}

#[tokio::test]
async fn a_step_that_changed_nothing_ends_the_recipe() {
    let (planner, decider, mut policy) = direct_policy(
        three_planner_answers(),
        vec![pass()],
        clicks(&["First button", "Second button"]),
    );
    let recorder = FakeRecorder::default();
    let ledger = Ledger::new();
    let frame = frame(0);
    let first = policy
        .next_step(context("same", &ledger, &frame, 0, None), &recorder)
        .await
        .unwrap();
    assert_eq!(target(&first), "First button");
    let mut unchanged = last_action();
    unchanged.changed = 0.0;
    let step = policy
        .next_step(
            context("same", &ledger, &frame, 1, Some(&unchanged)),
            &recorder,
        )
        .await
        .unwrap();
    assert!(matches!(step, Step::Act { .. }), "{step:?}");
    the_planner_keeps_the_turns(
        &mut policy,
        &planner,
        &decider,
        1,
        Some("action_changed_nothing"),
        &recorder,
    )
    .await;
}
#[tokio::test]
async fn an_interrupted_fill_ends_the_recipe() {
    let (planner, decider, mut policy) = direct_policy(
        three_planner_answers(),
        vec![pass()],
        clicks(&["First button", "Second button"]),
    );
    let recorder = FakeRecorder::default();
    let frame = frame(0);
    let first = policy
        .next_step(context("same", &Ledger::new(), &frame, 0, None), &recorder)
        .await
        .unwrap();
    assert_eq!(target(&first), "First button");
    // The ledger's last line says the action stopped part way.
    let mut ledger = Ledger::new();
    ledger.push("Fill interrupted: clicked the field; typed 3 of 10 characters.");
    let step = policy
        .next_step(
            context("same", &ledger, &frame, 1, Some(&last_action())),
            &recorder,
        )
        .await
        .unwrap();
    assert!(matches!(step, Step::Act { .. }), "{step:?}");
    the_planner_keeps_the_turns(
        &mut policy,
        &planner,
        &decider,
        1,
        Some("interrupted_fill"),
        &recorder,
    )
    .await;
}

#[tokio::test]
async fn a_refused_step_ends_the_recipe() {
    let (planner, decider, mut policy) = direct_policy(
        three_planner_answers(),
        vec![pass()],
        clicks(&["First button", "Second button"]),
    );
    let recorder = FakeRecorder::default();
    let ledger = Ledger::new();
    let first = policy
        .next_step(context("same", &ledger, &frame(0), 0, None), &recorder)
        .await
        .unwrap();
    assert_eq!(target(&first), "First button");
    // The engine refuses the recipe's own step: the recipe ends here.
    policy.action_refused();
    let step = policy
        .next_step(
            context("same", &ledger, &frame(0), 1, Some(&last_action())),
            &recorder,
        )
        .await
        .unwrap();
    assert!(matches!(step, Step::Act { .. }), "{step:?}");
    // A refusal adds no escalation reason of its own; the planner takes
    // the turns that follow and the decider is never asked again.
    the_planner_keeps_the_turns(&mut policy, &planner, &decider, 1, None, &recorder).await;
}

#[tokio::test]
async fn a_decider_error_ends_the_recipe() {
    // An empty script: every decide call fails.
    let (planner, decider, mut policy) = direct_policy(
        three_planner_answers(),
        Vec::new(),
        clicks(&["First button", "Second button"]),
    );
    let recorder = FakeRecorder::default();
    let ledger = Ledger::new();
    let step = policy
        .next_step(context("same", &ledger, &frame(0), 0, None), &recorder)
        .await
        .unwrap();
    assert!(matches!(step, Step::Act { .. }), "{step:?}");
    the_planner_keeps_the_turns(
        &mut policy,
        &planner,
        &decider,
        1,
        Some("decider_error"),
        &recorder,
    )
    .await;
}

#[tokio::test]
async fn a_finished_recipe_ends_with_the_planner() {
    let (planner, decider, mut policy) = direct_policy(
        three_planner_answers(),
        vec![pass()],
        clicks(&["First button"]),
    );
    let recorder = FakeRecorder::default();
    let ledger = Ledger::new();
    let first = policy
        .next_step(context("same", &ledger, &frame(0), 0, None), &recorder)
        .await
        .unwrap();
    assert_eq!(target(&first), "First button");
    let step = policy
        .next_step(
            context("same", &ledger, &frame(0), 1, Some(&last_action())),
            &recorder,
        )
        .await
        .unwrap();
    assert!(matches!(step, Step::Act { .. }), "{step:?}");
    the_planner_keeps_the_turns(
        &mut policy,
        &planner,
        &decider,
        1,
        Some("recipe_exhausted"),
        &recorder,
    )
    .await;
}

#[tokio::test]
async fn a_quiet_click_that_changes_nothing_goes_on() {
    let planner = Arc::new(FakeChatModel::from_json(vec![direct_answer("done", "")]));
    let decider = ScriptedDecider::new(vec![pass(), pass()]);
    let first = recipe_step("First button", false).with_quiet(true);
    let mut policy = ReplayPolicy::new(
        planner.clone(),
        decider.clone(),
        Some(recipe(
            "same",
            vec![first, recipe_step("Second button", false)],
        )),
        Box::new(DirectPolicy::new(planner.clone())),
    );
    let recorder = FakeRecorder::default();
    let ledger = Ledger::new();
    let frame = frame(0);
    let step = policy
        .next_step(context("same", &ledger, &frame, 0, None), &recorder)
        .await
        .unwrap();
    assert_eq!(target(&step), "First button");
    // The quiet step changed nothing again: expected, no doubt, the
    // recipe goes on and the decider checks the next step.
    let mut unchanged = last_action();
    unchanged.changed = 0.0;
    let step = policy
        .next_step(
            context("same", &ledger, &frame, 1, Some(&unchanged)),
            &recorder,
        )
        .await
        .unwrap();
    assert_eq!(target(&step), "Second button");
    assert!(
        !escalations(&recorder).contains(&"action_changed_nothing".to_string()),
        "{:?}",
        escalations(&recorder)
    );
    assert_eq!(decider.requests().len(), 2);
    // The recipe ends for good after its last step.
    let step = policy
        .next_step(
            context("same", &ledger, &frame, 2, Some(&last_action())),
            &recorder,
        )
        .await
        .unwrap();
    assert!(matches!(step, Step::Done { .. }), "{step:?}");
    assert_eq!(planner.requests().len(), 1);
    assert_eq!(decider.requests().len(), 2);
}

#[tokio::test]
async fn a_normal_click_that_changes_nothing_ends_the_recipe_with_a_handover() {
    let planner = Arc::new(FakeChatModel::from_json(three_planner_answers()));
    let decider = ScriptedDecider::new(vec![pass()]);
    let mut policy = ReplayPolicy::new(
        planner.clone(),
        decider.clone(),
        Some(recipe("same", clicks(&["First button", "Second button"]))),
        Box::new(GrowingPolicy::new(planner.clone(), 8)),
    );
    let recorder = FakeRecorder::default();
    let ledger = Ledger::new();
    let frame_a = frame(10);
    let first = policy
        .next_step(context("same", &ledger, &frame_a, 0, None), &recorder)
        .await
        .unwrap();
    assert_eq!(target(&first), "First button");
    // A click without the quiet mark that changed nothing ends the recipe.
    let mut unchanged = last_action();
    unchanged.changed = 0.0;
    let frame_b = frame(20);
    let step = policy
        .next_step(
            context("same", &ledger, &frame_b, 1, Some(&unchanged)),
            &recorder,
        )
        .await
        .unwrap();
    assert!(matches!(step, Step::Act { .. }), "{step:?}");
    assert!(escalations(&recorder).contains(&"action_changed_nothing".to_string()));
    // The first planner request carries the handover: the picture the
    // last recipe step ran on, then the picture of this turn.
    let requests = planner.requests();
    assert_eq!(requests.len(), 1);
    let parts = &requests[0].turns.last().unwrap().parts;
    assert!(parts.iter().any(|part| matches!(
        part,
        ChatPart::Text(text) if text.as_str() == HANDOVER_BEFORE
    )));
    let images: Vec<u8> = parts
        .iter()
        .filter_map(|part| match part {
            ChatPart::Image(image) => Some(image.get_pixel(0, 0).0[0]),
            _ => None,
        })
        .collect();
    assert_eq!(images, vec![10, 20]);
}
