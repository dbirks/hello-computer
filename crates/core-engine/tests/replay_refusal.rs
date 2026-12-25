// After a refusal the recipe must not propose the same step again: the
// step is spent and the planner takes the next turn. A look-again skip
// keeps the step, as before.
#![allow(clippy::unwrap_used)]

mod common;
mod replay_support;

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use agent_types::{ModelError, Recorder, SessionCommand, SessionEvent, SessionStatus};
use common::*;
use core_engine::{
    DirectPolicy, Engine, EngineConfig, Ledger, Policy, ReplayPolicy, Step, StepContext,
};
use replay_support::*;
use tokio::sync::{broadcast, mpsc};

/// The recipient text the tests type: never a person's name, only the
/// agent's own words read off a field.
const NAME: &str = "the team";

fn fill_step(target: &str, text: &str) -> Step {
    Step::Act {
        action: agent_types::Action::Fill {
            at: point(),
            text: text.into(),
            replace: false,
            submit: false,
        },
        target: target.into(),
        note: None,
        risk: false,
        why_risky: String::new(),
    }
}

#[tokio::test]
async fn a_refused_recipe_step_gives_the_turn_to_the_planner() {
    let planner = Arc::new(FakeChatModel::from_json(vec![direct_answer(
        "click",
        "Planner button",
    )]));
    let decider = ScriptedDecider::new(vec![pass()]);
    let mut policy = ReplayPolicy::new(
        planner.clone(),
        decider.clone(),
        Some(recipe(
            "same",
            vec![
                recipe_step("First button", false),
                recipe_step("Second button", false),
            ],
        )),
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
    assert_eq!(target(&first), "First button");
    // The engine refuses the step: the user said no to the confirmation,
    // or the recipient check refused the send.
    policy.action_refused();
    // The next turn goes to the planner, not back to the refused step.
    let changed = last_action();
    let second = policy
        .next_step(
            context("same", &ledger, &frame, 1, Some(&changed)),
            &recorder,
        )
        .await
        .unwrap();
    assert_eq!(target(&second), "Planner button");
    assert_eq!(planner.requests().len(), 1);
    // The decider was asked once: only for the first, refused step.
    assert_eq!(decider.requests().len(), 1);
}

#[tokio::test]
async fn a_refused_inner_step_keeps_the_recipe_asking_for_its_step() {
    let planner = Arc::new(FakeChatModel::from_json(vec![
        direct_answer("click", "Recipe button"),
        direct_answer("done", ""),
    ]));
    let decider = ScriptedDecider::new(vec![stop(), pass()]);
    let mut policy = ReplayPolicy::new(
        planner.clone(),
        decider.clone(),
        Some(recipe(
            "same",
            vec![
                recipe_step("Recipe button", false),
                recipe_step("Second button", false),
            ],
        )),
        Box::new(DirectPolicy::new(planner.clone())),
    );
    let frame = frame(0);
    let ledger = Ledger::new();
    let recorder = FakeRecorder::default();
    // The decider stops the recipe, so the planner proposes "Recipe
    // button", which matches the first saved step and waits as pending.
    let first = policy
        .next_step(context("same", &ledger, &frame, 0, None), &recorder)
        .await
        .unwrap();
    assert_eq!(target(&first), "Recipe button");
    // The engine refuses that inner step. The refusal is not the
    // recipe's, so the recipe does not end; the pending match is dropped
    // with the step, the way action_not_run treats it.
    policy.action_refused();
    let changed = last_action();
    let second = policy
        .next_step(
            context("same", &ledger, &frame, 1, Some(&changed)),
            &recorder,
        )
        .await
        .unwrap();
    // The recipe survived and asks for its first step again; the refused
    // proposal is not confirmed as done.
    assert_eq!(target(&second), "Recipe button");
    // The planner took only the first turn; the decider took both, the
    // second when the recipe proposed the step again.
    assert_eq!(planner.requests().len(), 1);
    assert_eq!(decider.requests().len(), 2);
}

#[tokio::test]
async fn a_look_again_skip_keeps_the_step_and_tries_it_again() {
    let planner = Arc::new(FakeChatModel::from_json(Vec::new()));
    let decider = ScriptedDecider::new(vec![pass(), pass()]);
    let mut policy = ReplayPolicy::new(
        planner.clone(),
        decider.clone(),
        Some(recipe(
            "same",
            vec![
                recipe_step("First button", false),
                recipe_step("Second button", false),
            ],
        )),
        Box::new(DirectPolicy::new(planner.clone())),
    );
    let frame = frame(0);
    let ledger = Ledger::new();
    let recorder = FakeRecorder::default();
    let first = policy
        .next_step(context("same", &ledger, &frame, 0, None), &recorder)
        .await
        .unwrap();
    assert_eq!(target(&first), "First button");
    // A look-again skip: the step did not run, but it is not spent.
    policy.action_not_run();
    let changed = last_action();
    let second = policy
        .next_step(
            context("same", &ledger, &frame, 1, Some(&changed)),
            &recorder,
        )
        .await
        .unwrap();
    // The recipe tries the same step again, as before.
    assert_eq!(target(&second), "First button");
    assert!(planner.requests().is_empty());
    assert_eq!(decider.requests().len(), 2);
}

// The engine wiring: both refusal sites report a refusal, never a skip.

fn config() -> EngineConfig {
    EngineConfig {
        check_recipient: true,
        max_ticks: 12,
        max_run_secs: 30,
        ledger_compact_threshold: 1500,
        no_progress_limit: 2,
        settle_ms: 0,
        ..EngineConfig::default()
    }
}

/// A scripted policy that counts the two reports the engine makes when a
/// step did not run, so the tests can see which one the refusal sites
/// use.
struct RefusalCounter {
    inner: ScriptedPolicy,
    refused: Arc<Mutex<usize>>,
    not_run: Arc<Mutex<usize>>,
}

impl RefusalCounter {
    fn new(steps: Vec<Result<Step, String>>) -> Self {
        Self {
            inner: ScriptedPolicy::new(steps),
            refused: Arc::new(Mutex::new(0)),
            not_run: Arc::new(Mutex::new(0)),
        }
    }
}

#[async_trait::async_trait]
impl Policy for RefusalCounter {
    fn name(&self) -> &str {
        "refusal-counter"
    }

    fn system_prompt(&self) -> &str {
        "test policy"
    }

    async fn next_step(
        &mut self,
        ctx: StepContext<'_>,
        recorder: &dyn Recorder,
    ) -> Result<Step, ModelError> {
        self.inner.next_step(ctx, recorder).await
    }

    async fn summarize(&mut self, lines: &[String]) -> Result<String, ModelError> {
        self.inner.summarize(lines).await
    }

    fn action_refused(&mut self) {
        *self.refused.lock().unwrap() += 1;
    }

    fn action_not_run(&mut self) {
        *self.not_run.lock().unwrap() += 1;
    }
}

struct Spawned {
    handle: tokio::task::JoinHandle<SessionStatus>,
    commands: mpsc::Sender<SessionCommand>,
    events: broadcast::Receiver<SessionEvent>,
}

fn spawn(
    backend: Arc<FakeBackend>,
    recorder: Arc<FakeRecorder>,
    policy: RefusalCounter,
) -> Spawned {
    let (command_tx, mut command_rx) = mpsc::channel(16);
    let (event_tx, event_rx) = broadcast::channel(128);
    let mut engine = Engine::new(backend, Box::new(policy), recorder, config());
    let handle = tokio::spawn(async move {
        engine
            .run("Email the report", &mut command_rx, &event_tx)
            .await
    });
    Spawned {
        handle,
        commands: command_tx,
        events: event_rx,
    }
}

async fn finish(handle: tokio::task::JoinHandle<SessionStatus>) -> SessionStatus {
    tokio::time::timeout(Duration::from_secs(5), handle)
        .await
        .unwrap()
        .unwrap()
}

async fn awaiting_confirmation(events: &mut broadcast::Receiver<SessionEvent>) -> String {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let SessionEvent::Status {
                status: SessionStatus::AwaitingConfirmation { question },
            } = events.recv().await.unwrap()
            {
                return question;
            }
        }
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn a_refused_send_reports_a_refusal_to_the_policy() {
    let backend = Arc::new(FakeBackend::new(0));
    let recorder = Arc::new(FakeRecorder::default());
    let policy = RefusalCounter::new(vec![
        Ok(fill_step("To field", NAME)),
        Ok(click("Send button")),
        Ok(done()),
    ]);
    let refused = policy.refused.clone();
    let not_run = policy.not_run.clone();
    let spawned = spawn(backend, recorder, policy);
    // The fill opens the bare name; the send is refused once and the
    // run goes on to done.
    let status = finish(spawned.handle).await;
    assert!(matches!(status, SessionStatus::Done { .. }));
    // The policy heard a refusal, never a skip.
    assert_eq!(*refused.lock().unwrap(), 1);
    assert_eq!(*not_run.lock().unwrap(), 0);
}

#[tokio::test]
async fn a_refused_confirmation_reports_a_refusal_to_the_policy() {
    let backend = Arc::new(FakeBackend::new(0));
    let recorder = Arc::new(FakeRecorder::default());
    let policy = RefusalCounter::new(vec![Ok(click("Send button")), Ok(done())]);
    let refused = policy.refused.clone();
    let not_run = policy.not_run.clone();
    let mut spawned = spawn(backend, recorder, policy);
    // The click on "Send button" is risky on its own words: the engine
    // asks, and the simulated user says no.
    let question = awaiting_confirmation(&mut spawned.events).await;
    assert!(question.contains("Send button"), "{question}");
    spawned
        .commands
        .send(SessionCommand::Confirm { approved: false })
        .await
        .unwrap();
    let status = finish(spawned.handle).await;
    assert!(matches!(status, SessionStatus::Done { .. }));
    // The policy heard a refusal, never a skip.
    assert_eq!(*refused.lock().unwrap(), 1);
    assert_eq!(*not_run.lock().unwrap(), 0);
}

// The default report: a policy that does not override action_refused
// must still hear about a refused step, through action_not_run, the way
// it heard about skips before action_refused existed.

/// A policy that overrides only `action_not_run`, so the default
/// `action_refused` has to report through it.
struct NotRunOnly {
    not_run: Arc<Mutex<usize>>,
}

#[async_trait::async_trait]
impl Policy for NotRunOnly {
    fn name(&self) -> &str {
        "not-run-only"
    }

    fn system_prompt(&self) -> &str {
        "test policy"
    }

    async fn next_step(
        &mut self,
        _ctx: StepContext<'_>,
        _recorder: &dyn Recorder,
    ) -> Result<Step, ModelError> {
        Ok(done())
    }

    async fn summarize(&mut self, _lines: &[String]) -> Result<String, ModelError> {
        Ok(String::new())
    }

    fn action_not_run(&mut self) {
        *self.not_run.lock().unwrap() += 1;
    }
}

#[tokio::test]
async fn a_default_refusal_is_reported_as_a_step_that_did_not_run() {
    let not_run = Arc::new(Mutex::new(0));
    let mut policy = NotRunOnly {
        not_run: Arc::clone(&not_run),
    };
    policy.action_refused();
    assert_eq!(*not_run.lock().unwrap(), 1);
}

// The replay policy splits the report by who proposed the step.

#[tokio::test]
async fn a_refused_inner_step_reaches_the_inner_policy_and_keeps_the_recipe() {
    let planner = Arc::new(FakeChatModel::from_json(Vec::new()));
    let decider = ScriptedDecider::new(vec![stop(), pass()]);
    let inner = RefusalCounter::new(vec![Ok(click("Inner button")), Ok(done())]);
    let refused = inner.refused.clone();
    let not_run = inner.not_run.clone();
    let mut policy = ReplayPolicy::new(
        planner,
        decider.clone(),
        Some(recipe("same", vec![recipe_step("Recipe button", false)])),
        Box::new(inner),
    );
    let frame = frame(0);
    let ledger = Ledger::new();
    let recorder = FakeRecorder::default();
    // The decider stops the recipe, so the inner policy takes the turn
    // and proposes its own step.
    let first = policy
        .next_step(context("same", &ledger, &frame, 0, None), &recorder)
        .await
        .unwrap();
    assert_eq!(target(&first), "Inner button");
    // The engine refuses that inner step.
    policy.action_refused();
    // The inner policy heard a refusal, never a skip.
    assert_eq!(*refused.lock().unwrap(), 1);
    assert_eq!(*not_run.lock().unwrap(), 0);
    // The recipe did not end: the next turn still runs the recipe, the
    // way it does after a step that did not run.
    let changed = last_action();
    let second = policy
        .next_step(
            context("same", &ledger, &frame, 1, Some(&changed)),
            &recorder,
        )
        .await
        .unwrap();
    assert_eq!(target(&second), "Recipe button");
    // The decider took both turns: the recipe is still alive.
    assert_eq!(decider.requests().len(), 2);
}

#[tokio::test]
async fn a_refused_recipe_step_ends_the_recipe_without_waking_the_inner_policy() {
    let planner = Arc::new(FakeChatModel::from_json(Vec::new()));
    let decider = ScriptedDecider::new(vec![pass()]);
    let inner = RefusalCounter::new(vec![Ok(done())]);
    let refused = inner.refused.clone();
    let not_run = inner.not_run.clone();
    let mut policy = ReplayPolicy::new(
        planner,
        decider.clone(),
        Some(recipe(
            "same",
            vec![
                recipe_step("First button", false),
                recipe_step("Second button", false),
            ],
        )),
        Box::new(inner),
    );
    let frame = frame(0);
    let ledger = Ledger::new();
    let recorder = FakeRecorder::default();
    // The recipe proposes its first step.
    let first = policy
        .next_step(context("same", &ledger, &frame, 0, None), &recorder)
        .await
        .unwrap();
    assert_eq!(target(&first), "First button");
    // The engine refuses the recipe's own step: the step is spent and
    // only the recipe ends.
    policy.action_refused();
    // The inner policy is not woken: the refusal was not its step.
    assert_eq!(*refused.lock().unwrap(), 0);
    assert_eq!(*not_run.lock().unwrap(), 0);
    // The next turn belongs to the inner policy, not the recipe.
    let changed = last_action();
    let second = policy
        .next_step(
            context("same", &ledger, &frame, 1, Some(&changed)),
            &recorder,
        )
        .await
        .unwrap();
    assert!(matches!(second, Step::Done { .. }));
    // The decider was asked once: only for the refused recipe step.
    assert_eq!(decider.requests().len(), 1);
}
