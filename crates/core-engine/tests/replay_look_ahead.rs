// Test fixtures use unwrap to keep async assertions readable.
#![allow(clippy::unwrap_used)]

mod common;
mod replay_support;

use std::{collections::BTreeMap, sync::Arc, time::Duration};

use agent_types::{Answer, DecisionResponse, NormPoint, Usage};
use common::*;
use core_engine::replay::{Recipe, RecipeAction, RecipeStep};
use core_engine::{Ledger, Policy, ReplayPolicy, Step, StepContext};
use replay_support::*;
use serde_json::Value;

fn look_policy(
    planner_answers: Vec<Value>,
    decider_answers: Vec<DecisionResponse>,
    recipe: Recipe,
) -> (Arc<FakeChatModel>, Arc<ScriptedDecider>, ReplayPolicy) {
    let planner = Arc::new(FakeChatModel::from_json(planner_answers));
    let decider = ScriptedDecider::new(decider_answers);
    let policy =
        ReplayPolicy::new(planner.clone(), decider.clone(), Some(recipe)).with_look_ahead(true);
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

/// The second question set's answers: `Some((visible, blocker, confidence))`
/// per step beyond the first, named `s2_`, `s3_`, ...; `None` leaves that
/// step unanswered.
fn ahead_response(steps: &[Option<(f64, f64, f64)>]) -> DecisionResponse {
    let mut answers = BTreeMap::new();
    for (index, step) in steps.iter().enumerate() {
        let Some((visible, blocker, confidence)) = step else {
            continue;
        };
        let prefix = format!("s{}_", index + 2);
        answers.insert(
            format!("{prefix}visible"),
            Answer::YesNo {
                probability: *visible,
            },
        );
        answers.insert(
            format!("{prefix}blocker"),
            Answer::YesNo {
                probability: *blocker,
            },
        );
        answers.insert(
            format!("{prefix}where"),
            Answer::Locate {
                point: NormPoint::new(0.3, 0.4),
                bbox: None,
                confidence: *confidence,
            },
        );
    }
    DecisionResponse {
        answers,
        usage: Usage::default(),
        latency: Duration::ZERO,
    }
}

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

#[tokio::test]
async fn clear_sight_acts_on_a_weakly_located_target() {
    let (planner, decider, mut policy) = look_policy(
        Vec::new(),
        vec![decision(0.95, 0.0, 0.35)],
        recipe("same", vec![recipe_step("Button", false)]),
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
    assert_eq!(target(&step), "Button");
    assert!(planner.requests().is_empty());
    assert_eq!(decider.requests().len(), 1);
}

#[tokio::test]
async fn one_short_of_clear_sight_goes_to_the_planner() {
    let (planner, decider, mut policy) = look_policy(
        vec![direct_answer("done", "")],
        vec![decision(0.94, 0.0, 0.35)],
        recipe("same", vec![recipe_step("Button", false)]),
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
    assert_eq!(
        escalations(&recorder),
        vec!["low_location_confidence (0.35)".to_string()]
    );
}

#[tokio::test]
async fn clear_sight_is_only_on_with_the_option() {
    let planner = Arc::new(FakeChatModel::from_json(vec![direct_answer("done", "")]));
    let decider = ScriptedDecider::new(vec![decision(0.95, 0.0, 0.35)]);
    let mut policy = ReplayPolicy::new(
        planner.clone(),
        decider.clone(),
        Some(recipe("same", vec![recipe_step("Button", false)])),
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
    // Without the option the weak location still hands over, as today.
    assert!(matches!(step, Step::Done { .. }));
    assert_eq!(planner.requests().len(), 1);
    assert_eq!(decider.requests().len(), 1);
    assert_eq!(
        escalations(&recorder),
        vec!["low_location_confidence (0.35)".to_string()]
    );
}

#[tokio::test]
async fn an_invisible_step_looks_ahead_and_skips_to_a_clear_one() {
    let (planner, decider, mut policy) = look_policy(
        Vec::new(),
        vec![
            decision_with_next(0.0, 0.0, 1.0, Some((0.4, 0.0, 1.0))),
            ahead_response(&[Some((1.0, 0.0, 0.9))]),
            pass(),
        ],
        recipe("same", clicks(&["One", "Two", "Three", "Four"])),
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
    assert_eq!(target(&first), "Three");
    assert!(planner.requests().is_empty());
    // One extra decision call: the first check plus the look-ahead.
    assert_eq!(decider.requests().len(), 2);
    let second = &decider.requests()[1];
    assert!(
        second
            .questions
            .iter()
            .any(|question| question.name == "s2_visible")
    );
    assert!(
        second
            .questions
            .iter()
            .any(|question| question.name == "s2_blocker")
    );
    assert!(
        second
            .questions
            .iter()
            .any(|question| question.name == "s2_where")
    );
    assert!(second.state.contains("Three"));
    assert_eq!(escalations(&recorder), vec!["looked_ahead (2)".to_string()]);
    // Both skipped steps are gone: the next turn checks the step after
    // the one that ran instead.
    let last = last_action();
    let second_turn = next(
        &mut policy,
        context("same", &ledger, &frame, 1, Some(&last)),
        &recorder,
    )
    .await;
    assert_eq!(target(&second_turn), "Four");
    assert_eq!(decider.requests().len(), 3);
    assert!(planner.requests().is_empty());
}

#[tokio::test]
async fn a_typed_step_in_between_goes_to_the_planner() {
    let (planner, decider, mut policy) = look_policy(
        vec![direct_answer("done", "")],
        vec![decision_with_next(0.0, 0.0, 1.0, Some((0.4, 0.0, 1.0)))],
        recipe(
            "same",
            vec![
                recipe_step("One", false),
                fill_step("Field", "hello"),
                recipe_step("Three", false),
            ],
        ),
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
    // No second call: nothing beyond a typed step may run.
    assert_eq!(decider.requests().len(), 1);
    assert_eq!(escalations(&recorder), vec!["next_not_visible".to_string()]);
}

#[tokio::test]
async fn a_risky_step_in_between_goes_to_the_planner() {
    let (planner, decider, mut policy) = look_policy(
        vec![direct_answer("done", "")],
        vec![decision_with_next(0.0, 0.0, 1.0, Some((0.4, 0.0, 1.0)))],
        recipe(
            "same",
            vec![
                recipe_step("One", false),
                recipe_step("Two", true),
                recipe_step("Three", false),
            ],
        ),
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
    assert_eq!(escalations(&recorder), vec!["risky_step".to_string()]);
}

#[tokio::test]
async fn a_dangerous_fill_in_between_goes_to_the_planner() {
    // A fill on a target that would be risky as a click is deterministically
    // risky even without submit: neither the check nor the look-ahead may
    // skip to it, and the planner takes the turn.
    let (planner, decider, mut policy) = look_policy(
        vec![direct_answer("done", "")],
        vec![decision_with_next(0.0, 0.0, 1.0, Some((0.4, 0.0, 1.0)))],
        recipe(
            "same",
            vec![
                recipe_step("One", false),
                fill_step("Place order button", "buy"),
                recipe_step("Three", false),
            ],
        ),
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
    assert_eq!(escalations(&recorder), vec!["risky_step".to_string()]);
}

#[tokio::test]
async fn no_candidate_goes_to_the_planner_with_todays_reason() {
    let (planner, decider, mut policy) = look_policy(
        vec![direct_answer("done", "")],
        vec![
            decision_with_next(0.0, 0.0, 1.0, Some((0.3, 0.0, 1.0))),
            ahead_response(&[Some((0.5, 0.0, 1.0))]),
        ],
        recipe("same", clicks(&["One", "Two", "Three"])),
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
    // The look-ahead asked, found nothing, and the handover kept today's
    // reason.
    assert_eq!(decider.requests().len(), 2);
    assert_eq!(planner.requests().len(), 1);
    assert_eq!(escalations(&recorder), vec!["next_not_visible".to_string()]);
}

#[tokio::test]
async fn no_candidate_beyond_the_first_step_needs_no_second_call() {
    let (planner, decider, mut policy) = look_policy(
        vec![direct_answer("done", "")],
        vec![decision_with_next(0.0, 0.0, 1.0, Some((0.3, 0.0, 1.0)))],
        recipe("same", clicks(&["One", "Two"])),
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
    assert_eq!(decider.requests().len(), 1);
    assert_eq!(planner.requests().len(), 1);
    assert_eq!(escalations(&recorder), vec!["next_not_visible".to_string()]);
}

#[tokio::test]
async fn a_second_skip_needs_a_changed_screen_first() {
    let (planner, decider, mut policy) = look_policy(
        vec![direct_answer("done", "")],
        vec![
            decision_with_next(0.0, 0.0, 1.0, Some((0.4, 0.0, 1.0))),
            ahead_response(&[Some((1.0, 0.0, 0.9))]),
            decision_with_next(0.0, 0.0, 1.0, Some((0.4, 0.0, 1.0))),
        ],
        recipe("same", clicks(&["One", "Two", "Three", "Four", "Five"])),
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
    assert_eq!(target(&first), "Three");
    // No recorded action means no changed screen: the skip may not stack.
    let second = next(
        &mut policy,
        context("same", &ledger, &frame, 1, None),
        &recorder,
    )
    .await;
    assert!(matches!(second, Step::Done { .. }));
    assert_eq!(planner.requests().len(), 1);
    // The second turn ran its check but not a look-ahead call.
    assert_eq!(decider.requests().len(), 3);
    assert_eq!(
        escalations(&recorder),
        vec![
            "looked_ahead (2)".to_string(),
            "next_not_visible".to_string()
        ]
    );
}

#[tokio::test]
async fn with_the_option_off_the_run_is_unchanged() {
    let planner = Arc::new(FakeChatModel::from_json(vec![direct_answer("done", "")]));
    let decider = ScriptedDecider::new(vec![decision_with_next(
        0.0,
        0.0,
        1.0,
        Some((0.4, 0.0, 1.0)),
    )]);
    let mut policy = ReplayPolicy::new(
        planner.clone(),
        decider.clone(),
        Some(recipe("same", clicks(&["One", "Two", "Three"]))),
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
    assert_eq!(escalations(&recorder), vec!["next_not_visible".to_string()]);
}

#[tokio::test]
async fn look_ahead_works_with_fast_fit_on() {
    let planner = Arc::new(FakeChatModel::from_json(Vec::new()));
    let decider = ScriptedDecider::new(vec![
        decision_with_next(0.0, 0.0, 1.0, Some((0.4, 0.0, 1.0))),
        ahead_response(&[Some((1.0, 0.0, 0.9))]),
    ]);
    let mut policy = ReplayPolicy::new(
        planner.clone(),
        decider.clone(),
        Some(recipe("same", clicks(&["One", "Two", "Three", "Four"]))),
    )
    .with_fast_fit(true)
    .with_look_ahead(true);
    let frame = frame(0);
    let ledger = Ledger::new();
    let recorder = FakeRecorder::default();
    let step = next(
        &mut policy,
        context("same", &ledger, &frame, 0, None),
        &recorder,
    )
    .await;
    assert_eq!(target(&step), "Three");
    assert!(planner.requests().is_empty());
    assert_eq!(decider.requests().len(), 2);
    assert_eq!(
        escalations(&recorder),
        vec!["fit_skipped".to_string(), "looked_ahead (2)".to_string()]
    );
}

#[tokio::test]
async fn a_covered_or_hard_to_locate_step_is_never_passed_over() {
    // (visible, blocker, confidence) of the current step: a popup covers it;
    // or it is there, but its place is unsure.
    for current in [(0.1, 0.9, 1.0), (0.9, 0.0, 0.2)] {
        let (planner, decider, mut policy) = look_policy(
            vec![direct_answer("click", "One")],
            vec![
                decision_with_next(current.0, current.1, current.2, Some((0.4, 0.0, 1.0))),
                ahead_response(&[Some((1.0, 0.0, 0.9))]),
            ],
            recipe("same", clicks(&["One", "Two", "Three"])),
        );
        let frame = frame(0);
        let ledger = Ledger::new();
        let recorder = FakeRecorder::default();
        let ctx = context("same", &ledger, &frame, 0, None);
        let step = next(&mut policy, ctx, &recorder).await;
        assert_eq!(target(&step), "One");
        assert_eq!(planner.requests().len(), 1);
        assert_eq!(decider.requests().len(), 1);
    }
}
