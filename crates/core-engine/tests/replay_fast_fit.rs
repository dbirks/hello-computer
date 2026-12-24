// Test fixtures use unwrap to keep async assertions readable.
#![allow(clippy::unwrap_used)]

mod common;
mod replay_support;

use std::sync::Arc;

use agent_types::{Action, DecisionResponse, TraceEvent};
use common::*;
use core_engine::replay::{RecipeAction, RecipeStep};
use core_engine::{Ledger, Policy, ReplayPolicy, Step, StepContext, replay::Recipe};
use replay_support::*;
use serde_json::{Value, json};

fn fast_policy(
    planner_answers: Vec<Value>,
    decider_answers: Vec<DecisionResponse>,
    recipe: Recipe,
) -> (Arc<FakeChatModel>, Arc<ScriptedDecider>, ReplayPolicy) {
    let planner = Arc::new(FakeChatModel::from_json(planner_answers));
    let decider = ScriptedDecider::new(decider_answers);
    let policy =
        ReplayPolicy::new(planner.clone(), decider.clone(), Some(recipe)).with_fast_fit(true);
    (planner, decider, policy)
}

async fn next(policy: &mut ReplayPolicy, ctx: StepContext<'_>, recorder: &FakeRecorder) -> Step {
    policy.next_step(ctx, recorder).await.unwrap()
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

fn system_prompt_of(request: &agent_types::ChatRequest) -> String {
    match &request.turns[0].parts[0] {
        agent_types::ChatPart::Text(text) => text.clone(),
        _ => panic!("the first turn must be text"),
    }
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

#[tokio::test]
async fn the_same_goal_needs_no_fitting_call() {
    let (planner, decider, mut policy) = fast_policy(
        vec![direct_answer("done", "")],
        vec![pass()],
        recipe("old goal", vec![recipe_step("First button", false)]),
    );
    let frame = frame(0);
    let ledger = Ledger::new();
    let recorder = FakeRecorder::default();
    // The new goal differs only in white space.
    let first = next(
        &mut policy,
        context("  old \t goal  ", &ledger, &frame, 0, None),
        &recorder,
    )
    .await;
    assert_eq!(target(&first), "First button");
    assert!(planner.requests().is_empty());
    assert_eq!(decider.requests().len(), 1);
    assert_eq!(escalations(&recorder), vec!["fit_skipped".to_string()]);
}

#[tokio::test]
async fn a_change_answer_gives_the_changed_step() {
    let old = recipe(
        "old goal",
        vec![
            recipe_step("First button", false),
            fill_step("Old field", "old"),
        ],
    );
    let (planner, decider, mut policy) = fast_policy(
        vec![
            json!({"usable": true, "change": [{"step": 2, "target": "New field", "text": "new"}]}),
            direct_answer("done", ""),
        ],
        vec![pass(), pass()],
        old,
    );
    let frame = frame(0);
    let ledger = Ledger::new();
    let recorder = FakeRecorder::default();
    let first = next(
        &mut policy,
        context("new goal", &ledger, &frame, 0, None),
        &recorder,
    )
    .await;
    assert_eq!(target(&first), "First button");
    let last = last_from_step(&first, 0.2);
    let second = next(
        &mut policy,
        context("new goal", &ledger, &frame, 1, Some(&last)),
        &recorder,
    )
    .await;
    match second {
        Step::Act {
            action: Action::Fill { text, .. },
            target,
            ..
        } => {
            assert_eq!(target, "New field");
            assert_eq!(text, "new");
        }
        other => panic!("expected a fill, got {other:?}"),
    }
    assert_eq!(planner.requests().len(), 1);
    assert_eq!(decider.requests().len(), 2);
    let fit = &planner.requests()[0];
    assert_eq!(fit.schema.as_ref().unwrap().0, "recipe_fit");
    assert!(system_prompt_of(fit).contains("one line of compact JSON"));
    assert!(
        recorder
            .events()
            .iter()
            .any(|event| matches!(event, TraceEvent::PlannerRequest { .. }))
    );
    assert!(
        recorder
            .events()
            .iter()
            .any(|event| matches!(event, TraceEvent::PlannerResponse { .. }))
    );
}

#[tokio::test]
async fn a_drop_answer_skips_the_step() {
    let (planner, decider, mut policy) = fast_policy(
        vec![
            json!({"usable": true, "drop": [1]}),
            direct_answer("done", ""),
        ],
        vec![pass()],
        // The first step echoes the old goal, so it waits for the answer
        // instead of running early.
        recipe(
            "Open the settings panel",
            vec![
                recipe_step("Settings button", false),
                recipe_step("Second button", false),
            ],
        ),
    );
    let frame = frame(0);
    let ledger = Ledger::new();
    let recorder = FakeRecorder::default();
    let first = next(
        &mut policy,
        context("new goal", &ledger, &frame, 0, None),
        &recorder,
    )
    .await;
    assert_eq!(target(&first), "Second button");
    assert_eq!(planner.requests().len(), 1);
    assert_eq!(decider.requests().len(), 1);
}

#[tokio::test]
async fn an_insert_answer_adds_a_click_before_the_step() {
    let (planner, decider, mut policy) = fast_policy(
        vec![
            json!({"usable": true, "insert": [{"before": 1, "target": "Choice option"}]}),
            direct_answer("done", ""),
        ],
        vec![pass(), pass()],
        // The old first step echoes the old goal, so it waits for the
        // answer instead of running early.
        recipe(
            "Open the settings panel",
            vec![recipe_step("Settings button", false)],
        ),
    );
    let frame = frame(0);
    let ledger = Ledger::new();
    let recorder = FakeRecorder::default();
    let first = next(
        &mut policy,
        context("new goal", &ledger, &frame, 0, None),
        &recorder,
    )
    .await;
    assert_eq!(target(&first), "Choice option");
    let last = last_from_step(&first, 0.2);
    let second = next(
        &mut policy,
        context("new goal", &ledger, &frame, 1, Some(&last)),
        &recorder,
    )
    .await;
    assert_eq!(target(&second), "Settings button");
    assert_eq!(planner.requests().len(), 1);
    assert_eq!(decider.requests().len(), 2);
}

#[tokio::test]
async fn every_invalid_answer_falls_back_to_direct() {
    let answers = vec![
        json!({"usable": true, "change": [{"step": 9, "target": "Gone"}]}),
        // A click types nothing, so its text cannot change.
        json!({"usable": true, "change": [{"step": 1, "target": "New", "text": "typed"}]}),
        json!({"usable": true, "change": [{"step": 1, "target": "New"}], "drop": [1]}),
        json!({"usable": true, "insert": [{"before": 0, "target": "Gone"}]}),
    ];
    for answer in answers {
        let (planner, decider, mut policy) = fast_policy(
            vec![answer.clone(), direct_answer("done", "")],
            Vec::new(),
            // The step echoes the old goal, so it waits for the answer
            // instead of running early.
            recipe(
                "Open the settings panel",
                vec![recipe_step("Settings button", false)],
            ),
        );
        let frame = frame(0);
        let ledger = Ledger::new();
        let recorder = FakeRecorder::default();
        let step = next(
            &mut policy,
            context("new goal", &ledger, &frame, 0, None),
            &recorder,
        )
        .await;
        assert!(matches!(step, Step::Done { .. }), "{answer}");
        assert_eq!(planner.requests().len(), 2, "{answer}");
        assert!(decider.requests().is_empty(), "{answer}");
        assert_eq!(
            escalations(&recorder),
            vec!["fit_error".to_string()],
            "{answer}"
        );
    }
}

#[tokio::test]
async fn an_unusable_answer_falls_back_to_direct() {
    let (planner, decider, mut policy) = fast_policy(
        vec![json!({"usable": false}), direct_answer("done", "")],
        Vec::new(),
        // The step echoes the old goal, so it waits for the answer
        // instead of running early.
        recipe(
            "Open the settings panel",
            vec![recipe_step("Settings button", false)],
        ),
    );
    let frame = frame(0);
    let ledger = Ledger::new();
    let recorder = FakeRecorder::default();
    let step = next(
        &mut policy,
        context("new goal", &ledger, &frame, 0, None),
        &recorder,
    )
    .await;
    assert!(matches!(step, Step::Done { .. }));
    assert_eq!(planner.requests().len(), 2);
    assert!(decider.requests().is_empty());
    assert_eq!(escalations(&recorder), vec!["fit_unusable".to_string()]);
}

#[tokio::test]
async fn with_the_option_off_a_whitespace_only_change_still_fits_the_old_way() {
    let planner = Arc::new(FakeChatModel::from_json(vec![
        json!({"usable": true, "steps": [{"from": 1, "target": "First button"}]}),
        direct_answer("done", ""),
    ]));
    let decider = ScriptedDecider::new(vec![pass()]);
    let mut policy = ReplayPolicy::new(
        planner.clone(),
        decider,
        Some(recipe("old goal", vec![recipe_step("First button", false)])),
    );
    let frame = frame(0);
    let ledger = Ledger::new();
    let recorder = FakeRecorder::default();
    let first = next(
        &mut policy,
        context("old  goal ", &ledger, &frame, 0, None),
        &recorder,
    )
    .await;
    assert_eq!(target(&first), "First button");
    let fit = &planner.requests()[0];
    assert_eq!(fit.schema.as_ref().unwrap().0, "recipe_fit");
    // The old prompt, not the short change-only one.
    assert!(!system_prompt_of(fit).contains("one line of compact JSON"));
}
