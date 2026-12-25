// Test assertions intentionally unwrap fake channels and scripted steps.
#![allow(clippy::unwrap_used)]

mod common;

use std::{sync::Arc, time::Duration};

use agent_types::{Action, SessionCommand, SessionEvent, SessionStatus, TraceEvent};
use common::*;
use core_engine::recipient::{BARE_RECIPIENT, hold_back_enter, not_sent_line};
use core_engine::{Engine, EngineConfig, Policy, Step};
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

async fn finish(handle: JoinHandle<SessionStatus>) -> SessionStatus {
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
            matches!(event, TraceEvent::Escalation { reason, .. } if reason == BARE_RECIPIENT)
        })
        .count()
}

fn clicks(backend: &FakeBackend) -> usize {
    backend
        .actions()
        .iter()
        .filter(|action| matches!(action, Action::Click { .. }))
        .count()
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

/// Runs one prefix of steps, then the send and done, and reports whether
/// the send ran: Done, no refusal line, and a click last on the desktop.
async fn send_runs_after(prefix: Vec<Step>) -> bool {
    let backend = Arc::new(FakeBackend::new(0));
    let recorder = Arc::new(FakeRecorder::default());
    let mut steps = prefix;
    steps.push(click("Send button"));
    steps.push(done());
    let policy = ScriptedPolicy::new(steps.into_iter().map(Ok).collect());
    let mut spawned = spawn(backend.clone(), recorder.clone(), policy, true);
    // The send click is risky on its own words, so the simulated user
    // approves it when the confirmation asks.
    let status = run_approving(
        spawned.handle,
        spawned.commands.clone(),
        &mut spawned.events,
    )
    .await;
    matches!(status, SessionStatus::Done { .. })
        && refusal_lines(&recorder).is_empty()
        && matches!(backend.actions().last(), Some(Action::Click { .. }))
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

fn fill(text: &str, submit: bool) -> Action {
    Action::Fill {
        at: point(),
        text: text.into(),
        replace: false,
        submit,
    }
}

// The hold-back is a pure rewrite of one action; these cover every shape
// it must leave alone.

#[test]
fn a_bare_name_into_a_recipient_field_holds_the_enter() {
    let (action, held) = hold_back_enter(fill(NAME, true), "To field");
    assert!(held);
    assert_eq!(action, fill(NAME, false));
}

#[test]
fn an_address_keeps_its_enter() {
    let address = fill("someone@work.example", true);
    let (action, held) = hold_back_enter(address.clone(), "To field");
    assert!(!held);
    assert_eq!(action, address);
}

#[test]
fn digits_only_keep_their_enter() {
    // No letter, so no bare name: the check stays out.
    let digits = fill("12345", true);
    let (action, held) = hold_back_enter(digits.clone(), "To field");
    assert!(!held);
    assert_eq!(action, digits);
}

#[test]
fn a_subject_field_is_never_held_back() {
    // The exclusion wins over the recipient word.
    let subject = fill(NAME, true);
    let (action, held) = hold_back_enter(subject.clone(), "Subject field");
    assert!(!held);
    assert_eq!(action, subject);
}

#[test]
fn a_search_field_is_never_held_back() {
    let search = fill(NAME, true);
    let (action, held) = hold_back_enter(search.clone(), "Search contacts field");
    assert!(!held);
    assert_eq!(action, search);
}

#[test]
fn a_fill_that_already_does_not_submit_stays_untouched() {
    let typed = fill(NAME, false);
    let (action, held) = hold_back_enter(typed.clone(), "To field");
    assert!(!held);
    assert_eq!(action, typed);
}

#[test]
fn anything_else_is_unchanged() {
    let press = Action::Press {
        combo: "enter".parse().unwrap(),
    };
    let (action, held) = hold_back_enter(press.clone(), "To field");
    assert!(!held);
    assert_eq!(action, press);
    let type_action = Action::Type { text: NAME.into() };
    let (action, held) = hold_back_enter(type_action.clone(), "To field");
    assert!(!held);
    assert_eq!(action, type_action);
}

#[tokio::test]
async fn a_name_then_send_is_refused_and_the_planner_decides_again() {
    let backend = Arc::new(FakeBackend::new(0));
    let recorder = Arc::new(FakeRecorder::default());
    let policy = ScriptedPolicy::new(vec![
        Ok(fill_step("To field", NAME, false)),
        Ok(click("Send button")),
        Ok(done()),
    ]);
    let asked = policy.clone();
    let spawned = spawn(backend.clone(), recorder.clone(), policy, true);
    let status = finish(spawned.handle).await;
    assert!(matches!(status, SessionStatus::Done { .. }));
    // The send never ran: the fill's click is the only click.
    assert_eq!(clicks(&backend), 1);
    // One plain line in the history, one escalation, and the planner was
    // asked again: three calls for the two steps plus the refusal.
    assert_eq!(refusal_lines(&recorder), vec![not_sent_line(NAME)]);
    assert_eq!(escalations(&recorder), 1);
    assert_eq!(asked.calls().len(), 3);
}

#[tokio::test]
async fn enter_tab_submit_and_suggestion_each_close_the_bare_recipient() {
    for closer in [
        press_step("enter", "To field"),
        press_step("tab", "To field"),
        fill_step("To field", "someone@work.example", true),
        click("Contact suggestion for the team"),
    ] {
        assert!(send_runs_after(vec![fill_step("To field", NAME, false), closer]).await);
    }
}

#[tokio::test]
async fn an_address_recipient_passes() {
    // Typed as an address from the start: the check never opens.
    assert!(send_runs_after(vec![fill_step("To field", "someone@work.example", false)]).await);
    // A bare name, then the field refilled with an address: closed.
    assert!(
        send_runs_after(vec![
            fill_step("To field", NAME, false),
            fill_step("To field", "someone@work.example", false),
        ])
        .await
    );
}

#[tokio::test]
async fn send_in_a_chat_without_a_recipient_field_passes() {
    // The target says body and message, so it is never a recipient
    // field, and the send runs as before.
    assert!(send_runs_after(vec![fill_step("Message body field", "hello there", false)]).await);
}

#[tokio::test]
async fn two_refusals_then_the_user_is_asked() {
    let backend = Arc::new(FakeBackend::new(0));
    let recorder = Arc::new(FakeRecorder::default());
    let policy = ScriptedPolicy::new(vec![
        Ok(fill_step("To field", NAME, false)),
        Ok(click("Send button")),
        Ok(click("Send button")),
        Ok(click("Send button")),
        Ok(done()),
    ]);
    let mut spawned = spawn(backend.clone(), recorder.clone(), policy, true);
    // The third send goes to the user through the confirmation, with the
    // reason on it.
    let question = awaiting_confirmation(&mut spawned.events).await;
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
    // Two refusals went on the history, and the send ran after approval.
    assert_eq!(refusal_lines(&recorder).len(), 2);
    assert_eq!(escalations(&recorder), 2);
    assert!(matches!(
        backend.actions().last(),
        Some(Action::Click { .. })
    ));
}

#[tokio::test]
async fn the_approved_send_closes_the_name_and_later_sends_run() {
    let backend = Arc::new(FakeBackend::new(0));
    let recorder = Arc::new(FakeRecorder::default());
    let policy = ScriptedPolicy::new(vec![
        Ok(fill_step("To field", NAME, false)),
        Ok(click("Send button")),
        Ok(click("Send button")),
        Ok(click("Send button")),
        Ok(click("Send button")),
        Ok(done()),
    ]);
    let mut spawned = spawn(backend.clone(), recorder.clone(), policy, true);
    // Two refusals, then the user is asked once and says yes.
    let question = awaiting_confirmation(&mut spawned.events).await;
    assert!(question.contains("is only a name"), "{question}");
    spawned
        .commands
        .send(SessionCommand::Confirm { approved: true })
        .await
        .unwrap();
    // The approval closed the name: the last send still goes through the
    // confirmation, because a "Send button" click is risky on its own
    // words, but its question is the plain one. Had the name stayed
    // open, the last send would have carried the recipient line again.
    let question = awaiting_confirmation(&mut spawned.events).await;
    assert!(!question.contains("is only a name"), "{question}");
    spawned
        .commands
        .send(SessionCommand::Confirm { approved: true })
        .await
        .unwrap();
    let status = finish(spawned.handle).await;
    assert!(matches!(status, SessionStatus::Done { .. }));
    // The approved send ran, and with it the last one: the fill's click
    // plus the two sends.
    assert_eq!(clicks(&backend), 3);
    assert_eq!(refusal_lines(&recorder).len(), 2);
}

#[tokio::test]
async fn a_refused_send_stays_open_and_the_next_send_asks_again() {
    let backend = Arc::new(FakeBackend::new(0));
    let recorder = Arc::new(FakeRecorder::default());
    let policy = ScriptedPolicy::new(vec![
        Ok(fill_step("To field", NAME, false)),
        Ok(click("Send button")),
        Ok(click("Send button")),
        Ok(click("Send button")),
        Ok(click("Send button")),
        Ok(done()),
    ]);
    let mut spawned = spawn(backend.clone(), recorder.clone(), policy, true);
    // Two refusals, then the user is asked and says no.
    let question = awaiting_confirmation(&mut spawned.events).await;
    assert!(question.contains("is only a name"), "{question}");
    spawned
        .commands
        .send(SessionCommand::Confirm { approved: false })
        .await
        .unwrap();
    // The refusal left the name open: the next send asks the user again
    // instead of running by itself.
    let question = awaiting_confirmation(&mut spawned.events).await;
    assert!(question.contains("is only a name"), "{question}");
    spawned
        .commands
        .send(SessionCommand::Confirm { approved: true })
        .await
        .unwrap();
    let status = finish(spawned.handle).await;
    assert!(matches!(status, SessionStatus::Done { .. }));
    // Of the four sends only the last ran, after the approval; the fill's
    // click is the other one.
    assert_eq!(clicks(&backend), 2);
    assert_eq!(refusal_lines(&recorder).len(), 2);
}
