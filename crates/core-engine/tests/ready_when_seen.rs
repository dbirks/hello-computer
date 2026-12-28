// The post-action wait ends early once the recipe's next saved button is
// on the changed screen; without a picture it waits exactly as before.
#![allow(clippy::unwrap_used)]

mod common;
mod replay_support;

use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use agent_types::{
    Action, BackendError, DesktopBackend, Frame, KeyCombo, MouseButton, NormPoint, Recorder,
    ScreenSize, SessionCommand, SessionStatus, TakeoverEvent, TraceEvent, WindowInfo,
};
use async_trait::async_trait;
use common::{FakeChatModel, FakeRecorder, ScriptedPolicy, click, done, frame_from_image};
use core_engine::{
    DirectPolicy, Engine, EngineConfig, Ledger, Policy, ReplayPolicy, Step,
    replay::{RecipeAction, RecipeStep, picture},
};
use image::{Rgb, RgbImage};
use replay_support::{ScriptedDecider, context, direct_answer, pass, recipe, target};
use serde_json::{Value, json};
use tokio::{
    sync::{broadcast, mpsc},
    task::JoinHandle,
};

const W: u32 = 320;
const LIGHT: Rgb<u8> = Rgb([240, 240, 240]);
const DARK: Rgb<u8> = Rgb([30, 60, 160]);

fn flat() -> RgbImage {
    let mut image = RgbImage::new(W, 240);
    for pixel in image.pixels_mut() {
        *pixel = LIGHT;
    }
    image
}

/// One dark button at x, rows 96..128: the screens the patches are cut from.
fn button(image: &mut RgbImage, x: u32) {
    for py in 96..128 {
        for px in x..x + 80 {
            image.put_pixel(px, py, DARK);
        }
    }
}

fn screen_at(x: u32) -> RgbImage {
    let mut image = flat();
    button(&mut image, x);
    image
}

/// Both buttons of the tests: A at x=40, B at x=200.
fn screen_ab() -> RgbImage {
    let mut image = screen_at(40);
    button(&mut image, 200);
    image
}

fn click_a() -> NormPoint {
    NormPoint::new(0.25, 112.0 / 240.0)
}
fn click_b() -> NormPoint {
    NormPoint::new(0.75, 112.0 / 240.0)
}
fn frame_of(image: &RgbImage) -> Frame {
    frame_from_image(image.clone())
}

/// A backend that counts its captures and scripts the screens: a queue of
/// frames one capture pops each, then an optional frame a click lands on,
/// and the plain frame when a click has nothing scripted. The runs set
/// `look_again` off, so every capture belongs to a turn or a settle and
/// the queue stays exact.
struct ReadyBackend {
    state: Mutex<ReadyState>,
    takeover: broadcast::Sender<TakeoverEvent>,
}

struct ReadyState {
    frame: Frame,
    queue: VecDeque<Frame>,
    action_frame: Option<Frame>,
    captures: usize,
    actions: Vec<Action>,
}

impl ReadyBackend {
    fn new(frame: Frame) -> Self {
        let (takeover, _) = broadcast::channel(16);
        let state = ReadyState {
            frame,
            queue: VecDeque::new(),
            action_frame: None,
            captures: 0,
            actions: Vec::new(),
        };
        Self {
            state: Mutex::new(state),
            takeover,
        }
    }

    fn set_action_frame(&self, frame: Frame) {
        self.state.lock().unwrap().action_frame = Some(frame);
    }
    fn set_queue(&self, frames: Vec<Frame>) {
        self.state.lock().unwrap().queue.extend(frames);
    }
    fn captures(&self) -> usize {
        self.state.lock().unwrap().captures
    }
    fn actions(&self) -> Vec<Action> {
        self.state.lock().unwrap().actions.clone()
    }
}

#[async_trait]
impl DesktopBackend for ReadyBackend {
    async fn capture(&self) -> Result<Frame, BackendError> {
        let mut state = self.state.lock().unwrap();
        state.captures += 1;
        if let Some(frame) = state.queue.pop_front() {
            state.frame = frame;
        }
        Ok(state.frame.clone())
    }
    async fn screen_size(&self) -> Result<ScreenSize, BackendError> {
        Ok(self.state.lock().unwrap().frame.size())
    }
    async fn active_window(&self) -> Result<Option<WindowInfo>, BackendError> {
        Ok(Some(WindowInfo {
            title: "Test window".into(),
            class: "test".into(),
        }))
    }
    async fn move_pointer(&self, to: NormPoint) -> Result<(), BackendError> {
        self.state
            .lock()
            .unwrap()
            .actions
            .push(Action::Hover { at: to });
        Ok(())
    }
    async fn click(
        &self,
        at: NormPoint,
        button: MouseButton,
        count: u8,
    ) -> Result<(), BackendError> {
        let mut state = self.state.lock().unwrap();
        state.actions.push(Action::Click { at, button, count });
        if let Some(frame) = state.action_frame.take() {
            state.frame = frame;
        }
        Ok(())
    }
    async fn type_text(&self, text: &str) -> Result<(), BackendError> {
        self.state
            .lock()
            .unwrap()
            .actions
            .push(Action::Type { text: text.into() });
        Ok(())
    }
    async fn press(&self, combo: &KeyCombo) -> Result<(), BackendError> {
        self.state.lock().unwrap().actions.push(Action::Press {
            combo: combo.clone(),
        });
        Ok(())
    }
    async fn scroll(&self, at: NormPoint, dx: i32, dy: i32) -> Result<(), BackendError> {
        self.state
            .lock()
            .unwrap()
            .actions
            .push(Action::Scroll { at, dx, dy });
        Ok(())
    }
    fn takeover_events(&self) -> broadcast::Receiver<TakeoverEvent> {
        self.takeover.subscribe()
    }
}

fn spawn(
    backend: Arc<ReadyBackend>,
    policy: Box<dyn Policy>,
    recorder: Arc<FakeRecorder>,
    settle_ms: u64,
) -> (mpsc::Sender<SessionCommand>, JoinHandle<SessionStatus>) {
    let (command_tx, mut command_rx) = mpsc::channel(16);
    let (event_tx, _event_rx) = broadcast::channel(128);
    // `look_again` off so the scripted captures stay exact; a
    // no-progress limit no run of these short tests reaches.
    let config = EngineConfig {
        look_again: false,
        no_progress_limit: 5,
        settle_ms,
        ..EngineConfig::default()
    };
    let handle = tokio::spawn(async move {
        let mut engine = Engine::new(backend, policy, recorder, config);
        engine.run("same goal", &mut command_rx, &event_tx).await
    });
    (command_tx, handle)
}

async fn finish(handle: JoinHandle<SessionStatus>) -> (SessionStatus, Duration) {
    let started = Instant::now();
    let status = tokio::time::timeout(Duration::from_secs(5), handle)
        .await
        .unwrap()
        .unwrap();
    (status, started.elapsed())
}

fn escalations(recorder: &FakeRecorder) -> Vec<String> {
    recorder
        .events()
        .iter()
        .filter_map(|event| match event {
            TraceEvent::Escalation { reason, .. } => Some(reason.clone()),
            _ => None,
        })
        .collect()
}

fn has_escalation(recorder: &FakeRecorder, prefix: &str) -> bool {
    escalations(recorder)
        .iter()
        .any(|reason| reason.starts_with(prefix))
}

fn step(target: &str, risky: bool, patch: Option<picture::StepPicture>) -> RecipeStep {
    RecipeStep::new(RecipeAction::new("click"), target, risky).with_picture(patch)
}

/// A replay policy on the goal of the tests, with the planner answers.
fn replay_policy(steps: Vec<RecipeStep>, planner_answers: Vec<Value>) -> ReplayPolicy {
    let planner = Arc::new(FakeChatModel::from_json(planner_answers));
    ReplayPolicy::new(
        planner.clone(),
        ScriptedDecider::new(vec![pass()]),
        Some(recipe("same goal", steps)),
        Box::new(DirectPolicy::new(planner)),
    )
}

/// One turn of the policy on a frame of the tests.
async fn turn(policy: &mut ReplayPolicy, frame: &Frame, tick: u32) -> Step {
    let ledger = Ledger::new();
    let recorder = FakeRecorder::default();
    let recorder: &dyn Recorder = &recorder;
    policy
        .next_step(context("same goal", &ledger, frame, tick, None), recorder)
        .await
        .unwrap()
}
#[tokio::test]
async fn without_a_picture_the_wait_runs_exactly_as_before() {
    let backend = Arc::new(ReadyBackend::new(frame_of(&screen_at(40))));
    let recorder = Arc::new(FakeRecorder::default());
    let policy = ScriptedPolicy::new(vec![Ok(click("first")), Ok(click("second")), Ok(done())]);
    let (_commands, handle) = spawn(backend.clone(), Box::new(policy), recorder.clone(), 200);
    let (status, elapsed) = finish(handle).await;
    assert!(matches!(status, SessionStatus::Done { .. }), "{status:?}");
    // Three turns, one capture each, plus two settle captures per action:
    // the fixed wait and the poll, the shapes of the wait as it was.
    assert_eq!(backend.captures(), 7);
    // Both settle waits ran the whole settle_ms.
    assert!(elapsed >= Duration::from_millis(400), "{elapsed:?}");
    assert!(!has_escalation(&recorder, "ready_early"));
}

#[tokio::test]
async fn the_wait_ends_early_when_the_next_button_is_on_the_changed_screen() {
    let before = screen_at(40);
    let after = screen_at(200);
    let patch_a = picture::cut(&before, click_a()).unwrap();
    let patch_b = picture::cut(&after, click_b()).unwrap();
    let backend = Arc::new(ReadyBackend::new(frame_of(&before)));
    backend.set_action_frame(frame_of(&after));
    let recorder = Arc::new(FakeRecorder::default());
    let policy = replay_policy(
        vec![
            step("Button A", false, Some(patch_a)),
            step("Button B", false, Some(patch_b)),
        ],
        vec![direct_answer("done", "")],
    );
    let (_commands, handle) = spawn(backend.clone(), Box::new(policy), recorder.clone(), 350);
    let (status, _elapsed) = finish(handle).await;
    assert!(matches!(status, SessionStatus::Done { .. }), "{status:?}");
    // The click moved on and the next button is there: the wait ended
    // early, inside the settle_ms the full wait would have run.
    let early = escalations(&recorder)
        .into_iter()
        .find(|reason| reason.starts_with("ready_early ("))
        .expect("ready_early in the trace");
    let ms: u64 = early
        .trim_start_matches("ready_early (")
        .trim_end_matches(" ms)")
        .parse()
        .unwrap();
    assert!(ms < 350, "{early}");
    // Both recipe steps ran: the turn after the early wait went on.
    assert_eq!(backend.actions().len(), 2);
}

#[tokio::test]
async fn a_button_that_was_already_there_does_not_end_the_wait() {
    // Both buttons sit on the screen from the start and the click changes
    // nothing: a button from before the action proves nothing.
    let screen = screen_ab();
    let patch_a = picture::cut(&screen, click_a()).unwrap();
    let patch_b = picture::cut(&screen, click_b()).unwrap();
    let backend = Arc::new(ReadyBackend::new(frame_of(&screen)));
    let recorder = Arc::new(FakeRecorder::default());
    let policy = replay_policy(
        vec![
            RecipeStep::new(RecipeAction::new("click"), "Button A", false)
                .with_picture(Some(patch_a))
                .with_quiet(true),
            step("Button B", false, Some(patch_b)),
        ],
        vec![direct_answer("done", "")],
    );
    let (_commands, handle) = spawn(backend.clone(), Box::new(policy), recorder.clone(), 150);
    let (status, elapsed) = finish(handle).await;
    assert!(matches!(status, SessionStatus::Done { .. }), "{status:?}");
    assert!(!has_escalation(&recorder, "ready_early"));
    // Both settles ran the whole settle_ms: the short wait never ended.
    assert!(elapsed >= Duration::from_millis(300), "{elapsed:?}");
}

#[tokio::test]
async fn a_button_at_another_place_in_the_second_picture_is_not_ready() {
    // The first settle picture holds the button at one place, the second
    // at another: not the same place twice, so not ready yet. The button
    // then leaves and the wait ends the plain way.
    let before = screen_at(40);
    let first = screen_at(200);
    let moved = screen_at(120);
    let gone = flat();
    let patch_a = picture::cut(&before, click_a()).unwrap();
    let patch_b = picture::cut(&first, click_b()).unwrap();
    let backend = Arc::new(ReadyBackend::new(frame_of(&gone)));
    backend.set_queue(vec![
        frame_of(&before),
        frame_of(&first),
        frame_of(&moved),
        frame_of(&gone),
    ]);
    let recorder = Arc::new(FakeRecorder::default());
    let policy = replay_policy(
        vec![
            step("Button A", false, Some(patch_a)),
            step("Button B", false, Some(patch_b)),
        ],
        vec![direct_answer("done", "")],
    );
    let (_commands, handle) = spawn(backend.clone(), Box::new(policy), recorder.clone(), 200);
    let (status, elapsed) = finish(handle).await;
    assert!(matches!(status, SessionStatus::Done { .. }), "{status:?}");
    assert!(!has_escalation(&recorder, "ready_early"));
    assert!(elapsed >= Duration::from_millis(200), "{elapsed:?}");
    assert_eq!(backend.actions().len(), 2);
}

#[tokio::test]
async fn a_button_that_never_appears_ends_the_wait_like_today() {
    let before = screen_at(40);
    let patch_a = picture::cut(&before, click_a()).unwrap();
    let patch_b = picture::cut(&screen_at(200), click_b()).unwrap();
    let backend = Arc::new(ReadyBackend::new(frame_of(&before)));
    backend.set_action_frame(frame_of(&flat()));
    let recorder = Arc::new(FakeRecorder::default());
    let policy = replay_policy(
        vec![
            step("Button A", false, Some(patch_a)),
            step("Button B", false, Some(patch_b)),
        ],
        vec![direct_answer("done", "")],
    );
    let (_commands, handle) = spawn(backend.clone(), Box::new(policy), recorder.clone(), 150);
    let (status, elapsed) = finish(handle).await;
    assert!(matches!(status, SessionStatus::Done { .. }), "{status:?}");
    assert!(!has_escalation(&recorder, "ready_early"));
    // The screen changed but the button never came: both settles ran the
    // whole settle_ms and the run ends the way the plain wait ends it.
    assert!(elapsed >= Duration::from_millis(300), "{elapsed:?}");
}

#[tokio::test]
async fn a_correction_during_the_short_wait_is_taken_at_once() {
    let before = screen_at(40);
    let patch_a = picture::cut(&before, click_a()).unwrap();
    let patch_b = picture::cut(&screen_ab(), click_b()).unwrap();
    let backend = Arc::new(ReadyBackend::new(frame_of(&before)));
    backend.set_action_frame(frame_of(&flat()));
    let recorder = Arc::new(FakeRecorder::default());
    // The first answer restates the corrected goal, the second is the done
    // the planner gives once the correction ended the recipe.
    let policy = replay_policy(
        vec![
            step("Button A", false, Some(patch_a)),
            step("Button B", false, Some(patch_b)),
        ],
        vec![json!({"goal": "same goal"}), direct_answer("done", "")],
    );
    let (commands, handle) = spawn(backend, Box::new(policy), recorder.clone(), 400);
    tokio::time::sleep(Duration::from_millis(60)).await;
    commands
        .send(SessionCommand::Correct {
            text: "look again".into(),
        })
        .await
        .unwrap();
    let (status, _elapsed) = finish(handle).await;
    assert!(matches!(status, SessionStatus::Done { .. }), "{status:?}");
    // The correction landed while the wait still ran: its trace line
    // comes before the screen diff that closes the turn of the action.
    let events = recorder.events();
    let update = events
        .iter()
        .position(|event| matches!(event, TraceEvent::UserUpdate { text } if text == "look again"))
        .expect("the correction was taken");
    let diff = events
        .iter()
        .position(|event| matches!(event, TraceEvent::ScreenDiff { tick: 0, .. }))
        .expect("the screen diff of the first turn");
    assert!(update < diff, "{update} before {diff}");
    assert!(has_escalation(&recorder, "user_correction"));
    assert!(!has_escalation(&recorder, "ready_early"));
}

#[tokio::test]
async fn expected_next_answers_only_the_picture_of_a_safe_next_step() {
    let screen = screen_ab();
    let frame = frame_of(&screen);
    let patch = picture::cut(&screen, click_a()).unwrap();
    let patch_b = picture::cut(&screen, click_b()).unwrap();
    // The picture of the step it would do next; without a recipe, nothing.
    let policy = replay_policy(
        vec![step("Button A", false, Some(patch.clone()))],
        Vec::new(),
    );
    assert_eq!(policy.expected_next(), Some(patch.clone()));
    let planner = Arc::new(FakeChatModel::from_json(Vec::new()));
    let bare = ReplayPolicy::new(
        planner.clone(),
        ScriptedDecider::new(vec![]),
        None,
        Box::new(DirectPolicy::new(planner)),
    );
    assert_eq!(bare.expected_next(), None);
    // A next step without a picture: nothing.
    let mut policy = replay_policy(
        vec![
            step("Button A", false, Some(patch.clone())),
            step("Button B", false, None),
        ],
        Vec::new(),
    );
    assert_eq!(target(&turn(&mut policy, &frame, 0).await), "Button A");
    assert_eq!(policy.expected_next(), None);
    // A risky next step: it waits for the confirmation, so nothing.
    let mut policy = replay_policy(
        vec![
            step("Button A", false, Some(patch.clone())),
            step("Button B", true, Some(patch_b)),
        ],
        Vec::new(),
    );
    turn(&mut policy, &frame, 0).await;
    assert_eq!(policy.expected_next(), None);
    // A paused recipe: the risky step paused it and the planner took over.
    let mut policy = replay_policy(
        vec![step("Button A", true, Some(patch.clone()))],
        vec![direct_answer("click", "Planner button")],
    );
    assert_eq!(
        target(&turn(&mut policy, &frame, 0).await),
        "Planner button"
    );
    assert_eq!(policy.expected_next(), None);
    // After a planner step: the recipe is exhausted, the planner took over.
    let mut policy = replay_policy(
        vec![step("Button A", false, Some(patch))],
        vec![direct_answer("done", "")],
    );
    turn(&mut policy, &frame, 0).await;
    assert!(matches!(
        turn(&mut policy, &frame, 1).await,
        Step::Done { .. }
    ));
    assert_eq!(policy.expected_next(), None);
}
