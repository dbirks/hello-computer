// Test assertions intentionally unwrap fake channels and scripted steps.
#![allow(clippy::unwrap_used)]

mod common;

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::Duration,
};

use agent_types::{
    Action, Answer, Decider, DecisionRequest, DecisionResponse, ModelError, NormPoint,
    SessionCommand, SessionEvent, SessionStatus, TraceEvent, Usage,
};
use async_trait::async_trait;
use common::*;
use core_engine::{DirectPolicy, Engine, EngineConfig, Policy, SplitConfig, SplitPolicy};
use serde_json::{Value, json};
use tokio::{
    sync::{broadcast, mpsc},
    task::JoinHandle,
};

/// The recipient text the tests type: never a person's name, only the
/// agent's own words read off a field.
const NAME: &str = "the team";
/// Longer than one typing chunk, so the fill leaves the fake screen
/// changed: the split policy drops a follow-up when the action before it
/// changed nothing it can see.
const NAME_LONG: &str = "the whole design team";

fn config(check: bool) -> EngineConfig {
    EngineConfig {
        check_recipient: check,
        max_ticks: 12,
        max_run_secs: 30,
        ledger_compact_threshold: 1500,
        no_progress_limit: 2,
        settle_ms: 0,
        ..EngineConfig::default()
    }
}

struct Spawned {
    handle: JoinHandle<SessionStatus>,
    commands: mpsc::Sender<SessionCommand>,
    events: broadcast::Receiver<SessionEvent>,
}

fn spawn<P: Policy + 'static>(
    backend: Arc<FakeBackend>,
    recorder: Arc<FakeRecorder>,
    policy: P,
    check: bool,
) -> Spawned {
    let (command_tx, mut command_rx) = mpsc::channel(16);
    let (event_tx, event_rx) = broadcast::channel(128);
    let mut engine = Engine::new(backend, Box::new(policy), recorder, config(check));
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

async fn finish(handle: JoinHandle<SessionStatus>) -> SessionStatus {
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

fn escalations(recorder: &FakeRecorder) -> usize {
    recorder
        .events()
        .iter()
        .filter(|event| {
            matches!(event, TraceEvent::Escalation { reason, .. } if reason == "bare_recipient")
        })
        .count()
}

/// One scripted decider that always says Go: the expectation is visible,
/// nothing blocks, nothing looks destructive, and the target is located.
fn pass() -> DecisionResponse {
    DecisionResponse {
        answers: BTreeMap::from([
            ("expect".into(), Answer::YesNo { probability: 1.0 }),
            ("blocker".into(), Answer::YesNo { probability: 0.0 }),
            ("destructive".into(), Answer::YesNo { probability: 0.0 }),
            (
                "where".into(),
                Answer::Locate {
                    point: NormPoint::new(0.25, 0.75),
                    bbox: None,
                    confidence: 1.0,
                },
            ),
        ]),
        usage: Usage::default(),
        latency: Duration::ZERO,
    }
}

struct ScriptedDecider {
    results: Mutex<std::collections::VecDeque<Result<DecisionResponse, ModelError>>>,
    requests: Mutex<Vec<DecisionRequest>>,
}

impl ScriptedDecider {
    fn new(responses: Vec<DecisionResponse>) -> Self {
        Self {
            results: Mutex::new(responses.into_iter().map(Ok).collect()),
            requests: Mutex::new(Vec::new()),
        }
    }

    fn requests(&self) -> Vec<DecisionRequest> {
        self.requests.lock().unwrap().clone()
    }
}

#[async_trait]
impl Decider for ScriptedDecider {
    fn name(&self) -> &str {
        "scripted-decider"
    }

    async fn decide(&self, request: DecisionRequest) -> Result<DecisionResponse, ModelError> {
        self.requests.lock().unwrap().push(request);
        self.results
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| Err(ModelError::BadResponse("no scripted decision".into())))
    }
}

fn direct_answer(action: &str, target: &str, text: &str) -> Value {
    json!({
        "seen": "The screen is unchanged.",
        "progress": "",
        "action": action,
        "target": target,
        "x": 250,
        "y": 750,
        "text": text,
        "risky": false
    })
}

/// A one-step answer for the split policy: the planner requires `then`
/// and `otherwise` on every answer, and no follow-ups are planned here.
fn split_answer(action: &str, target: &str, text: &str) -> Value {
    let mut value = direct_answer(action, target, text);
    value["otherwise"] = json!(null);
    value["then"] = json!(null);
    value
}

/// The split answer that types the text into the recipient field and
/// plans the send as one follow-up.
fn split_type_answer(text: &str) -> Value {
    let mut value = direct_answer("type", "To field", text);
    value["otherwise"] = json!(null);
    value["then"] = json!([json!({
        "action": "click",
        "target": "Send button",
        "text": "",
        "amount": null,
        "replace": false,
        "submit": false,
        "expect": "The Send button is ready",
        "risky": false
    })]);
    value
}

#[tokio::test]
async fn works_with_direct_policy() {
    let mut type_answer = direct_answer("type", "To field", NAME);
    type_answer["replace"] = json!(false);
    type_answer["submit"] = json!(false);
    let model = Arc::new(FakeChatModel::from_json(vec![
        type_answer,
        direct_answer("click", "Send button", ""),
        direct_answer("done", "", "finished"),
    ]));
    let backend = Arc::new(FakeBackend::new(0));
    let recorder = Arc::new(FakeRecorder::default());
    let spawned = spawn(
        backend.clone(),
        recorder.clone(),
        DirectPolicy::new(model.clone()),
        true,
    );
    let status = finish(spawned.handle).await;
    assert!(matches!(status, SessionStatus::Done { .. }));
    // The send never ran: the planner was asked again and the run ended
    // on the refusal line, with one fill click on the desktop.
    assert_eq!(model.requests().len(), 3);
    assert_eq!(refusal_lines(&recorder).len(), 1);
    assert_eq!(escalations(&recorder), 1);
    let actions = backend.actions();
    assert_eq!(
        actions
            .iter()
            .filter(|a| matches!(a, Action::Click { .. }))
            .count(),
        1
    );
}

#[tokio::test]
async fn works_with_a_policy_that_uses_the_decider() {
    let planner = Arc::new(FakeChatModel::from_json(vec![
        split_type_answer(NAME_LONG),
        split_answer("click", "Send button", ""),
        split_answer("click", "Send button", ""),
        split_answer("done", "", "finished"),
    ]));
    let decider = Arc::new(ScriptedDecider::new(vec![pass()]));
    let backend = Arc::new(FakeBackend::new(0));
    let recorder = Arc::new(FakeRecorder::default());
    let policy = SplitPolicy::new(planner.clone(), decider.clone(), SplitConfig::default());
    let mut spawned = spawn(backend.clone(), recorder.clone(), policy, true);
    // The planned follow-up send is refused twice; the third goes to the
    // user through the confirmation, with the reason on it.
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
    assert!(question.contains("is only a name"), "{question}");
    assert!(
        question.contains("Pick the suggestion or type the full address"),
        "{question}"
    );
    spawned
        .commands
        .send(SessionCommand::Confirm { approved: true })
        .await
        .unwrap();
    let status = finish(spawned.handle).await;
    assert!(matches!(status, SessionStatus::Done { .. }));
    // Two refusals on the history, one decider check for the follow-up,
    // and the send ran after the user approved it.
    assert_eq!(refusal_lines(&recorder).len(), 2);
    assert_eq!(escalations(&recorder), 2);
    assert_eq!(decider.requests().len(), 1);
    assert!(matches!(
        backend.actions().last(),
        Some(Action::Click { .. })
    ));
}
