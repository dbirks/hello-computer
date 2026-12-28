// Test fixtures use unwrap to keep async assertions readable.
#![allow(clippy::unwrap_used)]

mod common;
mod replay_support;

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use agent_types::{
    Action, BackendError, DesktopBackend, Frame, KeyCombo, ModelError, MouseButton, NormPoint,
    Recorder, ScreenSize, SessionCommand, SessionEvent, SessionStatus, TakeoverEvent, TraceEvent,
    WindowInfo,
};
use async_trait::async_trait;
use common::*;
use core_engine::{DirectPolicy, Engine, EngineConfig, Policy, ReplayPolicy, Step, StepContext};
use image::{Rgb, RgbImage};
use replay_support::{ScriptedDecider, direct_answer, pass, recipe, recipe_step, stop};
use serde_json::json;
use tokio::{
    sync::{broadcast, mpsc},
    task::JoinHandle,
};

fn config(look_again: bool) -> EngineConfig {
    EngineConfig {
        max_ticks: 10,
        max_run_secs: 30,
        ledger_compact_threshold: 1500,
        no_progress_limit: 2,
        settle_ms: 0,
        look_again,
        ..EngineConfig::default()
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
    tokio::time::timeout(Duration::from_secs(3), handle)
        .await
        .unwrap()
        .unwrap()
}

async fn wait_for_status(
    events: &mut broadcast::Receiver<SessionEvent>,
    wanted: fn(&SessionStatus) -> bool,
) -> SessionStatus {
    tokio::time::timeout(Duration::from_secs(3), async {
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

async fn wait_for_calls(calls: &Mutex<usize>, wanted: usize) {
    tokio::time::timeout(Duration::from_secs(3), async {
        while *calls.lock().unwrap() < wanted {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
}

fn escalations(recorder: &FakeRecorder) -> Vec<String> {
    recorder
        .events()
        .into_iter()
        .filter_map(|event| match event {
            TraceEvent::Escalation { reason, .. } => Some(reason),
            _ => None,
        })
        .collect()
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

fn screen_diffs(recorder: &FakeRecorder) -> Vec<f64> {
    recorder
        .events()
        .into_iter()
        .filter_map(|event| match event {
            TraceEvent::ScreenDiff { changed, .. } => Some(changed),
            _ => None,
        })
        .collect()
}

/// Wraps a fake backend and counts the captures, so a test can tell whether
/// the engine looked one extra time before acting.
struct CountingBackend {
    inner: Arc<FakeBackend>,
    captures: Mutex<usize>,
}

impl CountingBackend {
    fn new(inner: Arc<FakeBackend>) -> Self {
        Self {
            inner,
            captures: Mutex::new(0),
        }
    }

    fn captures(&self) -> usize {
        *self.captures.lock().unwrap()
    }
}

#[async_trait]
impl DesktopBackend for CountingBackend {
    async fn capture(&self) -> Result<Frame, BackendError> {
        *self.captures.lock().unwrap() += 1;
        self.inner.capture().await
    }

    async fn screen_size(&self) -> Result<ScreenSize, BackendError> {
        self.inner.screen_size().await
    }

    async fn active_window(&self) -> Result<Option<WindowInfo>, BackendError> {
        self.inner.active_window().await
    }

    async fn move_pointer(&self, to: NormPoint) -> Result<(), BackendError> {
        self.inner.move_pointer(to).await
    }

    async fn click(
        &self,
        at: NormPoint,
        button: MouseButton,
        count: u8,
    ) -> Result<(), BackendError> {
        self.inner.click(at, button, count).await
    }

    async fn type_text(&self, text: &str) -> Result<(), BackendError> {
        self.inner.type_text(text).await
    }

    async fn press(&self, combo: &KeyCombo) -> Result<(), BackendError> {
        self.inner.press(combo).await
    }

    async fn scroll(&self, at: NormPoint, dx: i32, dy: i32) -> Result<(), BackendError> {
        self.inner.scroll(at, dx, dy).await
    }

    fn takeover_events(&self) -> broadcast::Receiver<TakeoverEvent> {
        self.inner.takeover_events()
    }
}

/// A scripted policy that swaps the screen before each decision: the frame
/// queued for the call index lands on the backend, so the engine's next
/// capture sees the "moved" screen. It also remembers the corner pixel of
/// every picture it was shown.
struct FramePolicy {
    backend: Arc<FakeBackend>,
    responses: Arc<Mutex<std::collections::VecDeque<Result<Step, ModelError>>>>,
    frames: Vec<Frame>,
    calls: Arc<Mutex<usize>>,
    saw: Arc<Mutex<Vec<u8>>>,
}

impl FramePolicy {
    fn new(
        backend: Arc<FakeBackend>,
        responses: Vec<Result<Step, String>>,
        frames: Vec<Frame>,
    ) -> Self {
        Self {
            backend,
            responses: Arc::new(Mutex::new(
                responses
                    .into_iter()
                    .map(|result| result.map_err(ModelError::BadResponse))
                    .collect(),
            )),
            frames,
            calls: Arc::new(Mutex::new(0)),
            saw: Arc::new(Mutex::new(Vec::new())),
        }
    }
}

#[async_trait]
impl Policy for FramePolicy {
    fn name(&self) -> &str {
        "frame-scripted"
    }

    fn system_prompt(&self) -> &str {
        "test policy"
    }

    async fn next_step(
        &mut self,
        ctx: StepContext<'_>,
        _recorder: &dyn Recorder,
    ) -> Result<Step, ModelError> {
        let index = {
            let mut calls = self.calls.lock().unwrap();
            let current = *calls;
            *calls += 1;
            current
        };
        self.saw
            .lock()
            .unwrap()
            .push(ctx.frame.image.as_ref().get_pixel(0, 0)[0]);
        if let Some(frame) = self.frames.get(index) {
            self.backend.set_frame(frame.clone());
        }
        match self.responses.lock().unwrap().pop_front() {
            Some(result) => result,
            None => Ok(done()),
        }
    }

    async fn summarize(&mut self, _lines: &[String]) -> Result<String, ModelError> {
        Ok("compact summary".into())
    }
}

/// Wraps the replay policy and shifts the screen once, before the first
/// decision, so the engine's look-again sees a moved screen.
struct ShiftOncePolicy {
    inner: ReplayPolicy,
    backend: Arc<FakeBackend>,
    shift: Frame,
    shift_on_call: usize,
    calls: usize,
}

#[async_trait]
impl Policy for ShiftOncePolicy {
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
        self.calls += 1;
        if self.calls == self.shift_on_call {
            self.backend.set_frame(self.shift.clone());
        }
        self.inner.next_step(ctx, recorder).await
    }

    async fn summarize(&mut self, lines: &[String]) -> Result<String, ModelError> {
        self.inner.summarize(lines).await
    }

    fn action_not_run(&mut self) {
        self.inner.action_not_run();
    }
}

fn big_frame(color: u8) -> Frame {
    let mut image = RgbImage::new(1280, 800);
    for pixel in image.pixels_mut() {
        *pixel = Rgb([color, color, color]);
    }
    frame_from_image(image)
}

fn paint(image: &mut RgbImage, x1: u32, y1: u32, x2: u32, y2: u32) {
    for y in y1..y2 {
        for x in x1..x2 {
            image.put_pixel(x, y, Rgb([255, 255, 255]));
        }
    }
}
#[tokio::test]
async fn unchanged_screen_acts_after_one_extra_capture() {
    let backend = Arc::new(FakeBackend::new(0));
    backend.set_change_on_action(false);
    let counting = Arc::new(CountingBackend::new(Arc::clone(&backend)));
    let policy = FramePolicy::new(
        Arc::clone(&backend),
        vec![Ok(click("Compose button")), Ok(done())],
        Vec::new(),
    );
    let recorder = Arc::new(FakeRecorder::default());
    let (handle, _commands, _events) = spawn_run(
        counting.clone(),
        Box::new(policy),
        Arc::clone(&recorder),
        config(true),
    );
    assert!(matches!(finish(handle).await, SessionStatus::Done { .. }));
    assert_eq!(backend.actions().len(), 1);
    // The run has two turns: the click turn and the done turn. The click
    // turn holds the turn's picture, the look-again picture and the two
    // settling captures; the done turn adds its own picture. Without
    // look-again there are four captures in all.
    assert_eq!(counting.captures(), 5);
    assert!(escalations(&recorder).is_empty());
}

#[tokio::test]
async fn shifted_screen_skips_the_click_and_the_policy_is_asked_again() {
    let backend = Arc::new(FakeBackend::new(0));
    backend.set_change_on_action(false);
    let moved = frame(255);
    let policy = FramePolicy::new(
        Arc::clone(&backend),
        vec![
            Ok(click("Compose button")),
            Ok(click("Compose button")),
            Ok(done()),
        ],
        vec![moved],
    );
    let saw = policy.saw.clone();
    let recorder = Arc::new(FakeRecorder::default());
    let (handle, _commands, _events) = spawn_run(
        backend.clone(),
        Box::new(policy),
        Arc::clone(&recorder),
        config(true),
    );
    assert!(matches!(finish(handle).await, SessionStatus::Done { .. }));
    // The click only runs on the second decision, and the policy saw the
    // shifted screen the second time. The third call is the done turn.
    assert_eq!(backend.actions().len(), 1);
    assert_eq!(&saw.lock().unwrap()[..2], &[0, 255]);
    assert_eq!(
        escalations(&recorder),
        vec!["moved_before_click".to_owned()]
    );
    // The skipped turn added nothing to the history.
    let lines = ledger_lines(&recorder);
    assert_eq!(lines.len(), 1);
    assert!(
        lines[0].starts_with("Did: click \"Compose button\"."),
        "{}",
        lines[0]
    );
}

#[tokio::test]
async fn a_caret_blink_is_not_stale_and_the_fresh_picture_judges_the_action() {
    let backend = Arc::new(FakeBackend::new(0));
    backend.set_change_on_action(false);
    backend.set_frame(big_frame(0));
    let mut caret_image = big_frame(0).image.as_ref().clone();
    paint(&mut caret_image, 640, 400, 642, 418);
    let caret = frame_from_image(caret_image);
    let policy = FramePolicy::new(
        Arc::clone(&backend),
        vec![Ok(click("Compose button")), Ok(done())],
        vec![caret],
    );
    let counting = Arc::new(CountingBackend::new(Arc::clone(&backend)));
    let recorder = Arc::new(FakeRecorder::default());
    let (handle, _commands, _events) = spawn_run(
        counting.clone(),
        Box::new(policy),
        Arc::clone(&recorder),
        config(true),
    );
    assert!(matches!(finish(handle).await, SessionStatus::Done { .. }));
    // The blink at the click point stays below the stale threshold, so
    // the click runs after the one extra capture.
    assert_eq!(backend.actions().len(), 1);
    assert_eq!(counting.captures(), 5);
    // The fresh picture, not the one the planner saw, is the "before"
    // picture: between the fresh picture and the settled screen nothing
    // changed, so the recorded diff is exactly zero. Had the engine used
    // the planner's picture, the blink would show up in the diff.
    assert_eq!(screen_diffs(&recorder), vec![0.0]);
}

#[tokio::test]
async fn three_shifts_in_a_row_on_one_target_act_on_the_third() {
    let backend = Arc::new(FakeBackend::new(0));
    backend.set_change_on_action(false);
    let white = frame(255);
    let black = frame(0);
    let policy = FramePolicy::new(
        Arc::clone(&backend),
        vec![
            Ok(click("Compose button")),
            Ok(click("Compose button")),
            Ok(click("Compose button")),
            Ok(done()),
        ],
        vec![white.clone(), black, white],
    );
    let saw = policy.saw.clone();
    let recorder = Arc::new(FakeRecorder::default());
    let (handle, _commands, _events) = spawn_run(
        backend.clone(),
        Box::new(policy),
        Arc::clone(&recorder),
        config(true),
    );
    assert!(matches!(finish(handle).await, SessionStatus::Done { .. }));
    assert_eq!(backend.actions().len(), 1);
    // The three decisions saw black, white and black; the third stale
    // screen no longer blocks the click.
    assert_eq!(&saw.lock().unwrap()[..3], &[0, 255, 0]);
    assert_eq!(
        escalations(&recorder),
        vec![
            "moved_before_click".to_owned(),
            "moved_before_click".to_owned()
        ]
    );
    assert_eq!(ledger_lines(&recorder).len(), 1);
}

#[tokio::test]
async fn a_correction_during_the_capture_skips_the_click() {
    let backend = Arc::new(FakeBackend::new(0));
    backend.set_change_on_action(false);
    backend.set_capture_delay(Duration::from_millis(250));
    let policy = FramePolicy::new(
        Arc::clone(&backend),
        vec![Ok(click("Compose button")), Ok(done())],
        Vec::new(),
    );
    let calls = policy.calls.clone();
    let recorder = Arc::new(FakeRecorder::default());
    let (handle, commands, _events) = spawn_run(
        backend.clone(),
        Box::new(policy),
        Arc::clone(&recorder),
        config(true),
    );
    // The correction lands while the look-again picture is being taken.
    wait_for_calls(&calls, 1).await;
    commands
        .send(SessionCommand::Correct {
            text: "stop, do not click".into(),
        })
        .await
        .unwrap();
    assert!(matches!(finish(handle).await, SessionStatus::Done { .. }));
    // The old decision is not carried out.
    assert!(backend.actions().is_empty());
    assert!(
        ledger_lines(&recorder)
            .iter()
            .any(|line| line == "UserUpdate: stop, do not click")
    );
    assert!(escalations(&recorder).is_empty());
}

#[tokio::test]
async fn a_risky_action_is_not_captured_twice() {
    let backend = Arc::new(FakeBackend::new(0));
    backend.set_change_on_action(false);
    let counting = Arc::new(CountingBackend::new(Arc::clone(&backend)));
    let policy = FramePolicy::new(
        Arc::clone(&backend),
        vec![Ok(click("Send button")), Ok(done())],
        Vec::new(),
    );
    let recorder = Arc::new(FakeRecorder::default());
    let (handle, commands, mut events) = spawn_run(
        counting.clone(),
        Box::new(policy),
        Arc::clone(&recorder),
        config(true),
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
    // The confirmation step already took a fresh picture after the
    // approval: the click turn holds the turn's picture, that fresh
    // picture and the two settling captures, and the done turn adds its
    // own picture. A look-again capture would make it six.
    assert_eq!(counting.captures(), 5);
}

#[tokio::test]
async fn a_doubted_recipe_pauses_and_the_planner_click_runs_after_the_skip() {
    // The decider doubts the recipe: one second look, then a planner pause.
    // Its first click is skipped because the screen moved; the planner
    // proposes it again and it runs, at the point the planner named.
    let backend = Arc::new(FakeBackend::new(0));
    backend.set_change_on_action(false);
    let planner_click = |target: &str| {
        let mut answer = direct_answer("click", target);
        answer["x"] = json!(250);
        answer["y"] = json!(750);
        answer
    };
    let planner = Arc::new(FakeChatModel::from_json(vec![
        planner_click("First button"),
        planner_click("First button"),
        direct_answer("done", ""),
    ]));
    let decider = ScriptedDecider::new(vec![stop(), stop()]);
    let replay = ReplayPolicy::new(
        planner.clone(),
        decider.clone(),
        Some(recipe(
            "test goal",
            vec![recipe_step("First button", false)],
        )),
        Box::new(DirectPolicy::new(planner.clone())),
    );
    let policy = ShiftOncePolicy {
        inner: replay,
        backend: Arc::clone(&backend),
        shift: frame(255),
        shift_on_call: 2,
        calls: 0,
    };
    let recorder = Arc::new(FakeRecorder::default());
    let (handle, _commands, _events) = spawn_run(
        backend.clone(),
        Box::new(policy),
        Arc::clone(&recorder),
        config(true),
    );
    assert!(matches!(finish(handle).await, SessionStatus::Done { .. }));
    // The skipped click ran once, on the second planner decision, at the
    // point the planner located. Both recipe checks happened before the pause.
    assert_eq!(
        backend.actions(),
        vec![Action::Click {
            at: NormPoint::new(0.25, 0.75),
            button: MouseButton::Left,
            count: 1,
        }]
    );
    let escalations = escalations(&recorder);
    assert_eq!(
        escalations
            .iter()
            .filter(|reason| *reason == "moved_before_click")
            .count(),
        1
    );
    assert_eq!(decider.requests().len(), 2);
    // The skipped click added no click history; the second-look wait may
    // have its own ledger line.
    let lines = ledger_lines(&recorder);
    let clicks: Vec<_> = lines
        .iter()
        .filter(|line| line.starts_with("Did: click"))
        .collect();
    assert_eq!(clicks.len(), 1, "{lines:?}");
    assert!(
        clicks[0].starts_with("Did: click \"First button\"."),
        "{}",
        clicks[0]
    );
}

#[tokio::test]
async fn option_off_runs_the_click_without_looking_again() {
    let backend = Arc::new(FakeBackend::new(0));
    backend.set_change_on_action(false);
    let moved = frame(255);
    let policy = FramePolicy::new(
        Arc::clone(&backend),
        vec![Ok(click("Compose button")), Ok(done())],
        vec![moved],
    );
    let counting = Arc::new(CountingBackend::new(Arc::clone(&backend)));
    let recorder = Arc::new(FakeRecorder::default());
    let (handle, _commands, _events) = spawn_run(
        counting.clone(),
        Box::new(policy),
        Arc::clone(&recorder),
        config(false),
    );
    assert!(matches!(finish(handle).await, SessionStatus::Done { .. }));
    // With the option off the click runs even though the screen moved:
    // both turns capture their pictures plus the settling captures, and
    // nothing else.
    assert_eq!(backend.actions().len(), 1);
    assert_eq!(counting.captures(), 4);
    assert!(escalations(&recorder).is_empty());
    assert_eq!(ledger_lines(&recorder).len(), 1);
}

/// Counts how often the engine reports that a returned action did not
/// run, and how often it reports the action was refused.
struct NotRunPolicy {
    responses: Arc<Mutex<std::collections::VecDeque<Result<Step, ModelError>>>>,
    not_run: Arc<Mutex<usize>>,
    refused: Arc<Mutex<usize>>,
}

impl NotRunPolicy {
    fn new(responses: Vec<Result<Step, String>>) -> (Self, Arc<Mutex<usize>>, Arc<Mutex<usize>>) {
        let not_run = Arc::new(Mutex::new(0));
        let refused = Arc::new(Mutex::new(0));
        let policy = Self {
            responses: Arc::new(Mutex::new(
                responses
                    .into_iter()
                    .map(|result| result.map_err(ModelError::BadResponse))
                    .collect(),
            )),
            not_run: Arc::clone(&not_run),
            refused: Arc::clone(&refused),
        };
        (policy, not_run, refused)
    }
}

#[async_trait]
impl Policy for NotRunPolicy {
    fn name(&self) -> &str {
        "not-run-counter"
    }

    fn system_prompt(&self) -> &str {
        "test policy"
    }

    async fn next_step(
        &mut self,
        _ctx: StepContext<'_>,
        _recorder: &dyn Recorder,
    ) -> Result<Step, ModelError> {
        match self.responses.lock().unwrap().pop_front() {
            Some(result) => result,
            None => Ok(done()),
        }
    }

    async fn summarize(&mut self, _lines: &[String]) -> Result<String, ModelError> {
        Ok("compact summary".into())
    }

    fn action_not_run(&mut self) {
        *self.not_run.lock().unwrap() += 1;
    }

    fn action_refused(&mut self) {
        *self.refused.lock().unwrap() += 1;
    }
}

#[tokio::test]
async fn replay_reasks_the_step_the_engine_skipped() {
    let backend = Arc::new(FakeBackend::new(0));
    backend.set_change_on_action(false);
    // Each click lands on a full-screen flip, so the replay policy sees a
    // real change after the first click and does not treat the recipe as
    // stuck.
    backend.set_action_frames(vec![frame(0), frame(255)]);
    let planner = Arc::new(FakeChatModel::from_json(vec![direct_answer("done", "")]));
    let decider = ScriptedDecider::new(vec![pass(), pass(), pass()]);
    let replay = ReplayPolicy::new(
        planner.clone(),
        decider.clone(),
        Some(recipe(
            "test goal",
            vec![
                recipe_step("First button", false),
                recipe_step("Second button", false),
            ],
        )),
        Box::new(DirectPolicy::new(planner.clone())),
    );
    let policy = ShiftOncePolicy {
        inner: replay,
        backend: Arc::clone(&backend),
        shift: frame(255),
        shift_on_call: 1,
        calls: 0,
    };
    let recorder = Arc::new(FakeRecorder::default());
    let (handle, _commands, _events) = spawn_run(
        backend.clone(),
        Box::new(policy),
        Arc::clone(&recorder),
        config(true),
    );
    assert!(matches!(finish(handle).await, SessionStatus::Done { .. }));
    // Both clicks ran: the skipped first click was asked for again and
    // carried out on the next turn, then the second one. Without the
    // rewind the first click would be lost and the second would run first.
    assert_eq!(backend.actions().len(), 2);
    let lines = ledger_lines(&recorder);
    assert_eq!(lines.len(), 2);
    assert!(
        lines[0].starts_with("Did: click \"First button\"."),
        "{}",
        lines[0]
    );
    assert!(
        lines[1].starts_with("Did: click \"Second button\"."),
        "{}",
        lines[1]
    );
    // One look-again skip; the recipe survived it, so the only other
    // escalation is the normal end-of-recipe one.
    let escalations = escalations(&recorder);
    assert_eq!(
        escalations
            .iter()
            .filter(|reason| *reason == "moved_before_click")
            .count(),
        1
    );
    // The decision model checked the first step twice (once skipped, once
    // carried out) and the second step once. The planner was needed only
    // for the final done, never for a click.
    assert_eq!(decider.requests().len(), 3);
    assert_eq!(planner.requests().len(), 1);
}

#[tokio::test]
async fn replay_runs_both_steps_when_look_again_is_off() {
    let backend = Arc::new(FakeBackend::new(0));
    // change_on_action stays on: each click flips the screen, so the
    // replay policy sees progress after every step.
    let planner = Arc::new(FakeChatModel::from_json(vec![direct_answer("done", "")]));
    let decider = ScriptedDecider::new(vec![pass(), pass()]);
    let replay = ReplayPolicy::new(
        planner.clone(),
        decider.clone(),
        Some(recipe(
            "test goal",
            vec![
                recipe_step("First button", false),
                recipe_step("Second button", false),
            ],
        )),
        Box::new(DirectPolicy::new(planner.clone())),
    );
    let recorder = Arc::new(FakeRecorder::default());
    let (handle, _commands, _events) = spawn_run(
        backend.clone(),
        Box::new(replay),
        Arc::clone(&recorder),
        config(false),
    );
    assert!(matches!(finish(handle).await, SessionStatus::Done { .. }));
    // Both steps run in order, exactly as they do without the feature.
    assert_eq!(backend.actions().len(), 2);
    let lines = ledger_lines(&recorder);
    assert_eq!(lines.len(), 2);
    assert!(
        lines[0].starts_with("Did: click \"First button\"."),
        "{}",
        lines[0]
    );
    assert!(
        lines[1].starts_with("Did: click \"Second button\"."),
        "{}",
        lines[1]
    );
    let escalations = escalations(&recorder);
    assert!(
        !escalations
            .iter()
            .any(|reason| reason == "moved_before_click")
    );
    assert_eq!(decider.requests().len(), 2);
    assert_eq!(planner.requests().len(), 1);
}

#[tokio::test]
async fn a_refused_confirmation_tells_the_policy_the_step_was_refused() {
    let backend = Arc::new(FakeBackend::new(0));
    backend.set_change_on_action(false);
    let (policy, not_run, refused) = NotRunPolicy::new(vec![Ok(click("Send button")), Ok(done())]);
    let recorder = Arc::new(FakeRecorder::default());
    let (handle, commands, mut events) = spawn_run(
        backend.clone(),
        Box::new(policy),
        Arc::clone(&recorder),
        config(true),
    );
    wait_for_status(&mut events, |status| {
        matches!(status, SessionStatus::AwaitingConfirmation { .. })
    })
    .await;
    commands
        .send(SessionCommand::Confirm { approved: false })
        .await
        .unwrap();
    assert!(matches!(finish(handle).await, SessionStatus::Done { .. }));
    // The refused click never ran, and the engine told the policy the
    // step was refused, not skipped: a refusal is spent and the policy
    // must not propose it again.
    assert!(backend.actions().is_empty());
    assert_eq!(*refused.lock().unwrap(), 1);
    assert_eq!(*not_run.lock().unwrap(), 0);
    assert!(
        ledger_lines(&recorder)
            .iter()
            .any(|line| line.starts_with("The user refused:"))
    );
}
