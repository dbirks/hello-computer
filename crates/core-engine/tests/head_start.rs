// Head-start tests: fakes only. They use real tokio time because the
// workspace does not carry tokio's test-util feature and Cargo.toml is off
// limits; every assertion below is an ordering or count that also holds
// under `#[tokio::test]` once that feature exists.
// Test assertions
// intentionally unwrap fake channels and join handles.
#![allow(clippy::unwrap_used)]

mod common;

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use agent_types::{
    Action, BackendError, DesktopBackend, Effort, Frame, KeyCombo, ModelError, MouseButton,
    NormPoint, ScreenSize, SessionCommand, SessionEvent, SessionStatus, TakeoverEvent, TraceEvent,
    WindowInfo,
};
use async_trait::async_trait;
use common::*;
use core_engine::policy::last_action_line;
use core_engine::{DirectPolicy, Engine, EngineConfig, Policy, Step};
use image::{Rgb, RgbImage};
use tokio::{
    sync::{broadcast, mpsc},
    task::JoinHandle,
};

fn config(head_start: bool) -> EngineConfig {
    config_with(head_start, 120)
}

fn config_with(head_start: bool, head_start_ms: u64) -> EngineConfig {
    EngineConfig {
        max_ticks: 10,
        max_run_secs: 30,
        ledger_compact_threshold: 1500,
        no_progress_limit: 10,
        settle_ms: 350,
        head_start,
        head_start_ms,
        ..EngineConfig::default()
    }
}

/// One recorded policy call: when it started and ended, and the exact
/// history the prompt carried.
#[derive(Debug, Clone, PartialEq)]
struct CallRecord {
    start: tokio::time::Instant,
    end: tokio::time::Instant,
    ledger: String,
    last: String,
    effort: Effort,
    tick: u32,
}

impl CallRecord {
    /// The parts of the prompt the run decides on: the history, the turn
    /// state. The timestamps differ between runs and are not compared.
    fn prompt(&self) -> (String, String, Effort, u32) {
        (
            self.ledger.clone(),
            self.last.clone(),
            self.effort,
            self.tick,
        )
    }
}

/// A policy that sleeps for a fixed delay on every call and records what
/// each call saw. It opts into head start, like the direct policy does.
struct TimingPolicy {
    responses: Arc<Mutex<std::collections::VecDeque<Result<Step, ModelError>>>>,
    calls: Arc<Mutex<Vec<CallRecord>>>,
    delay: Duration,
}

impl TimingPolicy {
    fn new(
        responses: Vec<Result<Step, ModelError>>,
        delay: Duration,
    ) -> (Self, Arc<Mutex<Vec<CallRecord>>>) {
        let calls = Arc::new(Mutex::new(Vec::new()));
        (
            Self {
                responses: Arc::new(Mutex::new(responses.into())),
                calls: Arc::clone(&calls),
                delay,
            },
            calls,
        )
    }
}

#[async_trait]
impl Policy for TimingPolicy {
    fn name(&self) -> &str {
        "timing"
    }

    fn system_prompt(&self) -> &str {
        "test policy"
    }

    fn allows_head_start(&self) -> bool {
        true
    }

    async fn next_step(
        &mut self,
        ctx: core_engine::StepContext<'_>,
        _recorder: &dyn agent_types::Recorder,
    ) -> Result<Step, ModelError> {
        let start = tokio::time::Instant::now();
        self.calls.lock().unwrap().push(CallRecord {
            start,
            end: start,
            ledger: ctx.ledger.render(),
            last: last_action_line(ctx.last),
            effort: ctx.effort,
            tick: ctx.tick,
        });
        if !self.delay.is_zero() {
            tokio::time::sleep(self.delay).await;
        }
        let response = self.responses.lock().unwrap().pop_front();
        let record = CallRecord {
            end: tokio::time::Instant::now(),
            ..self.calls.lock().unwrap().pop().unwrap()
        };
        self.calls.lock().unwrap().push(record);
        response.unwrap_or_else(|| Ok(done()))
    }

    async fn summarize(&mut self, _lines: &[String]) -> Result<String, ModelError> {
        Ok("compact summary".into())
    }
}

/// A backend whose screen follows a script of pictures over time, so a test
/// can show the screen still changing while the settle loop polls it.
struct TimedBackend {
    started: tokio::time::Instant,
    frames: Mutex<Vec<(u64, Frame)>>,
    actions: Mutex<Vec<Action>>,
    takeover: broadcast::Sender<TakeoverEvent>,
}

impl TimedBackend {
    fn new(frames: Vec<(u64, Frame)>) -> Self {
        let (takeover, _) = broadcast::channel(16);
        Self {
            started: tokio::time::Instant::now(),
            frames: Mutex::new(frames),
            actions: Mutex::new(Vec::new()),
            takeover,
        }
    }

    fn actions(&self) -> Vec<Action> {
        self.actions.lock().unwrap().clone()
    }

    fn now_ms(&self) -> u64 {
        u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX)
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
}

#[async_trait]
impl DesktopBackend for TimedBackend {
    async fn capture(&self) -> Result<Frame, BackendError> {
        let now = self.now_ms();
        self.current(now)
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

    async fn move_pointer(&self, to: NormPoint) -> Result<(), BackendError> {
        self.actions.lock().unwrap().push(Action::Hover { at: to });
        Ok(())
    }

    async fn click(
        &self,
        at: NormPoint,
        button: MouseButton,
        count: u8,
    ) -> Result<(), BackendError> {
        self.actions
            .lock()
            .unwrap()
            .push(Action::Click { at, button, count });
        Ok(())
    }

    async fn type_text(&self, text: &str) -> Result<(), BackendError> {
        self.actions
            .lock()
            .unwrap()
            .push(Action::Type { text: text.into() });
        Ok(())
    }

    async fn press(&self, combo: &KeyCombo) -> Result<(), BackendError> {
        self.actions.lock().unwrap().push(Action::Press {
            combo: combo.clone(),
        });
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

fn escalation_reasons(events: &[TraceEvent]) -> Vec<String> {
    events
        .iter()
        .filter_map(|event| match event {
            TraceEvent::Escalation { reason, .. } if reason.starts_with("head_start") => {
                Some(reason.clone())
            }
            _ => None,
        })
        .collect()
}

fn escalations(recorder: &FakeRecorder) -> Vec<String> {
    escalation_reasons(&recorder.events())
}

#[tokio::test]
async fn a_still_screen_makes_one_early_call_and_is_quicker() {
    let backend = Arc::new(FakeBackend::new(0));
    backend.set_change_on_action(false);
    let (policy, calls) = TimingPolicy::new(
        vec![Ok(click("target")), Ok(click("target")), Ok(done())],
        Duration::from_millis(600),
    );
    let recorder = Arc::new(FakeRecorder::default());
    let (handle, _tx, _rx) = spawn_run(
        Arc::clone(&backend) as Arc<dyn DesktopBackend>,
        Box::new(policy),
        Arc::clone(&recorder),
        config(true),
    );
    let start = tokio::time::Instant::now();
    let status = finish(handle).await;
    let with_head_start = start.elapsed();
    assert!(matches!(status, SessionStatus::Done { .. }), "{status:?}");

    // One call per decision, and the call after the first action started
    // before the settle loop could end: the settle loop needs the fixed
    // wait plus one poll pair, 450 ms after the action.
    {
        let calls = calls.lock().unwrap();
        assert_eq!(calls.len(), 3);
        assert!(calls[1].start < calls[0].end + Duration::from_millis(400));
    }

    // The same run without head start pays the settle wait and the call in
    // sequence; the early call hides the wait under the planner call.
    let (policy, _calls) = TimingPolicy::new(
        vec![Ok(click("target")), Ok(click("target")), Ok(done())],
        Duration::from_millis(600),
    );
    let backend = Arc::new(FakeBackend::new(0));
    backend.set_change_on_action(false);
    let (handle, _tx, _rx) = spawn_run(
        Arc::clone(&backend) as Arc<dyn DesktopBackend>,
        Box::new(policy),
        Arc::new(FakeRecorder::default()),
        config(false),
    );
    let start = tokio::time::Instant::now();
    let status = finish(handle).await;
    assert!(matches!(status, SessionStatus::Done { .. }));
    assert!(
        with_head_start < start.elapsed(),
        "{with_head_start:?} vs {:?}",
        start.elapsed()
    );
}

#[tokio::test]
async fn a_changing_screen_drops_the_early_call() {
    // The screen changes at 320 ms: the early picture (taken 50 ms after
    // the action) is the old one, the first settle poll at 350 ms is the
    // new one, and the early call is dropped for a fresh one on the
    // settled picture.
    let backend = Arc::new(TimedBackend::new(vec![(0, frame(0)), (320, frame(255))]));
    let (policy, calls) = TimingPolicy::new(
        vec![
            Ok(click("target")),
            Ok(click("target")),
            Ok(click("target")),
            Ok(done()),
        ],
        Duration::ZERO,
    );
    let recorder = Arc::new(FakeRecorder::default());
    let (handle, _tx, _rx) = spawn_run(
        Arc::clone(&backend) as Arc<dyn DesktopBackend>,
        Box::new(policy),
        Arc::clone(&recorder),
        config_with(true, 50),
    );
    let status = finish(handle).await;
    assert!(matches!(status, SessionStatus::Done { .. }), "{status:?}");
    assert_eq!(backend.actions().len(), 2);
    // The dropped call and the kept one: one of each, and four calls in
    // all because the dropped early answer was asked for again.
    assert_eq!(calls.lock().unwrap().len(), 4);
    assert_eq!(
        escalations(&recorder),
        vec![
            "head_start_dropped".to_owned(),
            "head_start_used".to_owned()
        ]
    );
}

#[tokio::test]
async fn nothing_changed_gives_the_next_prompt_the_same_as_today() {
    // The action changes nothing on screen: the "Screen changed: no"
    // history must be known before the early call, and the prompt it got
    // must be byte the same as the one the normal path sends.
    let run = |head_start: bool| {
        let backend = Arc::new(FakeBackend::new(0));
        backend.set_change_on_action(false);
        let (policy, calls) = TimingPolicy::new(
            vec![Ok(click("target")), Ok(click("target")), Ok(done())],
            Duration::ZERO,
        );
        let (handle, _tx, _rx) = spawn_run(
            Arc::clone(&backend) as Arc<dyn DesktopBackend>,
            Box::new(policy),
            Arc::new(FakeRecorder::default()),
            config(head_start),
        );
        async move {
            let status = finish(handle).await;
            assert!(matches!(status, SessionStatus::Done { .. }));
            calls.lock().unwrap().clone()
        }
    };
    let on = run(true).await;
    let off = run(false).await;
    assert_eq!(on.len(), 3);
    assert!(on[1].last.contains("Screen changed: no"), "{}", on[1].last);
    // The decisions after the action, early and normal, saw the same
    // history, effort and turn.
    assert_eq!(on[1].prompt(), off[1].prompt());
    assert_eq!(on[2].prompt(), off[2].prompt());
}

#[tokio::test]
async fn a_correction_during_the_early_call_is_not_used() {
    let backend = Arc::new(FakeBackend::new(0));
    backend.set_change_on_action(false);
    let (policy, calls) = TimingPolicy::new(
        vec![Ok(click("target")), Ok(done())],
        Duration::from_millis(500),
    );
    let recorder = Arc::new(FakeRecorder::default());
    let (handle, command_tx, _rx) = spawn_run(
        Arc::clone(&backend) as Arc<dyn DesktopBackend>,
        Box::new(policy),
        Arc::clone(&recorder),
        config(true),
    );
    // Wait until the early call has started (the second recorded call),
    // then correct mid-call: the answer in flight is dropped and the next
    // decision is made fresh, on the ledger with the correction.
    tokio::time::timeout(Duration::from_secs(10), async {
        while calls.lock().unwrap().len() < 2 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    command_tx
        .send(SessionCommand::Correct {
            text: "actually send it to Alex".into(),
        })
        .await
        .unwrap();
    let status = finish(handle).await;
    assert!(matches!(status, SessionStatus::Done { .. }), "{status:?}");
    let calls = calls.lock().unwrap().clone();
    assert_eq!(calls.len(), 3);
    // The dropped early call never saw the correction; the decision that
    // was used did, on the ledger as it stands after the correction.
    assert!(!calls[1].ledger.contains("UserUpdate"));
    assert!(
        calls[2]
            .ledger
            .contains("UserUpdate: actually send it to Alex")
    );
    assert_eq!(
        escalations(&recorder),
        vec!["head_start_dropped".to_owned()]
    );
}

#[tokio::test]
async fn a_risky_early_answer_still_asks_confirmation() {
    let backend = Arc::new(FakeBackend::new(0));
    backend.set_change_on_action(false);
    let risky = Step::Act {
        action: Action::Click {
            at: NormPoint::new(0.5, 0.5),
            button: MouseButton::Left,
            count: 1,
        },
        target: "Send button".into(),
        note: None,
        risk: true,
        why_risky: "This sends the message to the recipient.".into(),
    };
    let (policy, calls) = TimingPolicy::new(
        vec![Ok(click("target")), Ok(risky), Ok(done())],
        Duration::ZERO,
    );
    let recorder = Arc::new(FakeRecorder::default());
    let (handle, command_tx, mut events) = spawn_run(
        Arc::clone(&backend) as Arc<dyn DesktopBackend>,
        Box::new(policy),
        Arc::clone(&recorder),
        config(true),
    );
    // The early answer is risky: the run must stop for the user before the
    // action, exactly as a decision made the normal way does.
    let awaiting = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Ok(SessionEvent::Status {
                status: SessionStatus::AwaitingConfirmation { .. },
            }) = events.recv().await
            {
                break;
            }
        }
    })
    .await;
    assert!(awaiting.is_ok(), "the run never asked for confirmation");
    command_tx
        .send(SessionCommand::Confirm { approved: true })
        .await
        .unwrap();
    let status = finish(handle).await;
    assert!(matches!(status, SessionStatus::Done { .. }), "{status:?}");
    assert_eq!(backend.actions().len(), 2);
    assert_eq!(calls.lock().unwrap().len(), 3);
    assert!(escalations(&recorder).contains(&"head_start_used".to_owned()));
    assert!(
        recorder
            .events()
            .iter()
            .any(|event| matches!(event, TraceEvent::Confirmation { approved: true, .. }))
    );
}

fn answer(action: &str) -> serde_json::Value {
    serde_json::json!({
        "seen": "The screen is unchanged.",
        "progress": "",
        "action": action,
        "target": "target",
        "x": 500,
        "y": 500,
        "text": "",
        "replace": false,
        "submit": false,
        "amount": 0,
        "why_risky": "",
        "risky": false
    })
}

fn prompt_texts(request: &agent_types::ChatRequest) -> (String, String) {
    let parts = &request.turns[1].parts;
    let (first, second) = match (&parts[0], &parts[1]) {
        (agent_types::ChatPart::Text(first), agent_types::ChatPart::Text(second)) => {
            (first.clone(), second.clone())
        }
        _ => panic!("the prompt zones are not text"),
    };
    (first, second)
}

#[tokio::test]
async fn option_off_keeps_the_events_and_requests_of_today() {
    // The real direct policy, with the option off: the trace keeps its
    // usual order and no head-start event appears, and with the option on
    // the same run, the early call's prompt is byte the same as the
    // normal call's for the same decision.
    let run = |head_start: bool| {
        let backend = Arc::new(FakeBackend::new(0));
        backend.set_change_on_action(false);
        let model = Arc::new(FakeChatModel::from_json(vec![
            answer("click"),
            answer("done"),
        ]));
        let policy = DirectPolicy::new(Arc::clone(&model) as Arc<dyn agent_types::ChatModel>);
        let recorder = Arc::new(FakeRecorder::default());
        let (handle, _tx, _rx) = spawn_run(
            Arc::clone(&backend) as Arc<dyn DesktopBackend>,
            Box::new(policy),
            Arc::clone(&recorder),
            config(head_start),
        );
        async move {
            let status = finish(handle).await;
            assert!(matches!(status, SessionStatus::Done { .. }));
            (recorder.events(), model.requests())
        }
    };
    let (off_events, off_requests) = run(false).await;
    let (on_events, on_requests) = run(true).await;

    let kinds = |events: &[TraceEvent]| {
        events
            .iter()
            .map(|event| match event {
                TraceEvent::RunStarted { .. } => "run_started",
                TraceEvent::PlannerRequest { .. } => "planner_request",
                TraceEvent::PlannerResponse { .. } => "planner_response",
                TraceEvent::ActionExec { .. } => "action_exec",
                TraceEvent::ScreenDiff { .. } => "screen_diff",
                TraceEvent::Ledger { .. } => "ledger",
                TraceEvent::Escalation { .. } => "escalation",
                TraceEvent::RunFinished { .. } => "run_finished",
                _ => "other",
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(
        kinds(&off_events),
        vec![
            "run_started",
            "planner_request",
            "planner_response",
            "action_exec",
            "screen_diff",
            "ledger",
            "planner_request",
            "planner_response",
            "run_finished",
        ]
    );
    assert!(
        !off_events.iter().any(|event| matches!(
            event,
            TraceEvent::Escalation { reason, .. } if reason.starts_with("head_start")
        )),
        "the option-off run kept a head-start event"
    );
    assert_eq!(off_requests.len(), 2);
    // The early call of the option-on run carries the same prompt zones as
    // the normal call for the same decision.
    assert_eq!(
        prompt_texts(&on_requests[1]),
        prompt_texts(&off_requests[1])
    );
    assert_eq!(
        prompt_texts(&on_requests[0]),
        prompt_texts(&off_requests[0])
    );
    // The early decision that was used escalates, so the trace shows the
    // answer was a head-start one.
    assert_eq!(
        escalation_reasons(&on_events),
        vec!["head_start_used".to_owned()]
    );
    // The policy boundary: only the direct policy opts in.
    assert!(
        DirectPolicy::new(
            Arc::new(FakeChatModel::from_json(vec![])) as Arc<dyn agent_types::ChatModel>
        )
        .allows_head_start()
    );
    assert!(!ScriptedPolicy::with_errors(vec![]).allows_head_start());
}

/// A black `size` x `size` picture with the given 8x8 blocks (col, row)
/// painted white. The blocks sit far from the centre, so a click at the
/// centre sees no change near it and only the global fraction moves.
fn block_frame(size: u32, blocks: &[(u32, u32)]) -> Frame {
    let mut image = RgbImage::from_pixel(size, size, Rgb([0, 0, 0]));
    for &(col, row) in blocks {
        for y in (row * 8)..(row * 8 + 8) {
            for x in (col * 8)..(col * 8 + 8) {
                image.put_pixel(x, y, Rgb([255, 255, 255]));
            }
        }
    }
    frame_from_image(image)
}

/// `count` block coordinates filling a grid from the top-left corner, well
/// away from the centre of the picture.
fn caret_blocks(count: usize) -> Vec<(u32, u32)> {
    let mut blocks = Vec::new();
    let mut col = 0;
    let mut row = 0;
    while blocks.len() < count {
        blocks.push((col, row));
        col += 1;
        if col >= 5 {
            col = 0;
            row += 1;
        }
    }
    blocks
}

#[tokio::test]
async fn a_changing_screen_with_a_slow_planner_does_not_wait_for_the_dropped_call() {
    // The planner is slow (1000 ms) and the screen changes between the
    // early picture and the settled one, so the early call is dropped. The
    // turn must not wait for that answer: the total time is the normal
    // path's — settle plus one fresh call — not settle plus the dropped
    // call plus a fresh one.
    let delay = Duration::from_millis(1000);
    let run = |head_start: bool| {
        // decide1 (1000 ms) acts at ~1000; the early picture at ~1050 is
        // the old one, the first settle poll at ~1350 the new one.
        let backend = Arc::new(TimedBackend::new(vec![(0, frame(0)), (1200, frame(255))]));
        let (policy, _calls) = TimingPolicy::new(vec![Ok(click("target")), Ok(done())], delay);
        let (handle, _tx, _rx) = spawn_run(
            Arc::clone(&backend) as Arc<dyn DesktopBackend>,
            Box::new(policy),
            Arc::new(FakeRecorder::default()),
            config_with(head_start, 50),
        );
        async move {
            let start = tokio::time::Instant::now();
            let status = finish(handle).await;
            assert!(matches!(status, SessionStatus::Done { .. }), "{status:?}");
            start.elapsed()
        }
    };
    let with_head_start = run(true).await;
    let without = run(false).await;
    assert!(
        with_head_start <= without + Duration::from_millis(400),
        "head start waited for the dropped call: {with_head_start:?} vs {without:?}"
    );
}

#[tokio::test]
async fn a_correction_during_a_settle_capture_is_not_used() {
    // The early call comes back while the screen is still settling, and a
    // correction lands during the settle loop. The capture applies the
    // correction but does not clear the running call, so the revision is
    // what must drop the early answer: the next decision is made fresh and
    // its prompt holds the correction.
    let backend = Arc::new(FakeBackend::new(0));
    backend.set_change_on_action(false);
    let (policy, calls) = TimingPolicy::new(vec![Ok(click("target")), Ok(done())], Duration::ZERO);
    let recorder = Arc::new(FakeRecorder::default());
    let (handle, command_tx, _rx) = spawn_run(
        Arc::clone(&backend) as Arc<dyn DesktopBackend>,
        Box::new(policy),
        Arc::clone(&recorder),
        EngineConfig {
            max_ticks: 10,
            max_run_secs: 30,
            ledger_compact_threshold: 1500,
            no_progress_limit: 10,
            settle_ms: 800,
            head_start: true,
            head_start_ms: 50,
            ..EngineConfig::default()
        },
    );
    // The early call (delay 0) has come back by now; the correction lands
    // inside the long settle wait, after that answer exists.
    tokio::time::sleep(Duration::from_millis(300)).await;
    command_tx
        .send(SessionCommand::Correct {
            text: "actually send it to Alex".into(),
        })
        .await
        .unwrap();
    let status = finish(handle).await;
    assert!(matches!(status, SessionStatus::Done { .. }), "{status:?}");
    let calls = calls.lock().unwrap().clone();
    // A fresh decision was made after the correction: the early answer was
    // not kept.
    assert_eq!(calls.len(), 3);
    assert!(!calls[1].ledger.contains("UserUpdate"));
    assert!(
        calls[2]
            .ledger
            .contains("UserUpdate: actually send it to Alex")
    );
    assert_eq!(
        escalations(&recorder),
        vec!["head_start_dropped".to_owned()]
    );
}

#[tokio::test]
async fn a_caret_difference_within_the_limit_keeps_the_early_answer() {
    // A blinking caret changes the exact changed fraction, but not the
    // prompt: the "Screen changed" wording and its three-digit number are
    // the same on both pictures (10 blocks reads 0.002, 11 blocks reads
    // 0.002). The early answer must be kept, because the next turn's prompt
    // would be byte the same apart from the picture.
    let black = block_frame(640, &[]);
    let ten = block_frame(640, &caret_blocks(10));
    let eleven = block_frame(640, &caret_blocks(11));
    // The screen picks the caret blocks up over time: black at the first
    // look, ten blocks by the early picture, eleven by the settle.
    let backend = Arc::new(TimedBackend::new(vec![
        (0, black),
        (100, ten),
        (300, eleven),
    ]));
    let (policy, _calls) = TimingPolicy::new(vec![Ok(click("target")), Ok(done())], Duration::ZERO);
    let recorder = Arc::new(FakeRecorder::default());
    let (handle, _tx, _rx) = spawn_run(
        Arc::clone(&backend) as Arc<dyn DesktopBackend>,
        Box::new(policy),
        Arc::clone(&recorder),
        EngineConfig {
            max_ticks: 10,
            max_run_secs: 30,
            ledger_compact_threshold: 1500,
            no_progress_limit: 10,
            settle_ms: 500,
            head_start: true,
            head_start_ms: 200,
            ..EngineConfig::default()
        },
    );
    let status = finish(handle).await;
    assert!(matches!(status, SessionStatus::Done { .. }), "{status:?}");
    // The early answer was kept: the exact fraction moved (10 to 11 blocks)
    // but the prompt did not, so the turn escalates head_start_used.
    assert_eq!(escalations(&recorder), vec!["head_start_used".to_owned()]);
}
