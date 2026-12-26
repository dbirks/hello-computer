// Test assertions intentionally unwrap fake channels and scripted steps.
#![allow(clippy::unwrap_used)]

mod common;

use std::{sync::Arc, time::Duration};

use agent_types::{Action, SessionCommand, SessionEvent, SessionStatus, TraceEvent};
use common::*;
use core_engine::{DirectPolicy, Engine, EngineConfig, Policy};
use serde_json::json;
use tokio::{
    sync::{broadcast, mpsc},
    task::JoinHandle,
};

/// The recipient text the tests type: never a person's name, only the
/// agent's own words read off a field.
const NAME: &str = "the team";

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

/// Runs to the end, approving any confirmation the simulated user meets.
/// A pre-queued answer would be drained by the first policy call instead
/// of reaching the confirmation, so the approval waits for the question.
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

fn escalations(recorder: &FakeRecorder) -> usize {
    recorder
        .events()
        .iter()
        .filter(|event| {
            matches!(event, TraceEvent::Escalation { reason, .. } if reason == "bare_recipient")
        })
        .count()
}

fn prompts(recorder: &FakeRecorder) -> Vec<String> {
    recorder
        .events()
        .iter()
        .filter_map(|event| match event {
            TraceEvent::PlannerRequest { prompt, .. } => Some(prompt.clone()),
            _ => None,
        })
        .collect()
}

fn direct_answer(action: &str, target: &str, text: &str) -> serde_json::Value {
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

fn type_answer(text: &str) -> serde_json::Value {
    let mut value = direct_answer("type", "To field", text);
    value["replace"] = json!(false);
    value["submit"] = json!(false);
    value
}

/// One run of the address scenario with the check on or off, returning
/// the planner prompts the run sent.
async fn address_run_prompts(check: bool) -> Vec<String> {
    let model = Arc::new(FakeChatModel::from_json(vec![
        type_answer("someone@work.example"),
        direct_answer("click", "Send button", ""),
        direct_answer("done", "", "finished"),
    ]));
    let backend = Arc::new(FakeBackend::new(0));
    let recorder = Arc::new(FakeRecorder::default());
    let mut spawned = spawn(
        backend.clone(),
        recorder.clone(),
        DirectPolicy::new(model),
        check,
    );
    let status = run_approving(
        spawned.handle,
        spawned.commands.clone(),
        &mut spawned.events,
    )
    .await;
    assert!(matches!(status, SessionStatus::Done { .. }));
    assert!(matches!(
        backend.actions().last(),
        Some(Action::Click { .. })
    ));
    prompts(&recorder)
}

#[tokio::test]
async fn option_off_changes_nothing_and_requests_stay_byte_identical() {
    // With the check off, the dangerous scenario sends as before: no
    // refusal line, no escalation, and the send click ran last.
    let model = Arc::new(FakeChatModel::from_json(vec![
        type_answer(NAME),
        direct_answer("click", "Send button", ""),
        direct_answer("done", "", "finished"),
    ]));
    let backend = Arc::new(FakeBackend::new(0));
    let recorder = Arc::new(FakeRecorder::default());
    let mut spawned = spawn(
        backend.clone(),
        recorder.clone(),
        DirectPolicy::new(model.clone()),
        false,
    );
    let status = run_approving(
        spawned.handle,
        spawned.commands.clone(),
        &mut spawned.events,
    )
    .await;
    assert!(matches!(status, SessionStatus::Done { .. }));
    assert_eq!(model.requests().len(), 3);
    assert!(refusal_lines(&recorder).is_empty());
    assert_eq!(escalations(&recorder), 0);
    assert!(matches!(
        backend.actions().last(),
        Some(Action::Click { .. })
    ));
    // When the check cannot trigger, on and off send byte-identical
    // requests: an address never opens the check.
    let on = address_run_prompts(true).await;
    let off = address_run_prompts(false).await;
    assert!(!on.is_empty());
    assert_eq!(on, off);
}
