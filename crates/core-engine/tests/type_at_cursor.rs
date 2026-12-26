// Type-at-cursor engine and prompt tests; they use only the scripted fakes.
#![allow(clippy::unwrap_used)]

mod common;

use std::{sync::Arc, time::Duration};

use agent_types::{
    Action, ChatModel, Key, Modifier, MouseButton, NormPoint, SessionCommand, SessionStatus,
    TraceEvent,
};
use common::*;
use core_engine::{DirectPolicy, Engine, EngineConfig, GrowingPolicy, Policy, Step};

/// The engine config the type-at-cursor tests run with: the option on and
/// nothing else changed from the defaults that matter here.
fn config_type_at_cursor() -> EngineConfig {
    EngineConfig {
        max_ticks: 50,
        max_run_secs: 30,
        settle_ms: 0,
        type_at_cursor: true,
        ..EngineConfig::default()
    }
}

fn spawn_run(
    backend: Arc<FakeBackend>,
    policy: ScriptedPolicy,
    recorder: Arc<FakeRecorder>,
    config: EngineConfig,
) -> (
    tokio::task::JoinHandle<SessionStatus>,
    tokio::sync::mpsc::Sender<SessionCommand>,
    ScriptedPolicy,
) {
    let policy_handle = policy.clone();
    let (command_tx, mut command_rx) = tokio::sync::mpsc::channel(16);
    let (event_tx, _event_rx) = tokio::sync::broadcast::channel(128);
    let handle = tokio::spawn(async move {
        let mut engine = Engine::new(backend, Box::new(policy), recorder, config);
        engine.run("test goal", &mut command_rx, &event_tx).await
    });
    (handle, command_tx, policy_handle)
}

async fn finish(handle: tokio::task::JoinHandle<SessionStatus>) -> SessionStatus {
    tokio::time::timeout(Duration::from_secs(5), handle)
        .await
        .unwrap()
        .unwrap()
}

fn press(combo: &str) -> Step {
    Step::Act {
        action: Action::Press {
            combo: combo.parse().unwrap(),
        },
        target: String::new(),
        note: None,
        risk: false,
        why_risky: String::new(),
    }
}

fn click_at(at: NormPoint) -> Step {
    Step::Act {
        action: Action::Click {
            at,
            button: MouseButton::Left,
            count: 1,
        },
        target: "line".into(),
        note: None,
        risk: false,
        why_risky: String::new(),
    }
}

fn fill_replace(text: &str, at: NormPoint) -> Step {
    Step::Act {
        action: Action::Fill {
            at,
            text: text.into(),
            replace: true,
            submit: false,
        },
        target: "line".into(),
        note: None,
        risk: false,
        why_risky: String::new(),
    }
}

/// The select-all a replace-fill would press: Ctrl+A.
fn is_select_all(action: &Action) -> bool {
    match action {
        Action::Press { combo } => {
            combo.modifiers.contains(&Modifier::Ctrl) && combo.key == Key::Char('a')
        }
        _ => false,
    }
}

#[tokio::test]
async fn a_replace_fill_after_a_selection_types_over_it_without_selecting_all() {
    let backend = Arc::new(FakeBackend::new(0));
    backend.set_change_on_action(false);
    let recorder = Arc::new(FakeRecorder::default());
    let at = NormPoint::new(0.5, 0.5);
    // The recorded case: click a line, Home, Shift+End to select it, then a
    // replace-fill. The fill must type over the selection, not select all.
    let policy = ScriptedPolicy::new(vec![
        Ok(click_at(at)),
        Ok(press("home")),
        Ok(press("shift+end")),
        Ok(fill_replace("corrected line", at)),
        Ok(done()),
    ]);
    let (handle, _commands, _policy) = spawn_run(
        backend.clone(),
        policy,
        recorder.clone(),
        config_type_at_cursor(),
    );
    assert!(matches!(finish(handle).await, SessionStatus::Done { .. }));
    let actions = backend.actions();
    // No select-all reached the backend.
    assert!(!actions.iter().any(is_select_all));
    // The fill's text was typed, where the cursor is.
    assert!(
        actions
            .iter()
            .any(|action| matches!(action, Action::Type { text } if text == "corrected line"))
    );
    // The fill added no click of its own: only the first step clicked.
    assert_eq!(
        actions
            .iter()
            .filter(|action| matches!(action, Action::Click { .. }))
            .count(),
        1
    );
    // The escalation and the ledger say why the selection was kept.
    assert!(recorder.events().iter().any(|event| matches!(
        event,
        TraceEvent::Escalation { reason, .. } if reason == "kept_selection"
    )));
    assert!(recorder.events().iter().any(|event| matches!(
        event,
        TraceEvent::Ledger { line, .. } if line.contains("typed \"corrected line\" at the cursor")
    )));
}

#[tokio::test]
async fn a_replace_fill_without_a_selection_still_selects_all() {
    let backend = Arc::new(FakeBackend::new(0));
    backend.set_change_on_action(false);
    let recorder = Arc::new(FakeRecorder::default());
    let at = NormPoint::new(0.5, 0.5);
    // Nothing selected anything before the fill, so it runs as today.
    let policy = ScriptedPolicy::new(vec![Ok(fill_replace("corrected line", at)), Ok(done())]);
    let (handle, _commands, _policy) = spawn_run(
        backend.clone(),
        policy,
        recorder.clone(),
        config_type_at_cursor(),
    );
    assert!(matches!(finish(handle).await, SessionStatus::Done { .. }));
    let actions = backend.actions();
    // Select-all is pressed, as today, and the field is clicked first.
    assert!(actions.iter().any(is_select_all));
    assert!(
        actions
            .iter()
            .any(|action| matches!(action, Action::Click { .. }))
    );
    assert!(
        actions
            .iter()
            .any(|action| matches!(action, Action::Type { text } if text == "corrected line"))
    );
    // No escalation: the selection was not kept, because there was none.
    assert!(!recorder.events().iter().any(|event| matches!(
        event,
        TraceEvent::Escalation { reason, .. } if reason == "kept_selection"
    )));
}

#[tokio::test]
async fn a_correction_interrupts_typing_over_a_selection() {
    let backend = Arc::new(FakeBackend::new(0));
    backend.set_change_on_action(false);
    backend.set_type_delay(Duration::from_millis(150), 1);
    let recorder = Arc::new(FakeRecorder::default());
    let at = NormPoint::new(0.5, 0.5);
    // 44 characters: chunks of 20, 20 and 4.
    let long_text = "abcdefghijklmnopqrstuvwxyz0123456789abcdefgh";
    let policy = ScriptedPolicy::new(vec![
        Ok(press("shift+end")),
        Ok(fill_replace(long_text, at)),
        Ok(done()),
    ]);
    let (handle, commands, policy_handle) = spawn_run(
        backend.clone(),
        policy,
        recorder.clone(),
        config_type_at_cursor(),
    );
    // Wait for the press and the first two chunks, then correct mid-typing.
    tokio::time::timeout(Duration::from_secs(5), async {
        while backend.actions().len() < 3 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    commands
        .send(SessionCommand::Correct {
            text: "stop typing".into(),
        })
        .await
        .unwrap();
    assert!(matches!(finish(handle).await, SessionStatus::Done { .. }));
    // The last chunk never ran: press plus two 20-character chunks.
    assert_eq!(backend.actions().len(), 3);
    assert!(recorder.events().iter().any(|event| matches!(
        event,
        TraceEvent::Ledger { line, .. }
            if line == "Typing interrupted after 40 of 44 characters."
    )));
    assert!(
        policy_handle
            .calls()
            .iter()
            .any(|call| call.ledger.contains("UserUpdate: stop typing"))
    );
}

#[test]
fn the_option_off_prompt_is_byte_identical_for_both_policies() {
    let model: Arc<dyn ChatModel> = Arc::new(FakeChatModel::new(vec![]));
    let direct = DirectPolicy::new(model.clone());
    assert_eq!(direct.system_prompt(), core_engine::direct::SYSTEM_PROMPT);
    let growing = GrowingPolicy::new(model, 4);
    assert_eq!(growing.system_prompt(), core_engine::direct::SYSTEM_PROMPT);
}

#[test]
fn the_option_on_prompt_is_the_inserted_variant_for_both_policies() {
    let model: Arc<dyn ChatModel> = Arc::new(FakeChatModel::new(vec![]));
    let direct = DirectPolicy::new(model.clone()).with_type_at_cursor(true);
    assert_eq!(
        direct.system_prompt(),
        core_engine::direct::type_at_cursor_system_prompt()
    );
    let growing = GrowingPolicy::new(model, 4).with_type_at_cursor(true);
    assert_eq!(
        growing.system_prompt(),
        core_engine::direct::type_at_cursor_system_prompt()
    );
}
