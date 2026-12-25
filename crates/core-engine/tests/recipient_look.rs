// Test assertions intentionally unwrap fake model responses and scripted
// steps; the fakes below are the only models these tests talk to.
#![allow(clippy::unwrap_used)]

mod common;

use std::{
    collections::{BTreeMap, VecDeque},
    sync::{Arc, Mutex},
    time::Duration,
};

use agent_types::{
    Action, Answer, Decider, DecisionRequest, DecisionResponse, Key, ModelError, Modifier,
    Recorder, SessionCommand, SessionEvent, SessionStatus, TakeoverEvent, TraceEvent, Usage,
};
use async_trait::async_trait;
use common::*;
use core_engine::recipient::{is_recipient_look_reason, not_sent_line, not_sent_line_stayed_open};
use core_engine::{Engine, EngineConfig, Policy, Step, StepContext};
use tokio::{
    sync::{broadcast, mpsc},
    task::JoinHandle,
};

/// The recipient text the tests type: never a person's name, only the
/// agent's own words read off a field.
const NAME: &str = "the team";
/// The exact words the look asks with, and the exact state it names.
const QUESTION: &str = "Is a list of suggested contacts open directly below the recipient field?";
const STATE: &str = "The agent typed \"the team\" into the recipient field of a new email.";

fn config(check: bool) -> EngineConfig {
    EngineConfig {
        check_recipient: check,
        max_ticks: 16,
        max_run_secs: 30,
        ledger_compact_threshold: 1500,
        no_progress_limit: 2,
        settle_ms: 0,
        ..EngineConfig::default()
    }
}

/// A decision model that answers from a script and records every request.
struct FakeDecider {
    responses: Mutex<VecDeque<Result<DecisionResponse, ModelError>>>,
    requests: Mutex<Vec<DecisionRequest>>,
}

impl FakeDecider {
    fn new(results: Vec<Result<DecisionResponse, ModelError>>) -> Arc<Self> {
        Arc::new(Self {
            responses: Mutex::new(results.into_iter().collect()),
            requests: Mutex::new(Vec::new()),
        })
    }

    fn requests(&self) -> Vec<DecisionRequest> {
        self.requests.lock().unwrap().clone()
    }
}

#[async_trait]
impl Decider for FakeDecider {
    fn name(&self) -> &str {
        "fake-decider"
    }

    async fn decide(&self, request: DecisionRequest) -> Result<DecisionResponse, ModelError> {
        self.requests.lock().unwrap().push(request);
        self.responses
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| Err(ModelError::BadResponse("no scripted answer".into())))
    }
}

/// One decider answer: a list of suggested contacts with this probability.
fn list_answer(probability: f64) -> DecisionResponse {
    DecisionResponse {
        answers: BTreeMap::from([("list".into(), Answer::YesNo { probability })]),
        usage: Usage::default(),
        latency: Duration::ZERO,
    }
}

struct Spawned {
    handle: JoinHandle<SessionStatus>,
    commands: mpsc::Sender<SessionCommand>,
    events: broadcast::Receiver<SessionEvent>,
}

fn spawn(
    backend: Arc<FakeBackend>,
    recorder: Arc<FakeRecorder>,
    policy: impl Policy + 'static,
    check: bool,
    decider: Option<Arc<dyn Decider>>,
) -> Spawned {
    let (command_tx, mut command_rx) = mpsc::channel(16);
    let (event_tx, event_rx) = broadcast::channel(128);
    let mut engine = Engine::new(backend, Box::new(policy), recorder, config(check))
        .with_recipient_decider(decider);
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

/// Runs to the end, approving any confirmation the simulated user meets.
async fn run_approving(
    handle: JoinHandle<SessionStatus>,
    commands: mpsc::Sender<SessionCommand>,
    events: &mut broadcast::Receiver<SessionEvent>,
) -> SessionStatus {
    let reached_end = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let SessionEvent::Status { status } = events.recv().await.unwrap() {
                match status {
                    SessionStatus::AwaitingConfirmation { .. } => {
                        commands
                            .send(SessionCommand::Confirm { approved: true })
                            .await
                            .unwrap();
                    }
                    SessionStatus::Done { .. }
                    | SessionStatus::Failed { .. }
                    | SessionStatus::NeedsUser { .. }
                    | SessionStatus::Cancelled => break,
                    _ => {}
                }
            }
        }
    })
    .await;
    assert!(reached_end.is_ok(), "the run never reached an end");
    tokio::time::timeout(Duration::from_secs(5), handle)
        .await
        .unwrap()
        .unwrap()
}

fn refusal_lines(recorder: &FakeRecorder) -> Vec<String> {
    recorder
        .events()
        .iter()
        .filter_map(|event| match event {
            TraceEvent::Ledger { line, .. } if line.starts_with("Not sent yet:") => {
                Some(line.clone())
            }
            _ => None,
        })
        .collect()
}

fn escalations_with(recorder: &FakeRecorder, reason: &str) -> usize {
    recorder
        .events()
        .iter()
        .filter(|event| {
            matches!(event, TraceEvent::Escalation { reason: event_reason, .. } if event_reason == reason)
        })
        .count()
}

fn decider_ticks(recorder: &FakeRecorder) -> usize {
    recorder
        .events()
        .iter()
        .filter(|event| matches!(event, TraceEvent::DeciderTick { .. }))
        .count()
}

fn fill_step(target: &str, text: &str, submit: bool) -> Step {
    Step::Act {
        action: Action::Fill {
            at: point(),
            text: text.into(),
            replace: false,
            submit,
        },
        target: target.into(),
        note: None,
        risk: false,
        why_risky: String::new(),
    }
}

fn press_step(combo: &str, target: &str) -> Step {
    Step::Act {
        action: Action::Press {
            combo: combo.parse().unwrap(),
        },
        target: target.into(),
        note: None,
        risk: false,
        why_risky: String::new(),
    }
}

fn scripted(steps: Vec<Step>) -> ScriptedPolicy {
    ScriptedPolicy::new(steps.into_iter().map(Ok).collect())
}

#[tokio::test]
async fn a_list_shown_resolves_the_name_and_the_send_runs() {
    let backend = Arc::new(FakeBackend::new(0));
    let recorder = Arc::new(FakeRecorder::default());
    let decider = FakeDecider::new(vec![Ok(list_answer(0.9))]);
    let mut spawned = spawn(
        backend.clone(),
        recorder.clone(),
        scripted(vec![
            fill_step("To field", NAME, false),
            press_step("enter", "To field"),
            click("Send button"),
            done(),
        ]),
        true,
        Some(Arc::clone(&decider) as Arc<dyn Decider>),
    );
    let status = run_approving(
        spawned.handle,
        spawned.commands.clone(),
        &mut spawned.events,
    )
    .await;
    assert!(matches!(status, SessionStatus::Done { .. }));
    // One look, with the exact words, and the send ran with no refusal.
    let requests = decider.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].questions.len(), 1);
    assert_eq!(requests[0].questions[0].instructions, QUESTION);
    assert_eq!(requests[0].state, STATE);
    assert!(refusal_lines(&recorder).is_empty());
    assert_eq!(escalations_with(&recorder, "recipient_look (list)"), 1);
    assert_eq!(decider_ticks(&recorder), 1);
    assert!(matches!(
        backend.actions().last(),
        Some(Action::Click { .. })
    ));
}

#[tokio::test]
async fn no_list_keeps_the_name_open_and_the_user_is_asked_after_two_refusals() {
    let backend = Arc::new(FakeBackend::new(0));
    let recorder = Arc::new(FakeRecorder::default());
    let decider = FakeDecider::new(vec![Ok(list_answer(0.1))]);
    let mut spawned = spawn(
        backend.clone(),
        recorder.clone(),
        scripted(vec![
            fill_step("To field", NAME, false),
            press_step("enter", "To field"),
            click("Send button"),
            click("Send button"),
            click("Send button"),
            done(),
        ]),
        true,
        Some(Arc::clone(&decider) as Arc<dyn Decider>),
    );
    // The third send goes to the user through the confirmation, and the
    // question carries the stayed-open line.
    let question = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let SessionEvent::Status {
                status: SessionStatus::AwaitingConfirmation { question },
            } = spawned.events.recv().await.unwrap()
            {
                break question;
            }
        }
    })
    .await
    .unwrap();
    assert!(
        question.contains("only a name without an address"),
        "{question}"
    );
    assert!(
        question.contains("If no address is known, ask the user."),
        "{question}"
    );
    spawned
        .commands
        .send(SessionCommand::Confirm { approved: true })
        .await
        .unwrap();
    let status = tokio::time::timeout(Duration::from_secs(5), spawned.handle)
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(status, SessionStatus::Done { .. }));
    // The key was pressed, the name stayed open, and the two refusals
    // carry the stayed-open line.
    assert!(backend.actions().iter().any(|action| matches!(
        action,
        Action::Press { combo } if combo.key == Key::Enter
    )));
    let stayed = not_sent_line_stayed_open(NAME);
    assert_eq!(refusal_lines(&recorder), vec![stayed.clone(), stayed]);
    assert_eq!(decider.requests().len(), 1);
    assert_eq!(escalations_with(&recorder, "recipient_look (no list)"), 1);
    assert_eq!(escalations_with(&recorder, "bare_recipient"), 2);
}

#[tokio::test]
async fn an_error_resolves_the_name_as_today() {
    let backend = Arc::new(FakeBackend::new(0));
    let recorder = Arc::new(FakeRecorder::default());
    let decider = FakeDecider::new(vec![Err(ModelError::Transport(
        "connection refused".into(),
    ))]);
    let mut spawned = spawn(
        backend.clone(),
        recorder.clone(),
        scripted(vec![
            fill_step("To field", NAME, false),
            press_step("enter", "To field"),
            click("Send button"),
            done(),
        ]),
        true,
        Some(Arc::clone(&decider) as Arc<dyn Decider>),
    );
    let status = run_approving(
        spawned.handle,
        spawned.commands.clone(),
        &mut spawned.events,
    )
    .await;
    // The run never fails on the look: the name resolved and the send ran.
    assert!(matches!(status, SessionStatus::Done { .. }));
    assert!(refusal_lines(&recorder).is_empty());
    assert_eq!(escalations_with(&recorder, "recipient_look (error)"), 1);
    assert_eq!(decider.requests().len(), 1);
    assert_eq!(decider_ticks(&recorder), 0);
}

#[tokio::test]
async fn the_look_stays_off_without_the_check_or_a_decider() {
    // The check off with a decider configured: no call, no new events.
    let backend = Arc::new(FakeBackend::new(0));
    let recorder = Arc::new(FakeRecorder::default());
    let decider = FakeDecider::new(vec![Ok(list_answer(0.9))]);
    let mut spawned = spawn(
        backend.clone(),
        recorder.clone(),
        scripted(vec![
            fill_step("To field", NAME, false),
            press_step("enter", "To field"),
            click("Send button"),
            done(),
        ]),
        false,
        Some(Arc::clone(&decider) as Arc<dyn Decider>),
    );
    let status = run_approving(
        spawned.handle,
        spawned.commands.clone(),
        &mut spawned.events,
    )
    .await;
    assert!(matches!(status, SessionStatus::Done { .. }));
    assert!(decider.requests().is_empty());
    assert_eq!(decider_ticks(&recorder), 0);
    assert_eq!(
        recorder
            .events()
            .iter()
            .filter(|event| matches!(
                event,
                TraceEvent::Escalation { reason, .. }
                    if is_recipient_look_reason(reason)
            ))
            .count(),
        0
    );
    // The check on without a decider: the same events as today, and the
    // send runs because Enter resolves the name.
    let backend = Arc::new(FakeBackend::new(0));
    let recorder = Arc::new(FakeRecorder::default());
    let mut spawned = spawn(
        backend,
        recorder.clone(),
        scripted(vec![
            fill_step("To field", NAME, false),
            press_step("enter", "To field"),
            click("Send button"),
            done(),
        ]),
        true,
        None,
    );
    let status = run_approving(
        spawned.handle,
        spawned.commands.clone(),
        &mut spawned.events,
    )
    .await;
    assert!(matches!(status, SessionStatus::Done { .. }));
    assert!(refusal_lines(&recorder).is_empty());
    assert_eq!(decider_ticks(&recorder), 0);
}

#[tokio::test]
async fn enter_in_a_field_with_no_open_name_makes_no_call() {
    let backend = Arc::new(FakeBackend::new(0));
    let recorder = Arc::new(FakeRecorder::default());
    let decider = FakeDecider::new(vec![Ok(list_answer(0.9))]);
    let mut spawned = spawn(
        backend,
        recorder,
        scripted(vec![
            fill_step("Message body field", "hello there", false),
            press_step("enter", "Message body field"),
            click("Send button"),
            done(),
        ]),
        true,
        Some(Arc::clone(&decider) as Arc<dyn Decider>),
    );
    let status = run_approving(
        spawned.handle,
        spawned.commands.clone(),
        &mut spawned.events,
    )
    .await;
    assert!(matches!(status, SessionStatus::Done { .. }));
    assert!(decider.requests().is_empty());
}

#[tokio::test]
async fn tab_asks_like_enter() {
    let backend = Arc::new(FakeBackend::new(0));
    let recorder = Arc::new(FakeRecorder::default());
    let decider = FakeDecider::new(vec![Ok(list_answer(0.9))]);
    let mut spawned = spawn(
        backend.clone(),
        recorder.clone(),
        scripted(vec![
            fill_step("To field", NAME, false),
            press_step("tab", "To field"),
            click("Send button"),
            done(),
        ]),
        true,
        Some(Arc::clone(&decider) as Arc<dyn Decider>),
    );
    let status = run_approving(
        spawned.handle,
        spawned.commands.clone(),
        &mut spawned.events,
    )
    .await;
    assert!(matches!(status, SessionStatus::Done { .. }));
    assert_eq!(decider.requests().len(), 1);
    assert_eq!(escalations_with(&recorder, "recipient_look (list)"), 1);
}

#[tokio::test]
async fn ctrl_enter_is_a_send_not_a_look() {
    let backend = Arc::new(FakeBackend::new(0));
    let recorder = Arc::new(FakeRecorder::default());
    let decider = FakeDecider::new(vec![Ok(list_answer(0.9))]);
    let mut spawned = spawn(
        backend.clone(),
        recorder.clone(),
        scripted(vec![
            fill_step("To field", NAME, false),
            press_step("ctrl+enter", "To field"),
            press_step("enter", "To field"),
            click("Send button"),
            done(),
        ]),
        true,
        Some(Arc::clone(&decider) as Arc<dyn Decider>),
    );
    let status = run_approving(
        spawned.handle,
        spawned.commands.clone(),
        &mut spawned.events,
    )
    .await;
    assert!(matches!(status, SessionStatus::Done { .. }));
    // ctrl+Enter was refused as a send with the plain line, and never
    // pressed; the bare Enter below it asked once.
    assert!(!backend.actions().iter().any(|action| matches!(
        action,
        Action::Press { combo } if combo.modifiers.contains(&Modifier::Ctrl)
    )));
    assert_eq!(refusal_lines(&recorder), vec![not_sent_line(NAME)]);
    assert_eq!(decider.requests().len(), 1);
    assert_eq!(escalations_with(&recorder, "bare_recipient"), 1);
    assert_eq!(escalations_with(&recorder, "recipient_look (list)"), 1);
}

#[tokio::test]
async fn after_removal_a_new_name_and_enter_asks_again() {
    let backend = Arc::new(FakeBackend::new(0));
    let recorder = Arc::new(FakeRecorder::default());
    let decider = FakeDecider::new(vec![Ok(list_answer(0.1)), Ok(list_answer(0.1))]);
    let mut spawned = spawn(
        backend.clone(),
        recorder.clone(),
        scripted(vec![
            fill_step("To field", NAME, false),
            press_step("enter", "To field"),
            click("Remove the team"),
            fill_step("To field", NAME, false),
            press_step("enter", "To field"),
            fill_step("To field", "someone@work.example", false),
            click("Send button"),
            done(),
        ]),
        true,
        Some(Arc::clone(&decider) as Arc<dyn Decider>),
    );
    let status = run_approving(
        spawned.handle,
        spawned.commands.clone(),
        &mut spawned.events,
    )
    .await;
    assert!(matches!(status, SessionStatus::Done { .. }));
    // The removal closed the name; the new bare name was asked about
    // again, and the address fill let the send run with no refusal.
    assert_eq!(decider.requests().len(), 2);
    assert_eq!(escalations_with(&recorder, "recipient_look (no list)"), 2);
    assert!(refusal_lines(&recorder).is_empty());
    assert_eq!(escalations_with(&recorder, "bare_recipient"), 0);
}

// The look must notice the user: commands, takeovers and the deadline are
// watched while it waits on the decider, and an interrupt ends the turn
// before the key goes down, the way the policy call is watched.

/// A decider that tells the test it was asked and then never answers, so
/// the look waits on it until the engine drops the call.
struct HangingDecider {
    entered: mpsc::Sender<()>,
}

#[async_trait]
impl Decider for HangingDecider {
    fn name(&self) -> &str {
        "hanging-decider"
    }

    async fn decide(&self, _request: DecisionRequest) -> Result<DecisionResponse, ModelError> {
        let _ = self.entered.send(()).await;
        std::future::pending().await
    }
}

/// Spawns a run whose recipient look hangs on the decider, and waits until
/// the decider has been asked, so the test can interrupt mid-look.
fn spawn_hanging_look(
    backend: Arc<FakeBackend>,
    recorder: Arc<FakeRecorder>,
) -> (Spawned, mpsc::Receiver<()>) {
    let (entered_tx, entered_rx) = mpsc::channel(1);
    let decider = HangingDecider {
        entered: entered_tx,
    };
    let spawned = spawn(
        backend,
        recorder,
        scripted(vec![
            fill_step("To field", NAME, false),
            press_step("enter", "To field"),
            click("Send button"),
            done(),
        ]),
        true,
        Some(Arc::new(decider) as Arc<dyn Decider>),
    );
    (spawned, entered_rx)
}

fn enter_pressed(backend: &FakeBackend) -> bool {
    backend
        .actions()
        .iter()
        .any(|action| matches!(action, Action::Press { combo } if combo.key == Key::Enter))
}

#[tokio::test]
async fn a_cancel_during_the_look_does_not_press_the_key() {
    let backend = Arc::new(FakeBackend::new(0));
    let recorder = Arc::new(FakeRecorder::default());
    let (spawned, mut entered_rx) = spawn_hanging_look(backend.clone(), recorder.clone());
    tokio::time::timeout(Duration::from_secs(5), entered_rx.recv())
        .await
        .expect("the look never reached the decider")
        .expect("the entered channel closed");
    spawned.commands.send(SessionCommand::Cancel).await.unwrap();
    let status = tokio::time::timeout(Duration::from_secs(5), spawned.handle)
        .await
        .expect("the run never ended after the cancel")
        .unwrap();
    assert!(matches!(status, SessionStatus::Cancelled));
    assert!(
        !enter_pressed(&backend),
        "the key went down despite the cancel"
    );
}

#[tokio::test]
async fn a_pause_during_the_look_ends_the_turn_without_pressing() {
    let backend = Arc::new(FakeBackend::new(0));
    let recorder = Arc::new(FakeRecorder::default());
    let (spawned, mut entered_rx) = spawn_hanging_look(backend.clone(), recorder.clone());
    tokio::time::timeout(Duration::from_secs(5), entered_rx.recv())
        .await
        .expect("the look never reached the decider")
        .expect("the entered channel closed");
    // The pause ends the turn and the run waits; the cancel ends it. The
    // command channel is first in, so the pause is applied before the
    // cancel is read.
    spawned.commands.send(SessionCommand::Pause).await.unwrap();
    spawned.commands.send(SessionCommand::Cancel).await.unwrap();
    let status = tokio::time::timeout(Duration::from_secs(5), spawned.handle)
        .await
        .expect("the run never ended after the pause and cancel")
        .unwrap();
    assert!(matches!(status, SessionStatus::Cancelled));
    assert!(
        !enter_pressed(&backend),
        "the key went down despite the pause"
    );
}

#[tokio::test]
async fn a_correction_during_the_look_does_not_press_the_key() {
    let backend = Arc::new(FakeBackend::new(0));
    let recorder = Arc::new(FakeRecorder::default());
    let (spawned, mut entered_rx) = spawn_hanging_look(backend.clone(), recorder.clone());
    tokio::time::timeout(Duration::from_secs(5), entered_rx.recv())
        .await
        .expect("the look never reached the decider")
        .expect("the entered channel closed");
    spawned
        .commands
        .send(SessionCommand::Correct {
            text: "email the summary instead".into(),
        })
        .await
        .unwrap();
    // The correction ends the turn before the key; the scripted policy
    // still holds the send and done steps, so the run finishes.
    let status = tokio::time::timeout(Duration::from_secs(5), spawned.handle)
        .await
        .expect("the run never ended after the correction")
        .unwrap();
    assert!(matches!(status, SessionStatus::Done { .. }));
    assert!(
        !enter_pressed(&backend),
        "the key went down despite the correction"
    );
}

#[tokio::test]
async fn a_takeover_during_the_look_does_not_press_the_key() {
    let backend = Arc::new(FakeBackend::new(0));
    let recorder = Arc::new(FakeRecorder::default());
    let (spawned, mut entered_rx) = spawn_hanging_look(backend.clone(), recorder.clone());
    tokio::time::timeout(Duration::from_secs(5), entered_rx.recv())
        .await
        .expect("the look never reached the decider")
        .expect("the entered channel closed");
    // A double escape takes over and cancels the run.
    backend.send_takeover(TakeoverEvent::DoubleEscape);
    let status = tokio::time::timeout(Duration::from_secs(5), spawned.handle)
        .await
        .expect("the run never ended after the takeover")
        .unwrap();
    assert!(matches!(status, SessionStatus::Cancelled));
    assert!(
        !enter_pressed(&backend),
        "the key went down despite the takeover"
    );
}

/// A scripted policy that counts how often it hears that a step did not run.
struct NotRunCounter {
    inner: ScriptedPolicy,
    not_run: Arc<Mutex<usize>>,
}

#[async_trait]
impl Policy for NotRunCounter {
    fn name(&self) -> &str {
        self.inner.name()
    }

    fn system_prompt(&self) -> &str {
        self.inner.system_prompt()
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

    fn action_not_run(&mut self) {
        *self.not_run.lock().unwrap() += 1;
    }
}

#[tokio::test]
async fn a_pause_during_the_look_tells_the_policy_that_the_step_did_not_run() {
    // Without this a recipe would go on as if Enter had been pressed.
    let (entered_tx, mut entered_rx) = mpsc::channel(1);
    let not_run = Arc::new(Mutex::new(0));
    let spawned = spawn(
        Arc::new(FakeBackend::new(0)),
        Arc::new(FakeRecorder::default()),
        NotRunCounter {
            inner: scripted(vec![
                fill_step("To field", NAME, false),
                press_step("enter", "To field"),
                done(),
            ]),
            not_run: Arc::clone(&not_run),
        },
        true,
        Some(Arc::new(HangingDecider {
            entered: entered_tx,
        }) as Arc<dyn Decider>),
    );
    tokio::time::timeout(Duration::from_secs(5), entered_rx.recv())
        .await
        .expect("the look never reached the decider");
    spawned.commands.send(SessionCommand::Pause).await.unwrap();
    spawned.commands.send(SessionCommand::Cancel).await.unwrap();
    tokio::time::timeout(Duration::from_secs(5), spawned.handle)
        .await
        .expect("the run never ended")
        .unwrap();
    assert_eq!(*not_run.lock().unwrap(), 1);
}

// The hold-back: a submitting fill of a bare name into a recipient field
// loses its Enter, so the look can ask before the name resolves.

#[tokio::test]
async fn a_submitting_fill_of_a_bare_name_types_the_name_without_its_enter() {
    let backend = Arc::new(FakeBackend::new(0));
    let recorder = Arc::new(FakeRecorder::default());
    let decider = FakeDecider::new(vec![Ok(list_answer(0.9))]);
    let mut spawned = spawn(
        backend.clone(),
        recorder.clone(),
        scripted(vec![fill_step("To field", NAME, true), done()]),
        true,
        Some(Arc::clone(&decider) as Arc<dyn Decider>),
    );
    let status = run_approving(
        spawned.handle,
        spawned.commands.clone(),
        &mut spawned.events,
    )
    .await;
    assert!(matches!(status, SessionStatus::Done { .. }));
    // The name was typed, no Enter went down, the hold-back is on the
    // trace, and the decider has not been asked yet.
    assert!(backend.actions().iter().any(|action| matches!(
        action,
        Action::Type { text } if text == NAME
    )));
    assert!(!enter_pressed(&backend));
    assert_eq!(
        escalations_with(&recorder, "recipient_look (enter held back)"),
        1
    );
    assert!(decider.requests().is_empty());
}

#[tokio::test]
async fn the_next_enter_asks_the_decider_and_no_list_refuses_the_send() {
    let backend = Arc::new(FakeBackend::new(0));
    let recorder = Arc::new(FakeRecorder::default());
    let decider = FakeDecider::new(vec![Ok(list_answer(0.1))]);
    let mut spawned = spawn(
        backend.clone(),
        recorder.clone(),
        scripted(vec![
            fill_step("To field", NAME, true),
            press_step("enter", "To field"),
            click("Send button"),
            click("Send button"),
            click("Send button"),
            done(),
        ]),
        true,
        Some(Arc::clone(&decider) as Arc<dyn Decider>),
    );
    // The third send goes to the user through the confirmation, and the
    // question carries the stayed-open line.
    let question = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let SessionEvent::Status {
                status: SessionStatus::AwaitingConfirmation { question },
            } = spawned.events.recv().await.unwrap()
            {
                break question;
            }
        }
    })
    .await
    .unwrap();
    assert!(
        question.contains("only a name without an address"),
        "{question}"
    );
    spawned
        .commands
        .send(SessionCommand::Confirm { approved: true })
        .await
        .unwrap();
    let status = tokio::time::timeout(Duration::from_secs(5), spawned.handle)
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(status, SessionStatus::Done { .. }));
    // The fill typed the name without its Enter, the separate Enter asked
    // the decider once, and with no list the name stayed open: the two
    // refusals carry the stayed-open line, and the third send went to the
    // user after the hold-back was recorded.
    assert_eq!(decider.requests().len(), 1);
    assert!(enter_pressed(&backend));
    let stayed = not_sent_line_stayed_open(NAME);
    assert_eq!(refusal_lines(&recorder), vec![stayed.clone(), stayed]);
    assert_eq!(
        escalations_with(&recorder, "recipient_look (enter held back)"),
        1
    );
    assert_eq!(escalations_with(&recorder, "recipient_look (no list)"), 1);
    assert_eq!(escalations_with(&recorder, "bare_recipient"), 2);
}

#[tokio::test]
async fn without_the_hold_back_a_submitting_fill_presses_its_enter() {
    // The check off, with a decider configured: the fill keeps its Enter
    // and nothing is held back.
    let backend = Arc::new(FakeBackend::new(0));
    let recorder = Arc::new(FakeRecorder::default());
    let decider = FakeDecider::new(vec![Ok(list_answer(0.1))]);
    let mut spawned = spawn(
        backend.clone(),
        recorder.clone(),
        scripted(vec![
            fill_step("To field", NAME, true),
            click("Send button"),
            done(),
        ]),
        false,
        Some(Arc::clone(&decider) as Arc<dyn Decider>),
    );
    let status = run_approving(
        spawned.handle,
        spawned.commands.clone(),
        &mut spawned.events,
    )
    .await;
    assert!(matches!(status, SessionStatus::Done { .. }));
    assert!(backend.actions().iter().any(|action| matches!(
        action,
        Action::Type { text } if text == NAME
    )));
    assert!(enter_pressed(&backend));
    assert!(decider.requests().is_empty());
    assert!(refusal_lines(&recorder).is_empty());
    assert_eq!(
        escalations_with(&recorder, "recipient_look (enter held back)"),
        0
    );
    // The check on without a decider: the same — the fill presses Enter
    // and the send runs with no refusal.
    let backend = Arc::new(FakeBackend::new(0));
    let recorder = Arc::new(FakeRecorder::default());
    let mut spawned = spawn(
        backend.clone(),
        recorder.clone(),
        scripted(vec![
            fill_step("To field", NAME, true),
            click("Send button"),
            done(),
        ]),
        true,
        None,
    );
    let status = run_approving(
        spawned.handle,
        spawned.commands.clone(),
        &mut spawned.events,
    )
    .await;
    assert!(matches!(status, SessionStatus::Done { .. }));
    assert!(enter_pressed(&backend));
    assert!(refusal_lines(&recorder).is_empty());
    assert_eq!(
        escalations_with(&recorder, "recipient_look (enter held back)"),
        0
    );
}
