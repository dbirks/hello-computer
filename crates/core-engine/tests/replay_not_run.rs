// A click that never ran is not counted as done: a skipped planner match
// must not be confirmed by an older action that ran.
#![allow(clippy::unwrap_used)]

mod common;
mod replay_support;

use std::sync::Arc;

use common::*;
use core_engine::{DirectPolicy, Ledger, Policy, ReplayPolicy, Step};
use replay_support::*;

#[tokio::test]
async fn a_skipped_planner_match_is_not_confirmed_as_done() {
    let planner = Arc::new(FakeChatModel::from_json(vec![
        direct_answer("click", "Alpha button"),
        direct_answer("done", ""),
    ]));
    let decider = ScriptedDecider::new(vec![pass(), stop(), pass()]);
    let mut policy = ReplayPolicy::new(
        planner.clone(),
        decider.clone(),
        Some(recipe(
            "same",
            vec![
                recipe_step("Alpha button", false),
                recipe_step("Alpha button", false),
            ],
        )),
        Box::new(DirectPolicy::new(planner.clone())),
    );
    let frame = frame(0);
    let ledger = Ledger::new();
    let recorder = FakeRecorder::default();
    // The recipe runs its first step.
    let first = policy
        .next_step(context("same", &ledger, &frame, 0, None), &recorder)
        .await
        .unwrap();
    assert_eq!(target(&first), "Alpha button");
    // The decider stops the recipe, so the planner proposes "Alpha
    // button" again; it matches the second saved step and waits as
    // pending, awaiting the engine's confirmation.
    let second = policy
        .next_step(context("same", &ledger, &frame, 1, None), &recorder)
        .await
        .unwrap();
    assert_eq!(target(&second), "Alpha button");
    // The engine skips that click before it runs.
    policy.action_not_run();
    // The next turn: the engine's last action is the older click that
    // ran. It must not confirm the skipped match and carry the recipe
    // past the step that never ran; the recipe tries the second step
    // again instead.
    let ran = last_from_step(&first, 0.2);
    let third = policy
        .next_step(context("same", &ledger, &frame, 2, Some(&ran)), &recorder)
        .await
        .unwrap();
    assert!(matches!(third, Step::Act { .. }), "{third:?}");
    assert_eq!(target(&third), "Alpha button");
    // The recipe survived and checked the second step: the decider was
    // asked three times, the planner only for the fallback turn.
    assert_eq!(decider.requests().len(), 3);
    assert_eq!(planner.requests().len(), 1);
}
