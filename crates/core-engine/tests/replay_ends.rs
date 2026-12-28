// The recipe is a head start: a doubt gets a second look and then a
// planner pause; only the safety and exhaustion cases end it for good.
#![allow(clippy::unwrap_used)]

mod common;
mod replay_support;

use std::sync::Arc;

use agent_types::{Action, ChatPart, DecisionResponse, TraceEvent};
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

/// A check doubt gets a second look, the planner does the paused step,
/// and the recipe runs the following step before handing over at exhaustion.
async fn doubt_goes_on(
    policy: &mut ReplayPolicy,
    planner: &Arc<FakeChatModel>,
    decider: &Arc<ScriptedDecider>,
    recorder: &FakeRecorder,
    current: &str,
    next: &str,
) {
    let ledger = Ledger::new();
    let frame = frame(0);
    let first = policy
        .next_step(context("same", &ledger, &frame, 0, None), recorder)
        .await
        .unwrap();
    assert!(matches!(
        first,
        Step::Act {
            action: Action::Wait { .. },
            ..
        }
    ));
    let wait = last_from_step(&first, 0.0);
    let paused = policy
        .next_step(context("same", &ledger, &frame, 1, Some(&wait)), recorder)
        .await
        .unwrap();
    assert_eq!(target(&paused), current);
    let planner_last = last_from_step(&paused, 0.2);
    let following = policy
        .next_step(
            context("same", &ledger, &frame, 2, Some(&planner_last)),
            recorder,
        )
        .await
        .unwrap();
    assert_eq!(target(&following), next);
    let recipe_last = last_from_step(&following, 0.2);
    let finished = policy
        .next_step(
            context("same", &ledger, &frame, 3, Some(&recipe_last)),
            recorder,
        )
        .await
        .unwrap();
    assert!(matches!(finished, Step::Done { .. }));
    assert_eq!(planner.requests().len(), 2);
    assert_eq!(decider.requests().len(), 3);
}

#[tokio::test]
async fn a_target_that_is_not_visible_pauses_then_goes_on() {
    let (planner, decider, mut policy) = direct_policy(
        vec![
            direct_answer("click", "First button"),
            direct_answer("done", ""),
        ],
        vec![stop(), stop(), pass()],
        clicks(&["First button", "Second button"]),
    );
    let recorder = FakeRecorder::default();
    doubt_goes_on(
        &mut policy,
        &planner,
        &decider,
        &recorder,
        "First button",
        "Second button",
    )
    .await;
    assert!(escalations(&recorder).contains(&"second_look (target_not_visible)".into()));
    assert!(escalations(&recorder).contains(&"pause: target_not_visible".into()));
}

#[tokio::test]
async fn a_covered_target_pauses_then_goes_on() {
    let (planner, decider, mut policy) = direct_policy(
        vec![
            direct_answer("click", "First button"),
            direct_answer("done", ""),
        ],
        vec![covered(), covered(), pass()],
        clicks(&["First button", "Second button"]),
    );
    let recorder = FakeRecorder::default();
    doubt_goes_on(
        &mut policy,
        &planner,
        &decider,
        &recorder,
        "First button",
        "Second button",
    )
    .await;
    assert!(escalations(&recorder).contains(&"pause: blocker (1.00)".into()));
}

#[tokio::test]
async fn a_step_that_cannot_be_located_pauses_then_goes_on() {
    // Below the place-limit visibility, an unsure place still gets a
    // second look and then a planner pause rather than being skipped.
    let (planner, decider, mut policy) = direct_policy(
        vec![
            direct_answer("click", "First button"),
            direct_answer("done", ""),
        ],
        vec![decision(0.79, 0.0, 0.0), decision(0.79, 0.0, 0.0), pass()],
        clicks(&["First button", "Second button"]),
    );
    let recorder = FakeRecorder::default();
    doubt_goes_on(
        &mut policy,
        &planner,
        &decider,
        &recorder,
        "First button",
        "Second button",
    )
    .await;
    assert!(escalations(&recorder).contains(&"pause: low_location_confidence (0.00)".into()));
}

#[tokio::test]
async fn a_risky_step_pauses_then_goes_on() {
    let (planner, decider, mut policy) = direct_policy(
        vec![
            direct_answer("click", "Send button"),
            direct_answer("done", ""),
        ],
        vec![pass()],
        vec![
            recipe_step("Send button", true),
            recipe_step("Next button", false),
        ],
    );
    let recorder = FakeRecorder::default();
    let ledger = Ledger::new();
    let frame = frame(0);
    let paused = policy
        .next_step(context("same", &ledger, &frame, 0, None), &recorder)
        .await
        .unwrap();
    assert_eq!(target(&paused), "Send button");
    assert!(decider.requests().is_empty());
    assert!(escalations(&recorder).contains(&"pause: risky_step".into()));
    let planner_last = last_from_step(&paused, 0.2);
    let following = policy
        .next_step(
            context("same", &ledger, &frame, 1, Some(&planner_last)),
            &recorder,
        )
        .await
        .unwrap();
    assert_eq!(target(&following), "Next button");
    let recipe_last = last_from_step(&following, 0.2);
    let finished = policy
        .next_step(
            context("same", &ledger, &frame, 2, Some(&recipe_last)),
            &recorder,
        )
        .await
        .unwrap();
    assert!(matches!(finished, Step::Done { .. }));
    assert_eq!(planner.requests().len(), 2);
    assert_eq!(decider.requests().len(), 1);
}

#[tokio::test]
async fn a_step_that_changed_nothing_pauses_then_goes_on() {
    let (planner, decider, mut policy) = direct_policy(
        vec![
            direct_answer("click", "First button"),
            direct_answer("done", ""),
        ],
        vec![pass(), pass()],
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
    let paused = policy
        .next_step(
            context("same", &ledger, &frame, 1, Some(&unchanged)),
            &recorder,
        )
        .await
        .unwrap();
    assert_eq!(target(&paused), "First button");
    assert!(escalations(&recorder).contains(&"pause: action_changed_nothing".into()));
    let planner_last = last_from_step(&paused, 0.2);
    let following = policy
        .next_step(
            context("same", &ledger, &frame, 2, Some(&planner_last)),
            &recorder,
        )
        .await
        .unwrap();
    assert_eq!(target(&following), "Second button");
    let recipe_last = last_from_step(&following, 0.2);
    let finished = policy
        .next_step(
            context("same", &ledger, &frame, 3, Some(&recipe_last)),
            &recorder,
        )
        .await
        .unwrap();
    assert!(matches!(finished, Step::Done { .. }));
    assert_eq!(planner.requests().len(), 2);
    assert_eq!(decider.requests().len(), 2);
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
async fn a_decider_error_ends_the_recipe_after_two_failures() {
    // The first failure gets a second look; the second still ends the
    // recipe for good and never retries the refused decider step.
    let (planner, decider, mut policy) = direct_policy(
        vec![direct_answer("done", "")],
        Vec::new(),
        clicks(&["First button", "Second button"]),
    );
    let recorder = FakeRecorder::default();
    let ledger = Ledger::new();
    let frame = frame(0);
    let first = policy
        .next_step(context("same", &ledger, &frame, 0, None), &recorder)
        .await
        .unwrap();
    assert!(matches!(
        first,
        Step::Act {
            action: Action::Wait { .. },
            ..
        }
    ));
    let wait = last_from_step(&first, 0.0);
    let step = policy
        .next_step(context("same", &ledger, &frame, 1, Some(&wait)), &recorder)
        .await
        .unwrap();
    assert!(matches!(step, Step::Done { .. }));
    assert!(escalations(&recorder).contains(&"second_look (decider_error)".into()));
    assert!(escalations(&recorder).contains(&"decider_error".into()));
    assert_eq!(planner.requests().len(), 1);
    assert_eq!(decider.requests().len(), 2);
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
async fn a_normal_click_that_changes_nothing_pauses_with_a_handover() {
    let planner = Arc::new(FakeChatModel::from_json(vec![
        direct_answer("click", "First button"),
        direct_answer("done", ""),
    ]));
    let decider = ScriptedDecider::new(vec![pass(), pass()]);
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
    // A click without the quiet mark that changed nothing pauses with the
    // handover, then the planner does the paused step and the recipe goes on.
    let mut unchanged = last_action();
    unchanged.changed = 0.0;
    let frame_b = frame(20);
    let paused = policy
        .next_step(
            context("same", &ledger, &frame_b, 1, Some(&unchanged)),
            &recorder,
        )
        .await
        .unwrap();
    assert_eq!(target(&paused), "First button");
    assert!(escalations(&recorder).contains(&"pause: action_changed_nothing".into()));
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
    let planner_last = last_from_step(&paused, 0.2);
    let following = policy
        .next_step(
            context("same", &ledger, &frame_b, 2, Some(&planner_last)),
            &recorder,
        )
        .await
        .unwrap();
    assert_eq!(target(&following), "Second button");
    let recipe_last = last_from_step(&following, 0.2);
    let finished = policy
        .next_step(
            context("same", &ledger, &frame_b, 3, Some(&recipe_last)),
            &recorder,
        )
        .await
        .unwrap();
    assert!(matches!(finished, Step::Done { .. }));
}
