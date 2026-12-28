// The recipe survives a doubt: a needless doubt costs one second look and
// no planner call; a real doubt pauses the recipe for one planner turn, and
// the recipe only ever goes on at the paused step or the one right after
// it. An earlier version tried to find its way back and lost its place,
// because it jumped to later steps; these tests pin the strict rule.
// Test fixtures use unwrap to keep async assertions readable.
#![allow(clippy::unwrap_used)]

mod common;
mod replay_support;

use std::sync::Arc;

use agent_types::{Action, DecisionResponse, NormPoint, TraceEvent};
use common::*;
use core_engine::{
    DirectPolicy, LastAction, Ledger, Policy, ReplayPolicy, Step, StepContext, replay::RecipeStep,
};
use replay_support::*;
use serde_json::{Value, json};

fn clicks(targets: &[&str]) -> Vec<RecipeStep> {
    targets
        .iter()
        .map(|target| recipe_step(target, false))
        .collect()
}

fn make_policy(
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

async fn next(policy: &mut ReplayPolicy, ctx: StepContext<'_>, recorder: &FakeRecorder) -> Step {
    policy.next_step(ctx, recorder).await.unwrap()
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

/// The last action of a step the engine ran, for the next turn's context.
fn ran(step: &Step, changed: f64) -> LastAction {
    last_from_step(step, changed)
}

/// The wait of one second look: about 500 ms, on the step's own target.
fn assert_wait(step: &Step, target: &str) {
    match step {
        Step::Act {
            action: Action::Wait { ms },
            target: step_target,
            ..
        } => {
            assert_eq!(*ms, 500, "the second look waits about 500 ms");
            assert_eq!(step_target, target);
        }
        other => panic!("expected the second look's wait, got {other:?}"),
    }
}

/// A planner click at a named point of the screen.
fn click_at(target: &str, x: u32, y: u32) -> Value {
    let mut answer = direct_answer("click", target);
    answer["x"] = json!(x);
    answer["y"] = json!(y);
    answer
}

#[tokio::test]
async fn a_needless_doubt_costs_one_second_look_and_no_planner_call() {
    // The check doubts the step; after the wait the fresh picture settles
    // the doubt and the recipe acts on the step. The planner is never
    // asked.
    let (planner, decider, mut policy) = make_policy(
        Vec::new(),
        vec![decision(1.0, 0.9, 1.0), pass()],
        clicks(&["First button", "Second button"]),
    );
    let recorder = FakeRecorder::default();
    let ledger = Ledger::new();
    let frame = frame(0);
    let first = next(
        &mut policy,
        context("same", &ledger, &frame, 0, None),
        &recorder,
    )
    .await;
    assert_wait(&first, "First button");
    assert!(
        planner.requests().is_empty(),
        "a needless doubt costs no planner call"
    );
    assert_eq!(decider.requests().len(), 1);
    assert_eq!(
        escalations(&recorder),
        vec![
            "fit_skipped".to_string(),
            "second_look (blocker (0.90))".to_string()
        ]
    );
    // The wait ran; the fresh picture says Go and the recipe acts.
    let wait_last = LastAction::new(Action::Wait { ms: 500 }, "First button", 0.0);
    let second = next(
        &mut policy,
        context("same", &ledger, &frame, 1, Some(&wait_last)),
        &recorder,
    )
    .await;
    assert_eq!(target(&second), "First button");
    assert_eq!(decider.requests().len(), 2);
    assert!(planner.requests().is_empty());
}

#[tokio::test]
async fn a_real_doubt_costs_one_planner_turn_and_the_recipe_goes_on() {
    // The second look also doubts: the planner takes the turn, does the
    // paused step itself, and the recipe goes on with the step after it.
    let (planner, decider, mut policy) = make_policy(
        vec![direct_answer("click", "First button")],
        vec![stop(), stop(), pass()],
        clicks(&["First button", "Second button"]),
    );
    let recorder = FakeRecorder::default();
    let ledger = Ledger::new();
    let frame = frame(0);
    let first = next(
        &mut policy,
        context("same", &ledger, &frame, 0, None),
        &recorder,
    )
    .await;
    assert_wait(&first, "First button");
    let wait_last = LastAction::new(Action::Wait { ms: 500 }, "First button", 0.0);
    let paused = next(
        &mut policy,
        context("same", &ledger, &frame, 1, Some(&wait_last)),
        &recorder,
    )
    .await;
    assert_eq!(target(&paused), "First button");
    assert_eq!(
        planner.requests().len(),
        1,
        "one planner turn for the doubt"
    );
    // The planner did the paused step: the recipe goes on with the
    // following step, and the toggle of the paused step is not done again.
    let third = next(
        &mut policy,
        context("same", &ledger, &frame, 2, Some(&ran(&paused, 0.2))),
        &recorder,
    )
    .await;
    assert_eq!(target(&third), "Second button");
    assert_eq!(decider.requests().len(), 3);
    assert_eq!(
        escalations(&recorder),
        vec![
            "fit_skipped".to_string(),
            "second_look (target_not_visible)".to_string(),
            "pause: target_not_visible".to_string(),
        ]
    );
}

#[tokio::test]
async fn the_planner_does_something_else_first_and_the_recipe_then_does_the_paused_step() {
    // The planner does an in-between action; the check asks about the
    // paused step again, this time it passes, and the recipe runs it.
    let (planner, decider, mut policy) = make_policy(
        vec![direct_answer("click", "Look around")],
        vec![stop(), stop(), pass()],
        clicks(&["First button", "Second button"]),
    );
    let recorder = FakeRecorder::default();
    let ledger = Ledger::new();
    let frame = frame(0);
    let first = next(
        &mut policy,
        context("same", &ledger, &frame, 0, None),
        &recorder,
    )
    .await;
    assert_wait(&first, "First button");
    let wait_last = LastAction::new(Action::Wait { ms: 500 }, "First button", 0.0);
    let paused = next(
        &mut policy,
        context("same", &ledger, &frame, 1, Some(&wait_last)),
        &recorder,
    )
    .await;
    assert_eq!(target(&paused), "Look around");
    let third = next(
        &mut policy,
        context("same", &ledger, &frame, 2, Some(&ran(&paused, 0.2))),
        &recorder,
    )
    .await;
    // The recipe does the paused step itself after the in-between action.
    assert_eq!(target(&third), "First button");
    assert_eq!(decider.requests().len(), 3);
    assert_eq!(planner.requests().len(), 1);
}

#[tokio::test]
async fn a_toggle_the_planner_already_pressed_is_not_pressed_again() {
    // The check doubts the toggle; the planner presses it itself, at the
    // located point but under another name. The recipe goes on with the
    // step after it and never presses the toggle again.
    let (planner, decider, mut policy) = make_policy(
        vec![click_at("The switch", 250, 750)],
        vec![decision(1.0, 0.9, 1.0), decision(1.0, 0.9, 1.0), pass()],
        vec![
            recipe_step("Notifications toggle", false),
            recipe_step("Done button", false),
        ],
    );
    let recorder = FakeRecorder::default();
    let ledger = Ledger::new();
    let frame = frame(0);
    let first = next(
        &mut policy,
        context("same", &ledger, &frame, 0, None),
        &recorder,
    )
    .await;
    assert_wait(&first, "Notifications toggle");
    let wait_last = LastAction::new(Action::Wait { ms: 500 }, "Notifications toggle", 0.0);
    let paused = next(
        &mut policy,
        context("same", &ledger, &frame, 1, Some(&wait_last)),
        &recorder,
    )
    .await;
    assert_eq!(target(&paused), "The switch");
    // The planner's click lies inside the box of the located answer grown
    // by 0.02, so it counts as the paused step even under another name.
    let third = next(
        &mut policy,
        context("same", &ledger, &frame, 2, Some(&ran(&paused, 0.2))),
        &recorder,
    )
    .await;
    assert_eq!(target(&third), "Done button");
    assert_eq!(decider.requests().len(), 3);
    assert_eq!(planner.requests().len(), 1);
}

#[tokio::test]
async fn a_planner_that_jumps_ahead_ends_the_recipe() {
    // The planner does one of the next three saved steps instead of the
    // paused one: the recipe ends for good and never follows.
    let (planner, decider, mut policy) = make_policy(
        vec![
            direct_answer("click", "Third button"),
            direct_answer("done", ""),
        ],
        vec![stop(), stop()],
        clicks(&[
            "First button",
            "Second button",
            "Third button",
            "Fourth button",
        ]),
    );
    let recorder = FakeRecorder::default();
    let ledger = Ledger::new();
    let frame = frame(0);
    let first = next(
        &mut policy,
        context("same", &ledger, &frame, 0, None),
        &recorder,
    )
    .await;
    assert_wait(&first, "First button");
    let wait_last = LastAction::new(Action::Wait { ms: 500 }, "First button", 0.0);
    let paused = next(
        &mut policy,
        context("same", &ledger, &frame, 1, Some(&wait_last)),
        &recorder,
    )
    .await;
    assert_eq!(target(&paused), "Third button");
    let third = next(
        &mut policy,
        context("same", &ledger, &frame, 2, Some(&ran(&paused, 0.2))),
        &recorder,
    )
    .await;
    assert!(matches!(third, Step::Done { .. }), "{third:?}");
    assert!(
        escalations(&recorder).contains(&"planner_went_ahead".to_string()),
        "{:?}",
        escalations(&recorder)
    );
    assert_eq!(planner.requests().len(), 2);
    assert_eq!(decider.requests().len(), 2);
}

#[tokio::test]
async fn four_planner_turns_in_one_pause_end_the_recipe() {
    // The planner does something in between on every turn: after four
    // planner turns in a row inside one pause the recipe ends for good.
    let (planner, decider, mut policy) = make_policy(
        vec![
            direct_answer("click", "Look around"),
            direct_answer("click", "Look around"),
            direct_answer("click", "Look around"),
            direct_answer("click", "Look around"),
            direct_answer("done", ""),
        ],
        vec![stop(); 10],
        clicks(&["First button", "Second button"]),
    );
    let recorder = FakeRecorder::default();
    let ledger = Ledger::new();
    let frame = frame(0);
    let first = next(
        &mut policy,
        context("same", &ledger, &frame, 0, None),
        &recorder,
    )
    .await;
    assert_wait(&first, "First button");
    let wait_last = LastAction::new(Action::Wait { ms: 500 }, "First button", 0.0);
    let mut last = wait_last;
    let mut step = next(
        &mut policy,
        context("same", &ledger, &frame, 1, Some(&last)),
        &recorder,
    )
    .await;
    for tick in 2..6u32 {
        last = ran(&step, 0.2);
        step = next(
            &mut policy,
            context("same", &ledger, &frame, tick, Some(&last)),
            &recorder,
        )
        .await;
    }
    assert!(matches!(step, Step::Done { .. }), "{step:?}");
    assert_eq!(
        planner.requests().len(),
        5,
        "four inside the pause, one after"
    );
    let pauses = escalations(&recorder)
        .iter()
        .filter(|reason| reason.starts_with("pause: "))
        .count();
    assert_eq!(pauses, 4, "one pause escalation per planner turn");
    assert!(
        escalations(&recorder).contains(&"lost_the_place".to_string()),
        "{:?}",
        escalations(&recorder)
    );
    assert_eq!(
        decider.requests().len(),
        6,
        "one recheck per turn, the last before the end"
    );
}

#[tokio::test]
async fn a_risky_step_goes_to_the_planner_and_the_recipe_goes_on_after_it() {
    // The recipe never does a risky step; the planner does it, and the
    // recipe goes on with the step after it.
    let (planner, decider, mut policy) = make_policy(
        vec![direct_answer("click", "Send button")],
        vec![pass()],
        vec![
            recipe_step("Send button", true),
            recipe_step("Next button", false),
        ],
    );
    let recorder = FakeRecorder::default();
    let ledger = Ledger::new();
    let frame = frame(0);
    let first = next(
        &mut policy,
        context("same", &ledger, &frame, 0, None),
        &recorder,
    )
    .await;
    assert_eq!(target(&first), "Send button");
    assert!(
        escalations(&recorder).contains(&"pause: risky_step".to_string()),
        "{:?}",
        escalations(&recorder)
    );
    // The decider was never asked about the risky step.
    assert_eq!(decider.requests().len(), 0);
    let second = next(
        &mut policy,
        context("same", &ledger, &frame, 1, Some(&ran(&first, 0.2))),
        &recorder,
    )
    .await;
    assert_eq!(target(&second), "Next button");
    assert_eq!(decider.requests().len(), 1);
    assert_eq!(planner.requests().len(), 1);
}

#[tokio::test]
async fn a_user_correction_during_a_pause_ends_the_recipe() {
    // A correction ends the recipe even inside a pause.
    let (planner, decider, mut policy) = make_policy(
        vec![
            direct_answer("click", "Something"),
            json!({"goal": "corrected goal"}),
            direct_answer("done", ""),
        ],
        vec![stop(), stop()],
        clicks(&["First button", "Second button"]),
    );
    let recorder = FakeRecorder::default();
    let ledger = Ledger::new();
    let frame = frame(0);
    let first = next(
        &mut policy,
        context("same", &ledger, &frame, 0, None),
        &recorder,
    )
    .await;
    assert_wait(&first, "First button");
    let wait_last = LastAction::new(Action::Wait { ms: 500 }, "First button", 0.0);
    let paused = next(
        &mut policy,
        context("same", &ledger, &frame, 1, Some(&wait_last)),
        &recorder,
    )
    .await;
    assert_eq!(target(&paused), "Something");
    // The user corrects the run while the pause is on.
    let mut corrected = Ledger::new();
    corrected.push("UserUpdate: click the other button");
    let third = next(
        &mut policy,
        context("same", &corrected, &frame, 2, Some(&ran(&paused, 0.2))),
        &recorder,
    )
    .await;
    assert!(matches!(third, Step::Done { .. }), "{third:?}");
    assert!(
        escalations(&recorder).contains(&"user_correction".to_string()),
        "{:?}",
        escalations(&recorder)
    );
    assert_eq!(decider.requests().len(), 2, "no check after the correction");
    assert_eq!(planner.requests().len(), 3, "restatement, then the planner");
}

#[tokio::test]
async fn a_planner_step_that_did_not_run_does_not_move_the_recipe() {
    // The engine skipped the planner's step: the recipe stays where it is
    // and the planner takes the turn again. When its next step finally runs
    // and matches the paused one, the recipe goes on.
    let (planner, decider, mut policy) = make_policy(
        vec![
            direct_answer("click", "Look around"),
            direct_answer("click", "First button"),
        ],
        vec![stop(), stop(), pass()],
        clicks(&["First button", "Second button"]),
    );
    let recorder = FakeRecorder::default();
    let ledger = Ledger::new();
    let frame = frame(0);
    let first = next(
        &mut policy,
        context("same", &ledger, &frame, 0, None),
        &recorder,
    )
    .await;
    assert_wait(&first, "First button");
    let wait_last = LastAction::new(Action::Wait { ms: 500 }, "First button", 0.0);
    let paused = next(
        &mut policy,
        context("same", &ledger, &frame, 1, Some(&wait_last)),
        &recorder,
    )
    .await;
    assert_eq!(target(&paused), "Look around");
    // The engine did not carry the planner's step out.
    policy.action_not_run();
    let again = next(
        &mut policy,
        context("same", &ledger, &frame, 2, Some(&wait_last)),
        &recorder,
    )
    .await;
    assert_eq!(target(&again), "First button");
    assert_eq!(decider.requests().len(), 2, "the recipe did not move");
    assert_eq!(planner.requests().len(), 2);
    // The step ran this time and matches the paused one: the recipe goes
    // on with the following step.
    let after = next(
        &mut policy,
        context("same", &ledger, &frame, 3, Some(&ran(&again, 0.2))),
        &recorder,
    )
    .await;
    assert_eq!(target(&after), "Second button");
    assert_eq!(decider.requests().len(), 3);
}

#[tokio::test]
async fn an_invisible_box_does_not_turn_a_popup_click_into_the_paused_step() {
    // The small model cannot see the target, so its location is not a
    // usable box. The planner closes a popup at that point; the recipe
    // must still check and perform the paused step itself.
    let (planner, decider, mut policy) = make_policy(
        vec![click_at("Close popup", 250, 750)],
        vec![stop(), stop(), pass()],
        clicks(&["First button", "Second button"]),
    );
    let recorder = FakeRecorder::default();
    let ledger = Ledger::new();
    let frame = frame(0);
    let first = next(
        &mut policy,
        context("same", &ledger, &frame, 0, None),
        &recorder,
    )
    .await;
    assert_wait(&first, "First button");
    let wait_last = LastAction::new(Action::Wait { ms: 500 }, "First button", 0.0);
    let paused = next(
        &mut policy,
        context("same", &ledger, &frame, 1, Some(&wait_last)),
        &recorder,
    )
    .await;
    assert_eq!(target(&paused), "Close popup");
    let third = next(
        &mut policy,
        context("same", &ledger, &frame, 2, Some(&ran(&paused, 0.2))),
        &recorder,
    )
    .await;
    assert_eq!(target(&third), "First button");
    assert_eq!(decider.requests().len(), 3);
    assert_eq!(planner.requests().len(), 1);
}

#[tokio::test]
async fn a_clearly_visible_target_acts_on_a_confidence_of_008() {
    // The place limit: visible at least 0.80 and nothing covering acts on
    // the located point however weak the confidence is.
    let (planner, decider, mut policy) = make_policy(
        Vec::new(),
        vec![decision(0.9, 0.0, 0.08)],
        clicks(&["First button"]),
    );
    let recorder = FakeRecorder::default();
    let ledger = Ledger::new();
    let step = next(
        &mut policy,
        context("same", &ledger, &frame(0), 0, None),
        &recorder,
    )
    .await;
    match &step {
        Step::Act {
            action: Action::Click { at, .. },
            target,
            ..
        } => {
            assert_eq!(target, "First button");
            assert_eq!(*at, NormPoint::new(0.25, 0.75));
        }
        other => panic!("expected the located click, got {other:?}"),
    }
    assert!(planner.requests().is_empty());
    assert_eq!(decider.requests().len(), 1);
}
