// Short-wait tests: fakes only. They use real tokio time because the
// workspace does not carry tokio's test-util feature and Cargo.toml is off
// limits; every assertion below is an ordering, a count or a bound that
// also holds under `#[tokio::test(start_paused = true)]` once that feature
// exists.
// Test assertions intentionally unwrap fake channels and join handles.
#![allow(clippy::unwrap_used)]

mod common;

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use agent_types::{
    Action, BackendError, DesktopBackend, Frame, KeyCombo, ModelError, MouseButton, NormPoint,
    ScreenSize, SessionCommand, SessionEvent, SessionStatus, TakeoverEvent, TraceEvent, WindowInfo,
};
use async_trait::async_trait;
use common::{FakeRecorder, click, done, frame, point};
use core_engine::{Engine, EngineConfig, Policy, Step};
use tokio::{
    sync::{broadcast, mpsc},
    task::JoinHandle,
};

fn config(short_wait: bool) -> EngineConfig {
    EngineConfig {
        max_ticks: 10,
        max_run_secs: 30,
        no_progress_limit: 10,
        settle_ms: 350,
        short_wait,
        ..EngineConfig::default()
    }
}

fn head_start_config(short_wait: bool) -> EngineConfig {
    EngineConfig {
        head_start: true,
        ..config(short_wait)
    }
}

/// A policy that answers from a script and records the ledger of every
/// call, so a test can tell what the next decision saw.
struct StepPolicy {
    responses: Arc<Mutex<std::collections::VecDeque<Result<Step, ModelError>>>>,
    ledgers: Arc<Mutex<Vec<String>>>,
    head_start: bool,
}

impl StepPolicy {
    fn new(responses: Vec<Step>, head_start: bool) -> (Self, Arc<Mutex<Vec<String>>>) {
        let ledgers = Arc::new(Mutex::new(Vec::new()));
        (
            Self {
                responses: Arc::new(Mutex::new(
                    responses.into_iter().map(Ok::<_, ModelError>).collect(),
                )),
                ledgers: Arc::clone(&ledgers),
                head_start,
            },
            ledgers,
        )
    }
}

#[async_trait]
impl Policy for StepPolicy {
    fn name(&self) -> &str {
        "steps"
    }

    fn system_prompt(&self) -> &str {
        "test policy"
    }

    fn allows_head_start(&self) -> bool {
        self.head_start
    }

    async fn next_step(
        &mut self,
        ctx: core_engine::StepContext<'_>,
        _recorder: &dyn agent_types::Recorder,
    ) -> Result<Step, ModelError> {
        self.ledgers.lock().unwrap().push(ctx.ledger.render());
        let response = self.responses.lock().unwrap().pop_front();
        response.unwrap_or_else(|| Ok(done()))
    }

    async fn summarize(&mut self, _lines: &[String]) -> Result<String, ModelError> {
        Ok("compact summary".into())
    }
}

/// A backend whose screen follows a script of pictures over time. It also
/// records when every action and every capture happened, so a test can
/// measure the settle wait against the action that started it.
struct ScriptBackend {
    started: tokio::time::Instant,
    frames: Mutex<Vec<(u64, Frame)>>,
    actions: Mutex<Vec<tokio::time::Instant>>,
    captures: Mutex<Vec<tokio::time::Instant>>,
    takeover: broadcast::Sender<TakeoverEvent>,
}

impl ScriptBackend {
    fn new(frames: Vec<(u64, Frame)>) -> Self {
        let (takeover, _) = broadcast::channel(16);
        Self {
            started: tokio::time::Instant::now(),
            frames: Mutex::new(frames),
            actions: Mutex::new(Vec::new()),
            captures: Mutex::new(Vec::new()),
            takeover,
        }
    }

    fn action_times(&self) -> Vec<tokio::time::Instant> {
        self.actions.lock().unwrap().clone()
    }

    fn capture_times(&self) -> Vec<tokio::time::Instant> {
        self.captures.lock().unwrap().clone()
    }

    fn capture_offsets_ms(&self) -> Vec<u64> {
        self.capture_times()
            .iter()
            .map(|at| at.saturating_duration_since(self.started).as_millis() as u64)
            .collect()
    }

    fn current(&self, now: u64) -> Option<Frame> {
        self.frames
            .lock()
            .unwrap()
            .iter()
            .filter(|(at, _)| *at <= now)
            .map(|(_, frame)| frame)
            .next_back()
            .cloned()
    }

    fn now_ms(&self) -> u64 {
        u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX)
    }
}

#[async_trait]
impl DesktopBackend for ScriptBackend {
    async fn capture(&self) -> Result<Frame, BackendError> {
        self.captures
            .lock()
            .unwrap()
            .push(tokio::time::Instant::now());
        self.current(self.now_ms())
            .ok_or_else(|| BackendError::Input("no frame yet".into()))
    }

    async fn screen_size(&self) -> Result<ScreenSize, BackendError> {
        Ok(self
            .current(self.now_ms())
            .map(|frame| frame.size())
            .unwrap_or(ScreenSize {
                width: 16,
                height: 16,
            }))
    }

    async fn active_window(&self) -> Result<Option<WindowInfo>, BackendError> {
        Ok(Some(WindowInfo {
            title: "Test window".into(),
            class: "test".into(),
        }))
    }

    async fn move_pointer(&self, _to: NormPoint) -> Result<(), BackendError> {
        Ok(())
    }

    async fn click(
        &self,
        _at: NormPoint,
        _button: MouseButton,
        _count: u8,
    ) -> Result<(), BackendError> {
        self.actions
            .lock()
            .unwrap()
            .push(tokio::time::Instant::now());
        Ok(())
    }

    async fn type_text(&self, _text: &str) -> Result<(), BackendError> {
        Ok(())
    }

    async fn press(&self, _combo: &KeyCombo) -> Result<(), BackendError> {
        self.actions
            .lock()
            .unwrap()
            .push(tokio::time::Instant::now());
        Ok(())
    }

    async fn scroll(&self, _at: NormPoint, _dx: i32, _dy: i32) -> Result<(), BackendError> {
        Ok(())
    }

    fn takeover_events(&self) -> broadcast::Receiver<TakeoverEvent> {
        self.takeover.subscribe()
    }
}

fn spawn_run(
    backend: Arc<dyn DesktopBackend>,
    policy: Box<dyn Policy>,
    recorder: Arc<FakeRecorder>,
    config: EngineConfig,
) -> (
    JoinHandle<SessionStatus>,
    mpsc::Sender<SessionCommand>,
    broadcast::Receiver<SessionEvent>,
) {
    let (command_tx, mut command_rx) = mpsc::channel(16);
    let (event_tx, event_rx) = broadcast::channel(128);
    let handle = tokio::spawn(async move {
        let mut engine = Engine::new(backend, policy, recorder, config);
        engine.run("test goal", &mut command_rx, &event_tx).await
    });
    (handle, command_tx, event_rx)
}

async fn finish(handle: JoinHandle<SessionStatus>) -> SessionStatus {
    tokio::time::timeout(Duration::from_secs(30), handle)
        .await
        .unwrap()
        .unwrap()
}

/// The pictures taken after one action and before the next, in
/// milliseconds after the action. `drop_look` drops the last picture: the
/// next turn's look, which is not part of the settle wait. Pass `false`
/// only where the next turn decides without looking: a kept head start
/// carries its decision over and skips the look.
fn window_offsets(backend: &ScriptBackend, action_index: usize, drop_look: bool) -> Vec<u64> {
    let times = backend.action_times();
    let Some(from) = times.get(action_index) else {
        return Vec::new();
    };
    let to = times.get(action_index + 1).copied();
    let mut offsets: Vec<u64> = backend
        .capture_times()
        .iter()
        .filter(|at| **at > *from && to.is_none_or(|next| **at < next))
        .map(|at| at.saturating_duration_since(*from).as_millis() as u64)
        .collect();
    if drop_look {
        offsets.pop();
    }
    offsets
}

fn screen_diffs(recorder: &FakeRecorder) -> Vec<f64> {
    recorder
        .events()
        .iter()
        .filter_map(|event| match event {
            TraceEvent::ScreenDiff { changed, .. } => Some(*changed),
            _ => None,
        })
        .collect()
}

fn escalations(recorder: &FakeRecorder) -> Vec<String> {
    recorder
        .events()
        .iter()
        .filter_map(|event| match event {
            TraceEvent::Escalation { reason, .. } if reason.starts_with("head_start") => {
                Some(reason.clone())
            }
            _ => None,
        })
        .collect()
}

fn act(action: Action) -> Step {
    Step::Act {
        action,
        target: "target".into(),
        note: None,
        risk: false,
        why_risky: String::new(),
    }
}
#[tokio::test]
async fn a_screen_that_changes_at_once_and_stands_still_ends_early() {
    let backend = Arc::new(ScriptBackend::new(vec![(0, frame(0)), (10, frame(255))]));
    let (policy, _ledgers) = StepPolicy::new(vec![click("target"), click("target"), done()], false);
    let recorder = Arc::new(FakeRecorder::default());
    let (handle, _tx, _rx) = spawn_run(
        Arc::clone(&backend) as Arc<dyn DesktopBackend>,
        Box::new(policy),
        Arc::clone(&recorder),
        config(true),
    );
    let status = finish(handle).await;
    assert!(matches!(status, SessionStatus::Done { .. }), "{status:?}");

    // Pictures at ~80, ~150 and ~220 ms: the screen changed and the three
    // newest agree, so the wait ends there, well before today's 450 ms.
    let offsets = window_offsets(&backend, 0, true);
    assert_eq!(offsets.len(), 3, "{offsets:?}");
    assert!(offsets[0] >= 40, "{offsets:?}");
    assert!(offsets[2] <= 400, "{offsets:?}");
    let diffs = screen_diffs(&recorder);
    assert!(diffs[0] > 0.5, "{diffs:?}");
}

#[tokio::test]
async fn a_screen_that_stands_still_and_changes_again_does_not_stop_in_between() {
    // The screen changes at 10 ms, stands still until 180 ms and changes
    // again. The standstill covers two pictures but not three, so a
    // two-picture rule would end the wait in the middle of a page that is
    // still loading; the wait must ride out the second change.
    let backend = Arc::new(ScriptBackend::new(vec![
        (0, frame(0)),
        (10, frame(85)),
        (180, frame(255)),
    ]));
    let (policy, _ledgers) = StepPolicy::new(vec![click("target"), click("target"), done()], false);
    let recorder = Arc::new(FakeRecorder::default());
    let (handle, _tx, _rx) = spawn_run(
        Arc::clone(&backend) as Arc<dyn DesktopBackend>,
        Box::new(policy),
        Arc::clone(&recorder),
        config(true),
    );
    let status = finish(handle).await;
    assert!(matches!(status, SessionStatus::Done { .. }), "{status:?}");

    let offsets = window_offsets(&backend, 0, true);
    assert!(offsets.len() >= 4, "{offsets:?}");
    let diffs = screen_diffs(&recorder);
    assert!(diffs[0] > 0.5, "{diffs:?}");
}

#[tokio::test]
async fn a_screen_that_changes_only_after_300_ms_is_not_reported_as_unchanged() {
    let backend = Arc::new(ScriptBackend::new(vec![(0, frame(0)), (300, frame(255))]));
    let (policy, _ledgers) = StepPolicy::new(vec![click("target"), click("target"), done()], false);
    let recorder = Arc::new(FakeRecorder::default());
    let (handle, _tx, _rx) = spawn_run(
        Arc::clone(&backend) as Arc<dyn DesktopBackend>,
        Box::new(policy),
        Arc::clone(&recorder),
        config(true),
    );
    let status = finish(handle).await;
    assert!(matches!(status, SessionStatus::Done { .. }), "{status:?}");

    // The wait holds past the still screen and past today's floor, then
    // ends on three agreeing pictures of the changed screen.
    let offsets = window_offsets(&backend, 0, true);
    assert!(offsets.len() >= 5, "{offsets:?}");
    assert!(
        offsets.last().is_some_and(|last| *last >= 400),
        "{offsets:?}"
    );
    let diffs = screen_diffs(&recorder);
    assert!(diffs[0] > 0.5, "{diffs:?}");
    assert!(
        !recorder.events().iter().any(|event| matches!(
            event,
            TraceEvent::Escalation { reason, .. } if reason == "no_visual_change"
        )),
        "{:?}",
        recorder.events()
    );
}

#[tokio::test]
async fn a_screen_that_never_changes_takes_as_long_as_today_and_reads_unchanged() {
    let backend = Arc::new(ScriptBackend::new(vec![(0, frame(0))]));
    let (policy, _ledgers) = StepPolicy::new(vec![click("target"), click("target"), done()], false);
    let recorder = Arc::new(FakeRecorder::default());
    let (handle, _tx, _rx) = spawn_run(
        Arc::clone(&backend) as Arc<dyn DesktopBackend>,
        Box::new(policy),
        Arc::clone(&recorder),
        config(true),
    );
    let status = finish(handle).await;
    assert!(matches!(status, SessionStatus::Done { .. }), "{status:?}");

    // The pictures agree but nothing changed: the wait holds at today's
    // floor (settle_ms + 100 = 450 ms) and ends on the first picture after
    // it, and the screen reads as unchanged.
    let offsets = window_offsets(&backend, 0, true);
    assert!(offsets.len() >= 5, "{offsets:?}");
    assert!(
        offsets
            .last()
            .is_some_and(|last| (440..=700).contains(last)),
        "{offsets:?}"
    );
    let diffs = screen_diffs(&recorder);
    assert!(diffs[0] < 0.002, "{diffs:?}");
}

#[tokio::test]
async fn a_screen_that_never_stops_changing_ends_at_todays_limit() {
    // A different picture every 40 ms: every capture differs from the one
    // before it, so the wait can only end at today's limit, settle_ms plus
    // 1500 ms after the action.
    let frames: Vec<(u64, Frame)> = (0..200u64)
        .map(|step| (step * 40, frame((step * 7) as u8)))
        .collect();
    let backend = Arc::new(ScriptBackend::new(frames));
    let (policy, _ledgers) = StepPolicy::new(vec![click("target"), click("target"), done()], false);
    let recorder = Arc::new(FakeRecorder::default());
    let (handle, _tx, _rx) = spawn_run(
        Arc::clone(&backend) as Arc<dyn DesktopBackend>,
        Box::new(policy),
        Arc::clone(&recorder),
        config(true),
    );
    let status = finish(handle).await;
    assert!(matches!(status, SessionStatus::Done { .. }), "{status:?}");

    let offsets = window_offsets(&backend, 0, true);
    assert!(offsets.len() >= 20, "{offsets:?}");
    assert!(
        offsets
            .last()
            .is_some_and(|last| (1700..=2300).contains(last)),
        "{offsets:?}"
    );
}

/// One action that always takes today's full loop: the run shows the look,
/// today's two settle pictures and the last look. A short wait would have
/// taken its first settle picture at ~80 ms instead of at `settle_ms`.
async fn full_loop_for(action: Action) {
    let backend = Arc::new(ScriptBackend::new(vec![(0, frame(0)), (10, frame(255))]));
    let (policy, _ledgers) = StepPolicy::new(vec![act(action), done()], false);
    let recorder = Arc::new(FakeRecorder::default());
    let (handle, _tx, _rx) = spawn_run(
        Arc::clone(&backend) as Arc<dyn DesktopBackend>,
        Box::new(policy),
        Arc::clone(&recorder),
        config(true),
    );
    let status = finish(handle).await;
    assert!(matches!(status, SessionStatus::Done { .. }), "{status:?}");
    let offsets = backend.capture_offsets_ms();
    assert_eq!(offsets.len(), 4, "{offsets:?}");
    assert!(offsets[1] >= 300, "{offsets:?}");
}

#[tokio::test]
async fn enter_submit_and_wait_take_todays_full_loop() {
    // A page load often stands still for a moment before it goes on
    // loading, so these never take the short wait: a `wait`, an Enter
    // press and a fill that submits.
    full_loop_for(Action::Press {
        combo: "enter".parse().unwrap(),
    })
    .await;
    full_loop_for(Action::Fill {
        at: point(),
        text: "x".into(),
        replace: false,
        submit: true,
    })
    .await;
    full_loop_for(Action::Wait { ms: 0 }).await;
}

#[tokio::test]
async fn a_plain_key_press_uses_the_short_wait() {
    // Tab does not load a page, so the short wait applies to it.
    let backend = Arc::new(ScriptBackend::new(vec![(0, frame(0)), (10, frame(255))]));
    let (policy, _ledgers) = StepPolicy::new(
        vec![
            act(Action::Press {
                combo: "tab".parse().unwrap(),
            }),
            done(),
        ],
        false,
    );
    let recorder = Arc::new(FakeRecorder::default());
    let (handle, _tx, _rx) = spawn_run(
        Arc::clone(&backend) as Arc<dyn DesktopBackend>,
        Box::new(policy),
        Arc::clone(&recorder),
        config(true),
    );
    let status = finish(handle).await;
    assert!(matches!(status, SessionStatus::Done { .. }), "{status:?}");
    // The look, three short-wait pictures and the last look.
    let offsets = backend.capture_offsets_ms();
    assert_eq!(offsets.len(), 5, "{offsets:?}");
    assert!(offsets[1] <= 250, "{offsets:?}");
}

#[tokio::test]
async fn a_correction_during_the_short_wait_is_handled() {
    let backend = Arc::new(ScriptBackend::new(vec![(0, frame(0)), (10, frame(255))]));
    let (policy, ledgers) = StepPolicy::new(vec![click("target"), click("target"), done()], false);
    let recorder = Arc::new(FakeRecorder::default());
    let (handle, command_tx, _rx) = spawn_run(
        Arc::clone(&backend) as Arc<dyn DesktopBackend>,
        Box::new(policy),
        Arc::clone(&recorder),
        config(true),
    );
    // Correct while the first settle wait runs: the action has landed and
    // the short wait is still taking its pictures.
    tokio::time::timeout(Duration::from_secs(10), async {
        while backend.action_times().is_empty() {
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    })
    .await
    .unwrap();
    command_tx
        .send(SessionCommand::Correct {
            text: "do it differently".into(),
        })
        .await
        .unwrap();
    let status = finish(handle).await;
    assert!(matches!(status, SessionStatus::Done { .. }), "{status:?}");
    // The correction reached the ledger and the next decision saw it.
    assert!(
        recorder.events().iter().any(|event| matches!(
            event,
            TraceEvent::UserUpdate { text } if text == "do it differently"
        )),
        "{:?}",
        recorder.events()
    );
    let ledgers = ledgers.lock().unwrap();
    assert!(ledgers.len() >= 2, "{ledgers:?}");
    assert!(
        ledgers[1].contains("UserUpdate: do it differently"),
        "{}",
        ledgers[1]
    );
}

#[tokio::test]
async fn with_the_option_off_the_captures_are_todays() {
    // A screen that changes at once: today's loop takes its first settle
    // picture at settle_ms and a second 100 ms later, and stops there.
    let backend = Arc::new(ScriptBackend::new(vec![(0, frame(0)), (10, frame(255))]));
    let (policy, _ledgers) = StepPolicy::new(vec![click("target"), click("target"), done()], false);
    let recorder = Arc::new(FakeRecorder::default());
    let (handle, _tx, _rx) = spawn_run(
        Arc::clone(&backend) as Arc<dyn DesktopBackend>,
        Box::new(policy),
        Arc::clone(&recorder),
        config(false),
    );
    let status = finish(handle).await;
    assert!(matches!(status, SessionStatus::Done { .. }), "{status:?}");
    let offsets = window_offsets(&backend, 0, true);
    assert_eq!(offsets.len(), 2, "{offsets:?}");
    assert!((300..=800).contains(&offsets[0]), "{offsets:?}");
    assert!(offsets[1] >= offsets[0] + 60, "{offsets:?}");

    // A screen that never changes: the same two pictures, and the screen
    // reads as unchanged.
    let backend = Arc::new(ScriptBackend::new(vec![(0, frame(0))]));
    let (policy, _ledgers) = StepPolicy::new(vec![click("target"), click("target"), done()], false);
    let recorder = Arc::new(FakeRecorder::default());
    let (handle, _tx, _rx) = spawn_run(
        Arc::clone(&backend) as Arc<dyn DesktopBackend>,
        Box::new(policy),
        Arc::clone(&recorder),
        config(false),
    );
    let status = finish(handle).await;
    assert!(matches!(status, SessionStatus::Done { .. }), "{status:?}");
    let offsets = window_offsets(&backend, 0, true);
    assert_eq!(offsets.len(), 2, "{offsets:?}");
    let diffs = screen_diffs(&recorder);
    assert!(diffs[0] < 0.002, "{diffs:?}");
}

#[tokio::test]
async fn with_head_start_a_screen_that_changes_at_once_still_ends_early() {
    let backend = Arc::new(ScriptBackend::new(vec![(0, frame(0)), (10, frame(255))]));
    let (policy, _ledgers) = StepPolicy::new(vec![click("target"), done()], true);
    let recorder = Arc::new(FakeRecorder::default());
    let (handle, _tx, _rx) = spawn_run(
        Arc::clone(&backend) as Arc<dyn DesktopBackend>,
        Box::new(policy),
        Arc::clone(&recorder),
        head_start_config(true),
    );
    let status = finish(handle).await;
    assert!(matches!(status, SessionStatus::Done { .. }), "{status:?}");

    // The early picture at ~120 ms stands in for the first short-wait
    // picture, and the wait ends on three agreeing pictures shortly after.
    // The kept decision ends the run without a look, so nothing is
    // dropped from the window here.
    let offsets = window_offsets(&backend, 0, false);
    assert_eq!(offsets.len(), 4, "{offsets:?}");
    assert!(
        offsets.last().is_some_and(|last| *last <= 400),
        "{offsets:?}"
    );
    assert_eq!(escalations(&recorder), vec!["head_start_used".to_owned()]);
    let diffs = screen_diffs(&recorder);
    assert!(diffs[0] > 0.5, "{diffs:?}");
}

#[tokio::test]
async fn with_head_start_a_slow_screen_is_not_reported_as_unchanged() {
    let backend = Arc::new(ScriptBackend::new(vec![(0, frame(0)), (300, frame(255))]));
    let (policy, _ledgers) = StepPolicy::new(vec![click("target"), done()], true);
    let recorder = Arc::new(FakeRecorder::default());
    let (handle, _tx, _rx) = spawn_run(
        Arc::clone(&backend) as Arc<dyn DesktopBackend>,
        Box::new(policy),
        Arc::clone(&recorder),
        head_start_config(true),
    );
    let status = finish(handle).await;
    assert!(matches!(status, SessionStatus::Done { .. }), "{status:?}");

    // The early picture and six settle pictures: the wait rode out the
    // still screen and the change at 300 ms, and ended on three agreeing
    // pictures of the changed screen, so the screen reads as changed and
    // the early call made on the still one is dropped.
    let offsets = window_offsets(&backend, 0, true);
    assert!(offsets.len() >= 6, "{offsets:?}");
    assert!(
        offsets.last().is_some_and(|last| *last >= 400),
        "{offsets:?}"
    );
    assert_eq!(
        escalations(&recorder),
        vec!["head_start_dropped".to_owned()]
    );
    let diffs = screen_diffs(&recorder);
    assert!(diffs[0] > 0.5, "{diffs:?}");
}
