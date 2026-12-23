// Test assertions intentionally unwrap fake channels and join handles.
#![allow(clippy::unwrap_used)]

mod common;

use std::{sync::Arc, time::Duration};

use agent_types::{
    Action, Decider, DecisionRequest, DecisionResponse, ModelError, MouseButton, NormPoint,
    SessionCommand, SessionStatus, TraceEvent,
};
use async_trait::async_trait;
use common::*;
use core_engine::{Engine, EngineConfig, SplitConfig, SplitPolicy, Step};
use image::{Rgb, RgbImage};
use tokio::{
    sync::{broadcast, mpsc},
    task::JoinHandle,
};

fn config() -> EngineConfig {
    EngineConfig {
        max_ticks: 12,
        max_run_secs: 30,
        ledger_compact_threshold: 1500,
        no_progress_limit: 2,
        settle_ms: 0,
        ..EngineConfig::default()
    }
}

/// A left click at a point of the test's choosing: the shared `click`
/// helper always uses the middle of the screen, and these tests need rows
/// and menu items apart.
fn click_at(x: f64, y: f64, target: &str) -> Step {
    Step::Act {
        action: Action::Click {
            at: NormPoint::new(x, y),
            button: MouseButton::Left,
            count: 1,
        },
        target: target.into(),
        note: None,
        risk: false,
        why_risky: String::new(),
    }
}

fn spawn_run(
    backend: Arc<FakeBackend>,
    policy: ScriptedPolicy,
    recorder: Arc<FakeRecorder>,
) -> (
    JoinHandle<SessionStatus>,
    mpsc::Sender<SessionCommand>,
    broadcast::Receiver<agent_types::SessionEvent>,
) {
    let (command_tx, mut command_rx) = mpsc::channel(16);
    let (event_tx, event_rx) = broadcast::channel(128);
    let handle = tokio::spawn(async move {
        let mut engine = Engine::new(backend, Box::new(policy), recorder, config());
        engine.run("test goal", &mut command_rx, &event_tx).await
    });
    (handle, command_tx, event_rx)
}

async fn finish(handle: JoinHandle<SessionStatus>) -> SessionStatus {
    tokio::time::timeout(Duration::from_secs(2), handle)
        .await
        .unwrap()
        .unwrap()
}

/// The ledger lines of a finished run, in order.
fn ledger_lines(recorder: &FakeRecorder) -> Vec<String> {
    recorder
        .events()
        .iter()
        .filter_map(|event| match event {
            TraceEvent::Ledger { line, .. } => Some(line.clone()),
            _ => None,
        })
        .collect()
}

fn repeat_sentences(recorder: &FakeRecorder) -> Vec<String> {
    ledger_lines(recorder)
        .iter()
        .filter(|line| line.contains("Done "))
        .cloned()
        .collect()
}

fn repeated_action_escalations(recorder: &FakeRecorder) -> usize {
    recorder
        .events()
        .iter()
        .filter(|event| {
            matches!(event, TraceEvent::Escalation { reason, .. } if reason == "repeated_action")
        })
        .count()
}

/// The sequence from the report that motivated this: a row's menu is
/// opened, an item is clicked, the menu closes and nothing on the screen
/// says the item took. The agent does the same thing again. The item must
/// fire on its second time; the menu opener fires on its second open too,
/// which is acceptable: the sentence is factual and does not block, and
/// "check the result where it would show" reads correctly for an opener as
/// well, because its result is the menu appearing.
#[tokio::test]
async fn menu_item_menu_item_fires_on_the_second_time() {
    let backend = Arc::new(FakeBackend::new(0));
    let recorder = Arc::new(FakeRecorder::default());
    let policy = ScriptedPolicy::new(vec![
        Ok(click_at(0.2, 0.3, "row menu button")),
        Ok(click_at(0.2, 0.5, "menu item")),
        // The model names the same item with a couple of words added; the
        // check must still see it as the same element.
        Ok(click_at(0.2, 0.3, "row menu button")),
        Ok(click_at(0.2, 0.5, "menu item in the opened menu")),
        Ok(done()),
    ]);
    let (handle, _commands, _events) = spawn_run(backend.clone(), policy, recorder.clone());
    assert!(matches!(finish(handle).await, SessionStatus::Done { .. }));

    let lines = ledger_lines(&recorder);
    // The first open and the first item click carry no repeat sentence.
    assert!(!lines[0].contains("Done "));
    assert!(!lines[1].contains("Done "));
    // The second open and the second item click each gain the sentence.
    assert!(lines[2].contains("Done 2 times now from the same screen."));
    assert!(lines[3].contains("Done 2 times now from the same screen."));
    assert_eq!(repeated_action_escalations(&recorder), 0);
    // Nothing is blocked: all four clicks ran.
    assert_eq!(backend.actions().len(), 4);
}

/// Opening the same kind of menu on another row must not fire, in the two
/// shapes it takes: rows at different places on the screen (the point is
/// too far), and the same screen place reused for a different row, such as
/// the first result of a new search (the words keep a word of their own).
#[tokio::test]
async fn the_same_menu_on_another_row_does_not_fire() {
    // Rows apart on the screen.
    let backend = Arc::new(FakeBackend::new(0));
    let recorder = Arc::new(FakeRecorder::default());
    let policy = ScriptedPolicy::new(vec![
        Ok(click_at(0.2, 0.3, "row menu button")),
        Ok(click_at(0.2, 0.45, "menu item")),
        Ok(click_at(0.2, 0.55, "row menu button")),
        Ok(click_at(0.2, 0.7, "menu item")),
        Ok(done()),
    ]);
    let (handle, _commands, _events) = spawn_run(backend.clone(), policy, recorder.clone());
    assert!(matches!(finish(handle).await, SessionStatus::Done { .. }));
    assert!(repeat_sentences(&recorder).is_empty());

    // The same place, a different row: the screen place is reused, and only
    // the row's name in the target tells the rows apart.
    let backend = Arc::new(FakeBackend::new(0));
    let recorder = Arc::new(FakeRecorder::default());
    let policy = ScriptedPolicy::new(vec![
        Ok(click_at(0.9, 0.3, "menu button for the first result")),
        Ok(click_at(0.8, 0.4, "menu item for the first result")),
        Ok(click_at(0.9, 0.3, "menu button for the second result")),
        Ok(click_at(0.8, 0.4, "menu item for the second result")),
        Ok(done()),
    ]);
    let (handle, _commands, _events) = spawn_run(backend.clone(), policy, recorder.clone());
    assert!(matches!(finish(handle).await, SessionStatus::Done { .. }));
    assert!(repeat_sentences(&recorder).is_empty());
    assert_eq!(repeated_action_escalations(&recorder), 0);
}

/// A quantity stepper whose number visibly changes with every click. What
/// happens: nothing fires. Each click is planned on a screen whose number
/// differs from the one before it, and once the number is large enough to
/// see, that difference is more than the allowance for moving parts, so the
/// check treats every click as its own. The number is exactly the result
/// where it would show, so the model can read it and carry on.
#[tokio::test]
async fn a_stepper_whose_number_changes_does_not_fire() {
    let backend = Arc::new(FakeBackend::new(0));
    // Three screens with three different numbers: each click lands on the
    // next, and no two planned screens are the same.
    backend.set_frame(common::frame(0));
    backend.set_action_frames(vec![
        common::frame(85),
        common::frame(170),
        common::frame(255),
    ]);
    let recorder = Arc::new(FakeRecorder::default());
    let policy = ScriptedPolicy::new(vec![
        Ok(click_at(0.6, 0.5, "quantity plus button")),
        Ok(click_at(0.6, 0.5, "quantity plus button")),
        Ok(click_at(0.6, 0.5, "quantity plus button")),
        Ok(done()),
    ]);
    let (handle, _commands, _events) = spawn_run(backend.clone(), policy, recorder.clone());
    assert!(matches!(finish(handle).await, SessionStatus::Done { .. }));

    assert!(repeat_sentences(&recorder).is_empty());
    assert_eq!(repeated_action_escalations(&recorder), 0);
    // The action is never blocked: all three clicks ran.
    assert_eq!(backend.actions().len(), 3);
}

/// A stepper whose number is too small to move the screen past the allowance
/// for moving parts still fires. The number here is a small bright digit:
/// on a 512x512 screen its quarter-scale thumbnail difference is two blocks
/// of 256, 0.0078, under the one percent the check allows, so the two
/// clicks still look like the same screen. The sentence is factual and
/// never blocks, and the model can still read the number. The unit tests
/// pin the boundary itself; this shows the run shape around it.
#[tokio::test]
async fn a_stepper_whose_number_barely_changes_still_fires() {
    let backend = Arc::new(FakeBackend::new(0));
    let plain = RgbImage::from_pixel(512, 512, Rgb([128, 128, 128]));
    // A small digit next to the stepper buttons, near the click point.
    let mut digit = plain.clone();
    for y in 250..266 {
        for x in 300..308 {
            digit.put_pixel(x, y, Rgb([255, 255, 255]));
        }
    }
    // The screen the second click lands on: a clear change near the point.
    let mut after = plain.clone();
    for y in 236..276 {
        for x in 287..327 {
            after.put_pixel(x, y, Rgb([255, 255, 255]));
        }
    }
    backend.set_frame(common::frame_from_image(plain));
    backend.set_action_frames(vec![
        common::frame_from_image(digit),
        common::frame_from_image(after),
    ]);
    let recorder = Arc::new(FakeRecorder::default());
    let policy = ScriptedPolicy::new(vec![
        Ok(click_at(0.6, 0.5, "quantity plus button")),
        Ok(click_at(0.6, 0.5, "quantity plus button")),
        Ok(done()),
    ]);
    let (handle, _commands, _events) = spawn_run(backend.clone(), policy, recorder.clone());
    assert!(matches!(finish(handle).await, SessionStatus::Done { .. }));

    let lines = ledger_lines(&recorder);
    assert!(!lines[0].contains("Done "));
    assert!(lines[1].contains("Done 2 times now from the same screen."));
    assert_eq!(repeated_action_escalations(&recorder), 0);
}

/// A toggle clicked twice. The toggle's state is the visible result: the
/// second click is planned on the flipped screen, so the screens differ and
/// the check stays silent. The model can see the toggle state and decides.
#[tokio::test]
async fn a_toggle_whose_state_changes_does_not_fire() {
    let backend = Arc::new(FakeBackend::new(0));
    let recorder = Arc::new(FakeRecorder::default());
    let policy = ScriptedPolicy::new(vec![
        Ok(click_at(0.4, 0.5, "toggle switch")),
        Ok(click_at(0.4, 0.5, "toggle switch")),
        Ok(done()),
    ]);
    let (handle, _commands, _events) = spawn_run(backend.clone(), policy, recorder.clone());
    assert!(matches!(finish(handle).await, SessionStatus::Done { .. }));

    // The default backend flips the screen on every action, so the two
    // clicks were planned on different screens.
    assert!(repeat_sentences(&recorder).is_empty());
    assert_eq!(repeated_action_escalations(&recorder), 0);
    assert_eq!(backend.actions().len(), 2);
}

/// The same click on the same spot with the same name, but on a screen that
/// really changed in between (the default backend flips the whole screen on
/// every action): not a repeat, because the first click's result is part of
/// the scene the second click was planned on.
#[tokio::test]
async fn a_click_after_a_changed_screen_does_not_fire() {
    let backend = Arc::new(FakeBackend::new(0));
    let recorder = Arc::new(FakeRecorder::default());
    let policy = ScriptedPolicy::new(vec![
        Ok(click_at(0.5, 0.5, "add to list button")),
        Ok(click_at(0.5, 0.5, "add to list button")),
        Ok(done()),
    ]);
    let (handle, _commands, _events) = spawn_run(backend.clone(), policy, recorder.clone());
    assert!(matches!(finish(handle).await, SessionStatus::Done { .. }));

    assert!(repeat_sentences(&recorder).is_empty());
    assert_eq!(repeated_action_escalations(&recorder), 0);
}

/// A click that changed nothing is left to the no-progress bookkeeping:
/// the existing "Screen unchanged" wording and the mistake lines cover it,
/// so the repeat sentence must stay away.
#[tokio::test]
async fn a_click_that_changed_nothing_does_not_fire() {
    let backend = Arc::new(FakeBackend::new(0));
    backend.set_change_on_action(false);
    let recorder = Arc::new(FakeRecorder::default());
    let policy = ScriptedPolicy::new(vec![
        Ok(click_at(0.4, 0.5, "toggle switch")),
        Ok(click_at(0.4, 0.5, "toggle switch")),
        Ok(done()),
    ]);
    let (handle, _commands, _events) = spawn_run(backend.clone(), policy, recorder.clone());
    assert!(matches!(finish(handle).await, SessionStatus::Done { .. }));

    assert!(repeat_sentences(&recorder).is_empty());
    // The existing repeated-mistake wording still carries the turn.
    assert!(
        ledger_lines(&recorder)
            .iter()
            .any(|line| line.contains("MISTAKE: repeated"))
    );
}

/// Scrolling, key presses, waits, hovers and typing never fire the repeat
/// sentence, whatever they repeat: a list is stepped through with them, and
/// typing different text is a different action by definition. Typing the
/// same text also stays away: the typed text is the visible result, so the
/// agent can see whether it landed.
#[tokio::test]
async fn the_other_action_kinds_never_fire() {
    let scroll = || {
        Ok(Step::Act {
            action: Action::Scroll {
                at: NormPoint::new(0.5, 0.5),
                dx: 0,
                dy: 5,
            },
            target: "track list".into(),
            note: None,
            risk: false,
            why_risky: String::new(),
        })
    };
    let press = || {
        Ok(Step::Act {
            action: Action::Press {
                combo: "down".parse().unwrap(),
            },
            target: "track list".into(),
            note: None,
            risk: false,
            why_risky: String::new(),
        })
    };
    let hover = || {
        Ok(Step::Act {
            action: Action::Hover {
                at: NormPoint::new(0.5, 0.5),
            },
            target: "track list".into(),
            note: None,
            risk: false,
            why_risky: String::new(),
        })
    };
    let wait = || {
        Ok(Step::Act {
            action: Action::Wait { ms: 1 },
            target: "page".into(),
            note: None,
            risk: false,
            why_risky: String::new(),
        })
    };
    let type_same = || {
        Ok(Step::Act {
            action: Action::Type {
                text: "hello".into(),
            },
            target: "message field".into(),
            note: None,
            risk: false,
            why_risky: String::new(),
        })
    };
    let policy = ScriptedPolicy::new(vec![
        scroll(),
        scroll(),
        press(),
        press(),
        hover(),
        hover(),
        wait(),
        wait(),
        type_same(),
        type_same(),
        Ok(done()),
    ]);
    let backend = Arc::new(FakeBackend::new(0));
    let recorder = Arc::new(FakeRecorder::default());
    let (handle, _commands, _events) = spawn_run(backend, policy, recorder.clone());
    assert!(matches!(finish(handle).await, SessionStatus::Done { .. }));
    assert!(repeat_sentences(&recorder).is_empty());
    assert_eq!(repeated_action_escalations(&recorder), 0);
}

/// The split policy reads the same shared ledger, so its repeated clicks
/// gain the same sentence. The planner never plans follow-ups here, so the
/// decider is never asked.
struct UnusedDecider;

#[async_trait]
impl Decider for UnusedDecider {
    fn name(&self) -> &str {
        "unused-decider"
    }

    async fn decide(&self, _request: DecisionRequest) -> Result<DecisionResponse, ModelError> {
        Err(ModelError::BadResponse(
            "the test never plans follow-ups".into(),
        ))
    }
}

fn split_click_answer(x: u32, y: u32, target: &str) -> serde_json::Value {
    serde_json::json!({
        "seen": "screen sentence",
        "action": "click",
        "target": target,
        "x": x,
        "y": y,
        "text": "",
        "risky": false,
        "progress": "",
        "otherwise": null,
        "then": null
    })
}

#[tokio::test]
async fn the_split_policy_gets_the_same_sentence() {
    use common::FakeChatModel;
    let planner = Arc::new(FakeChatModel::from_json(vec![
        split_click_answer(200, 300, "row menu button"),
        split_click_answer(200, 300, "row menu button"),
        serde_json::json!({
            "seen": "the work is done", "action": "done", "target": "", "x": 0, "y": 0,
            "text": "finished", "risky": false, "progress": "",
            "otherwise": null, "then": null
        }),
    ]));
    let policy = SplitPolicy::new(planner, Arc::new(UnusedDecider), SplitConfig::default());
    let backend = Arc::new(FakeBackend::new(0));
    // Both clicks are planned on the first screen, and the second one
    // changes it, so the repeat check sees the same screen twice.
    backend.set_frame(common::frame(0));
    backend.set_action_frames(vec![common::frame(0), common::frame(255)]);
    let recorder = Arc::new(FakeRecorder::default());
    let engine_backend = Arc::clone(&backend);
    let engine_recorder = Arc::clone(&recorder);
    let (command_tx, mut command_rx) = mpsc::channel(16);
    let (event_tx, event_rx) = broadcast::channel(128);
    let handle = tokio::spawn(async move {
        let mut engine = Engine::new(engine_backend, Box::new(policy), engine_recorder, config());
        engine.run("test goal", &mut command_rx, &event_tx).await
    });
    let _ = event_rx;
    assert!(matches!(
        tokio::time::timeout(Duration::from_secs(2), handle)
            .await
            .unwrap()
            .unwrap(),
        SessionStatus::Done { .. }
    ));
    drop(command_tx);
    let lines = ledger_lines(&recorder);
    assert!(lines[1].contains("Done 2 times now from the same screen."));
    assert_eq!(repeated_action_escalations(&recorder), 0);
    assert_eq!(backend.actions().len(), 2);
}
