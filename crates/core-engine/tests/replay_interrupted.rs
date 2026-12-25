// An interrupted fill or typing stopped part way: the recipe step is not
// finished and must not be treated as done. After "Fill interrupted" or
// "Typing interrupted" on a recipe step, the next turn goes to the planner
// and the recipe resumes the way it does after every other planner turn.
#![allow(clippy::unwrap_used)]

mod common;
mod replay_support;

use std::sync::Arc;

use common::*;
use core_engine::replay::{Recipe, RecipeAction, RecipeStep};
use core_engine::{DirectPolicy, Ledger, Policy, ReplayPolicy};
use replay_support::*;

/// The recipe's first step is the fill that gets interrupted: a fill on a
/// plain field. The second step is a neutral click that is not risky, so
/// without the fix the decider would be asked about it on the next turn.
fn recipe_with_fill() -> Recipe {
    let mut fill = RecipeAction::new("fill");
    fill.text = "hello there".into();
    recipe(
        "same",
        vec![
            RecipeStep::new(fill, "Message field", false),
            recipe_step("Second button", false),
        ],
    )
}

/// Runs the recipe's first step, then feeds the ledger the way an
/// interrupted fill or typing would leave it, and checks that the next turn
/// goes to the planner instead of back to the recipe.
async fn interrupted_step_gives_the_turn_to_the_planner(interrupted_line: &str) {
    let planner = Arc::new(FakeChatModel::from_json(vec![direct_answer(
        "click",
        "Planner button",
    )]));
    let decider = ScriptedDecider::new(vec![pass()]);
    let mut policy = ReplayPolicy::new(
        planner.clone(),
        decider.clone(),
        Some(recipe_with_fill()),
        Box::new(DirectPolicy::new(planner.clone())),
    );
    let frame = frame(0);
    let ledger = Ledger::new();
    let recorder = FakeRecorder::default();
    // The recipe proposes its first step.
    let first = policy
        .next_step(context("same", &ledger, &frame, 0, None), &recorder)
        .await
        .unwrap();
    assert_eq!(target(&first), "Message field");
    // The action was interrupted part way: the ledger's last line says so.
    let interrupted = ledger_with(interrupted_line);
    let changed = last_action();
    let second = policy
        .next_step(
            context("same", &interrupted, &frame, 1, Some(&changed)),
            &recorder,
        )
        .await
        .unwrap();
    // The planner took the turn, not the recipe: the decider was asked only
    // for the first step.
    assert_eq!(target(&second), "Planner button");
    assert_eq!(planner.requests().len(), 1);
    assert_eq!(decider.requests().len(), 1);
}

#[tokio::test]
async fn an_interrupted_fill_sends_the_next_turn_to_the_planner() {
    interrupted_step_gives_the_turn_to_the_planner(
        "Fill interrupted: clicked the field; typed 3 of 10 characters.",
    )
    .await;
}

#[tokio::test]
async fn an_interrupted_typing_sends_the_next_turn_to_the_planner() {
    interrupted_step_gives_the_turn_to_the_planner("Typing interrupted after 4 of 12 characters.")
        .await;
}
