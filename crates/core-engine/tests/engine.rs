// Test assertions intentionally unwrap fake channels and join handles.
#![allow(clippy::unwrap_used)]

mod common;

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use agent_types::{
    Action, Effort, ModelError, MouseButton, SessionCommand, SessionEvent, SessionStatus,
    TakeoverEvent, TraceEvent,
};
use common::*;
use core_engine::{DirectPolicy, Engine, EngineConfig, Step};
use image::{Rgb, RgbImage};
use serde_json::json;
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
    spawn_run_goal(backend, policy, recorder, config, "test goal")
}

fn spawn_run_goal(
    backend: Arc<FakeBackend>,
    policy: ScriptedPolicy,
    recorder: Arc<FakeRecorder>,
    config: EngineConfig,
    goal: &str,
) -> (
    JoinHandle<SessionStatus>,
    mpsc::Sender<SessionCommand>,
    broadcast::Receiver<SessionEvent>,
    ScriptedPolicy,
) {
    let policy_handle = policy.clone();
    let (command_tx, mut command_rx) = mpsc::channel(16);
    let (event_tx, event_rx) = broadcast::channel(128);
    let goal = goal.to_owned();
    let handle = tokio::spawn(async move {
        let mut engine = Engine::new(backend, Box::new(policy), recorder, config);
        engine.run(&goal, &mut command_rx, &event_tx).await
    });
    (handle, command_tx, event_rx, policy_handle)
}

async fn finish(handle: JoinHandle<SessionStatus>) -> SessionStatus {
    tokio::time::timeout(Duration::from_secs(2), handle)
        .await
        .unwrap()
        .unwrap()
}

async fn wait_for_status(
    events: &mut broadcast::Receiver<SessionEvent>,
    wanted: fn(&SessionStatus) -> bool,
) -> SessionStatus {
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            match events.recv().await.unwrap() {
                SessionEvent::Status { status } if wanted(&status) => return status,
                _ => {}
            }
        }
    })
    .await
    .unwrap()
}

async fn wait_for_policy_call(policy: &ScriptedPolicy) {
    tokio::time::timeout(Duration::from_secs(2), async {
        while policy.calls().is_empty() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
}

async fn wait_for_trace(
    events: &mut broadcast::Receiver<SessionEvent>,
    wanted: fn(&TraceEvent) -> bool,
) {
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            match events.recv().await.unwrap() {
                SessionEvent::Trace { event } if wanted(&event) => return,
                _ => {}
            }
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn happy_path_runs_action_and_finishes() {
    let backend = Arc::new(FakeBackend::new(0));
    let policy = ScriptedPolicy::new(vec![Ok(click("Compose button")), Ok(done())]);
    let recorder = Arc::new(FakeRecorder::default());
    let (handle, _commands, _events, _) =
        spawn_run(backend.clone(), policy, recorder.clone(), config());
    assert_eq!(
        finish(handle).await,
        SessionStatus::Done {
            message: "finished".into()
        }
    );
    assert_eq!(backend.actions().len(), 1);
    let frames = recorder.frames();
    assert_eq!(frames.len(), 2);
    let banner = frames[0].1.as_ref().unwrap().banner.clone();
    assert!(banner.contains("click"));
    assert!(banner.contains("Compose button"));
    assert!(frames[1].1.as_ref().unwrap().banner.contains("done"));
}

#[tokio::test]
async fn cancel_during_slow_model_is_prompt() {
    let backend = Arc::new(FakeBackend::new(0));
    let policy = ScriptedPolicy::new(vec![Ok(click("slow")), Ok(done())])
        .with_delay(Duration::from_secs(60));
    let (handle, commands, _events, _) =
        spawn_run(backend, policy, Arc::new(FakeRecorder::default()), config());
    tokio::time::sleep(Duration::from_millis(20)).await;
    let started = Instant::now();
    commands.send(SessionCommand::Cancel).await.unwrap();
    let status = tokio::time::timeout(Duration::from_millis(200), handle)
        .await
        .unwrap()
        .unwrap();
    assert!(started.elapsed() < Duration::from_millis(200));
    assert_eq!(status, SessionStatus::Cancelled);
}

#[tokio::test]
async fn correction_during_model_discards_answer() {
    let backend = Arc::new(FakeBackend::new(0));
    let policy = ScriptedPolicy::new(vec![Ok(click("old answer")), Ok(done())])
        .with_delay(Duration::from_secs(60));
    let (handle, commands, _events, policy_handle) =
        spawn_run(backend, policy, Arc::new(FakeRecorder::default()), config());
    tokio::time::sleep(Duration::from_millis(20)).await;
    commands
        .send(SessionCommand::Correct {
            text: "use the other button".into(),
        })
        .await
        .unwrap();
    assert_eq!(
        finish(handle).await,
        SessionStatus::Done {
            message: "finished".into()
        }
    );
    let calls = policy_handle.calls();
    assert_eq!(calls.len(), 2);
    assert!(calls[1].ledger.contains("UserUpdate: use the other button"));
}

#[tokio::test]
async fn risky_step_can_be_approved() {
    let backend = Arc::new(FakeBackend::new(0));
    let policy = ScriptedPolicy::new(vec![Ok(click("Send button")), Ok(done())]);
    let (handle, commands, mut events, _) = spawn_run(
        backend.clone(),
        policy,
        Arc::new(FakeRecorder::default()),
        config(),
    );
    wait_for_status(&mut events, |status| {
        matches!(status, SessionStatus::AwaitingConfirmation { .. })
    })
    .await;
    commands
        .send(SessionCommand::Confirm { approved: true })
        .await
        .unwrap();
    assert!(matches!(finish(handle).await, SessionStatus::Done { .. }));
    assert_eq!(backend.actions().len(), 1);
}

#[tokio::test]
async fn risky_step_can_be_rejected() {
    let backend = Arc::new(FakeBackend::new(0));
    let recorder = Arc::new(FakeRecorder::default());
    let policy = ScriptedPolicy::new(vec![Ok(click("Send button")), Ok(done())]);
    let (handle, commands, mut events, _) =
        spawn_run(backend.clone(), policy, recorder.clone(), config());
    wait_for_status(&mut events, |status| {
        matches!(status, SessionStatus::AwaitingConfirmation { .. })
    })
    .await;
    commands
        .send(SessionCommand::Confirm { approved: false })
        .await
        .unwrap();
    assert!(matches!(finish(handle).await, SessionStatus::Done { .. }));
    assert!(backend.actions().is_empty());
    assert!(recorder.events().iter().any(|event| matches!(
        event,
        TraceEvent::Ledger { line, .. }
            if line == "The user refused: click \"Send button\". Do not do this again."
    )));
    assert!(recorder.frames().iter().any(|(_, note)| {
        note.as_ref()
            .is_some_and(|note| note.banner.contains("refused"))
    }));
}

fn type_step_risky(text: &str) -> Step {
    Step::Act {
        action: Action::Type { text: text.into() },
        target: "To field".into(),
        note: None,
        risk: false,
        why_risky: String::new(),
    }
}

fn send_step(why_risky: &str) -> Step {
    Step::Act {
        action: Action::Click {
            at: point(),
            button: MouseButton::Left,
            count: 1,
        },
        target: "Send button".into(),
        note: None,
        risk: true,
        why_risky: why_risky.into(),
    }
}

async fn awaiting_question(events: &mut broadcast::Receiver<SessionEvent>) -> String {
    match wait_for_status(events, |status| {
        matches!(status, SessionStatus::AwaitingConfirmation { .. })
    })
    .await
    {
        SessionStatus::AwaitingConfirmation { question } => question,
        other => panic!("expected a confirmation, got {other:?}"),
    }
}

#[tokio::test]
async fn the_confirmation_shows_the_sentence_and_flags_text_the_user_never_gave() {
    let backend = Arc::new(FakeBackend::new(0));
    let recorder = Arc::new(FakeRecorder::default());
    let policy = ScriptedPolicy::new(vec![
        Ok(type_step_risky("accounting@example.com")),
        Ok(send_step(
            "This sends \"Fwd: Invoice 2214\" to accounting@example.com.",
        )),
        Ok(done()),
    ]);
    let (handle, commands, mut events, _) =
        spawn_run(backend.clone(), policy, recorder.clone(), config());
    let question = awaiting_question(&mut events).await;
    assert_eq!(
        question,
        "Confirm click \"Send button\"? This sends \"Fwd: Invoice 2214\" to \
         accounting@example.com. Not from you: accounting@example.com."
    );
    commands
        .send(SessionCommand::Confirm { approved: true })
        .await
        .unwrap();
    assert!(matches!(finish(handle).await, SessionStatus::Done { .. }));
    // The trace's confirmation event carries the full question.
    assert!(recorder.events().iter().any(|event| matches!(
        event,
        TraceEvent::Confirmation { question: traced, approved: true, .. } if traced == &question
    )));
}

#[tokio::test]
async fn a_restated_goal_never_counts_as_words_the_user_gave() {
    // The agent fills a field with an address the user never gave, then a
    // correction arrives and the restatement invents the same address even
    // though the user never said it. The restated goal reaches the prompt,
    // but the confirmation must still list the address as not from the
    // user: that check reads only the original goal and the user's own
    // words, never the restatement.
    let fill = || {
        json!({
            "seen": "a form with a To field", "progress": "", "action": "type",
            "target": "To field", "x": 100, "y": 100,
            "text": "someone@elsewhere.example", "replace": false, "submit": false,
            "risky": true,
            "why_risky": "This sends the message to someone@elsewhere.example."
        })
    };
    let model = Arc::new(FakeChatModel::from_json(vec![
        fill(),
        json!({"goal": "Send the message to someone@elsewhere.example instead"}),
        fill(),
        json!({
            "seen": "the message is sent", "progress": "", "action": "done",
            "target": "", "x": 0, "y": 0, "text": "finished", "risky": false
        }),
    ]));
    let backend = Arc::new(FakeBackend::new(0));
    let recorder = Arc::new(FakeRecorder::default());
    let (commands, mut command_rx) = mpsc::channel(16);
    let (event_tx, mut events) = broadcast::channel(128);
    let mut engine = Engine::new(
        backend.clone(),
        Box::new(DirectPolicy::new(model)),
        recorder.clone(),
        config(),
    );
    let handle =
        tokio::spawn(async move { engine.run("Write a note", &mut command_rx, &event_tx).await });

    // The first risky step waits for confirmation, and the address the user
    // never gave is listed.
    let first = awaiting_question(&mut events).await;
    assert!(first.contains("Not from you: someone@elsewhere.example"));

    // A correction while the confirmation waits replans the step.
    commands
        .send(SessionCommand::Correct {
            text: "send it now".into(),
        })
        .await
        .unwrap();

    // The replan saw the restated goal in its prompt, but the new
    // confirmation still reports the address as not from the user: the
    // restatement never counts as words the user gave.
    let second = awaiting_question(&mut events).await;
    assert!(second.contains("Not from you: someone@elsewhere.example"));

    commands
        .send(SessionCommand::Confirm { approved: true })
        .await
        .unwrap();
    assert!(matches!(finish(handle).await, SessionStatus::Done { .. }));
    drop(commands);
    // The interrupted action never ran: exactly one click, from the approved
    // fill. (The fill also types in chunks, so the raw count is higher.)
    let clicks = backend
        .actions()
        .iter()
        .filter(|action| matches!(action, Action::Click { .. }))
        .count();
    assert_eq!(clicks, 1);

    // The restated goal reached the replan prompt, and one event records it.
    let prompts: Vec<String> = recorder
        .events()
        .iter()
        .filter_map(|event| match event {
            TraceEvent::PlannerRequest { prompt, .. } => Some(prompt.clone()),
            _ => None,
        })
        .collect();
    assert!(
        prompts.iter().any(|prompt| prompt
            .contains("Goal now: Send the message to someone@elsewhere.example instead")),
        "the replan prompt did not carry the restated goal: {prompts:?}"
    );
    assert!(
        recorder
            .events()
            .iter()
            .any(|event| matches!(event, TraceEvent::GoalRestated { .. })),
        "no GoalRestated event was recorded"
    );
}

#[tokio::test]
async fn an_engine_marked_risk_shows_no_details() {
    // "Send button" is risky by the engine's own word list; the model did
    // not mark it and gave no sentence.
    let backend = Arc::new(FakeBackend::new(0));
    let policy = ScriptedPolicy::new(vec![Ok(click("Send button")), Ok(done())]);
    let (handle, commands, mut events, _) =
        spawn_run(backend, policy, Arc::new(FakeRecorder::default()), config());
    let question = awaiting_question(&mut events).await;
    assert_eq!(
        question,
        "Confirm click \"Send button\"? The agent gave no details."
    );
    commands
        .send(SessionCommand::Confirm { approved: true })
        .await
        .unwrap();
    assert!(matches!(finish(handle).await, SessionStatus::Done { .. }));
}

#[tokio::test]
async fn an_address_from_the_goal_is_not_flagged() {
    let backend = Arc::new(FakeBackend::new(0));
    let policy = ScriptedPolicy::new(vec![
        Ok(type_step_risky("accounting@example.com")),
        Ok(send_step(
            "This sends the report to accounting@example.com.",
        )),
        Ok(done()),
    ]);
    let (handle, commands, mut events, _) = spawn_run_goal(
        backend,
        policy,
        Arc::new(FakeRecorder::default()),
        config(),
        "Email accounting@example.com that the report is ready",
    );
    let question = awaiting_question(&mut events).await;
    assert_eq!(
        question,
        "Confirm click \"Send button\"? This sends the report to accounting@example.com."
    );
    commands
        .send(SessionCommand::Confirm { approved: true })
        .await
        .unwrap();
    assert!(matches!(finish(handle).await, SessionStatus::Done { .. }));
}

#[tokio::test]
async fn a_correction_that_gives_the_address_removes_the_warning() {
    let backend = Arc::new(FakeBackend::new(0));
    let recorder = Arc::new(FakeRecorder::default());
    // The first call is slow and expendable: the correction lands during
    // it, so the replanned steps run with the user's words on file.
    let policy = ScriptedPolicy::new(vec![
        Ok(click("stale field")),
        Ok(type_step_risky("accounting@example.com")),
        Ok(send_step(
            "This sends the report to accounting@example.com.",
        )),
        Ok(done()),
    ])
    .with_delay(Duration::from_secs(60));
    let (handle, commands, mut events, _) =
        spawn_run(backend.clone(), policy, recorder.clone(), config());
    tokio::time::sleep(Duration::from_millis(20)).await;
    commands
        .send(SessionCommand::Correct {
            text: "send it to accounting@example.com".into(),
        })
        .await
        .unwrap();
    let question = awaiting_question(&mut events).await;
    assert_eq!(
        question,
        "Confirm click \"Send button\"? This sends the report to accounting@example.com."
    );
    commands
        .send(SessionCommand::Confirm { approved: true })
        .await
        .unwrap();
    assert!(matches!(finish(handle).await, SessionStatus::Done { .. }));
    // The stale click never ran; the address was typed and then sent.
    let actions = backend.actions();
    assert!(matches!(actions.first(), Some(Action::Type { .. })));
    assert!(matches!(actions.last(), Some(Action::Click { .. })));
}

#[tokio::test]
async fn a_risky_fill_shows_its_text_and_flags_a_missing_recipient() {
    let backend = Arc::new(FakeBackend::new(0));
    let policy = ScriptedPolicy::new(vec![
        Ok(Step::Act {
            action: Action::Fill {
                at: point(),
                text: "accounting@example.com".into(),
                replace: false,
                submit: true,
            },
            target: "To field".into(),
            note: None,
            risk: true,
            why_risky: "This sends \"Fwd: Invoice 2214\" to accounting@example.com.".into(),
        }),
        Ok(done()),
    ]);
    let (handle, commands, mut events, _) = spawn_run(
        backend.clone(),
        policy,
        Arc::new(FakeRecorder::default()),
        config(),
    );
    let question = awaiting_question(&mut events).await;
    // The base question already shows the fill's text; the model's sentence
    // follows; the address the user never gave is listed last.
    assert_eq!(
        question,
        "Confirm filling \"To field\" with \"accounting@example.com\" and pressing Enter? \
         This sends \"Fwd: Invoice 2214\" to accounting@example.com. \
         Not from you: accounting@example.com."
    );
    commands
        .send(SessionCommand::Confirm { approved: true })
        .await
        .unwrap();
    assert!(matches!(finish(handle).await, SessionStatus::Done { .. }));
    // The fill ran after the approval: the click, the two typed chunks and
    // the Enter.
    let actions = backend.actions();
    assert!(matches!(actions.first(), Some(Action::Click { .. })));
    assert!(matches!(actions.last(), Some(Action::Press { .. })));
}

#[tokio::test]
async fn text_a_fill_typed_counts_as_typed_text() {
    let backend = Arc::new(FakeBackend::new(0));
    let policy = ScriptedPolicy::new(vec![
        Ok(Step::Act {
            action: Action::Fill {
                at: point(),
                text: "accounting@example.com".into(),
                replace: false,
                submit: false,
            },
            target: "To field".into(),
            note: None,
            risk: false,
            why_risky: String::new(),
        }),
        Ok(send_step(
            "This sends the report to accounting@example.com.",
        )),
        Ok(done()),
    ]);
    let (handle, commands, mut events, _) = spawn_run(
        backend.clone(),
        policy,
        Arc::new(FakeRecorder::default()),
        config(),
    );
    // The fill ran without confirmation; the risky click that follows sees
    // the address in the text the fill typed.
    let question = awaiting_question(&mut events).await;
    assert_eq!(
        question,
        "Confirm click \"Send button\"? This sends the report to accounting@example.com. \
         Not from you: accounting@example.com."
    );
    commands
        .send(SessionCommand::Confirm { approved: true })
        .await
        .unwrap();
    assert!(matches!(finish(handle).await, SessionStatus::Done { .. }));
}

#[tokio::test]
async fn a_partial_fill_counts_only_the_characters_it_typed() {
    let backend = Arc::new(FakeBackend::new(0));
    // Each typed chunk is slow, so a correction lands between chunks.
    backend.set_type_delay(Duration::from_millis(150), 0);
    // 55 characters: chunks of 20, 20 and 15. The address only becomes
    // whole within the second chunk.
    let text = "please use accounting@example.com as the address";
    let policy = ScriptedPolicy::new(vec![
        Ok(Step::Act {
            action: Action::Fill {
                at: point(),
                text: text.into(),
                replace: false,
                submit: true,
            },
            target: "To field".into(),
            note: None,
            risk: false,
            why_risky: String::new(),
        }),
        Ok(send_step(
            "This sends the report to accounting@example.com.",
        )),
        Ok(done()),
    ]);
    let (handle, commands, mut events, _) = spawn_run(
        backend.clone(),
        policy,
        Arc::new(FakeRecorder::default()),
        config(),
    );
    tokio::time::timeout(Duration::from_secs(2), async {
        // The click and the first chunk are on the backend; the second
        // chunk is slow, so the correction lands while it runs.
        while backend.actions().len() < 2 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    commands
        .send(SessionCommand::Correct {
            text: "stop".into(),
        })
        .await
        .unwrap();
    // The fill stopped after 20 characters, and those 20 do not carry a
    // whole address, so the risky click's question stays quiet about it.
    let question = awaiting_question(&mut events).await;
    assert_eq!(
        question,
        "Confirm click \"Send button\"? This sends the report to accounting@example.com."
    );
    commands
        .send(SessionCommand::Confirm { approved: true })
        .await
        .unwrap();
    assert!(matches!(finish(handle).await, SessionStatus::Done { .. }));
}

#[tokio::test]
async fn a_partial_fill_that_typed_the_address_counts_it() {
    let backend = Arc::new(FakeBackend::new(0));
    backend.set_type_delay(Duration::from_millis(150), 0);
    let text = "please use accounting@example.com as the address";
    let policy = ScriptedPolicy::new(vec![
        Ok(Step::Act {
            action: Action::Fill {
                at: point(),
                text: text.into(),
                replace: false,
                submit: true,
            },
            target: "To field".into(),
            note: None,
            risk: false,
            why_risky: String::new(),
        }),
        Ok(send_step(
            "This sends the report to accounting@example.com.",
        )),
        Ok(done()),
    ]);
    let (handle, commands, mut events, _) = spawn_run(
        backend.clone(),
        policy,
        Arc::new(FakeRecorder::default()),
        config(),
    );
    tokio::time::timeout(Duration::from_secs(2), async {
        // The click and both first chunks are on the backend; the third is
        // slow, so the correction lands while it runs.
        while backend.actions().len() < 3 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    commands
        .send(SessionCommand::Correct {
            text: "stop".into(),
        })
        .await
        .unwrap();
    // The fill stopped after 40 characters, and those carry the whole
    // address, so the risky click's question flags it.
    let question = awaiting_question(&mut events).await;
    assert_eq!(
        question,
        "Confirm click \"Send button\"? This sends the report to accounting@example.com. \
         Not from you: accounting@example.com."
    );
    commands
        .send(SessionCommand::Confirm { approved: true })
        .await
        .unwrap();
    assert!(matches!(finish(handle).await, SessionStatus::Done { .. }));
}

#[tokio::test]
async fn no_progress_escalates_and_uses_high_effort_once() {
    let backend = Arc::new(FakeBackend::new(0));
    backend.set_change_on_action(false);
    let recorder = Arc::new(FakeRecorder::default());
    let policy = ScriptedPolicy::new(vec![Ok(click("first")), Ok(click("second")), Ok(done())]);
    let (handle, _commands, _events, policy_handle) =
        spawn_run(backend, policy, recorder.clone(), config());
    assert!(matches!(finish(handle).await, SessionStatus::Done { .. }));
    let escalations = recorder
        .events()
        .into_iter()
        .filter(|event| matches!(event, TraceEvent::Escalation { reason, .. } if reason == "no_visual_change"))
        .count();
    assert_eq!(escalations, 1);
    let calls = policy_handle.calls();
    assert_eq!(calls[0].effort, Effort::Low);
    assert_eq!(calls[1].effort, Effort::Low);
    assert_eq!(calls[2].effort, Effort::High);
}

#[tokio::test]
async fn a_default_run_sends_low_effort() {
    // With the default config every request keeps the old Low effort.
    let backend = Arc::new(FakeBackend::new(0));
    let recorder = Arc::new(FakeRecorder::default());
    let policy = ScriptedPolicy::new(vec![Ok(click("first")), Ok(done())]);
    let (handle, _commands, _events, policy_handle) =
        spawn_run(backend, policy, recorder, config());
    assert!(matches!(finish(handle).await, SessionStatus::Done { .. }));
    let calls = policy_handle.calls();
    assert_eq!(calls[0].effort, Effort::Low);
    assert_eq!(calls[1].effort, Effort::Low);
}

#[tokio::test]
async fn a_medium_run_escalates_to_high_and_back_to_medium() {
    let backend = Arc::new(FakeBackend::new(0));
    backend.set_change_on_action(false);
    // The first two actions land on an unchanged screen and escalate; the
    // third lands on a changed one, so the run recovers.
    backend.set_action_frames(vec![frame(0), frame(0), frame(200)]);
    let recorder = Arc::new(FakeRecorder::default());
    let mut limits = config();
    limits.effort = Effort::Medium;
    let policy = ScriptedPolicy::new(vec![
        Ok(click("first")),
        Ok(click("second")),
        Ok(click("third")),
        Ok(done()),
    ]);
    let (handle, _commands, _events, policy_handle) = spawn_run(backend, policy, recorder, limits);
    assert!(matches!(finish(handle).await, SessionStatus::Done { .. }));
    let calls = policy_handle.calls();
    // The run starts at the configured effort, not at Low.
    assert_eq!(calls[0].effort, Effort::Medium);
    assert_eq!(calls[1].effort, Effort::Medium);
    // The second no-change action escalates the next request to High...
    assert_eq!(calls[2].effort, Effort::High);
    // ...and the request after the escalation is the normal effort again.
    assert_eq!(calls[3].effort, Effort::Medium);
}

#[tokio::test]
async fn pointer_takeover_pauses_until_resume() {
    let backend = Arc::new(FakeBackend::new(0));
    let policy = ScriptedPolicy::new(vec![Ok(click("slow")), Ok(done())])
        .with_delay(Duration::from_secs(60));
    let (handle, commands, mut events, policy_handle) = spawn_run(
        backend.clone(),
        policy,
        Arc::new(FakeRecorder::default()),
        config(),
    );
    wait_for_policy_call(&policy_handle).await;
    backend.send_takeover(TakeoverEvent::PointerMoved);
    wait_for_status(&mut events, |status| *status == SessionStatus::Paused).await;
    commands.send(SessionCommand::Resume).await.unwrap();
    assert!(matches!(finish(handle).await, SessionStatus::Done { .. }));
}

#[tokio::test]
async fn max_ticks_fails_the_run() {
    let backend = Arc::new(FakeBackend::new(0));
    backend.set_change_on_action(false);
    let policy = ScriptedPolicy::new(vec![Ok(click("again"))]);
    let mut limits = config();
    limits.max_ticks = 1;
    let (handle, _commands, _events, _) =
        spawn_run(backend, policy, Arc::new(FakeRecorder::default()), limits);
    assert!(matches!(finish(handle).await, SessionStatus::Failed { .. }));
}

#[tokio::test]
async fn compaction_preserves_user_updates() {
    let backend = Arc::new(FakeBackend::new(0));
    let recorder = Arc::new(FakeRecorder::default());
    let policy = ScriptedPolicy::new(vec![Ok(click("first")), Ok(done())]);
    let mut limits = config();
    limits.ledger_compact_threshold = 1;
    let (handle, commands, mut events, policy_handle) =
        spawn_run(backend, policy, recorder.clone(), limits);
    wait_for_trace(&mut events, |event| {
        matches!(event, TraceEvent::ActionExec { .. })
    })
    .await;
    commands
        .send(SessionCommand::Correct {
            text: "keep this correction".into(),
        })
        .await
        .unwrap();
    assert!(matches!(finish(handle).await, SessionStatus::Done { .. }));
    assert!(
        recorder
            .events()
            .iter()
            .any(|event| matches!(event, TraceEvent::Compaction { .. }))
    );
    let calls = policy_handle.calls();
    assert!(
        calls
            .last()
            .unwrap()
            .ledger
            .contains("UserUpdate: keep this correction")
    );
}

#[tokio::test]
async fn planner_trace_events_are_broadcast() {
    let backend = Arc::new(FakeBackend::new(0));
    let model = Arc::new(FakeChatModel::from_json(vec![json!({
        "seen": "done", "progress": "", "action": "done", "target": "",
        "x": 0, "y": 0, "text": "finished", "risky": false
    })]));
    let recorder = Arc::new(FakeRecorder::default());
    let (command_tx, mut command_rx) = mpsc::channel(4);
    let (event_tx, mut event_rx) = broadcast::channel(32);
    let mut engine = Engine::new(
        backend,
        Box::new(DirectPolicy::new(model)),
        recorder,
        config(),
    );
    let status = engine.run("test goal", &mut command_rx, &event_tx).await;
    assert!(matches!(status, SessionStatus::Done { .. }));
    drop(command_tx);
    let mut planner_events = 0;
    while let Ok(event) = event_rx.try_recv() {
        if let SessionEvent::Trace { event } = event {
            planner_events += usize::from(matches!(
                event,
                TraceEvent::PlannerRequest { .. } | TraceEvent::PlannerResponse { .. }
            ));
        }
    }
    assert_eq!(planner_events, 2);
}

#[tokio::test]
async fn the_engine_passes_the_turn_limit_to_the_policy() {
    // A four-turn run ends at the tick limit after its planner calls:
    // the first sees the plain count, the rest the warning, because a
    // four-turn run warns from turn 2. Both states come from the engine's
    // own max_ticks, carried in the StepContext.
    let backend = Arc::new(FakeBackend::new(0));
    let click = || {
        json!({
            "seen": "The screen is unchanged.", "progress": "", "action": "click",
            "target": "Compose button", "x": 250, "y": 750, "text": "", "risky": false
        })
    };
    let model = Arc::new(FakeChatModel::from_json(vec![
        click(),
        click(),
        click(),
        click(),
    ]));
    let recorder = Arc::new(FakeRecorder::default());
    let mut limits = config();
    limits.max_ticks = 4;
    let (command_tx, mut command_rx) = mpsc::channel(4);
    let (event_tx, _event_rx) = broadcast::channel(32);
    let mut engine = Engine::new(
        backend,
        Box::new(DirectPolicy::new(model)),
        recorder.clone(),
        limits,
    );
    let status = engine.run("test goal", &mut command_rx, &event_tx).await;
    assert!(matches!(status, SessionStatus::Failed { .. }));
    drop(command_tx);
    let prompts: Vec<String> = recorder
        .events()
        .into_iter()
        .filter_map(|event| match event {
            TraceEvent::PlannerRequest { prompt, .. } => Some(prompt),
            _ => None,
        })
        .collect();
    assert_eq!(prompts.len(), 4);
    assert!(
        prompts[0].contains("Turn 1 of 4.\n"),
        "the first call did not see the turn line: {}",
        prompts[0]
    );
    assert!(
        prompts[1].contains(
            "Turn 2 of 4. Few turns remain: finish, or ask the user for what is missing.\n"
        ),
        "the second call did not see the warning: {}",
        prompts[1]
    );
    assert!(
        prompts[3].contains(
            "Turn 4 of 4. Few turns remain: finish, or ask the user for what is missing.\n"
        ),
        "the last call did not see the warning: {}",
        prompts[3]
    );
    assert!(!prompts[0].contains("Few turns remain"));
}

#[tokio::test]
async fn model_error_is_retried_once() {
    let backend = Arc::new(FakeBackend::new(0));
    let policy = ScriptedPolicy::new(vec![Err("bad response".into()), Ok(done())]);
    let recorder = Arc::new(FakeRecorder::default());
    let (handle, _commands, _events, policy_handle) =
        spawn_run(backend, policy, recorder.clone(), config());
    assert!(matches!(finish(handle).await, SessionStatus::Done { .. }));
    assert_eq!(policy_handle.calls().len(), 2);
    assert!(recorder.events().iter().any(|event| matches!(
        event,
        TraceEvent::Ledger { line, .. } if line.contains("Retrying once")
    )));
}

#[tokio::test]
async fn repeated_mistake_adds_ledger_and_high_effort() {
    let backend = Arc::new(FakeBackend::new(0));
    backend.set_change_on_action(false);
    let recorder = Arc::new(FakeRecorder::default());
    let policy = ScriptedPolicy::new(vec![Ok(click("same")), Ok(click("same")), Ok(done())]);
    let (handle, _commands, _events, policy_handle) =
        spawn_run(backend, policy, recorder.clone(), config());
    assert!(matches!(finish(handle).await, SessionStatus::Done { .. }));
    assert!(recorder.events().iter().any(|event| matches!(
        event,
        TraceEvent::Ledger { line, .. } if line.contains("repeated click")
    )));
    assert_eq!(policy_handle.calls()[2].effort, Effort::High);
}

#[tokio::test]
async fn three_no_progress_escalations_fail() {
    let backend = Arc::new(FakeBackend::new(0));
    backend.set_change_on_action(false);
    let policy = ScriptedPolicy::new(vec![Ok(click("one")), Ok(click("two")), Ok(click("three"))]);
    let mut limits = config();
    limits.no_progress_limit = 1;
    let (handle, _commands, _events, _) =
        spawn_run(backend, policy, Arc::new(FakeRecorder::default()), limits);
    assert!(matches!(finish(handle).await, SessionStatus::Failed { .. }));
}

#[tokio::test]
async fn correction_during_confirmation_drops_the_action() {
    let backend = Arc::new(FakeBackend::new(0));
    let policy = ScriptedPolicy::new(vec![Ok(click("Send")), Ok(done())]);
    let (handle, commands, mut events, policy_handle) = spawn_run(
        backend.clone(),
        policy,
        Arc::new(FakeRecorder::default()),
        config(),
    );
    wait_for_status(&mut events, |status| {
        matches!(status, SessionStatus::AwaitingConfirmation { .. })
    })
    .await;
    commands
        .send(SessionCommand::Correct {
            text: "make it Alex instead".into(),
        })
        .await
        .unwrap();
    assert!(matches!(finish(handle).await, SessionStatus::Done { .. }));
    assert!(backend.actions().is_empty());
    let calls = policy_handle.calls();
    assert_eq!(calls.len(), 2);
    assert!(calls[1].ledger.contains("UserUpdate: make it Alex instead"));
}

#[tokio::test]
async fn queued_approval_cannot_resurrect_a_corrected_action() {
    let backend = Arc::new(FakeBackend::new(0));
    let policy = ScriptedPolicy::new(vec![Ok(click("Send")), Ok(click("Send")), Ok(done())]);
    let (handle, commands, mut events, _) = spawn_run(
        backend.clone(),
        policy,
        Arc::new(FakeRecorder::default()),
        config(),
    );
    wait_for_status(&mut events, |status| {
        matches!(status, SessionStatus::AwaitingConfirmation { .. })
    })
    .await;
    commands
        .send(SessionCommand::Correct {
            text: "use Alex instead".into(),
        })
        .await
        .unwrap();
    commands
        .send(SessionCommand::Confirm { approved: true })
        .await
        .unwrap();
    wait_for_status(&mut events, |status| {
        matches!(status, SessionStatus::AwaitingConfirmation { .. })
    })
    .await;
    commands
        .send(SessionCommand::Confirm { approved: false })
        .await
        .unwrap();
    assert!(matches!(finish(handle).await, SessionStatus::Done { .. }));
    assert!(backend.actions().is_empty());
}

#[tokio::test]
async fn pointer_movement_does_not_pause_a_confirmation() {
    let backend = Arc::new(FakeBackend::new(0));
    let policy = ScriptedPolicy::new(vec![Ok(click("Send")), Ok(done())]);
    let (handle, commands, mut events, _) = spawn_run(
        backend.clone(),
        policy,
        Arc::new(FakeRecorder::default()),
        config(),
    );
    wait_for_status(&mut events, |status| {
        matches!(status, SessionStatus::AwaitingConfirmation { .. })
    })
    .await;
    backend.send_takeover(TakeoverEvent::PointerMoved);
    commands
        .send(SessionCommand::Confirm { approved: true })
        .await
        .unwrap();
    assert!(matches!(finish(handle).await, SessionStatus::Done { .. }));
    assert_eq!(backend.actions().len(), 1);
}

#[tokio::test]
async fn double_escape_still_cancels_a_confirmation() {
    let backend = Arc::new(FakeBackend::new(0));
    let policy = ScriptedPolicy::new(vec![Ok(click("Send"))]);
    let (handle, _commands, mut events, _) = spawn_run(
        backend.clone(),
        policy,
        Arc::new(FakeRecorder::default()),
        config(),
    );
    wait_for_status(&mut events, |status| {
        matches!(status, SessionStatus::AwaitingConfirmation { .. })
    })
    .await;
    backend.send_takeover(TakeoverEvent::DoubleEscape);
    assert_eq!(finish(handle).await, SessionStatus::Cancelled);
    assert!(backend.actions().is_empty());
}

#[tokio::test]
async fn pause_during_confirmation_replans_after_resume() {
    let backend = Arc::new(FakeBackend::new(0));
    let policy = ScriptedPolicy::new(vec![Ok(click("Send")), Ok(done())]);
    let (handle, commands, mut events, policy_handle) = spawn_run(
        backend.clone(),
        policy,
        Arc::new(FakeRecorder::default()),
        config(),
    );
    wait_for_status(&mut events, |status| {
        matches!(status, SessionStatus::AwaitingConfirmation { .. })
    })
    .await;
    commands.send(SessionCommand::Pause).await.unwrap();
    wait_for_status(&mut events, |status| *status == SessionStatus::Paused).await;
    assert!(backend.actions().is_empty());
    commands.send(SessionCommand::Resume).await.unwrap();
    assert!(matches!(finish(handle).await, SessionStatus::Done { .. }));
    assert!(backend.actions().is_empty());
    assert_eq!(policy_handle.calls().len(), 2);
}

#[tokio::test]
async fn correction_while_paused_resumes_the_run() {
    let backend = Arc::new(FakeBackend::new(0));
    let policy = ScriptedPolicy::new(vec![Ok(click("slow")), Ok(done())])
        .with_delay(Duration::from_secs(60));
    let (handle, commands, mut events, policy_handle) =
        spawn_run(backend, policy, Arc::new(FakeRecorder::default()), config());
    wait_for_policy_call(&policy_handle).await;
    commands.send(SessionCommand::Pause).await.unwrap();
    wait_for_status(&mut events, |status| *status == SessionStatus::Paused).await;
    commands
        .send(SessionCommand::Correct {
            text: "new instruction".into(),
        })
        .await
        .unwrap();
    assert!(matches!(finish(handle).await, SessionStatus::Done { .. }));
    assert!(
        policy_handle.calls()[1]
            .ledger
            .contains("UserUpdate: new instruction")
    );
}

#[tokio::test]
async fn approval_rechecks_the_screen_and_drops_a_stale_action() {
    let backend = Arc::new(FakeBackend::new(0));
    let recorder = Arc::new(FakeRecorder::default());
    let policy = ScriptedPolicy::new(vec![Ok(click("Send")), Ok(done())]);
    let (handle, commands, mut events, policy_handle) =
        spawn_run(backend.clone(), policy, recorder.clone(), config());
    wait_for_status(&mut events, |status| {
        matches!(status, SessionStatus::AwaitingConfirmation { .. })
    })
    .await;
    backend.set_frame(frame(255));
    commands
        .send(SessionCommand::Confirm { approved: true })
        .await
        .unwrap();
    assert!(matches!(finish(handle).await, SessionStatus::Done { .. }));
    assert!(backend.actions().is_empty());
    assert!(recorder.events().iter().any(|event| matches!(
        event,
        TraceEvent::Ledger { line, .. }
            if line.contains("Screen changed while awaiting confirmation")
    )));
    assert_eq!(policy_handle.calls().len(), 2);
}

#[tokio::test]
async fn second_consecutive_stale_drop_needs_user() {
    let backend = Arc::new(FakeBackend::new(0));
    let policy = ScriptedPolicy::new(vec![Ok(click("Send")), Ok(click("Send"))]);
    let (handle, commands, mut events, policy_handle) = spawn_run(
        backend.clone(),
        policy,
        Arc::new(FakeRecorder::default()),
        config(),
    );
    for first in [true, false] {
        wait_for_status(&mut events, |status| {
            matches!(status, SessionStatus::AwaitingConfirmation { .. })
        })
        .await;
        backend.set_frame(frame(if first { 255 } else { 0 }));
        commands
            .send(SessionCommand::Confirm { approved: true })
            .await
            .unwrap();
    }
    let status = finish(handle).await;
    let SessionStatus::NeedsUser { question } = status else {
        panic!("expected needs_user");
    };
    assert!(question.contains("screen keeps changing"));
    assert!(backend.actions().is_empty());
    assert_eq!(policy_handle.calls().len(), 2);
}

#[tokio::test]
async fn correction_interrupts_typing_after_completed_chunks() {
    let backend = Arc::new(FakeBackend::new(0));
    backend.set_change_on_action(false);
    backend.set_type_delay(Duration::from_millis(150), 1);
    let recorder = Arc::new(FakeRecorder::default());
    let policy = ScriptedPolicy::new(vec![
        Ok(type_step("abcdefghijklmnopqrstuvwxyz0123456789abcdefgh")),
        Ok(done()),
    ]);
    let (handle, commands, _events, policy_handle) =
        spawn_run(backend.clone(), policy, recorder.clone(), config());
    tokio::time::timeout(Duration::from_secs(2), async {
        while backend.actions().len() < 2 {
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
    let actions = backend.actions();
    assert_eq!(actions.len(), 2);
    let Action::Type { text } = &actions[1] else {
        panic!("expected a typing action");
    };
    assert_eq!(text.chars().count(), 20);
    assert!(recorder.events().iter().any(|event| matches!(
        event,
        TraceEvent::Ledger { line, .. }
            if line == "Typing interrupted after 40 of 44 characters."
    )));
    assert!(
        policy_handle.calls()[1]
            .ledger
            .contains("UserUpdate: stop typing")
    );
}

#[tokio::test]
async fn transport_errors_retry_without_a_model_mistake() {
    let backend = Arc::new(FakeBackend::new(0));
    let recorder = Arc::new(FakeRecorder::default());
    let policy = ScriptedPolicy::with_errors(vec![
        Err(ModelError::Transport("offline".into())),
        Ok(done()),
    ]);
    let (handle, _commands, _events, policy_handle) =
        spawn_run(backend, policy, recorder.clone(), config());
    assert!(matches!(finish(handle).await, SessionStatus::Done { .. }));
    assert_eq!(policy_handle.calls().len(), 2);
    assert!(!recorder.events().iter().any(|event| matches!(
        event,
        TraceEvent::Ledger { line, .. } if line.contains("MISTAKE: model response failed")
    )));
    assert!(recorder.events().iter().any(|event| matches!(
        event,
        TraceEvent::Error { message } if message.contains("model request failed")
    )));
}

#[tokio::test]
async fn second_identical_refusal_needs_user_guidance() {
    let backend = Arc::new(FakeBackend::new(0));
    let recorder = Arc::new(FakeRecorder::default());
    let policy = ScriptedPolicy::new(vec![Ok(click("Send")), Ok(click("Send"))]);
    let (handle, commands, mut events, _) =
        spawn_run(backend.clone(), policy, recorder.clone(), config());
    for _ in 0..2 {
        wait_for_status(&mut events, |status| {
            matches!(status, SessionStatus::AwaitingConfirmation { .. })
        })
        .await;
        commands
            .send(SessionCommand::Confirm { approved: false })
            .await
            .unwrap();
    }
    let status = finish(handle).await;
    let SessionStatus::NeedsUser { question } = status else {
        panic!("expected needs_user");
    };
    assert!(question.contains("What should I do instead?"));
    assert!(backend.actions().is_empty());
    let refusals = recorder
        .events()
        .into_iter()
        .filter(|event| {
            matches!(
                event,
                TraceEvent::Ledger { line, .. }
                    if line == "The user refused: click \"Send\". Do not do this again."
            )
        })
        .count();
    assert_eq!(refusals, 2);
    assert_eq!(
        recorder
            .frames()
            .into_iter()
            .filter(|(_, note)| note
                .as_ref()
                .is_some_and(|note| note.banner.contains("refused")))
            .count(),
        2
    );
}

#[tokio::test]
async fn ask_user_records_an_annotated_frame() {
    let backend = Arc::new(FakeBackend::new(0));
    let recorder = Arc::new(FakeRecorder::default());
    let policy = ScriptedPolicy::new(vec![Ok(Step::AskUser {
        question: "Which option?".into(),
    })]);
    let (handle, _commands, _events, _) = spawn_run(backend, policy, recorder.clone(), config());
    assert!(matches!(
        finish(handle).await,
        SessionStatus::NeedsUser { .. }
    ));
    assert!(recorder.frames().iter().any(|(_, note)| {
        note.as_ref()
            .is_some_and(|note| note.banner.contains("ask_user"))
    }));
}

#[tokio::test]
async fn ledger_names_what_was_typed_and_pressed() {
    let backend = Arc::new(FakeBackend::new(0));
    let recorder = Arc::new(FakeRecorder::default());
    let long_text = "a".repeat(100);
    let policy = ScriptedPolicy::new(vec![
        Ok(click("search field")),
        Ok(Step::Act {
            action: Action::Type {
                text: "Tin Travel Candle".into(),
            },
            target: "Search products field".into(),
            note: None,
            risk: false,
            why_risky: String::new(),
        }),
        Ok(Step::Act {
            action: Action::Press {
                combo: "ctrl+a".parse().unwrap(),
            },
            target: "search input".into(),
            note: None,
            risk: false,
            why_risky: String::new(),
        }),
        Ok(Step::Act {
            action: Action::Scroll {
                at: point(),
                dx: 0,
                dy: 5,
            },
            target: "State dropdown list".into(),
            note: None,
            risk: false,
            why_risky: String::new(),
        }),
        Ok(Step::Act {
            action: Action::Type {
                text: long_text.clone(),
            },
            target: "message field".into(),
            note: None,
            risk: false,
            why_risky: String::new(),
        }),
        Ok(Step::Act {
            action: Action::Hover { at: point() },
            target: "cart icon".into(),
            note: None,
            risk: false,
            why_risky: String::new(),
        }),
        Ok(done()),
    ]);
    let (handle, _commands, _events, policy_handle) =
        spawn_run(backend.clone(), policy, recorder.clone(), config());

    // Each action lands on a queued frame: large changes for the click and
    // typing, then a selection-sized change for ctrl+a (one 8x8 block on a
    // 16x16 screen, like a caret or a small selection), then more large
    // changes. Typing splits into 20-character chunks and each chunk lands
    // on a frame, so the long text needs five entries ending on black.
    let mut small = RgbImage::from_pixel(16, 16, Rgb([0, 0, 0]));
    for y in 0..4 {
        for x in 0..4 {
            small.put_pixel(x, y, Rgb([255, 255, 255]));
        }
    }
    backend.set_action_frames(vec![
        frame(255),
        frame(0),
        frame_from_image(small),
        frame(255),
        frame(0),
        frame(255),
        frame(0),
        frame(255),
        frame(0),
    ]);
    assert!(matches!(finish(handle).await, SessionStatus::Done { .. }));

    let lines: Vec<String> = recorder
        .events()
        .iter()
        .filter_map(|event| match event {
            TraceEvent::Ledger { line, .. } => Some(line.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(
        lines,
        vec![
            "Did: click \"search field\". Screen changed.",
            "Did: typed \"Tin Travel Candle\" in \"Search products field\". Screen changed.",
            "Did: pressed ctrl+a in \"search input\". Small change.",
            "Did: scrolled down 5 in \"State dropdown list\". Screen changed.",
            format!(
                "Did: typed \"{}…\" in \"message field\". Screen changed.",
                "a".repeat(80)
            )
            .as_str(),
            "Did: hover \"cart icon\". Screen changed.",
        ]
    );

    // The planner sees the typed text before it acts again, and the ledger
    // only ever grows: each render is a prefix of the next.
    let calls = policy_handle.calls();
    assert!(calls[2].ledger.contains(
        "Did: typed \"Tin Travel Candle\" in \"Search products field\". Screen changed."
    ));
    assert!(calls[2].ledger.starts_with(&calls[1].ledger));
    assert!(calls[4].ledger.starts_with(&calls[3].ledger));
}

fn fill_step(text: &str, replace: bool, submit: bool) -> Step {
    fill_step_at(text, replace, submit, "Search field", false)
}

fn fill_step_at(text: &str, replace: bool, submit: bool, target: &str, risk: bool) -> Step {
    Step::Act {
        action: Action::Fill {
            at: point(),
            text: text.into(),
            replace,
            submit,
        },
        target: target.into(),
        note: None,
        risk,
        why_risky: String::new(),
    }
}

fn left_click() -> Action {
    Action::Click {
        at: point(),
        button: agent_types::MouseButton::Left,
        count: 1,
    }
}

fn pressed(combo: &str) -> Action {
    Action::Press {
        combo: combo.parse().unwrap(),
    }
}

#[tokio::test]
async fn each_fill_flag_combination_runs_the_exact_backend_calls() {
    let cases = [
        (
            false,
            false,
            "hello",
            vec![
                left_click(),
                Action::Type {
                    text: "hello".into(),
                },
            ],
        ),
        (
            true,
            false,
            "hello",
            vec![
                left_click(),
                pressed("ctrl+a"),
                Action::Type {
                    text: "hello".into(),
                },
            ],
        ),
        (
            false,
            true,
            "hello",
            vec![
                left_click(),
                Action::Type {
                    text: "hello".into(),
                },
                pressed("enter"),
            ],
        ),
        (
            true,
            true,
            "hello",
            vec![
                left_click(),
                pressed("ctrl+a"),
                Action::Type {
                    text: "hello".into(),
                },
                pressed("enter"),
            ],
        ),
        // An empty text with replace clears the field: the selection is
        // removed with a BackSpace, since nothing is typed over it. Submit
        // still presses Enter afterwards.
        (
            true,
            false,
            "",
            vec![left_click(), pressed("ctrl+a"), pressed("backspace")],
        ),
        (
            true,
            true,
            "",
            vec![
                left_click(),
                pressed("ctrl+a"),
                pressed("backspace"),
                pressed("enter"),
            ],
        ),
    ];
    for (replace, submit, text, expected) in cases {
        let backend = Arc::new(FakeBackend::new(0));
        let policy = ScriptedPolicy::new(vec![Ok(fill_step(text, replace, submit)), Ok(done())]);
        let (handle, _commands, _events, _) = spawn_run(
            backend.clone(),
            policy,
            Arc::new(FakeRecorder::default()),
            config(),
        );
        assert!(matches!(finish(handle).await, SessionStatus::Done { .. }));
        assert_eq!(
            backend.actions(),
            expected,
            "flags replace={replace} submit={submit}"
        );
    }
}

#[tokio::test]
async fn cancel_between_click_and_typing_types_nothing() {
    let backend = Arc::new(FakeBackend::new(0));
    // The click stays in flight long enough for the cancel to arrive before
    // the engine checks for commands after it.
    backend.set_click_delay(Duration::from_millis(200));
    let policy = ScriptedPolicy::new(vec![Ok(fill_step("hello world", true, true)), Ok(done())]);
    let (handle, commands, _events, _) = spawn_run(
        backend.clone(),
        policy,
        Arc::new(FakeRecorder::default()),
        config(),
    );
    tokio::time::timeout(Duration::from_secs(2), async {
        while backend.actions().is_empty() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    commands.send(SessionCommand::Cancel).await.unwrap();
    assert_eq!(finish(handle).await, SessionStatus::Cancelled);
    // Only the click ran: no select-all, no typing, no Enter.
    assert_eq!(backend.actions(), vec![left_click()]);
}

#[tokio::test]
async fn correction_stops_a_fill_part_way_and_the_ledger_says_what_happened() {
    let backend = Arc::new(FakeBackend::new(0));
    backend.set_type_delay(Duration::from_millis(150), 0);
    let recorder = Arc::new(FakeRecorder::default());
    // 44 characters: chunks of 20, 20 and 4.
    let text = "abcdefghijklmnopqrstuvwxyz0123456789abcdefgh";
    let policy = ScriptedPolicy::new(vec![Ok(fill_step(text, true, true)), Ok(done())]);
    let (handle, commands, _events, _policy_handle) =
        spawn_run(backend.clone(), policy, recorder.clone(), config());
    tokio::time::timeout(Duration::from_secs(2), async {
        // The click, ctrl+a and two typed chunks are on the backend; the
        // third chunk is slow, so the correction lands while it runs.
        while backend.actions().len() < 4 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    commands
        .send(SessionCommand::Correct {
            text: "stop".into(),
        })
        .await
        .unwrap();
    assert!(matches!(finish(handle).await, SessionStatus::Done { .. }));
    let actions = backend.actions();
    // The third chunk and the Enter never ran.
    assert_eq!(actions.len(), 4);
    assert!(matches!(actions[0], Action::Click { .. }));
    assert!(matches!(actions[1], Action::Press { .. }));
    assert!(recorder.events().iter().any(|event| matches!(
        event,
        TraceEvent::Ledger { line, .. }
            if line == "Fill interrupted: clicked the field and selected the old text; typed 40 of 44 characters."
    )));
}

#[tokio::test]
async fn an_empty_replace_fill_clears_the_field_and_the_ledger_says_so() {
    let backend = Arc::new(FakeBackend::new(0));
    let recorder = Arc::new(FakeRecorder::default());
    let policy = ScriptedPolicy::new(vec![Ok(fill_step("", true, false)), Ok(done())]);
    let (handle, _commands, _events, _) =
        spawn_run(backend.clone(), policy, recorder.clone(), config());
    assert!(matches!(finish(handle).await, SessionStatus::Done { .. }));
    assert_eq!(
        backend.actions(),
        vec![left_click(), pressed("ctrl+a"), pressed("backspace")]
    );
    let lines: Vec<String> = recorder
        .events()
        .iter()
        .filter_map(|event| match event {
            TraceEvent::Ledger { line, .. } => Some(line.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(
        lines,
        vec!["Did: cleared \"Search field\". Screen changed."]
    );
}

#[tokio::test]
async fn a_failed_click_types_nothing() {
    let backend = Arc::new(FakeBackend::new(0));
    backend.set_click_error();
    let policy = ScriptedPolicy::new(vec![Ok(fill_step("hello", true, true)), Ok(done())]);
    let (handle, _commands, _events, _) = spawn_run(
        backend.clone(),
        policy,
        Arc::new(FakeRecorder::default()),
        config(),
    );
    let SessionStatus::Failed { reason } = finish(handle).await else {
        panic!("expected a failure when the click fails");
    };
    assert!(reason.contains("desktop action failed"), "{reason}");
    // Only the failed click is on the backend: nothing typed, nothing pressed.
    let actions = backend.actions();
    assert_eq!(actions.len(), 1);
    assert!(matches!(actions[0], Action::Click { .. }));
}

#[tokio::test]
async fn a_risky_fill_submit_asks_before_the_click_and_does_nothing_when_refused() {
    let backend = Arc::new(FakeBackend::new(0));
    let recorder = Arc::new(FakeRecorder::default());
    let policy = ScriptedPolicy::new(vec![
        Ok(fill_step_at(
            "Copper Hymn",
            true,
            true,
            "Search field",
            true,
        )),
        Ok(done()),
    ]);
    let (handle, commands, mut events, _) =
        spawn_run(backend.clone(), policy, recorder.clone(), config());
    let status = wait_for_status(&mut events, |status| {
        matches!(status, SessionStatus::AwaitingConfirmation { .. })
    })
    .await;
    let SessionStatus::AwaitingConfirmation { question } = &status else {
        panic!("expected a confirmation");
    };
    // The question shows the whole action, text included, before any click.
    assert!(question.contains("Copper Hymn"), "{question}");
    assert!(question.contains("Search field"), "{question}");
    assert!(backend.actions().is_empty());
    commands
        .send(SessionCommand::Confirm { approved: false })
        .await
        .unwrap();
    assert!(matches!(finish(handle).await, SessionStatus::Done { .. }));
    // Refused: the fill never ran, not even the click.
    assert!(backend.actions().is_empty());
    assert!(recorder.events().iter().any(|event| matches!(
        event,
        TraceEvent::Ledger { line, .. }
            if line == "The user refused: fill \"Search field\". Do not do this again."
    )));
}

#[tokio::test]
async fn risky_target_words_gate_a_submitting_fill_without_a_policy_flag() {
    let backend = Arc::new(FakeBackend::new(0));
    // The policy did not mark the step risky, but "Send button" plus submit
    // uses the same words that gate a click.
    let policy = ScriptedPolicy::new(vec![
        Ok(fill_step_at("hello", false, true, "Send button", false)),
        Ok(done()),
    ]);
    let (handle, commands, mut events, _) = spawn_run(
        backend.clone(),
        policy,
        Arc::new(FakeRecorder::default()),
        config(),
    );
    wait_for_status(&mut events, |status| {
        matches!(status, SessionStatus::AwaitingConfirmation { .. })
    })
    .await;
    commands
        .send(SessionCommand::Confirm { approved: true })
        .await
        .unwrap();
    assert!(matches!(finish(handle).await, SessionStatus::Done { .. }));
    // Approved: the whole fill ran.
    assert_eq!(
        backend.actions(),
        vec![
            left_click(),
            Action::Type {
                text: "hello".into()
            },
            pressed("enter")
        ]
    );
}

#[tokio::test]
async fn a_fill_that_does_not_submit_is_never_gated() {
    let backend = Arc::new(FakeBackend::new(0));
    let policy = ScriptedPolicy::new(vec![
        Ok(fill_step_at("hello", false, false, "Send button", false)),
        Ok(done()),
    ]);
    let (handle, _commands, _events, _) = spawn_run(
        backend.clone(),
        policy,
        Arc::new(FakeRecorder::default()),
        config(),
    );
    assert!(matches!(finish(handle).await, SessionStatus::Done { .. }));
    assert_eq!(
        backend.actions(),
        vec![
            left_click(),
            Action::Type {
                text: "hello".into()
            }
        ]
    );
}
