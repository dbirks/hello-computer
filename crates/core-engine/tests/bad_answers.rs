// Test assertions intentionally unwrap fake channels and join handles.
#![allow(clippy::unwrap_used)]

mod common;

use std::{sync::Arc, time::Duration};

use agent_types::{ModelError, SessionCommand, SessionEvent, SessionStatus, TraceEvent};
use common::*;
use core_engine::{Engine, EngineConfig};
use tokio::{
    sync::{broadcast, mpsc},
    task::JoinHandle,
};

fn config() -> EngineConfig {
    EngineConfig {
        max_ticks: 10,
        max_run_secs: 30,
        ledger_compact_threshold: 1500,
        no_progress_limit: 2,
        settle_ms: 0,
        ..EngineConfig::default()
    }
}

fn spawn_run(
    backend: Arc<FakeBackend>,
    policy: ScriptedPolicy,
    recorder: Arc<FakeRecorder>,
    config: EngineConfig,
) -> (
    JoinHandle<SessionStatus>,
    mpsc::Sender<SessionCommand>,
    broadcast::Receiver<SessionEvent>,
    ScriptedPolicy,
) {
    let policy_handle = policy.clone();
    let (command_tx, mut command_rx) = mpsc::channel(16);
    let (event_tx, event_rx) = broadcast::channel(128);
    let handle = tokio::spawn(async move {
        let mut engine = Engine::new(backend, Box::new(policy), recorder, config);
        engine.run("test goal", &mut command_rx, &event_tx).await
    });
    (handle, command_tx, event_rx, policy_handle)
}

async fn finish(handle: JoinHandle<SessionStatus>) -> SessionStatus {
    tokio::time::timeout(Duration::from_secs(2), handle)
        .await
        .unwrap()
        .unwrap()
}

fn ledger_lines(recorder: &FakeRecorder) -> Vec<String> {
    recorder
        .events()
        .into_iter()
        .filter_map(|event| match event {
            TraceEvent::Ledger { line, .. } => Some(line),
            _ => None,
        })
        .collect()
}

fn action_ticks(recorder: &FakeRecorder) -> Vec<u32> {
    recorder
        .events()
        .into_iter()
        .filter_map(|event| match event {
            TraceEvent::ActionExec { tick, .. } => Some(tick),
            _ => None,
        })
        .collect()
}

fn failed_reason(status: &SessionStatus) -> String {
    match status {
        SessionStatus::Failed { reason } => reason.clone(),
        other => panic!("expected Failed, got {other:?}"),
    }
}

/// Two unreadable answers, then a good one: the run finishes, the ledger
/// has both MISTAKE lines, and the unreadable turn counted, so the action
/// ran on the turn after it.
#[tokio::test]
async fn two_unreadable_answers_then_a_good_one_finishes() {
    let backend = Arc::new(FakeBackend::new(0));
    let policy = ScriptedPolicy::new(vec![
        Err("bad response".into()),
        Err("bad response".into()),
        Ok(click("Compose button")),
        Ok(done()),
    ]);
    let recorder = Arc::new(FakeRecorder::default());
    let (handle, _commands, _events, policy_handle) =
        spawn_run(backend, policy, recorder.clone(), config());
    assert!(matches!(finish(handle).await, SessionStatus::Done { .. }));

    let lines = ledger_lines(&recorder);
    assert!(
        lines
            .iter()
            .any(|line| line.contains("MISTAKE: model response failed:")
                && line.contains("Retrying once.")),
        "the first mistake line is missing: {lines:?}"
    );
    assert!(
        lines.iter().any(
            |line| line.contains("MISTAKE: model response failed twice:")
                && line.contains("Choose a different action.")
        ),
        "the second mistake line is missing: {lines:?}"
    );
    // The unreadable turn counted: the click ran on tick 1, not tick 0.
    assert_eq!(action_ticks(&recorder), vec![1]);
    // The policy heard both lines, and its effort stayed the run's normal
    // one: an unreadable answer does not raise or drop it.
    let calls = policy_handle.calls();
    assert_eq!(calls.len(), 4);
    assert!(
        calls[2].ledger.contains("failed twice"),
        "{}",
        calls[2].ledger
    );
    assert_eq!(calls[2].effort, config().effort);
}

/// Three turns in a row with two unreadable answers each: the run fails
/// with the message of today.
#[tokio::test]
async fn three_unreadable_turns_in_a_row_fail() {
    let backend = Arc::new(FakeBackend::new(0));
    let policy = ScriptedPolicy::new(vec![
        Err("bad response".into()),
        Err("bad response".into()),
        Err("bad response".into()),
        Err("bad response".into()),
        Err("bad response".into()),
        Err("bad response".into()),
    ]);
    let recorder = Arc::new(FakeRecorder::default());
    let (handle, _commands, _events, policy_handle) =
        spawn_run(backend, policy, recorder.clone(), config());
    let status = finish(handle).await;
    assert_eq!(
        failed_reason(&status),
        "model failed after one retry: unexpected response: bad response"
    );
    // Each of the three turns answered twice, and no action ever ran.
    assert_eq!(policy_handle.calls().len(), 6);
    assert!(action_ticks(&recorder).is_empty());
}

/// Two unreadable turns, one good turn, two more unreadable turns, and
/// the pattern again: the readable answers reset the count, so the run
/// finishes. Without the reset the third unreadable pair would end it,
/// because four unreadable turns in total would stack up.
#[tokio::test]
async fn a_readable_answer_resets_the_count() {
    let backend = Arc::new(FakeBackend::new(0));
    let policy = ScriptedPolicy::new(vec![
        Err("bad response".into()),
        Err("bad response".into()),
        Ok(click("Compose button")),
        Err("bad response".into()),
        Err("bad response".into()),
        Ok(click("Inbox button")),
        Err("bad response".into()),
        Err("bad response".into()),
        Ok(done()),
    ]);
    let recorder = Arc::new(FakeRecorder::default());
    let (handle, _commands, _events, policy_handle) =
        spawn_run(backend, policy, recorder.clone(), config());
    assert!(matches!(finish(handle).await, SessionStatus::Done { .. }));
    // All three unreadable turns counted: the first click ran on tick 1,
    // the second on tick 3.
    assert_eq!(action_ticks(&recorder), vec![1, 3]);
    let lines = ledger_lines(&recorder);
    assert_eq!(
        lines
            .iter()
            .filter(|line| line.contains("failed twice"))
            .count(),
        3,
        "{lines:?}"
    );
    // Nine planner calls: two answers per unreadable turn, one per good.
    assert_eq!(policy_handle.calls().len(), 9);
}

/// Two transport errors stay exactly as today: one trace, one retry, and
/// then the run fails. No MISTAKE line belongs to them.
#[tokio::test]
async fn two_transport_errors_fail_as_today() {
    let backend = Arc::new(FakeBackend::new(0));
    let policy = ScriptedPolicy::with_errors(vec![
        Err(ModelError::Transport("down".into())),
        Err(ModelError::Transport("down".into())),
    ]);
    let recorder = Arc::new(FakeRecorder::default());
    let (handle, _commands, _events, policy_handle) =
        spawn_run(backend, policy, recorder.clone(), config());
    let status = finish(handle).await;
    assert_eq!(
        failed_reason(&status),
        "model failed after one retry: transport error: down"
    );
    assert_eq!(policy_handle.calls().len(), 2);
    let lines = ledger_lines(&recorder);
    assert!(
        !lines.iter().any(|line| line.contains("MISTAKE")),
        "transport errors must not write MISTAKE lines: {lines:?}"
    );
    assert!(recorder.events().iter().any(|event| matches!(
        event,
        TraceEvent::Error { message } if message == "model request failed: transport error: down"
    )));
}

/// The turn limit still ends a hopeless run when every answer is
/// unreadable: two turns fit the budget, and the limit closes the run
/// before the streak limit could.
#[tokio::test]
async fn the_turn_limit_ends_an_all_unreadable_run() {
    let backend = Arc::new(FakeBackend::new(0));
    let policy = ScriptedPolicy::new(vec![
        Err("bad response".into()),
        Err("bad response".into()),
        Err("bad response".into()),
        Err("bad response".into()),
    ]);
    let recorder = Arc::new(FakeRecorder::default());
    let mut limits = config();
    limits.max_ticks = 2;
    let (handle, _commands, _events, policy_handle) =
        spawn_run(backend, policy, recorder.clone(), limits);
    let status = finish(handle).await;
    assert_eq!(failed_reason(&status), "maximum ticks reached");
    // Two turns, two answers each; the third turn never started.
    assert_eq!(policy_handle.calls().len(), 4);
}
