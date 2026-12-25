// Replay check tests: the clear-sight rule, and the turn a failed check
// hands to the planner. The look-ahead skip that once jumped over steps is
// gone; a step whose target is not visible always goes to the planner.
// Test fixtures use unwrap to keep async assertions readable.
#![allow(clippy::unwrap_used)]

mod common;
mod replay_support;

use std::sync::Arc;

use agent_types::DecisionResponse;
use common::*;
use core_engine::replay::{Recipe, RecipeAction, RecipeStep};
use core_engine::{DirectPolicy, Ledger, Policy, ReplayPolicy, Step, StepContext};
use replay_support::*;
use serde_json::Value;

fn look_policy(
    planner_answers: Vec<Value>,
    decider_answers: Vec<DecisionResponse>,
    recipe: Recipe,
) -> (Arc<FakeChatModel>, Arc<ScriptedDecider>, ReplayPolicy) {
    let planner = Arc::new(FakeChatModel::from_json(planner_answers));
    let decider = ScriptedDecider::new(decider_answers);
    // The partner the recipe mechanisms are pinned with: the plain policy
    // these tests ran with before the options became the one form.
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
        vec![
            "fit_skipped".to_string(),
            "low_location_confidence (0.35)".to_string()
        ]
    );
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
    // One call: the current step is not visible and nothing may run in its
    // place, so the planner takes the turn.
    assert_eq!(decider.requests().len(), 1);
    assert_eq!(
        escalations(&recorder),
        vec!["fit_skipped".to_string(), "target_not_visible".to_string()]
    );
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
    assert_eq!(
        escalations(&recorder),
        vec!["fit_skipped".to_string(), "target_not_visible".to_string()]
    );
}
#[tokio::test]
async fn a_dangerous_fill_in_between_goes_to_the_planner() {
    // A fill on a target that would be risky as a click is deterministically
    // risky even without submit: the check never runs in its place, and the
    // planner takes the turn.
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
    assert_eq!(
        escalations(&recorder),
        vec!["fit_skipped".to_string(), "target_not_visible".to_string()]
    );
}

#[tokio::test]
async fn no_candidate_goes_to_the_planner_with_todays_reason() {
    // The current step is not visible: the planner takes the turn with the
    // reason the check gave.
    let (planner, decider, mut policy) = look_policy(
        vec![direct_answer("done", "")],
        vec![decision_with_next(0.0, 0.0, 1.0, Some((0.3, 0.0, 1.0)))],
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
    assert_eq!(decider.requests().len(), 1);
    assert_eq!(planner.requests().len(), 1);
    assert_eq!(
        escalations(&recorder),
        vec!["fit_skipped".to_string(), "target_not_visible".to_string()]
    );
}

#[tokio::test]
async fn an_invisible_step_goes_to_the_planner_even_with_a_visible_fill_later() {
    // The old look-ahead jumped over the steps before it to the first
    // clearly visible one, and a search field is always visible: the steps
    // "open the menu" and "add to queue" were dropped. Now the planner
    // takes the turn and the recipe does not advance past the steps in
    // between: the next turn checks the first step again.
    let (planner, decider, mut policy) = look_policy(
        vec![
            direct_answer("click", "Look around"),
            direct_answer("click", "Look around"),
        ],
        vec![
            decision_with_next(0.0, 0.0, 1.0, Some((0.0, 0.0, 1.0))),
            decision_with_next(0.0, 0.0, 1.0, Some((0.0, 0.0, 1.0))),
        ],
        recipe(
            "same",
            vec![
                recipe_step("Open menu", false),
                recipe_step("Add to queue", false),
                fill_step("Search field", "hat"),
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
    // The planner takes the turn; nothing may be skipped to.
    assert_eq!(target(&first), "Look around");
    assert_eq!(planner.requests().len(), 1);
    assert_eq!(decider.requests().len(), 1);
    assert!(escalations(&recorder).contains(&"target_not_visible".to_string()));
    // The recipe did not advance past the steps in between: the second
    // turn still checks the first step, never the fill on the search field.
    let second = next(
        &mut policy,
        context("same", &ledger, &frame, 1, None),
        &recorder,
    )
    .await;
    assert_eq!(target(&second), "Look around");
    assert_eq!(decider.requests().len(), 2);
    let state = &decider.requests()[1].state;
    assert!(
        state.contains("Current step: click on \"Open menu\""),
        "{state}"
    );
    assert!(!state.contains("Search field"), "{state}");
}

#[tokio::test]
async fn a_covered_or_hard_to_locate_step_is_never_passed_over() {
    // (visible, blocker, confidence) of the current step: a popup covers it;
    // or it is there, but its place is unsure. In both cases the planner
    // takes the turn.
    for current in [(0.1, 0.9, 1.0), (0.9, 0.0, 0.2)] {
        let (planner, decider, mut policy) = look_policy(
            vec![direct_answer("click", "One")],
            vec![decision_with_next(
                current.0,
                current.1,
                current.2,
                Some((0.4, 0.0, 1.0)),
            )],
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

#[tokio::test]
async fn an_invisible_mark_unread_step_is_not_passed_to_a_checkbox() {
    let checkbox = recipe_step("Mark as read checkbox", false);
    let (planner, decider, mut policy) = look_policy(
        vec![direct_answer("done", "")],
        vec![
            decision_with_next(0.66, 0.0, 1.0, Some((1.0, 0.0, 1.0))),
            pass(),
        ],
        recipe("same", vec![recipe_step("Mark as unread", false), checkbox]),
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
    assert!(matches!(first, Step::Done { .. }));
    assert_eq!(planner.requests().len(), 1);
    assert!(
        escalations(&recorder).contains(&"target_not_visible".to_string()),
        "{:?}",
        escalations(&recorder)
    );

    let second = next(
        &mut policy,
        context("same", &ledger, &frame, 1, None),
        &recorder,
    )
    .await;
    assert_eq!(target(&second), "Mark as unread");
    assert_eq!(planner.requests().len(), 1);
    assert_eq!(decider.requests().len(), 2);
    let state = &decider.requests()[1].state;
    assert!(
        state.contains("Current step: click on \"Mark as unread\""),
        "{state}"
    );
}

#[tokio::test]
async fn decider_request_only_asks_about_the_current_step() {
    let (planner, decider, mut policy) = look_policy(
        Vec::new(),
        vec![pass()],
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
    assert_eq!(target(&step), "Current button");
    assert!(planner.requests().is_empty());
    let requests = decider.requests();
    assert_eq!(requests.len(), 1);
    let names: Vec<&str> = requests[0]
        .questions
        .iter()
        .map(|question| question.name.as_str())
        .collect();
    assert_eq!(names, vec!["visible", "blocker", "where"]);
}
