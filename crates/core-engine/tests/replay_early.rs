// Test fixtures use unwrap to keep async assertions readable.
#![allow(clippy::unwrap_used)]

mod common;
mod replay_support;

use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use agent_types::{Action, ChatModel, ChatRequest, ChatResponse, ModelError, TraceEvent};
use async_trait::async_trait;
use common::*;
use core_engine::replay::{RecipeAction, RecipeStep};
use core_engine::{DirectPolicy, Ledger, Policy, ReplayPolicy, Step, StepContext};
use replay_support::*;
use serde_json::{Value, json};
use tokio::sync::Notify;

/// The fitting call sleeps this long on purpose. Every assertion about time
/// compares against it, so the early steps have a wide margin.
const FIT_DELAY: Duration = Duration::from_millis(500);

/// A planner whose fitting call is slow: it starts, says so, and answers
/// only after `FIT_DELAY`. Later calls answer from a queue. The tokio
/// `test-util` feature is not available in this workspace, so the delay is
/// real time and the assertions keep a wide margin.
struct SlowFitModel {
    started: Notify,
    requests: Mutex<Vec<ChatRequest>>,
    responses: Mutex<VecDeque<Value>>,
    fit_answer: Value,
}

impl SlowFitModel {
    fn new(fit_answer: Value, responses: Vec<Value>) -> Arc<Self> {
        Arc::new(Self {
            started: Notify::new(),
            requests: Mutex::new(Vec::new()),
            responses: Mutex::new(responses.into()),
            fit_answer,
        })
    }

    async fn wait_started(&self) {
        self.started.notified().await;
    }

    fn fit_requests(&self) -> usize {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .filter(|request| {
                request
                    .schema
                    .as_ref()
                    .is_some_and(|(name, _)| name == "recipe_fit")
            })
            .count()
    }
}

#[async_trait]
impl ChatModel for SlowFitModel {
    fn name(&self) -> &str {
        "slow-fit"
    }

    async fn complete(&self, request: ChatRequest) -> Result<ChatResponse, ModelError> {
        let is_fit = request
            .schema
            .as_ref()
            .is_some_and(|(name, _)| name == "recipe_fit");
        self.requests.lock().unwrap().push(request);
        if is_fit {
            self.started.notify_one();
            tokio::time::sleep(FIT_DELAY).await;
            return Ok(json_response(self.fit_answer.clone()));
        }
        match self.responses.lock().unwrap().pop_front() {
            Some(value) => Ok(json_response(value)),
            None => Err(ModelError::BadResponse("no fake response".into())),
        }
    }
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

fn has_event(recorder: &FakeRecorder, wanted: fn(&TraceEvent) -> bool) -> bool {
    recorder.events().iter().any(wanted)
}

#[tokio::test]
async fn a_neutral_step_runs_before_the_slow_answer() {
    let planner = SlowFitModel::new(
        json!({"usable": true, "change": [{"step": 3, "target": "New field", "text": "new"}]}),
        Vec::new(),
    );
    let decider = ScriptedDecider::new(vec![pass(), pass(), pass()]);
    let old = recipe(
        "Send the report",
        vec![
            recipe_step("Compose button", false),
            recipe_step("Drafts folder", false),
            fill_step("Old field", "old"),
        ],
    );
    let mut policy = ReplayPolicy::new(
        planner.clone(),
        decider.clone(),
        Some(old),
        Box::new(DirectPolicy::new(planner.clone())),
    );
    let frame = frame(0);
    let ledger = Ledger::new();
    let recorder = FakeRecorder::default();
    let start = Instant::now();
    // The first two steps are neutral clicks, so they run while the
    // fitting call is still in flight.
    let first = next(
        &mut policy,
        context("Send the summary", &ledger, &frame, 0, None),
        &recorder,
    )
    .await;
    assert_eq!(target(&first), "Compose button");
    let last = last_from_step(&first, 0.2);
    let second = next(
        &mut policy,
        context("Send the summary", &ledger, &frame, 1, Some(&last)),
        &recorder,
    )
    .await;
    assert_eq!(target(&second), "Drafts folder");
    // Both steps came back without waiting for the call, which needs
    // FIT_DELAY: the total time to the first action is shorter.
    assert!(
        start.elapsed() < FIT_DELAY,
        "early steps waited for the fit"
    );
    // Let the spawned task start so its request is recorded, without
    // waiting for the answer.
    planner.wait_started().await;
    assert_eq!(planner.fit_requests(), 1);
    assert!(!has_event(&recorder, |event| matches!(
        event,
        TraceEvent::PlannerResponse { .. }
    )));
    // Now the answer is ready; the third call uses it.
    let last = last_from_step(&second, 0.2);
    let third = next(
        &mut policy,
        context("Send the summary", &ledger, &frame, 2, Some(&last)),
        &recorder,
    )
    .await;
    match third {
        Step::Act {
            action: Action::Fill { text, .. },
            target,
            ..
        } => {
            assert_eq!(target, "New field");
            assert_eq!(text, "new");
        }
        other => panic!("expected the fitted fill, got {other:?}"),
    }
    assert!(start.elapsed() >= FIT_DELAY);
    assert_eq!(planner.fit_requests(), 1);
    assert_eq!(escalations(&recorder), vec!["fit_early_steps".to_string()]);
}

#[tokio::test]
async fn a_step_that_shares_a_word_with_the_old_goal_waits() {
    let planner = SlowFitModel::new(
        json!({"usable": true, "change": [{"step": 1, "target": "Archive button"}]}),
        Vec::new(),
    );
    let decider = ScriptedDecider::new(vec![pass()]);
    let mut policy = ReplayPolicy::new(
        planner.clone(),
        decider.clone(),
        Some(recipe(
            "Send the report",
            vec![recipe_step("Send button", false)],
        )),
        Box::new(DirectPolicy::new(planner.clone())),
    );
    let frame = frame(0);
    let ledger = Ledger::new();
    // The recorder goes into the spawned call; the test keeps its own
    // handle on it through the Arc.
    let recorder = Arc::new(FakeRecorder::default());
    let handle_recorder = Arc::clone(&recorder);
    let handle = tokio::spawn(async move {
        let ctx = context("Send the summary", &ledger, &frame, 0, None);
        policy.next_step(ctx, &*handle_recorder).await.unwrap()
    });
    planner.wait_started().await;
    let first = handle.await.unwrap();
    // "Send button" echoes the old goal, so it did not run early: the
    // fitted target ran after the answer arrived.
    assert_eq!(target(&first), "Archive button");
    assert_eq!(decider.requests().len(), 1);
    assert!(has_event(&recorder, |event| matches!(
        event,
        TraceEvent::PlannerResponse { .. }
    )));
}

#[tokio::test]
async fn a_conflict_drops_the_recipe() {
    let planner = SlowFitModel::new(
        json!({"usable": true, "change": [{"step": 2, "target": "Drafts folder v2"}]}),
        vec![direct_answer("done", "")],
    );
    let decider = ScriptedDecider::new(vec![pass(), pass()]);
    let old = recipe(
        "Send the report",
        vec![
            recipe_step("Compose button", false),
            recipe_step("Drafts folder", false),
            recipe_step("Archive button", false),
        ],
    );
    let mut policy = ReplayPolicy::new(
        planner.clone(),
        decider.clone(),
        Some(old),
        Box::new(DirectPolicy::new(planner.clone())),
    );
    let frame = frame(0);
    let ledger = Ledger::new();
    let recorder = FakeRecorder::default();
    let first = next(
        &mut policy,
        context("Send the summary", &ledger, &frame, 0, None),
        &recorder,
    )
    .await;
    let last = last_from_step(&first, 0.2);
    let second = next(
        &mut policy,
        context("Send the summary", &ledger, &frame, 1, Some(&last)),
        &recorder,
    )
    .await;
    assert_eq!(target(&first), "Compose button");
    assert_eq!(target(&second), "Drafts folder");
    planner.wait_started().await;
    // The answer changes a step that already ran: drop the recipe.
    let last = last_from_step(&second, 0.2);
    let third = next(
        &mut policy,
        context("Send the summary", &ledger, &frame, 2, Some(&last)),
        &recorder,
    )
    .await;
    assert!(matches!(third, Step::Done { .. }));
    assert_eq!(escalations(&recorder), vec!["fit_conflict".to_string()]);
    assert_eq!(decider.requests().len(), 2);
}

#[tokio::test]
async fn a_correction_aborts_the_fitting_call() {
    let planner = SlowFitModel::new(
        json!({"usable": true, "change": [{"step": 1, "target": "Archive button"}]}),
        vec![json!({"goal": "corrected goal"}), direct_answer("done", "")],
    );
    let decider = ScriptedDecider::new(vec![pass()]);
    let old = recipe(
        "Send the report",
        vec![
            recipe_step("Compose button", false),
            recipe_step("Drafts folder", false),
        ],
    );
    let mut policy = ReplayPolicy::new(
        planner.clone(),
        decider.clone(),
        Some(old),
        Box::new(DirectPolicy::new(planner.clone())),
    );
    let frame = frame(0);
    let ledger = Ledger::new();
    let recorder = FakeRecorder::default();
    let start = Instant::now();
    let first = next(
        &mut policy,
        context("Send the summary", &ledger, &frame, 0, None),
        &recorder,
    )
    .await;
    assert_eq!(target(&first), "Compose button");
    planner.wait_started().await;
    // The correction lands while the call runs: abort it, then go on with
    // the direct policy, as after any correction.
    let mut corrected = Ledger::new();
    corrected.push("UserUpdate: Actually, send it to Alex");
    let step = next(
        &mut policy,
        context("Send the summary", &corrected, &frame, 1, None),
        &recorder,
    )
    .await;
    assert!(matches!(step, Step::Done { .. }));
    // The aborted call needed no wait and its answer was never used: no
    // event carries the fit response. The direct policy's own calls still
    // record theirs.
    assert!(start.elapsed() < FIT_DELAY);
    assert!(!has_event(
        &recorder,
        |event| matches!(event, TraceEvent::PlannerResponse { text, .. } if text.contains("usable"))
    ));
    assert_eq!(escalations(&recorder), vec!["user_correction".to_string()]);
    assert_eq!(planner.fit_requests(), 1);
}

#[tokio::test]
async fn a_risky_step_waits_and_asks_as_usual() {
    let planner = SlowFitModel::new(
        json!({"usable": true, "change": [{"step": 1, "target": "Drafts folder"}]}),
        vec![json!({
            "seen": "screen", "action": "click", "target": "Drafts folder",
            "x": 0, "y": 0, "text": "", "replace": false, "submit": false,
            "amount": 0, "why_risky": "it empties the drafts", "risky": true,
            "progress": ""
        })],
    );
    let decider = ScriptedDecider::new(Vec::new());
    let old = recipe(
        "Send the report",
        vec![RecipeStep::new(
            RecipeAction::new("click"),
            "Drafts folder",
            true,
        )],
    );
    let mut policy = ReplayPolicy::new(
        planner.clone(),
        decider.clone(),
        Some(old),
        Box::new(DirectPolicy::new(planner.clone())),
    );
    let frame = frame(0);
    let ledger = Ledger::new();
    let recorder = FakeRecorder::default();
    let step = next(
        &mut policy,
        context("Send the summary", &ledger, &frame, 0, None),
        &recorder,
    )
    .await;
    // The risky step never ran early: the planner was asked, and the step
    // carries risk, so the engine asks for confirmation.
    match step {
        Step::Act { risk, target, .. } => {
            assert!(risk);
            assert_eq!(target, "Drafts folder");
        }
        other => panic!("expected a risky action, got {other:?}"),
    }
    assert!(decider.requests().is_empty());
    assert_eq!(planner.fit_requests(), 1);
    assert_eq!(
        escalations(&recorder),
        vec!["pause: risky_step".to_string()]
    );
}

#[tokio::test]
async fn a_dangerous_fill_waits_and_asks_as_usual() {
    // The leading fill on a target that would be risky as a click is
    // deterministically risky even without submit: it never runs early,
    // and the planner takes the turn with the risky_step reason.
    let planner = SlowFitModel::new(
        json!({"usable": true, "change": [{"step": 2, "target": "Archive folder"}]}),
        vec![direct_answer("done", "")],
    );
    let decider = ScriptedDecider::new(Vec::new());
    let old = recipe(
        "Send the report",
        vec![
            RecipeStep::new(
                RecipeAction {
                    text: "buy".into(),
                    ..RecipeAction::new("fill")
                },
                "Place order button",
                false,
            ),
            RecipeStep::new(RecipeAction::new("click"), "Drafts folder", false),
        ],
    );
    let mut policy = ReplayPolicy::new(
        planner.clone(),
        decider.clone(),
        Some(old),
        Box::new(DirectPolicy::new(planner.clone())),
    );
    let frame = frame(0);
    let ledger = Ledger::new();
    let recorder = FakeRecorder::default();
    let step = next(
        &mut policy,
        context("Send the summary", &ledger, &frame, 0, None),
        &recorder,
    )
    .await;
    assert!(matches!(step, Step::Done { .. }));
    // The early path never asked the decider about the fill.
    assert!(decider.requests().is_empty());
    assert_eq!(planner.fit_requests(), 1);
    assert_eq!(
        escalations(&recorder),
        vec!["pause: risky_step".to_string()]
    );
}

#[tokio::test]
async fn a_dropped_wait_does_not_lose_the_fitted_steps() {
    let planner = SlowFitModel::new(
        json!({"usable": true, "change": [{"step": 1, "target": "Archive button"}]}),
        Vec::new(),
    );
    let decider = ScriptedDecider::new(vec![pass()]);
    let old = recipe("Send the report", vec![recipe_step("Send button", false)]);
    let mut policy = ReplayPolicy::new(
        planner.clone(),
        decider,
        Some(old),
        Box::new(DirectPolicy::new(planner.clone())),
    );
    let frame = frame(0);
    let ledger = Ledger::new();
    let recorder = FakeRecorder::default();
    // The engine stops waiting on a pause; here a short timeout does.
    let ctx = context("Send the summary", &ledger, &frame, 0, None);
    let stopped = tokio::time::timeout(FIT_DELAY / 5, policy.next_step(ctx, &recorder)).await;
    assert!(stopped.is_err(), "the wait should have been cut short");
    let ctx = context("Send the summary", &ledger, &frame, 0, None);
    let step = next(&mut policy, ctx, &recorder).await;
    // Never "Send button", the step of the old goal.
    assert_eq!(target(&step), "Archive button");
    assert_eq!(planner.fit_requests(), 1);
}

#[tokio::test]
async fn a_step_without_a_target_never_runs_early() {
    // A plain click with no target is neutral by kind, but the small model
    // has nothing it could check about it, so it never runs while the
    // fitting call is in flight.
    let planner = SlowFitModel::new(json!({"usable": true}), vec![direct_answer("done", "")]);
    let decider = ScriptedDecider::new(Vec::new());
    let old = recipe(
        "Send the report",
        vec![
            RecipeStep::new(RecipeAction::new("click"), "", false),
            recipe_step("Archive button", false),
        ],
    );
    let mut policy = ReplayPolicy::new(
        planner.clone(),
        decider.clone(),
        Some(old),
        Box::new(DirectPolicy::new(planner.clone())),
    );
    let frame = frame(0);
    let ledger = Ledger::new();
    let recorder = FakeRecorder::default();
    let step = next(
        &mut policy,
        context("Send the summary", &ledger, &frame, 0, None),
        &recorder,
    )
    .await;
    // The decider was never asked about the targetless step: the turn
    // waited for the fitting answer, then the inner policy answered.
    assert!(decider.requests().is_empty());
    assert!(matches!(step, Step::Done { .. }));
    assert!(escalations(&recorder).contains(&"pause: step_without_target".to_string()));
}
