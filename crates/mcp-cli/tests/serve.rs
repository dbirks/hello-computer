//! Tests for `agent serve`. Fakes everywhere: no display, no microphone, no
//! live model. Each test gets its own temp socket and stops the service.

#![allow(clippy::unwrap_used, clippy::expect_used)] // Failures should show the failing value.

// The CLI module is part of the `agent` binary, which has no library half,
// so the test pulls the same source in directly. Everything except the parts
// serve reaches stays unused here.
#[allow(dead_code)]
#[path = "../src/cli/mod.rs"]
mod cli;

use std::{
    collections::VecDeque,
    fs,
    io::Read as _,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    time::Duration,
};

use agent_types::{
    Action, Annotation, BackendError, ClientMessage, Config, ControlMessage, DesktopBackend, Frame,
    KeyCombo, ModelError, MouseButton, NormPoint, Recorder, ScreenSize, ServerMessage,
    ServiceState, SessionCommand, SessionEvent, SessionStatus, TakeoverEvent, TraceEvent,
    VoiceIntent, WindowInfo, config::VoiceConfig,
};
use anyhow::{Result, anyhow};
use cli::serve::{
    BoxFuture, ServiceFactory, VoiceParts, bind_listener, serve_inner, socket_path,
    voice::{MicSource, map_intent},
};
use core_engine::{Policy, Step, StepContext};
use model_clients::voice::{TaskEnd, VoiceCall};
use tempfile::TempDir;
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{
        UnixStream,
        unix::{OwnedReadHalf, OwnedWriteHalf},
    },
    sync::{Notify, broadcast, mpsc},
    task::JoinHandle,
};

/// Compares one message against the microphone state it should carry:
/// on, connecting, available.
fn assert_microphone_state(message: &ServerMessage, on: bool, connecting: bool, available: bool) {
    assert!(
        matches!(
            message,
            ServerMessage::State(ServiceState::Microphone {
                on: state_on,
                available: state_available,
                connecting: state_connecting
            }) if *state_on == on && *state_connecting == connecting && *state_available == available
        ),
        "expected the microphone state {{on: {on}, connecting: {connecting}, available: {available}}}, got {message:?}"
    );
}

// ---------------------------------------------------------------- fakes

/// A desktop that always answers: one empty frame, and it remembers input.
/// A held click keeps a run alive the way a hung desktop call would, and a
/// failing capture stands in for a closed session.
#[derive(Debug)]
struct FakeBackend {
    clicks: Mutex<Vec<String>>,
    typed: Mutex<Vec<String>>,
    takeover: broadcast::Sender<TakeoverEvent>,
    hold_click: Arc<AtomicBool>,
    click_gate: Arc<Notify>,
    fail_capture: Arc<AtomicBool>,
}

impl FakeBackend {
    fn make(
        hold_click: Arc<AtomicBool>,
        click_gate: Arc<Notify>,
        fail_capture: Arc<AtomicBool>,
    ) -> Arc<dyn DesktopBackend> {
        Self::make_tracked(hold_click, click_gate, fail_capture)
    }

    /// The same fake as a concrete handle, so a test can look at the
    /// actions it recorded.
    fn make_tracked(
        hold_click: Arc<AtomicBool>,
        click_gate: Arc<Notify>,
        fail_capture: Arc<AtomicBool>,
    ) -> Arc<Self> {
        Arc::new(Self {
            clicks: Mutex::new(Vec::new()),
            typed: Mutex::new(Vec::new()),
            takeover: broadcast::channel(8).0,
            hold_click,
            click_gate,
            fail_capture,
        })
    }
}

fn black_frame() -> Frame {
    // The default image is empty; the engine only needs a stable frame.
    Frame {
        image: Arc::new(Default::default()),
        capture_time: Duration::ZERO,
    }
}

impl DesktopBackend for FakeBackend {
    fn capture<'life0, 'async_trait>(
        &'life0 self,
    ) -> BoxFuture<'async_trait, Result<Frame, BackendError>>
    where
        'life0: 'async_trait,
        Self: 'async_trait,
    {
        let fail = Arc::clone(&self.fail_capture);
        Box::pin(async move {
            if fail.load(Ordering::Relaxed) {
                return Err(BackendError::Capture("the session is gone".into()));
            }
            Ok(black_frame())
        })
    }

    fn screen_size<'life0, 'async_trait>(
        &'life0 self,
    ) -> BoxFuture<'async_trait, Result<ScreenSize, BackendError>>
    where
        'life0: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async {
            Ok(ScreenSize {
                width: 1,
                height: 1,
            })
        })
    }

    fn active_window<'life0, 'async_trait>(
        &'life0 self,
    ) -> BoxFuture<'async_trait, Result<Option<WindowInfo>, BackendError>>
    where
        'life0: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async { Ok(None) })
    }

    fn move_pointer<'life0, 'async_trait>(
        &'life0 self,
        _to: NormPoint,
    ) -> BoxFuture<'async_trait, Result<(), BackendError>>
    where
        'life0: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async { Ok(()) })
    }

    fn click<'life0, 'async_trait>(
        &'life0 self,
        _at: NormPoint,
        button: MouseButton,
        count: u8,
    ) -> BoxFuture<'async_trait, Result<(), BackendError>>
    where
        'life0: 'async_trait,
        Self: 'async_trait,
    {
        let label = format!("{button:?} click x{count}");
        let hold_click = Arc::clone(&self.hold_click);
        let click_gate = Arc::clone(&self.click_gate);
        Box::pin(async move {
            if hold_click.load(Ordering::Relaxed) {
                click_gate.notified().await;
            }
            self.clicks.lock().unwrap().push(label);
            Ok(())
        })
    }

    fn type_text<'life0, 'life1, 'async_trait>(
        &'life0 self,
        text: &'life1 str,
    ) -> BoxFuture<'async_trait, Result<(), BackendError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait,
    {
        let text = text.to_owned();
        Box::pin(async move {
            self.typed.lock().unwrap().push(text);
            Ok(())
        })
    }

    fn press<'life0, 'life1, 'async_trait>(
        &'life0 self,
        _combo: &'life1 KeyCombo,
    ) -> BoxFuture<'async_trait, Result<(), BackendError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async { Ok(()) })
    }

    fn scroll<'life0, 'async_trait>(
        &'life0 self,
        _at: NormPoint,
        _dx: i32,
        _dy: i32,
    ) -> BoxFuture<'async_trait, Result<(), BackendError>>
    where
        'life0: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async { Ok(()) })
    }

    fn takeover_events(&self) -> broadcast::Receiver<TakeoverEvent> {
        self.takeover.subscribe()
    }
}

/// A policy that replays scripted steps. When the script runs out it waits
/// for the test to push a step on `extra`, so a run can stay alive on
/// purpose.
#[derive(Debug)]
struct FakePolicy {
    steps: Arc<Mutex<VecDeque<Step>>>,
    extra: broadcast::Receiver<Step>,
    panic_on_step: Arc<AtomicBool>,
}

impl Policy for FakePolicy {
    fn name(&self) -> &str {
        "fake"
    }

    fn system_prompt(&self) -> &str {
        ""
    }

    fn next_step<'life0, 'life1, 'life2, 'async_trait>(
        &'life0 mut self,
        _ctx: StepContext<'life1>,
        _recorder: &'life2 dyn Recorder,
    ) -> BoxFuture<'async_trait, Result<Step, ModelError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async move {
            if self.panic_on_step.load(Ordering::Relaxed) {
                // The run task dies without reporting, the way a panic would.
                panic!("the fake policy exploded");
            }
            if let Some(step) = self.steps.lock().unwrap().pop_front() {
                return Ok(step);
            }
            loop {
                match self.extra.recv().await {
                    Ok(step) => return Ok(step),
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => {
                        return Err(ModelError::Transport("the script ended".into()));
                    }
                }
            }
        })
    }

    fn summarize<'life0, 'life1, 'async_trait>(
        &'life0 mut self,
        lines: &'life1 [String],
    ) -> BoxFuture<'async_trait, Result<String, ModelError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async move { Ok(lines.join("\n")) })
    }
}

#[derive(Debug)]
struct FakeRecorder {
    events: Arc<Mutex<Vec<TraceEvent>>>,
}

impl Recorder for FakeRecorder {
    fn record(&self, event: &TraceEvent) {
        self.events.lock().unwrap().push(event.clone());
    }

    fn frame(&self, _tick: u32, _frame: &Frame, _note: Option<&Annotation>) {}
}

/// The fake voice server state: a script of delivered calls, the receipts
/// the service reported, the audio it received and the microphone it was
/// given.
#[derive(Debug)]
struct FakeVoice {
    /// `None` once the test has "dropped" the voice server. Every entry is
    /// a call id with the intent it carries.
    intents: Mutex<Option<broadcast::Sender<(String, VoiceIntent)>>>,
    sent: Arc<Mutex<Vec<usize>>>,
    /// The receipts the service reported, as (call id, end, detail), in
    /// the order they arrived.
    reports: Arc<Mutex<Vec<(String, TaskEnd, String)>>>,
    /// Hands out the call ids of the pushed intents.
    call_counter: Arc<AtomicUsize>,
    /// The audio feed of the most recent microphone.
    mic_sender: Mutex<Option<mpsc::Sender<Vec<u8>>>>,
    stopped: Arc<AtomicBool>,
    /// Knobs for the slow paths: a connect that hangs or fails, and audio
    /// the session stops accepting.
    hold_connect: Arc<AtomicBool>,
    connect_gate: Arc<Notify>,
    connect_fails: Arc<AtomicBool>,
    /// How often the service asked for a voice session, and how many of
    /// the first connects fail before one answers: the live server closes
    /// a session started too soon after the last one ended.
    connect_attempts: Arc<AtomicUsize>,
    fail_first_connects: Arc<AtomicUsize>,
    hold_audio: Arc<AtomicBool>,
    audio_gate: Arc<Notify>,
    /// Set once a send has begun, held or not.
    audio_started: Arc<AtomicBool>,
}

impl FakeVoice {
    fn new() -> Self {
        Self {
            intents: Mutex::new(Some(broadcast::channel(8).0)),
            sent: Arc::new(Mutex::new(Vec::new())),
            reports: Arc::new(Mutex::new(Vec::new())),
            call_counter: Arc::new(AtomicUsize::new(0)),
            mic_sender: Mutex::new(None),
            stopped: Arc::new(AtomicBool::new(false)),
            hold_connect: Arc::new(AtomicBool::new(false)),
            connect_gate: Arc::new(Notify::new()),
            connect_fails: Arc::new(AtomicBool::new(false)),
            connect_attempts: Arc::new(AtomicUsize::new(0)),
            fail_first_connects: Arc::new(AtomicUsize::new(0)),
            hold_audio: Arc::new(AtomicBool::new(false)),
            audio_gate: Arc::new(Notify::new()),
            audio_started: Arc::new(AtomicBool::new(false)),
        }
    }

    fn open(&self) -> VoiceParts {
        let (sender, chunks) = mpsc::channel(8);
        *self.mic_sender.lock().unwrap() = Some(sender);
        let intents = self
            .intents
            .lock()
            .unwrap()
            .as_ref()
            .expect("the voice server is open")
            .subscribe();
        VoiceParts {
            session: Box::new(FakeVoiceSession {
                intents,
                sent: Arc::clone(&self.sent),
                reports: Arc::clone(&self.reports),
                hold_audio: Arc::clone(&self.hold_audio),
                audio_gate: Arc::clone(&self.audio_gate),
                audio_started: Arc::clone(&self.audio_started),
            }),
            mic: Box::new(FakeMic {
                chunks,
                stopped: Arc::clone(&self.stopped),
            }),
        }
    }

    /// Delivers one call; the service sees it with a fresh call id.
    fn push_intent(&self, intent: VoiceIntent) {
        let call_id = format!("call-{}", self.call_counter.fetch_add(1, Ordering::Relaxed));
        self.intents
            .lock()
            .unwrap()
            .as_ref()
            .expect("the voice server is open")
            .send((call_id, intent))
            .unwrap();
    }

    /// The receipts reported so far, in order.
    fn reports(&self) -> Vec<(String, TaskEnd, String)> {
        self.reports.lock().unwrap().clone()
    }

    /// How many times the service asked for a voice session.
    fn connect_attempts(&self) -> usize {
        self.connect_attempts.load(Ordering::Relaxed)
    }

    /// Drops the voice server: every open session sees the connection end.
    fn close_server(&self) {
        *self.intents.lock().unwrap() = None;
    }

    async fn push_audio(&self, bytes: Vec<u8>) {
        let sender = self
            .mic_sender
            .lock()
            .unwrap()
            .clone()
            .expect("the microphone is on");
        sender.send(bytes).await.unwrap();
    }
}

#[derive(Debug)]
struct FakeVoiceSession {
    intents: broadcast::Receiver<(String, VoiceIntent)>,
    sent: Arc<Mutex<Vec<usize>>>,
    reports: Arc<Mutex<Vec<(String, TaskEnd, String)>>>,
    hold_audio: Arc<AtomicBool>,
    audio_gate: Arc<Notify>,
    audio_started: Arc<AtomicBool>,
}

impl agent_types::VoiceSession for FakeVoiceSession {
    fn send_audio<'life0, 'life1, 'async_trait>(
        &'life0 mut self,
        samples: &'life1 [i16],
    ) -> BoxFuture<'async_trait, Result<(), ModelError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait,
    {
        let count = samples.len();
        let sent = Arc::clone(&self.sent);
        let hold_audio = Arc::clone(&self.hold_audio);
        let audio_gate = Arc::clone(&self.audio_gate);
        let audio_started = Arc::clone(&self.audio_started);
        Box::pin(async move {
            audio_started.store(true, Ordering::Relaxed);
            if hold_audio.load(Ordering::Relaxed) {
                // A stalled voice server: the send never finishes until the
                // gate opens, which this test never does.
                audio_gate.notified().await;
            }
            sent.lock().unwrap().push(count);
            Ok(())
        })
    }

    fn next_intent<'life0, 'async_trait>(
        &'life0 mut self,
    ) -> BoxFuture<'async_trait, Result<Option<VoiceIntent>, ModelError>>
    where
        'life0: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async move {
            loop {
                match self.intents.recv().await {
                    Ok((_call_id, intent)) => return Ok(Some(intent)),
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => return Ok(None),
                }
            }
        })
    }
}

impl cli::serve::VoiceTaskSession for FakeVoiceSession {
    fn next_call(&mut self) -> BoxFuture<'_, Result<Option<VoiceCall>, ModelError>> {
        Box::pin(async move {
            loop {
                match self.intents.recv().await {
                    Ok((call_id, intent)) => return Ok(Some(VoiceCall { call_id, intent })),
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => return Ok(None),
                }
            }
        })
    }

    fn report_task_end(
        &mut self,
        call_id: &str,
        end: TaskEnd,
        detail: &str,
    ) -> BoxFuture<'_, Result<(), ModelError>> {
        // The strings are owned, so the boxed future only borrows nothing
        // of the session and outlives this call.
        let reports = Arc::clone(&self.reports);
        let call_id = call_id.to_owned();
        let detail = detail.to_owned();
        Box::pin(async move {
            reports.lock().unwrap().push((call_id, end, detail));
            Ok(())
        })
    }
}

#[derive(Debug)]
struct FakeMic {
    chunks: mpsc::Receiver<Vec<u8>>,
    stopped: Arc<AtomicBool>,
}

impl MicSource for FakeMic {
    fn next_chunk(&mut self) -> BoxFuture<'_, Option<Vec<u8>>> {
        Box::pin(async move { self.chunks.recv().await })
    }

    fn stop(&mut self) {
        self.stopped
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

/// A clock the test moves by hand, so the late-correction window is
/// tested without real sleeps.
#[derive(Debug)]
struct FakeClock {
    base: std::time::Instant,
    offset_ms: AtomicU64,
}

impl FakeClock {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            base: std::time::Instant::now(),
            offset_ms: AtomicU64::new(0),
        })
    }

    fn now(&self) -> std::time::Instant {
        self.base + std::time::Duration::from_millis(self.offset_ms.load(Ordering::Relaxed))
    }

    /// Moves the clock forward.
    fn advance(&self, duration: std::time::Duration) {
        self.offset_ms
            .fetch_add(duration.as_millis() as u64, Ordering::Relaxed);
    }
}

/// Builds fakes the service can run on. The test keeps an `Arc` of it to
/// push steps and voice intents while runs are live.
struct FakeFactory {
    /// The desktop the runs act through, kept concrete so a test can look
    /// at the actions it recorded.
    backend_handle: Arc<FakeBackend>,
    /// The connect coordination the service sees: at most one connect in
    /// flight, joinable by a later run, and kept even when the run that
    /// started it was cancelled.
    connect: cli::serve::factory::BackendCache,
    steps: Arc<Mutex<VecDeque<Step>>>,
    extra: broadcast::Sender<Step>,
    recorder_events: Arc<Mutex<Vec<TraceEvent>>>,
    voice: FakeVoice,
    /// Knobs for the failure paths: a piece that refuses to be built, a
    /// desktop whose captures fail (the "session closed" case), and whether
    /// the recorder was reached at all.
    fail_backend: Arc<AtomicBool>,
    fail_policy: Arc<AtomicBool>,
    fail_recorder: Arc<AtomicBool>,
    fail_capture: Arc<AtomicBool>,
    recorder_calls: Arc<AtomicUsize>,
    panic_on_step: Arc<AtomicBool>,
    /// A click that never finishes, the way a hung desktop call would.
    hold_click: Arc<AtomicBool>,
    click_gate: Arc<Notify>,
    /// Knobs for the backend connect: `fail_backend` makes it fail; the two
    /// hold knobs make it hang the way the portal consent dialog does, once
    /// by blocking the worker thread (the old mistake) and once by awaiting
    /// a gate (the fix). `backend_release` carries the test's key for the
    /// blocking hold.
    hold_backend_await: Arc<AtomicBool>,
    backend_gate: Arc<Notify>,
    hold_backend_block: Arc<AtomicBool>,
    backend_release: Arc<Mutex<Option<std::sync::mpsc::Sender<()>>>>,
    /// How often the service asked for the backend, and how often a failed
    /// run told the factory to forget it.
    backend_calls: Arc<AtomicUsize>,
    forget_calls: Arc<AtomicUsize>,
    /// How long one microphone-on attempt reconnects: small, so the tests
    /// stay fast.
    retry: cli::serve::reconnect::VoiceRetry,
    /// The service clock, so a test can move the late-correction window
    /// without real sleeps.
    clock: Arc<FakeClock>,
}

impl std::fmt::Debug for FakeFactory {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The backend is a trait object; its internals stay private.
        formatter
            .debug_struct("FakeFactory")
            .finish_non_exhaustive()
    }
}

impl FakeFactory {
    fn new() -> Self {
        let hold_click = Arc::new(AtomicBool::new(false));
        let click_gate = Arc::new(Notify::new());
        let fail_capture = Arc::new(AtomicBool::new(false));
        let backend_handle = FakeBackend::make_tracked(
            Arc::clone(&hold_click),
            Arc::clone(&click_gate),
            Arc::clone(&fail_capture),
        );
        Self {
            backend_handle: Arc::clone(&backend_handle),
            connect: cli::serve::factory::BackendCache::new(),
            steps: Arc::new(Mutex::new(VecDeque::new())),
            extra: broadcast::channel(8).0,
            recorder_events: Arc::new(Mutex::new(Vec::new())),
            voice: FakeVoice::new(),
            fail_backend: Arc::new(AtomicBool::new(false)),
            fail_policy: Arc::new(AtomicBool::new(false)),
            fail_recorder: Arc::new(AtomicBool::new(false)),
            fail_capture,
            recorder_calls: Arc::new(AtomicUsize::new(0)),
            panic_on_step: Arc::new(AtomicBool::new(false)),
            hold_click,
            click_gate,
            hold_backend_await: Arc::new(AtomicBool::new(false)),
            backend_gate: Arc::new(Notify::new()),
            hold_backend_block: Arc::new(AtomicBool::new(false)),
            backend_release: Arc::new(Mutex::new(None)),
            backend_calls: Arc::new(AtomicUsize::new(0)),
            forget_calls: Arc::new(AtomicUsize::new(0)),
            retry: cli::serve::reconnect::VoiceRetry {
                budget: Duration::from_millis(300),
                backoff: Duration::from_millis(30),
            },
            clock: FakeClock::new(),
        }
    }

    /// Queues steps for the next run(s) to replay.
    fn script(&self, steps: Vec<Step>) {
        self.steps.lock().unwrap().extend(steps);
    }

    fn push_step(&self, step: Step) {
        self.extra.send(step).unwrap();
    }
}

impl ServiceFactory for FakeFactory {
    fn backend<'a>(
        &'a self,
        _display: Option<&str>,
    ) -> BoxFuture<'a, Result<Arc<dyn DesktopBackend>>> {
        let fail = Arc::clone(&self.fail_backend);
        let hold_await = Arc::clone(&self.hold_backend_await);
        let gate = Arc::clone(&self.backend_gate);
        let hold_block = Arc::clone(&self.hold_backend_block);
        let release = Arc::clone(&self.backend_release);
        let calls = Arc::clone(&self.backend_calls);
        let backend = self.backend_handle.clone();
        let connect = async move {
            calls.fetch_add(1, Ordering::Relaxed);
            if fail.load(Ordering::Relaxed) {
                return Err(anyhow!("the fake backend is down"));
            }
            if hold_block.load(Ordering::Relaxed) {
                // The old mistake, kept for one proof test: block the worker
                // thread the way `WaylandBackend::connect` blocks its caller
                // while the portal consent dialog is open. The test opens
                // the channel from its own thread of control.
                let (sender, receiver) = std::sync::mpsc::channel::<()>();
                *release.lock().unwrap() = Some(sender);
                let _ = receiver.recv();
            }
            if hold_await.load(Ordering::Relaxed) {
                // The consent dialog: held until the test opens the gate.
                gate.notified().await;
            }
            let settled: Arc<dyn DesktopBackend> = backend;
            Ok(settled)
        };
        Box::pin(async move { self.connect.acquire(connect).await })
    }

    fn forget_backend(&self) {
        self.forget_calls.fetch_add(1, Ordering::Relaxed);
        // A failed run drops the cached connection: the next run must ask
        // for the backend again, which is the reconnect.
        self.connect.clear();
    }

    fn policy(&self, _config: &Config) -> Result<Box<dyn Policy>> {
        if self.fail_policy.load(Ordering::Relaxed) {
            return Err(anyhow!("the fake policy is down"));
        }
        Ok(Box::new(FakePolicy {
            steps: Arc::clone(&self.steps),
            extra: self.extra.subscribe(),
            panic_on_step: Arc::clone(&self.panic_on_step),
        }))
    }

    fn recorder(&self, _goal: &str, _config: &Config) -> Result<Arc<dyn Recorder>> {
        self.recorder_calls.fetch_add(1, Ordering::Relaxed);
        if self.fail_recorder.load(Ordering::Relaxed) {
            return Err(anyhow!("the fake recorder is down"));
        }
        Ok(Arc::new(FakeRecorder {
            events: Arc::clone(&self.recorder_events),
        }))
    }

    fn voice<'a>(&'a self, _config: &'a VoiceConfig) -> BoxFuture<'a, Result<VoiceParts>> {
        let voice = &self.voice;
        Box::pin(async move {
            if voice.connect_fails.load(Ordering::Relaxed) {
                return Err(anyhow!("the fake voice server refused the connection"));
            }
            let attempt = voice.connect_attempts.fetch_add(1, Ordering::Relaxed);
            if attempt < voice.fail_first_connects.load(Ordering::Relaxed) {
                // The server closes a session started too soon after the
                // last one ended: the connect fails and the service tries
                // again.
                return Err(anyhow!("the fake voice server closed the connection early"));
            }
            if voice.hold_connect.load(Ordering::Relaxed) {
                // The connect hangs until the gate opens, which this test
                // never does.
                voice.connect_gate.notified().await;
            }
            Ok(voice.open())
        })
    }

    fn voice_retry(&self) -> cli::serve::reconnect::VoiceRetry {
        self.retry
    }

    fn now(&self) -> std::time::Instant {
        self.clock.now()
    }
}

fn click_step() -> Step {
    Step::Act {
        action: Action::Click {
            at: NormPoint { x: 0.5, y: 0.5 },
            button: MouseButton::Left,
            count: 1,
        },
        target: "the button".into(),
        note: None,
        risk: false,
        why_risky: String::new(),
    }
}

fn risky_click_step() -> Step {
    Step::Act {
        action: Action::Click {
            at: NormPoint { x: 0.5, y: 0.5 },
            button: MouseButton::Left,
            count: 1,
        },
        target: "the delete button".into(),
        note: None,
        risk: true,
        why_risky: String::new(),
    }
}

fn done_step(message: &str) -> Step {
    Step::Done {
        message: message.into(),
    }
}

fn test_config(voice_enabled: bool) -> Config {
    let mut config = Config::default();
    config.engine.settle_ms = 0;
    config.engine.max_ticks = 400;
    config.engine.max_run_secs = 120;
    config.voice.enabled = voice_enabled;
    config
}
// ---------------------------------------------------------------- harness

/// One connected test client. Unless it is silent, a task collects every
/// message in order.
struct TestClient {
    /// Kept only by a silent client, which reads it once to see the EOF.
    read: Option<OwnedReadHalf>,
    write: OwnedWriteHalf,
    received: Arc<Mutex<Vec<ServerMessage>>>,
    task: Option<JoinHandle<()>>,
}

impl Drop for TestClient {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

impl TestClient {
    async fn connect(path: &Path) -> Self {
        Self::connect_inner(path, true).await
    }

    /// A client that never reads: the hub fills its queue and drops it.
    async fn connect_silent(path: &Path) -> Self {
        Self::connect_inner(path, false).await
    }

    async fn connect_inner(path: &Path, reading: bool) -> Self {
        let stream = UnixStream::connect(path).await.unwrap();
        let (read, write) = stream.into_split();
        let received = Arc::new(Mutex::new(Vec::new()));
        let mut read = Some(read);
        let task = if reading {
            let received = Arc::clone(&received);
            let reader = read.take().unwrap();
            Some(tokio::spawn(async move {
                let mut reader = BufReader::new(reader);
                loop {
                    let mut line = String::new();
                    match reader.read_line(&mut line).await {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {
                            let message: ServerMessage = serde_json::from_str(line.trim()).unwrap();
                            received.lock().unwrap().push(message);
                        }
                    }
                }
            }))
        } else {
            None
        };
        Self {
            read,
            write,
            received,
            task,
        }
    }

    async fn send(&mut self, message: &ClientMessage) {
        let mut line = serde_json::to_string(message).unwrap();
        line.push('\n');
        self.write.write_all(line.as_bytes()).await.unwrap();
        self.write.flush().await.unwrap();
    }

    async fn send_raw(&mut self, line: &str) {
        self.write.write_all(line.as_bytes()).await.unwrap();
        self.write.flush().await.unwrap();
    }

    fn messages(&self) -> Vec<ServerMessage> {
        self.received.lock().unwrap().clone()
    }

    fn trace_events(&self) -> Vec<TraceEvent> {
        self.messages()
            .iter()
            .filter_map(|message| match message {
                ServerMessage::Event(SessionEvent::Trace { event }) => Some(event.clone()),
                _ => None,
            })
            .collect()
    }

    /// Waits until at least `count` microphone state messages arrived.
    async fn wait_for_states(&self, count: usize) {
        for _ in 0..1000 {
            let states = self
                .received
                .lock()
                .unwrap()
                .iter()
                .filter(|message| matches!(message, ServerMessage::State(_)))
                .count();
            if states >= count {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let got = self
            .received
            .lock()
            .unwrap()
            .iter()
            .filter(|message| matches!(message, ServerMessage::State(_)))
            .count();
        panic!("fewer than {count} state messages arrived (got {got})");
    }

    /// The microphone states so far, in order.
    fn microphone_states(&self) -> Vec<bool> {
        self.messages()
            .iter()
            .filter_map(|message| match message {
                ServerMessage::State(ServiceState::Microphone { on, .. }) => Some(*on),
                _ => None,
            })
            .collect()
    }

    /// Waits until at least `count` messages arrived.
    async fn wait_for(&self, count: usize) {
        for _ in 0..500 {
            if self.received.lock().unwrap().len() >= count {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!(
            "only {} of {count} messages arrived",
            self.received.lock().unwrap().len()
        );
    }

    /// Waits until a trace event matches.
    async fn wait_for_event(&self, matches: impl Fn(&TraceEvent) -> bool) {
        for _ in 0..500 {
            let found = self.messages().iter().any(|message| match message {
                ServerMessage::Event(SessionEvent::Trace { event }) => matches(event),
                _ => false,
            });
            if found {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("no matching event arrived");
    }

    /// Waits until a status matches.
    async fn wait_for_status(&self, matches: impl Fn(&SessionStatus) -> bool) {
        for _ in 0..500 {
            let found = self.messages().iter().any(|message| match message {
                ServerMessage::Event(SessionEvent::Status { status }) => matches(status),
                _ => false,
            });
            if found {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("no matching status arrived");
    }

    /// Waits until at least `count` messages match, counting in place so a
    /// long feed does not clone on every poll.
    async fn wait_for_count(&self, count: usize, matches: impl Fn(&ServerMessage) -> bool) {
        for _ in 0..5000 {
            let found = self
                .received
                .lock()
                .unwrap()
                .iter()
                .filter(|message| matches(message))
                .count();
            if found >= count {
                return;
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        let found = self
            .received
            .lock()
            .unwrap()
            .iter()
            .filter(|message| matches(message))
            .count();
        panic!("fewer than {count} matching messages arrived (got {found})");
    }

    /// True once the socket reports end of file: the hub disconnected it.
    /// Buffered messages come first, so read until EOF rather than once.
    async fn disconnected(&mut self) -> bool {
        let mut read = self
            .read
            .take()
            .expect("a reading client does not check EOF");
        let mut buffer = [0u8; 16];
        loop {
            match tokio::time::timeout(Duration::from_secs(2), read.read(&mut buffer)).await {
                Ok(Ok(0)) => return true,
                Ok(Ok(_)) => continue,
                _ => return false,
            }
        }
    }
}

/// The service under test, with its own temp socket.
struct Service {
    path: PathBuf,
    stop: mpsc::Sender<()>,
    task: Option<JoinHandle<Result<u8>>>,
    // Only its Drop matters: it removes the socket's directory at the end.
    #[expect(dead_code)]
    dir: TempDir,
}

impl Service {
    fn start<F: ServiceFactory>(config: &Config, factory: Arc<F>) -> Self {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("hello-computer.sock");
        let listener = bind_listener(&path).unwrap();
        let (stop, stop_rx) = mpsc::channel(1);
        let task = tokio::spawn(serve_inner(
            path.clone(),
            listener,
            config.clone(),
            None,
            factory,
            stop_rx,
        ));
        Self {
            path,
            stop,
            task: Some(task),
            dir,
        }
    }

    /// Stops the service and checks that it exited cleanly.
    async fn stop(mut self) {
        self.stop.send(()).await.unwrap();
        let task = self.task.take().unwrap();
        let result = tokio::time::timeout(Duration::from_secs(5), task).await;
        let code = result
            .ok()
            .and_then(|joined| joined.ok())
            .and_then(|outcome| outcome.ok());
        assert_eq!(code, Some(0), "the service should exit cleanly");
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

// ---------------------------------------------------------------- tests

#[tokio::test]
async fn a_new_client_gets_the_status_and_microphone_state() {
    let service = Service::start(&test_config(false), Arc::new(FakeFactory::new()));
    let client = TestClient::connect(&service.path).await;
    client.wait_for(2).await;
    let messages = client.messages();
    assert!(matches!(
        &messages[0],
        ServerMessage::Event(SessionEvent::Status {
            status: SessionStatus::Idle
        })
    ));
    assert_microphone_state(&messages[1], false, false, false);
    service.stop().await;
}

#[tokio::test]
async fn a_late_joiner_sees_the_runs_trace_once_and_in_order() {
    let factory = Arc::new(FakeFactory::new());
    factory.script(vec![click_step(), done_step("finished")]);
    let service = Service::start(&test_config(false), Arc::clone(&factory));
    let mut early = TestClient::connect(&service.path).await;
    early
        .send(&ClientMessage::Command(SessionCommand::Start {
            goal: "open the mail".into(),
        }))
        .await;
    early
        .wait_for_event(|event| matches!(event, TraceEvent::RunFinished { .. }))
        .await;

    let late = TestClient::connect(&service.path).await;
    late.wait_for(3).await;
    let messages = late.messages();
    assert!(matches!(
        &messages[0],
        ServerMessage::Event(SessionEvent::Status {
            status: SessionStatus::Done { .. }
        })
    ));
    assert_microphone_state(&messages[1], false, false, false);
    // The history matches, event for event, what the early client saw live.
    let late_trace: Vec<TraceEvent> = messages[2..]
        .iter()
        .filter_map(|message| match message {
            ServerMessage::Event(SessionEvent::Trace { event }) => Some(event.clone()),
            _ => None,
        })
        .collect();
    let early_trace = early.trace_events();
    let encode = |events: &[TraceEvent]| {
        events
            .iter()
            .map(|event| serde_json::to_string(event).unwrap())
            .collect::<Vec<_>>()
    };
    assert!(!early_trace.is_empty());
    // The history starts at the run's first event: the connecting note
    // belongs to the attempt that led up to the run, and the hub begins
    // the replay at RunStarted. Everything from there matches, event for
    // event, what the early client saw live.
    let start = early_trace
        .iter()
        .position(|event| matches!(event, TraceEvent::RunStarted { .. }))
        .expect("the run started");
    assert_eq!(encode(&early_trace[start..]), encode(&late_trace));
    assert!(matches!(
        early_trace.first(),
        Some(TraceEvent::Notice { text })
            if text == "connecting to the desktop; if the portal opens a permission dialog, approve it and the run continues"
    ));
    assert!(matches!(
        early_trace.get(1),
        Some(TraceEvent::RunStarted { goal, policy: _ }) if goal == "open the mail"
    ));
    assert!(matches!(
        early_trace.last(),
        Some(TraceEvent::RunFinished { outcome, .. }) if outcome == "done"
    ));
    service.stop().await;
}

#[tokio::test]
async fn start_correct_and_cancel_drive_one_run() {
    let service = Service::start(&test_config(false), Arc::new(FakeFactory::new()));
    let mut client = TestClient::connect(&service.path).await;
    client
        .send(&ClientMessage::Command(SessionCommand::Start {
            goal: "open the mail".into(),
        }))
        .await;
    client
        .wait_for_event(|event| {
            matches!(event, TraceEvent::RunStarted { goal, policy: _ } if goal == "open the mail")
        })
        .await;

    client
        .send(&ClientMessage::Command(SessionCommand::Correct {
            text: "actually the calendar".into(),
        }))
        .await;
    client
        .wait_for_event(|event| {
            matches!(event, TraceEvent::UserUpdate { text } if text == "actually the calendar")
        })
        .await;

    client
        .send(&ClientMessage::Command(SessionCommand::Cancel))
        .await;
    client
        .wait_for_event(|event| {
            matches!(event, TraceEvent::RunFinished { outcome, .. } if outcome == "cancelled")
        })
        .await;
    service.stop().await;
}

#[tokio::test]
async fn the_connecting_message_is_a_notice_and_a_correction_is_a_user_update() {
    let service = Service::start(&test_config(false), Arc::new(FakeFactory::new()));
    let mut client = TestClient::connect(&service.path).await;
    client
        .send(&ClientMessage::Command(SessionCommand::Start {
            goal: "open the mail".into(),
        }))
        .await;
    // The service's own words while it waits for the desktop must not look
    // like something the user said.
    client
        .wait_for_event(|event| {
            matches!(
                event,
                TraceEvent::Notice { text }
                    if text == "connecting to the desktop; if the portal opens a permission dialog, approve it and the run continues"
            )
        })
        .await;
    client
        .wait_for_event(|event| matches!(event, TraceEvent::RunStarted { .. }))
        .await;
    // A real correction still arrives as a user update.
    client
        .send(&ClientMessage::Command(SessionCommand::Correct {
            text: "actually the calendar".into(),
        }))
        .await;
    client
        .wait_for_event(|event| {
            matches!(event, TraceEvent::UserUpdate { text } if text == "actually the calendar")
        })
        .await;
    client
        .send(&ClientMessage::Command(SessionCommand::Cancel))
        .await;
    service.stop().await;
}

#[tokio::test]
async fn a_correct_while_idle_starts_a_run() {
    let service = Service::start(&test_config(false), Arc::new(FakeFactory::new()));
    let mut client = TestClient::connect(&service.path).await;
    client
        .send(&ClientMessage::Command(SessionCommand::Correct {
            text: "just do this".into(),
        }))
        .await;
    client
        .wait_for_event(|event| {
            matches!(event, TraceEvent::RunStarted { goal, policy: _ } if goal == "just do this")
        })
        .await;
    service.stop().await;
}

// ------------------------------------------------- late corrections

/// Waits for the supervisor to reap the run that just ended. The terminal
/// event reaches the clients through the event channel while the
/// supervisor reaps the run on its own; a correction sent in between
/// would go to the dying run instead of starting a follow-up.
async fn let_the_supervisor_reap() {
    tokio::time::sleep(Duration::from_millis(200)).await;
}

/// A correction that arrives by socket just after a run ended starts a
/// follow-up run whose goal carries the context in plain words, instead
/// of a bare text the agent cannot make sense of.
#[tokio::test]
async fn a_correction_just_after_a_run_carries_the_context() {
    let factory = Arc::new(FakeFactory::new());
    factory.script(vec![done_step("first"), done_step("second")]);
    let service = Service::start(&test_config(false), Arc::clone(&factory));
    let mut client = TestClient::connect(&service.path).await;

    client
        .send(&ClientMessage::Command(SessionCommand::Start {
            goal: "open the mail and reply".into(),
        }))
        .await;
    client
        .wait_for_event(
            |event| matches!(event, TraceEvent::RunFinished { outcome, .. } if outcome == "done"),
        )
        .await;
    let_the_supervisor_reap().await;

    client
        .send(&ClientMessage::Command(SessionCommand::Correct {
            text: "make it Alex Moreno instead".into(),
        }))
        .await;
    client
        .wait_for_event(|event| {
            matches!(
                event,
                TraceEvent::RunStarted { goal, .. }
                    if goal == "The last task was: \"open the mail and reply\". It ended as done. The user now says: \"make it Alex Moreno instead\" Carry out the corrected task completely, to its end."
            )
        })
        .await;
    service.stop().await;
}

/// A correction after a run that failed says so in the follow-up goal.
#[tokio::test]
async fn a_correction_after_a_failed_run_says_failed() {
    let factory = Arc::new(FakeFactory::new());
    factory.script(vec![done_step("second")]);
    factory.fail_backend.store(true, Ordering::Relaxed);
    let service = Service::start(&test_config(false), Arc::clone(&factory));
    let mut client = TestClient::connect(&service.path).await;

    client
        .send(&ClientMessage::Command(SessionCommand::Start {
            goal: "open the mail".into(),
        }))
        .await;
    client
        .wait_for_status(|status| matches!(status, SessionStatus::Failed { .. }))
        .await;
    let_the_supervisor_reap().await;
    factory.fail_backend.store(false, Ordering::Relaxed);

    client
        .send(&ClientMessage::Command(SessionCommand::Correct {
            text: "try again".into(),
        }))
        .await;
    client
        .wait_for_event(|event| {
            matches!(
                event,
                TraceEvent::RunStarted { goal, .. }
                    if goal == "The last task was: \"open the mail\". It ended as failed. The user now says: \"try again\" Carry out the corrected task completely, to its end."
            )
        })
        .await;
    service.stop().await;
}

/// A correction after a cancelled run still carries the context, saying
/// the last task ended as cancelled.
#[tokio::test]
async fn a_correction_after_a_cancelled_run_says_cancelled() {
    let factory = Arc::new(FakeFactory::new());
    factory.hold_click.store(true, Ordering::Relaxed);
    factory.script(vec![click_step(), done_step("second")]);
    let service = Service::start(&test_config(false), Arc::clone(&factory));
    let mut client = TestClient::connect(&service.path).await;

    client
        .send(&ClientMessage::Command(SessionCommand::Start {
            goal: "open the mail".into(),
        }))
        .await;
    client
        .wait_for_event(|event| matches!(event, TraceEvent::RunStarted { .. }))
        .await;

    client
        .send(&ClientMessage::Command(SessionCommand::Cancel))
        .await;
    // The held click finishes only when the test opens the gate.
    factory.click_gate.notify_one();
    client
        .wait_for_event(|event| {
            matches!(event, TraceEvent::RunFinished { outcome, .. } if outcome == "cancelled")
        })
        .await;
    let_the_supervisor_reap().await;

    client
        .send(&ClientMessage::Command(SessionCommand::Correct {
            text: "make it Alex Moreno instead".into(),
        }))
        .await;
    client
        .wait_for_event(|event| {
            matches!(
                event,
                TraceEvent::RunStarted { goal, .. }
                    if goal == "The last task was: \"open the mail\". It ended as cancelled. The user now says: \"make it Alex Moreno instead\" Carry out the corrected task completely, to its end."
            )
        })
        .await;
    service.stop().await;
}

/// A correction after a run that ended waiting for the user says so in
/// plain words.
#[tokio::test]
async fn a_correction_after_a_needs_user_run_says_waiting_for_the_user() {
    let factory = Arc::new(FakeFactory::new());
    factory.script(vec![
        risky_click_step(),
        risky_click_step(),
        done_step("second"),
    ]);
    let service = Service::start(&test_config(false), Arc::clone(&factory));
    let mut client = TestClient::connect(&service.path).await;

    client
        .send(&ClientMessage::Command(SessionCommand::Start {
            goal: "open the mail".into(),
        }))
        .await;
    // The first refusal goes on; the same action and target refused again
    // ends the run with NeedsUser.
    client
        .wait_for_status(|status| matches!(status, SessionStatus::AwaitingConfirmation { .. }))
        .await;
    client
        .send(&ClientMessage::Command(SessionCommand::Confirm {
            approved: false,
        }))
        .await;
    // The second refusal needs the second question: a Confirm outside a
    // confirmation is dropped, and the first question already matched a
    // plain status wait.
    client
        .wait_for_count(2, |message| {
            matches!(
                message,
                ServerMessage::Event(SessionEvent::Status {
                    status: SessionStatus::AwaitingConfirmation { .. }
                })
            )
        })
        .await;
    client
        .send(&ClientMessage::Command(SessionCommand::Confirm {
            approved: false,
        }))
        .await;
    client
        .wait_for_status(|status| matches!(status, SessionStatus::NeedsUser { .. }))
        .await;
    let_the_supervisor_reap().await;

    client
        .send(&ClientMessage::Command(SessionCommand::Correct {
            text: "now what should I do".into(),
        }))
        .await;
    client
        .wait_for_event(|event| {
            matches!(
                event,
                TraceEvent::RunStarted { goal, .. }
                    if goal == "The last task was: \"open the mail\". It ended as waiting for the user. The user now says: \"now what should I do\" Carry out the corrected task completely, to its end."
            )
        })
        .await;
    service.stop().await;
}

/// The window is exact: a correction 60 s after the end still carries the
/// context, one 61 s after starts a bare run. The test clock moves, so no
/// real sleep waits for the window.
#[tokio::test]
async fn the_late_correction_window_is_sixty_seconds() {
    let factory = Arc::new(FakeFactory::new());
    factory.script(vec![
        done_step("first"),
        done_step("second"),
        done_step("third"),
    ]);
    let service = Service::start(&test_config(false), Arc::clone(&factory));
    let mut client = TestClient::connect(&service.path).await;

    client
        .send(&ClientMessage::Command(SessionCommand::Start {
            goal: "open the mail".into(),
        }))
        .await;
    client
        .wait_for_event(
            |event| matches!(event, TraceEvent::RunFinished { outcome, .. } if outcome == "done"),
        )
        .await;
    let_the_supervisor_reap().await;

    // Exactly at the window edge the correction still belongs to the run.
    factory.clock.advance(Duration::from_secs(60));
    client
        .send(&ClientMessage::Command(SessionCommand::Correct {
            text: "first correction".into(),
        }))
        .await;
    client
        .wait_for_event(|event| {
            matches!(
                event,
                TraceEvent::RunStarted { goal, .. }
                    if goal == "The last task was: \"open the mail\". It ended as done. The user now says: \"first correction\" Carry out the corrected task completely, to its end."
            )
        })
        .await;
    // Two done runs by now: the follow-up run has ended too.
    client
        .wait_for_count(
            2,
            |message| {
                matches!(
                    message,
                    ServerMessage::Event(SessionEvent::Trace { event: TraceEvent::RunFinished { outcome, .. } })
                        if outcome == "done"
                )
            },
        )
        .await;
    let_the_supervisor_reap().await;

    // One second past the window the correction stands alone.
    factory.clock.advance(Duration::from_secs(61));
    client
        .send(&ClientMessage::Command(SessionCommand::Correct {
            text: "second correction".into(),
        }))
        .await;
    client
        .wait_for_event(|event| {
            matches!(event, TraceEvent::RunStarted { goal, .. } if goal == "second correction")
        })
        .await;
    service.stop().await;
}

/// A correction after a follow-up run keeps the original goal and the
/// corrections in order, instead of nesting a goal in a goal.
#[tokio::test]
async fn a_second_late_correction_flattens_the_history() {
    let factory = Arc::new(FakeFactory::new());
    factory.script(vec![
        done_step("first"),
        done_step("second"),
        done_step("third"),
    ]);
    let service = Service::start(&test_config(false), Arc::clone(&factory));
    let mut client = TestClient::connect(&service.path).await;

    client
        .send(&ClientMessage::Command(SessionCommand::Start {
            goal: "open the mail".into(),
        }))
        .await;
    client
        .wait_for_event(
            |event| matches!(event, TraceEvent::RunFinished { outcome, .. } if outcome == "done"),
        )
        .await;
    let_the_supervisor_reap().await;

    client
        .send(&ClientMessage::Command(SessionCommand::Correct {
            text: "make it Alex Moreno".into(),
        }))
        .await;
    client
        .wait_for_event(|event| {
            matches!(
                event,
                TraceEvent::RunStarted { goal, .. }
                    if goal == "The last task was: \"open the mail\". It ended as done. The user now says: \"make it Alex Moreno\" Carry out the corrected task completely, to its end."
            )
        })
        .await;
    client
        .wait_for_count(
            2,
            |message| {
                matches!(
                    message,
                    ServerMessage::Event(SessionEvent::Trace { event: TraceEvent::RunFinished { outcome, .. } })
                        if outcome == "done"
                )
            },
        )
        .await;
    let_the_supervisor_reap().await;

    client
        .send(&ClientMessage::Command(SessionCommand::Correct {
            text: "and send it now".into(),
        }))
        .await;
    client
        .wait_for_event(|event| {
            matches!(
                event,
                TraceEvent::RunStarted { goal, .. }
                    if goal == "The last task was: \"open the mail\". It ended as done after the user said: \"make it Alex Moreno\". The user now says: \"and send it now\" Carry out the corrected task completely, to its end."
            )
        })
        .await;
    service.stop().await;
}

/// A correction given during the run is remembered too: the follow-up
/// goal lists the first goal and every correction, in order, once each.
#[tokio::test]
async fn a_mid_run_correction_appears_in_a_follow_up_goal() {
    let factory = Arc::new(FakeFactory::new());
    factory.hold_click.store(true, Ordering::Relaxed);
    factory.script(vec![click_step(), done_step("after"), done_step("follow")]);
    let service = Service::start(&test_config(false), Arc::clone(&factory));
    let mut client = TestClient::connect(&service.path).await;

    client
        .send(&ClientMessage::Command(SessionCommand::Start {
            goal: "reply to Alex".into(),
        }))
        .await;
    client
        .wait_for_event(|event| matches!(event, TraceEvent::RunStarted { .. }))
        .await;

    // The correction lands while the run is live, on a held click: it
    // reaches the engine when the click finishes and is remembered for
    // the follow-up.
    client
        .send(&ClientMessage::Command(SessionCommand::Correct {
            text: "make it Alex Moreno".into(),
        }))
        .await;
    factory.click_gate.notify_one();
    client
        .wait_for_event(|event| {
            matches!(event, TraceEvent::UserUpdate { text, .. } if text == "make it Alex Moreno")
        })
        .await;
    client
        .wait_for_event(
            |event| matches!(event, TraceEvent::RunFinished { outcome, .. } if outcome == "done"),
        )
        .await;
    let_the_supervisor_reap().await;

    client
        .send(&ClientMessage::Command(SessionCommand::Correct {
            text: "and say one o'clock instead of noon".into(),
        }))
        .await;
    client
        .wait_for_event(|event| {
            matches!(
                event,
                TraceEvent::RunStarted { goal, .. }
                    if goal == "The last task was: \"reply to Alex\". It ended as done after the user said: \"make it Alex Moreno\". The user now says: \"and say one o'clock instead of noon\" Carry out the corrected task completely, to its end."
            )
        })
        .await;
    service.stop().await;
}

/// Two follow-ups in a row, with a correction during the second run:
/// the third goal keeps the original goal and all three corrections in
/// order.
#[tokio::test]
async fn two_follow_ups_in_a_row_keep_the_whole_history() {
    let factory = Arc::new(FakeFactory::new());
    factory.hold_click.store(true, Ordering::Relaxed);
    factory.script(vec![
        done_step("run1"),
        click_step(),
        done_step("run2"),
        done_step("run3"),
    ]);
    let service = Service::start(&test_config(false), Arc::clone(&factory));
    let mut client = TestClient::connect(&service.path).await;

    client
        .send(&ClientMessage::Command(SessionCommand::Start {
            goal: "open the mail".into(),
        }))
        .await;
    client
        .wait_for_event(
            |event| matches!(event, TraceEvent::RunFinished { outcome, .. } if outcome == "done"),
        )
        .await;
    let_the_supervisor_reap().await;

    // The first follow-up: its goal carries the plain first goal.
    client
        .send(&ClientMessage::Command(SessionCommand::Correct {
            text: "first follow-up".into(),
        }))
        .await;
    client
        .wait_for_event(|event| {
            matches!(
                event,
                TraceEvent::RunStarted { goal, .. }
                    if goal == "The last task was: \"open the mail\". It ended as done. The user now says: \"first follow-up\" Carry out the corrected task completely, to its end."
            )
        })
        .await;

    // A correction during the second run, on its held click.
    client
        .send(&ClientMessage::Command(SessionCommand::Correct {
            text: "mid-run correction".into(),
        }))
        .await;
    factory.click_gate.notify_one();
    client
        .wait_for_event(|event| {
            matches!(event, TraceEvent::UserUpdate { text, .. } if text == "mid-run correction")
        })
        .await;
    client
        .wait_for_count(
            2,
            |message| {
                matches!(
                    message,
                    ServerMessage::Event(SessionEvent::Trace { event: TraceEvent::RunFinished { outcome, .. } })
                        if outcome == "done"
                )
            },
        )
        .await;
    let_the_supervisor_reap().await;

    // The second follow-up: the original goal, then all the corrections
    // in order, once each.
    client
        .send(&ClientMessage::Command(SessionCommand::Correct {
            text: "third".into(),
        }))
        .await;
    client
        .wait_for_event(|event| {
            matches!(
                event,
                TraceEvent::RunStarted { goal, .. }
                    if goal == "The last task was: \"open the mail\". It ended as done after the user said: \"first follow-up\", \"mid-run correction\". The user now says: \"third\" Carry out the corrected task completely, to its end."
            )
        })
        .await;
    service.stop().await;
}

/// The same fix on the voice path: an interrupt spoken just after the run
/// ended starts a follow-up run whose goal carries the context.
#[tokio::test]
async fn a_spoken_correction_just_after_the_run_carries_the_context() {
    let factory = Arc::new(FakeFactory::new());
    factory.script(vec![done_step("first"), done_step("second")]);
    let service = Service::start(&test_config(true), Arc::clone(&factory));
    let mut client = TestClient::connect(&service.path).await;
    mic_on(&mut client, &factory).await;

    factory.voice.push_intent(VoiceIntent::Delegate {
        instruction: "open the mail".into(),
    });
    client
        .wait_for_event(
            |event| matches!(event, TraceEvent::RunFinished { outcome, .. } if outcome == "done"),
        )
        .await;
    let_the_supervisor_reap().await;

    factory.voice.push_intent(VoiceIntent::Interrupt {
        correction: "make it Alex Moreno instead".into(),
    });
    client
        .wait_for_event(|event| {
            matches!(
                event,
                TraceEvent::RunStarted { goal, .. }
                    if goal == "The last task was: \"open the mail\". It ended as done. The user now says: \"make it Alex Moreno instead\" Carry out the corrected task completely, to its end."
            )
        })
        .await;
    service.stop().await;
}

/// The voice model calls the correction a new task (`delegate`, kind task):
/// a delegate worded like a correction that arrives after a run still gets
/// the follow-up goal, because the wording rule recognises it.
#[tokio::test]
async fn a_spoken_correction_worded_as_a_task_after_a_run_carries_the_context() {
    let factory = Arc::new(FakeFactory::new());
    factory.script(vec![done_step("first"), done_step("second")]);
    let service = Service::start(&test_config(true), Arc::clone(&factory));
    let mut client = TestClient::connect(&service.path).await;
    mic_on(&mut client, &factory).await;

    factory.voice.push_intent(VoiceIntent::Delegate {
        instruction: "open the mail".into(),
    });
    client
        .wait_for_event(
            |event| matches!(event, TraceEvent::RunFinished { outcome, .. } if outcome == "done"),
        )
        .await;
    let_the_supervisor_reap().await;

    factory.voice.push_intent(VoiceIntent::Delegate {
        instruction: "Actually, make it Alex Moreno instead.".into(),
    });
    client
        .wait_for_event(|event| {
            matches!(
                event,
                TraceEvent::RunStarted { goal, .. }
                    if goal == "The last task was: \"open the mail\". It ended as done. The user now says: \"Actually, make it Alex Moreno instead.\" Carry out the corrected task completely, to its end."
            )
        })
        .await;
    service.stop().await;
}

/// A normal new task is never changed: after a run ended, a Start still
/// starts the bare goal, with no follow-up context.
#[tokio::test]
async fn a_new_task_after_a_run_is_never_changed() {
    let factory = Arc::new(FakeFactory::new());
    factory.script(vec![done_step("first"), done_step("second")]);
    let service = Service::start(&test_config(false), Arc::clone(&factory));
    let mut client = TestClient::connect(&service.path).await;

    client
        .send(&ClientMessage::Command(SessionCommand::Start {
            goal: "open the mail".into(),
        }))
        .await;
    client
        .wait_for_event(
            |event| matches!(event, TraceEvent::RunFinished { outcome, .. } if outcome == "done"),
        )
        .await;
    let_the_supervisor_reap().await;

    client
        .send(&ClientMessage::Command(SessionCommand::Start {
            goal: "a new task".into(),
        }))
        .await;
    client
        .wait_for_event(
            |event| matches!(event, TraceEvent::RunStarted { goal, .. } if goal == "a new task"),
        )
        .await;
    service.stop().await;
}

#[tokio::test]
async fn a_second_start_replaces_the_first_run() {
    let service = Service::start(&test_config(false), Arc::new(FakeFactory::new()));
    let mut client = TestClient::connect(&service.path).await;
    client
        .send(&ClientMessage::Command(SessionCommand::Start {
            goal: "first".into(),
        }))
        .await;
    client
        .wait_for_event(
            |event| matches!(event, TraceEvent::RunStarted { goal, policy: _ } if goal == "first"),
        )
        .await;
    client
        .send(&ClientMessage::Command(SessionCommand::Start {
            goal: "second".into(),
        }))
        .await;

    client
        .wait_for_event(|event| {
            matches!(event, TraceEvent::RunFinished { outcome, .. } if outcome == "cancelled")
        })
        .await;
    client
        .wait_for_event(
            |event| matches!(event, TraceEvent::RunStarted { goal, policy: _ } if goal == "second"),
        )
        .await;

    let trace = client.trace_events();
    let first = trace
        .iter()
        .position(
            |event| matches!(event, TraceEvent::RunStarted { goal, policy: _ } if goal == "first"),
        )
        .unwrap();
    let cancelled = trace
        .iter()
        .position(|event| {
            matches!(event, TraceEvent::RunFinished { outcome, .. } if outcome == "cancelled")
        })
        .unwrap();
    let second = trace
        .iter()
        .position(
            |event| matches!(event, TraceEvent::RunStarted { goal, policy: _ } if goal == "second"),
        )
        .unwrap();
    assert!(first < cancelled && cancelled < second);
    service.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_client_that_never_reads_does_not_block_the_others() {
    let factory = Arc::new(FakeFactory::new());
    factory.script(vec![click_step(), done_step("done")]);
    let service = Service::start(&test_config(true), Arc::clone(&factory));
    let mut silent = TestClient::connect_silent(&service.path).await;
    let mut reader = TestClient::connect(&service.path).await;

    // A short run finishes while the silent client never reads.
    reader
        .send(&ClientMessage::Command(SessionCommand::Start {
            goal: "busy work".into(),
        }))
        .await;
    reader
        .wait_for_event(|event| matches!(event, TraceEvent::RunFinished { .. }))
        .await;

    // Toggle the microphone in batches, letting the reader drain between
    // them. The silent client never reads: once its socket buffer (about
    // 208 KiB, roughly 4400 lines) fills, its writer stops, its queue
    // overflows, and the hub drops it. The reader drains between batches,
    // so its queue never overflows and it sees every state.
    //
    // Each on/off pair now sends three microphone states: on while the voice
    // session opens (connecting), on once it is open, and off. A batch of 500
    // commands is 250 pairs, so 750 states. The wait must target the state
    // count, not the command count: waiting for `sent` returns while half a
    // batch's states are still unread, and the unread remainder piles up in
    // the reader's queue until the hub disconnects it.
    const TOTAL: usize = 12_000;
    const STATES_PER_BATCH: usize = 750; // 250 pairs x 3 states.
    let mut sent = 0;
    let mut expected_states = 1; // the snapshot microphone state
    while sent < TOTAL {
        for _ in 0..250 {
            reader
                .send(&ClientMessage::Control(ControlMessage::Microphone {
                    on: true,
                }))
                .await;
            reader
                .send(&ClientMessage::Control(ControlMessage::Microphone {
                    on: false,
                }))
                .await;
        }
        sent += 500;
        expected_states += STATES_PER_BATCH;
        reader.wait_for_states(expected_states).await;
    }

    assert!(silent.disconnected().await, "the silent client was dropped");
    // One state comes from the snapshot, the rest from the toggles; an exact
    // count rules out both gaps and duplicates.
    let states = reader
        .messages()
        .iter()
        .filter(|message| matches!(message, ServerMessage::State(_)))
        .count();
    assert_eq!(states, expected_states, "the reader saw every state");
    service.stop().await;
}

#[tokio::test]
async fn bad_and_huge_lines_are_dropped_and_the_client_stays() {
    let service = Service::start(&test_config(false), Arc::new(FakeFactory::new()));
    let mut client = TestClient::connect(&service.path).await;
    client.wait_for(2).await;

    client.send_raw("this is not json\n").await;
    client.send_raw("\n\n\n").await;
    // A valid message over the line limit is dropped whole.
    let huge = serde_json::to_string(&ClientMessage::Command(SessionCommand::Start {
        goal: "x".repeat(70 * 1024),
    }))
    .unwrap();
    client.send_raw(&format!("{huge}\n")).await;
    // A small valid message still works.
    client
        .send(&ClientMessage::Command(SessionCommand::Start {
            goal: "works".into(),
        }))
        .await;

    client
        .wait_for_event(
            |event| matches!(event, TraceEvent::RunStarted { goal, policy: _ } if goal == "works"),
        )
        .await;
    let starts = client
        .trace_events()
        .iter()
        .filter(|event| matches!(event, TraceEvent::RunStarted { .. }))
        .count();
    assert_eq!(starts, 1, "the huge line must not have started a run");
    service.stop().await;
}

#[tokio::test]
async fn a_stale_socket_is_replaced() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("hello-computer.sock");
    {
        // A listener that goes away leaves its socket file behind.
        let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        drop(listener);
    }
    assert!(path.exists());
    let listener = bind_listener(&path).unwrap();
    assert!(std::os::unix::net::UnixStream::connect(&path).is_ok());
    drop(listener);
}

#[test]
fn a_live_service_is_refused_and_the_socket_is_left_alone() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("hello-computer.sock");
    let live = std::os::unix::net::UnixListener::bind(&path).unwrap();
    let error = bind_listener(&path).unwrap_err();
    assert!(format!("{error:#}").contains("already running"));
    assert!(path.exists());
    drop(live);
}

#[test]
fn a_regular_file_at_the_path_is_left_alone() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("hello-computer.sock");
    fs::write(&path, b"not a socket").unwrap();
    let error = bind_listener(&path).unwrap_err();
    assert!(format!("{error:#}").contains("not a socket"));
    assert!(path.is_file());
    assert_eq!(fs::read(&path).unwrap(), b"not a socket");
}

#[tokio::test]
async fn the_socket_is_private_to_the_owner() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("hello-computer.sock");
    let listener = bind_listener(&path).unwrap();
    let meta = fs::symlink_metadata(&path).unwrap();
    assert_eq!(meta.permissions().mode() & 0o777, 0o600);
    drop(listener);
}

#[test]
fn the_socket_path_comes_from_the_environment() {
    // Setting variables is unsafe in edition 2024; this test owns these two
    // variables for its duration and no other test reads them.
    #[allow(unsafe_code)]
    unsafe {
        std::env::set_var("HELLO_COMPUTER_SOCKET", "/tmp/hello-check.sock");
        assert_eq!(
            socket_path().unwrap(),
            PathBuf::from("/tmp/hello-check.sock")
        );
        std::env::remove_var("HELLO_COMPUTER_SOCKET");
        std::env::set_var("XDG_RUNTIME_DIR", "/run/user/42");
        assert_eq!(
            socket_path().unwrap(),
            PathBuf::from("/run/user/42/hello-computer.sock")
        );
        std::env::remove_var("XDG_RUNTIME_DIR");
        let error = socket_path().unwrap_err();
        assert!(format!("{error:#}").contains("XDG_RUNTIME_DIR"));
    }
}

#[tokio::test]
async fn a_clean_exit_removes_the_socket() {
    let service = Service::start(&test_config(false), Arc::new(FakeFactory::new()));
    let path = service.path.clone();
    let client = TestClient::connect(&path).await;
    client.wait_for(2).await;
    service.stop().await;
    assert!(!path.exists());
}

#[test]
fn voice_intents_map_onto_commands() {
    let delegate = VoiceIntent::Delegate {
        instruction: "open the music app".into(),
    };
    assert_eq!(
        map_intent(&delegate, false),
        SessionCommand::Start {
            goal: "open the music app".into()
        }
    );
    // A delegate while a run is live corrects it instead of replacing it.
    assert_eq!(
        map_intent(&delegate, true),
        SessionCommand::Correct {
            text: "open the music app".into()
        }
    );
    // A delegate worded like a correction is a correction even with no run
    // live: the supervisor gives it the last task's context.
    let correction = VoiceIntent::Delegate {
        instruction: "Actually, make it Alex Moreno instead.".into(),
    };
    assert_eq!(
        map_intent(&correction, false),
        SessionCommand::Correct {
            text: "Actually, make it Alex Moreno instead.".into()
        }
    );
    // A full new task stays a new task.
    let new_task = VoiceIntent::Delegate {
        instruction: "Play Velvet Static".into(),
    };
    assert_eq!(
        map_intent(&new_task, false),
        SessionCommand::Start {
            goal: "Play Velvet Static".into()
        }
    );
    let interrupt = VoiceIntent::Interrupt {
        correction: "louder".into(),
    };
    assert_eq!(
        map_intent(&interrupt, true),
        SessionCommand::Correct {
            text: "louder".into()
        }
    );
    assert_eq!(
        map_intent(&interrupt, false),
        SessionCommand::Correct {
            text: "louder".into()
        }
    );
    assert_eq!(
        map_intent(&VoiceIntent::Cancel, true),
        SessionCommand::Cancel
    );
    assert_eq!(
        map_intent(&VoiceIntent::Cancel, false),
        SessionCommand::Cancel
    );
}

#[tokio::test]
async fn the_microphone_starts_off_and_only_a_client_turns_it_on() {
    let factory = Arc::new(FakeFactory::new());
    let service = Service::start(&test_config(true), Arc::clone(&factory));
    let mut client = TestClient::connect(&service.path).await;
    client.wait_for(2).await;
    assert_microphone_state(&client.messages()[1], false, false, true);

    client
        .send(&ClientMessage::Control(ControlMessage::Microphone {
            on: true,
        }))
        .await;
    // The state goes to on and connecting while the session opens.
    client.wait_for(3).await;
    assert_microphone_state(&client.messages()[2], true, true, true);
    assert!(!factory.voice.stopped.load(Ordering::Relaxed));

    // The session opens: on, and no longer connecting.
    client.wait_for(4).await;
    assert_microphone_state(&client.messages()[3], true, false, true);

    // Wait for the session before feeding it audio.
    for _ in 0..200 {
        if factory.voice.mic_sender.lock().unwrap().is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    // Captured audio streams through to the session as PCM16 samples.
    factory.voice.push_audio(vec![1, 0, 2, 0, 3, 0]).await;
    for _ in 0..200 {
        if !factory.voice.sent.lock().unwrap().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(*factory.voice.sent.lock().unwrap(), vec![3]);

    client
        .send(&ClientMessage::Control(ControlMessage::Microphone {
            on: false,
        }))
        .await;
    client.wait_for(5).await;
    assert_microphone_state(&client.messages()[4], false, false, true);
    // The recorder was killed and the connection closed at once.
    assert!(factory.voice.stopped.load(Ordering::Relaxed));
    service.stop().await;
}

#[tokio::test]
async fn voice_intents_drive_the_run() {
    let factory = Arc::new(FakeFactory::new());
    let service = Service::start(&test_config(true), Arc::clone(&factory));
    let mut client = TestClient::connect(&service.path).await;
    client
        .send(&ClientMessage::Control(ControlMessage::Microphone {
            on: true,
        }))
        .await;
    client.wait_for(3).await;

    // A delegate starts a run, and the intent shows up in the trace.
    factory.voice.push_intent(VoiceIntent::Delegate {
        instruction: "open the mail".into(),
    });
    client
        .wait_for_event(|event| {
            matches!(event, TraceEvent::RunStarted { goal, policy: _ } if goal == "open the mail")
        })
        .await;
    client
        .wait_for_event(|event| matches!(event, TraceEvent::VoiceEvent { .. }))
        .await;

    // An interrupt while the run is live corrects it.
    factory.voice.push_intent(VoiceIntent::Interrupt {
        correction: "the calendar instead".into(),
    });
    client
        .wait_for_event(|event| {
            matches!(event, TraceEvent::UserUpdate { text } if text == "the calendar instead")
        })
        .await;

    // A cancel stops it.
    factory.voice.push_intent(VoiceIntent::Cancel);
    client
        .wait_for_event(|event| {
            matches!(event, TraceEvent::RunFinished { outcome, .. } if outcome == "cancelled")
        })
        .await;
    service.stop().await;
}

#[tokio::test]
async fn a_dropped_voice_server_turns_the_microphone_off() {
    let factory = Arc::new(FakeFactory::new());
    let service = Service::start(&test_config(true), Arc::clone(&factory));
    let mut client = TestClient::connect(&service.path).await;
    client
        .send(&ClientMessage::Control(ControlMessage::Microphone {
            on: true,
        }))
        .await;
    client.wait_for(3).await;

    // The session sees the connection end, so the microphone turns off and
    // clients are told.
    factory.voice.close_server();
    client.wait_for(5).await;
    assert_microphone_state(&client.messages()[4], false, false, true);
    assert!(factory.voice.stopped.load(Ordering::Relaxed));
    service.stop().await;
}

// ------------------------------------------------- voice task receipts

/// Turns the microphone on and waits until the session is really open.
async fn mic_on(client: &mut TestClient, factory: &FakeFactory) {
    client
        .send(&ClientMessage::Control(ControlMessage::Microphone {
            on: true,
        }))
        .await;
    client.wait_for_states(2).await;
    for _ in 0..200 {
        if factory.voice.mic_sender.lock().unwrap().is_some() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the voice session never opened");
}

/// Waits until `count` receipts were reported, then returns all of them.
async fn wait_for_reports(factory: &FakeFactory, count: usize) -> Vec<(String, TaskEnd, String)> {
    for _ in 0..500 {
        let reports = factory.voice.reports();
        if reports.len() >= count {
            return reports;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let reports = factory.voice.reports();
    panic!(
        "only {} of {count} receipts were reported: {reports:?}",
        reports.len()
    );
}

/// A spoken task keeps its call id; the run ending reports it.
#[tokio::test]
async fn a_spoken_task_reports_done_when_the_run_finishes() {
    let factory = Arc::new(FakeFactory::new());
    factory.script(vec![done_step("done")]);
    let service = Service::start(&test_config(true), Arc::clone(&factory));
    let mut client = TestClient::connect(&service.path).await;
    mic_on(&mut client, &factory).await;

    factory.voice.push_intent(VoiceIntent::Delegate {
        instruction: "open the mail".into(),
    });
    client
        .wait_for_event(
            |event| matches!(event, TraceEvent::RunFinished { outcome, .. } if outcome == "done"),
        )
        .await;

    let reports = wait_for_reports(&factory, 1).await;
    assert_eq!(
        reports,
        vec![(
            "call-0".to_string(),
            TaskEnd::Done,
            "the task finished".to_string()
        )]
    );
    service.stop().await;
}

/// A run that could not start reports the spoken task as failed.
#[tokio::test]
async fn a_spoken_task_whose_run_fails_reports_failed() {
    let factory = Arc::new(FakeFactory::new());
    factory.fail_backend.store(true, Ordering::Relaxed);
    let service = Service::start(&test_config(true), Arc::clone(&factory));
    let mut client = TestClient::connect(&service.path).await;
    mic_on(&mut client, &factory).await;

    factory.voice.push_intent(VoiceIntent::Delegate {
        instruction: "open the mail".into(),
    });
    client
        .wait_for_status(|status| matches!(status, SessionStatus::Failed { .. }))
        .await;

    let reports = wait_for_reports(&factory, 1).await;
    assert_eq!(
        reports,
        vec![(
            "call-0".to_string(),
            TaskEnd::Failed,
            "the task failed".to_string()
        )]
    );
    service.stop().await;
}

/// A spoken stop is finished at once; the stopped task reports stopped
/// when the run ends.
#[tokio::test]
async fn a_spoken_stop_reports_done_then_the_run_reports_stopped() {
    let factory = Arc::new(FakeFactory::new());
    factory.hold_click.store(true, Ordering::Relaxed);
    factory.script(vec![click_step(), done_step("done")]);
    let service = Service::start(&test_config(true), Arc::clone(&factory));
    let mut client = TestClient::connect(&service.path).await;
    mic_on(&mut client, &factory).await;

    factory.voice.push_intent(VoiceIntent::Delegate {
        instruction: "open the mail".into(),
    });
    client
        .wait_for_event(
            |event| matches!(event, TraceEvent::RunStarted { goal, .. } if goal == "open the mail"),
        )
        .await;

    factory.voice.push_intent(VoiceIntent::Cancel);
    let reports = wait_for_reports(&factory, 1).await;
    assert_eq!(
        reports,
        vec![(
            "call-1".to_string(),
            TaskEnd::Done,
            "the stop reached the running task".to_string()
        )]
    );

    factory.click_gate.notify_one();
    client
        .wait_for_event(|event| {
            matches!(event, TraceEvent::RunFinished { outcome, .. } if outcome == "cancelled")
        })
        .await;
    let reports = wait_for_reports(&factory, 2).await;
    assert_eq!(
        reports[1],
        (
            "call-0".to_string(),
            TaskEnd::Stopped,
            "the task was stopped".to_string()
        )
    );
    service.stop().await;
}

/// A run waiting for a confirmation is still running: no receipt goes out
/// until it ends.
#[tokio::test]
async fn a_run_waiting_for_confirmation_is_still_running() {
    let factory = Arc::new(FakeFactory::new());
    factory.script(vec![risky_click_step(), done_step("done")]);
    let service = Service::start(&test_config(true), Arc::clone(&factory));
    let mut client = TestClient::connect(&service.path).await;
    mic_on(&mut client, &factory).await;

    factory.voice.push_intent(VoiceIntent::Delegate {
        instruction: "delete the draft".into(),
    });
    client
        .wait_for_status(|status| matches!(status, SessionStatus::AwaitingConfirmation { .. }))
        .await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(
        factory.voice.reports().is_empty(),
        "a run waiting for a confirmation is still running"
    );

    client
        .send(&ClientMessage::Command(SessionCommand::Confirm {
            approved: true,
        }))
        .await;
    client
        .wait_for_event(
            |event| matches!(event, TraceEvent::RunFinished { outcome, .. } if outcome == "done"),
        )
        .await;
    let reports = wait_for_reports(&factory, 1).await;
    assert_eq!(reports[0].1, TaskEnd::Done);
    service.stop().await;
}

/// A correction while the run is live is finished at once and never
/// reported twice; with no task running, a cancel has nothing to stop.
#[tokio::test]
async fn a_correction_is_receipted_and_an_idle_cancel_reports_no_task_running() {
    let factory = Arc::new(FakeFactory::new());
    factory.hold_click.store(true, Ordering::Relaxed);
    factory.script(vec![click_step(), done_step("done")]);
    let service = Service::start(&test_config(true), Arc::clone(&factory));
    let mut client = TestClient::connect(&service.path).await;
    mic_on(&mut client, &factory).await;

    factory.voice.push_intent(VoiceIntent::Delegate {
        instruction: "open the mail".into(),
    });
    client
        .wait_for_event(|event| matches!(event, TraceEvent::RunStarted { .. }))
        .await;

    // A correction while the run is live is finished at once.
    factory.voice.push_intent(VoiceIntent::Interrupt {
        correction: "louder".into(),
    });
    let reports = wait_for_reports(&factory, 1).await;
    assert_eq!(
        reports[0],
        (
            "call-1".to_string(),
            TaskEnd::Done,
            "the correction reached the running task".to_string()
        )
    );

    factory.click_gate.notify_one();
    client
        .wait_for_event(
            |event| matches!(event, TraceEvent::RunFinished { outcome, .. } if outcome == "done"),
        )
        .await;
    // The task call ends with the run; the correction is not reported twice.
    let reports = wait_for_reports(&factory, 2).await;
    assert_eq!(
        reports[1],
        (
            "call-0".to_string(),
            TaskEnd::Done,
            "the task finished".to_string()
        )
    );

    // Now idle: a cancel has nothing to stop.
    factory.voice.push_intent(VoiceIntent::Cancel);
    let reports = wait_for_reports(&factory, 3).await;
    assert_eq!(
        reports[2],
        (
            "call-2".to_string(),
            TaskEnd::Failed,
            "no task is running".to_string()
        )
    );
    service.stop().await;
}

/// An interrupt with no task running reports no task is running; the run
/// it starts anyway has no call, so its ending reports nothing.
#[tokio::test]
async fn an_interrupt_with_no_task_running_reports_no_task_running() {
    let factory = Arc::new(FakeFactory::new());
    factory.script(vec![done_step("done")]);
    let service = Service::start(&test_config(true), Arc::clone(&factory));
    let mut client = TestClient::connect(&service.path).await;
    mic_on(&mut client, &factory).await;

    factory.voice.push_intent(VoiceIntent::Interrupt {
        correction: "louder".into(),
    });
    let reports = wait_for_reports(&factory, 1).await;
    assert_eq!(
        reports[0],
        (
            "call-0".to_string(),
            TaskEnd::Failed,
            "no task is running".to_string()
        )
    );

    // The correction started a run anyway; that run has no call to report.
    client
        .wait_for_event(
            |event| matches!(event, TraceEvent::RunFinished { outcome, .. } if outcome == "done"),
        )
        .await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(factory.voice.reports().len(), 1);
    service.stop().await;
}

/// A run started by a client has no call to report; a spoken correction
/// or stop for it still works.
#[tokio::test]
async fn a_spoken_stop_and_correction_work_on_a_client_run() {
    let factory = Arc::new(FakeFactory::new());
    factory.hold_click.store(true, Ordering::Relaxed);
    factory.script(vec![click_step(), done_step("done")]);
    let service = Service::start(&test_config(true), Arc::clone(&factory));
    let mut client = TestClient::connect(&service.path).await;
    mic_on(&mut client, &factory).await;

    // The run starts from the client, not from voice.
    client
        .send(&ClientMessage::Command(SessionCommand::Start {
            goal: "ui task".into(),
        }))
        .await;
    client
        .wait_for_event(
            |event| matches!(event, TraceEvent::RunStarted { goal, .. } if goal == "ui task"),
        )
        .await;

    factory.voice.push_intent(VoiceIntent::Interrupt {
        correction: "louder".into(),
    });
    let reports = wait_for_reports(&factory, 1).await;
    assert_eq!(
        reports[0],
        (
            "call-0".to_string(),
            TaskEnd::Done,
            "the correction reached the running task".to_string()
        )
    );

    factory.voice.push_intent(VoiceIntent::Cancel);
    let reports = wait_for_reports(&factory, 2).await;
    assert_eq!(
        reports[1],
        (
            "call-1".to_string(),
            TaskEnd::Done,
            "the stop reached the running task".to_string()
        )
    );

    factory.click_gate.notify_one();
    client
        .wait_for_event(|event| {
            matches!(event, TraceEvent::RunFinished { outcome, .. } if outcome == "cancelled")
        })
        .await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(
        factory.voice.reports().len(),
        2,
        "the client run itself has no call to report"
    );
    service.stop().await;
}

/// A second spoken task while one runs corrects it; both calls get
/// exactly one report.
#[tokio::test]
async fn two_spoken_tasks_get_exactly_one_report_each() {
    let factory = Arc::new(FakeFactory::new());
    factory.hold_click.store(true, Ordering::Relaxed);
    factory.script(vec![click_step(), done_step("done")]);
    let service = Service::start(&test_config(true), Arc::clone(&factory));
    let mut client = TestClient::connect(&service.path).await;
    mic_on(&mut client, &factory).await;

    factory.voice.push_intent(VoiceIntent::Delegate {
        instruction: "first".into(),
    });
    client
        .wait_for_event(
            |event| matches!(event, TraceEvent::RunStarted { goal, .. } if goal == "first"),
        )
        .await;

    // A second spoken task while the first runs corrects it.
    factory.voice.push_intent(VoiceIntent::Delegate {
        instruction: "second".into(),
    });
    let reports = wait_for_reports(&factory, 1).await;
    assert_eq!(
        reports[0],
        (
            "call-1".to_string(),
            TaskEnd::Done,
            "the correction reached the running task".to_string()
        )
    );

    factory.click_gate.notify_one();
    client
        .wait_for_event(
            |event| matches!(event, TraceEvent::RunFinished { outcome, .. } if outcome == "done"),
        )
        .await;
    let reports = wait_for_reports(&factory, 2).await;
    assert_eq!(
        reports[1],
        (
            "call-0".to_string(),
            TaskEnd::Done,
            "the task finished".to_string()
        )
    );
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(
        factory.voice.reports().len(),
        2,
        "exactly one report per call"
    );
    service.stop().await;
}

/// Blocks the microphone task on the voice session's audio send, so it
/// stops reading the event feed while the test works behind its back.
async fn stall_mic_on_audio(factory: &FakeFactory) {
    factory.voice.hold_audio.store(true, Ordering::Relaxed);
    factory.voice.push_audio(vec![1, 0]).await;
    for _ in 0..200 {
        if factory.voice.audio_started.load(Ordering::Relaxed) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the microphone task never reached the stalled audio send");
}

/// A run's terminal status can be lost behind a flood of events. When the
/// microphone task wakes up lagging, with no run active and the spoken
/// task's call still open, it reports that call done.
#[tokio::test]
async fn a_lagged_feed_reports_the_open_task_done() {
    let factory = Arc::new(FakeFactory::new());
    factory.hold_click.store(true, Ordering::Relaxed);
    factory.script(vec![click_step(), done_step("done")]);
    let service = Service::start(&test_config(true), Arc::clone(&factory));
    let mut client = TestClient::connect(&service.path).await;
    mic_on(&mut client, &factory).await;

    // A spoken task starts a run that holds on a click, so its call is open.
    factory.voice.push_intent(VoiceIntent::Delegate {
        instruction: "open the mail".into(),
    });
    client
        .wait_for_event(|event| matches!(event, TraceEvent::RunStarted { .. }))
        .await;

    // Freeze the microphone task on the audio send; it stops reading events.
    stall_mic_on_audio(&factory).await;

    // The run ends behind the frozen task, so its terminal status is queued
    // but never read.
    factory.click_gate.notify_one();
    client
        .wait_for_event(
            |event| matches!(event, TraceEvent::RunFinished { outcome, .. } if outcome == "done"),
        )
        .await;

    // Flood the feed: every failed start adds two events. The backend is
    // already cached from the first run, so the starts are made to fail at
    // the policy, the next step of a start. One run is ended before the next
    // starts, so none is queued as a pending goal; the backlog past the
    // frozen task's buffer loses the run's status.
    factory.fail_policy.store(true, Ordering::Relaxed);
    let failed = |message: &ServerMessage| {
        matches!(
            message,
            ServerMessage::Event(SessionEvent::Status {
                status: SessionStatus::Failed { .. }
            })
        )
    };
    for seen in 1..=600 {
        client
            .send(&ClientMessage::Command(SessionCommand::Start {
                goal: "flood".into(),
            }))
            .await;
        client.wait_for_count(seen, failed).await;
    }

    // The task wakes lagging: no run is active and the call is still open,
    // so it is reported done.
    factory.voice.audio_gate.notify_one();
    let reports = wait_for_reports(&factory, 1).await;
    assert_eq!(
        reports,
        vec![(
            "call-0".to_string(),
            TaskEnd::Done,
            "the task ended".to_string()
        )]
    );
    service.stop().await;
}

/// The end of an earlier run must not close the call of a run voice has
/// just started: each open call is closed once, oldest first.
#[tokio::test]
async fn an_earlier_run_end_does_not_close_a_new_spoken_task() {
    let factory = Arc::new(FakeFactory::new());
    factory.hold_click.store(true, Ordering::Relaxed);
    // The first spoken task clicks and finishes; the second only finishes.
    factory.script(vec![click_step(), done_step("done"), done_step("done")]);
    let service = Service::start(&test_config(true), Arc::clone(&factory));
    let mut client = TestClient::connect(&service.path).await;
    mic_on(&mut client, &factory).await;

    // The first spoken task starts a run that holds on a click.
    factory.voice.push_intent(VoiceIntent::Delegate {
        instruction: "first".into(),
    });
    client
        .wait_for_event(
            |event| matches!(event, TraceEvent::RunStarted { goal, .. } if goal == "first"),
        )
        .await;

    // Freeze the microphone task on the audio send.
    stall_mic_on_audio(&factory).await;

    // Behind the frozen task the first run ends, and a second spoken task
    // arrives. Neither is read yet.
    factory.click_gate.notify_one();
    client
        .wait_for_event(
            |event| matches!(event, TraceEvent::RunFinished { outcome, .. } if outcome == "done"),
        )
        .await;
    factory.voice.push_intent(VoiceIntent::Delegate {
        instruction: "second".into(),
    });

    // The task wakes with the first run's end and the second task waiting.
    // Whichever it reads first, the first run's end must close the first
    // call, not the second.
    factory.voice.audio_gate.notify_one();
    let reports = wait_for_reports(&factory, 2).await;
    assert_eq!(
        reports,
        vec![
            (
                "call-0".to_string(),
                TaskEnd::Done,
                "the task finished".to_string()
            ),
            (
                "call-1".to_string(),
                TaskEnd::Done,
                "the task finished".to_string()
            ),
        ]
    );
    service.stop().await;
}

/// The microphone off while a run goes on: the run continues, the open
/// calls are closed by the client, and nothing panics when the run ends
/// later.
#[tokio::test]
async fn the_run_goes_on_when_the_microphone_turns_off() {
    let factory = Arc::new(FakeFactory::new());
    factory.hold_click.store(true, Ordering::Relaxed);
    factory.script(vec![click_step(), done_step("done")]);
    let service = Service::start(&test_config(true), Arc::clone(&factory));
    let mut client = TestClient::connect(&service.path).await;
    mic_on(&mut client, &factory).await;

    factory.voice.push_intent(VoiceIntent::Delegate {
        instruction: "open the mail".into(),
    });
    client
        .wait_for_event(|event| matches!(event, TraceEvent::RunStarted { .. }))
        .await;

    client
        .send(&ClientMessage::Control(ControlMessage::Microphone {
            on: false,
        }))
        .await;
    // States: off, on-connecting, on-open, off.
    client.wait_for_states(4).await;
    assert!(factory.voice.stopped.load(Ordering::Relaxed));

    // The run finishes later; the session is gone, so nothing is reported
    // and nothing panics.
    factory.click_gate.notify_one();
    client
        .wait_for_event(
            |event| matches!(event, TraceEvent::RunFinished { outcome, .. } if outcome == "done"),
        )
        .await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(factory.voice.reports().is_empty());
    service.stop().await;
}

/// The voice server drops while a run goes on: the run continues and
/// nothing panics when it ends later.
#[tokio::test]
async fn the_run_goes_on_when_the_voice_server_drops() {
    let factory = Arc::new(FakeFactory::new());
    factory.hold_click.store(true, Ordering::Relaxed);
    factory.script(vec![click_step(), done_step("done")]);
    let service = Service::start(&test_config(true), Arc::clone(&factory));
    let mut client = TestClient::connect(&service.path).await;
    mic_on(&mut client, &factory).await;

    factory.voice.push_intent(VoiceIntent::Delegate {
        instruction: "open the mail".into(),
    });
    client
        .wait_for_event(|event| matches!(event, TraceEvent::RunStarted { .. }))
        .await;

    factory.voice.close_server();
    // States: off, on-connecting, on-open, off.
    client.wait_for_states(4).await;

    factory.click_gate.notify_one();
    client
        .wait_for_event(
            |event| matches!(event, TraceEvent::RunFinished { outcome, .. } if outcome == "done"),
        )
        .await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(factory.voice.reports().is_empty());
    service.stop().await;
}

/// The server closes a session started too soon after the last one ended;
/// the attempt keeps trying until one answers.
#[tokio::test]
async fn the_microphone_keeps_reconnecting_until_the_server_answers() {
    let factory = Arc::new(FakeFactory::new());
    factory
        .voice
        .fail_first_connects
        .store(2, Ordering::Relaxed);
    let service = Service::start(&test_config(true), Arc::clone(&factory));
    let mut client = TestClient::connect(&service.path).await;
    client
        .send(&ClientMessage::Control(ControlMessage::Microphone {
            on: true,
        }))
        .await;
    client.wait_for_states(3).await;
    for _ in 0..500 {
        if factory.voice.connect_attempts() >= 3 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        factory.voice.connect_attempts() >= 3,
        "the attempt must keep reconnecting after a refused connect"
    );
    assert_eq!(
        client.microphone_states(),
        vec![false, true, true],
        "the state must stay on while the attempt reconnects, then stay on once open"
    );
    service.stop().await;
}

#[tokio::test]
async fn without_voice_configuration_the_microphone_is_refused() {
    let service = Service::start(&test_config(false), Arc::new(FakeFactory::new()));
    let mut client = TestClient::connect(&service.path).await;
    client.wait_for(2).await;
    assert_microphone_state(&client.messages()[1], false, false, false);

    client
        .send(&ClientMessage::Control(ControlMessage::Microphone {
            on: true,
        }))
        .await;
    // The request is refused: no state change arrives.
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(client.messages().len(), 2);
    service.stop().await;
}

#[tokio::test]
async fn run_commands_while_idle_do_nothing() {
    let service = Service::start(&test_config(false), Arc::new(FakeFactory::new()));
    let mut client = TestClient::connect(&service.path).await;
    client.wait_for(2).await;
    client
        .send(&ClientMessage::Command(SessionCommand::Confirm {
            approved: true,
        }))
        .await;
    client
        .send(&ClientMessage::Command(SessionCommand::Pause))
        .await;
    client
        .send(&ClientMessage::Command(SessionCommand::Resume))
        .await;
    client
        .send(&ClientMessage::Command(SessionCommand::Cancel))
        .await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(
        client.messages().len(),
        2,
        "idle commands must not start or change anything"
    );
    service.stop().await;
}

#[tokio::test]
async fn a_risky_step_waits_for_confirmation() {
    let factory = Arc::new(FakeFactory::new());
    factory.script(vec![risky_click_step(), done_step("done")]);
    let service = Service::start(&test_config(false), Arc::clone(&factory));
    let mut client = TestClient::connect(&service.path).await;
    client
        .send(&ClientMessage::Command(SessionCommand::Start {
            goal: "delete the draft".into(),
        }))
        .await;

    // The service never answers a confirmation on its own: the run waits.
    client
        .wait_for_status(|status| matches!(status, SessionStatus::AwaitingConfirmation { .. }))
        .await;
    assert!(
        !client.messages().iter().any(|message| matches!(
            message,
            ServerMessage::Event(SessionEvent::Trace {
                event: TraceEvent::ActionExec { .. }
            })
        )),
        "the risky step must not happen before a confirmation"
    );

    client
        .send(&ClientMessage::Command(SessionCommand::Confirm {
            approved: true,
        }))
        .await;
    client
        .wait_for_event(|event| matches!(event, TraceEvent::ActionExec { .. }))
        .await;
    factory.push_step(done_step("done"));
    client
        .wait_for_event(
            |event| matches!(event, TraceEvent::RunFinished { outcome, .. } if outcome == "done"),
        )
        .await;
    service.stop().await;
}

#[tokio::test]
async fn a_run_keeps_going_when_every_client_disconnects() {
    let factory = Arc::new(FakeFactory::new());
    factory.script(vec![risky_click_step()]);
    let service = Service::start(&test_config(false), Arc::clone(&factory));
    let mut first = TestClient::connect(&service.path).await;
    first
        .send(&ClientMessage::Command(SessionCommand::Start {
            goal: "delete the draft".into(),
        }))
        .await;
    first
        .wait_for_status(|status| matches!(status, SessionStatus::AwaitingConfirmation { .. }))
        .await;
    drop(first); // The only client is gone.
    tokio::time::sleep(Duration::from_millis(300)).await;

    // The open confirmation waits; the run did not fail.
    let mut second = TestClient::connect(&service.path).await;
    second.wait_for(2).await;
    assert!(matches!(
        &second.messages()[0],
        ServerMessage::Event(SessionEvent::Status {
            status: SessionStatus::AwaitingConfirmation { .. }
        })
    ));

    second
        .send(&ClientMessage::Command(SessionCommand::Confirm {
            approved: true,
        }))
        .await;
    second
        .wait_for_event(|event| matches!(event, TraceEvent::ActionExec { .. }))
        .await;
    factory.push_step(done_step("done"));
    second
        .wait_for_event(
            |event| matches!(event, TraceEvent::RunFinished { outcome, .. } if outcome == "done"),
        )
        .await;
    service.stop().await;
}

// ------------------------------------------------- review round 1 fixes

/// A run stuck in a click the test never releases, so the supervisor's wait
/// paths can be observed.
async fn start_a_stuck_run(client: &mut TestClient, goal: &str) {
    client
        .send(&ClientMessage::Command(SessionCommand::Start {
            goal: goal.into(),
        }))
        .await;
    client
        .wait_for_event(|event| {
            matches!(event, TraceEvent::RunStarted { goal: started, .. } if started == goal)
        })
        .await;
    // Let the run reach the click that never finishes.
    tokio::time::sleep(Duration::from_millis(300)).await;
}

#[tokio::test]
async fn cancel_clears_a_pending_goal() {
    let factory = Arc::new(FakeFactory::new());
    factory.hold_click.store(true, Ordering::Relaxed);
    factory.script(vec![click_step()]);
    let service = Service::start(&test_config(false), Arc::clone(&factory));
    let mut client = TestClient::connect(&service.path).await;
    start_a_stuck_run(&mut client, "first").await;

    // The second Start queues behind the first run; the Cancel must clear
    // it too, so after the Cancel nothing starts.
    client
        .send(&ClientMessage::Command(SessionCommand::Start {
            goal: "second".into(),
        }))
        .await;
    client
        .send(&ClientMessage::Command(SessionCommand::Cancel))
        .await;
    // The stuck click is the only thing holding the first run; once it
    // finishes, the cancelled run must not start its replacement.
    factory.click_gate.notify_one();
    client
        .wait_for_event(|event| {
            matches!(event, TraceEvent::RunFinished { outcome, .. } if outcome == "cancelled")
        })
        .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        !client.messages().iter().any(|message| matches!(
            message,
            ServerMessage::Event(SessionEvent::Trace {
                event: TraceEvent::RunStarted { goal, .. }
            }) if goal == "second"
        )),
        "a Cancel must also cancel the pending replacement goal"
    );
    // The service still takes new goals.
    client
        .send(&ClientMessage::Command(SessionCommand::Start {
            goal: "third".into(),
        }))
        .await;
    client
        .wait_for_event(
            |event| matches!(event, TraceEvent::RunStarted { goal, .. } if goal == "third"),
        )
        .await;
    service.stop().await;
}

#[tokio::test]
async fn a_correction_changes_the_pending_goal() {
    let factory = Arc::new(FakeFactory::new());
    factory.hold_click.store(true, Ordering::Relaxed);
    factory.script(vec![click_step()]);
    let service = Service::start(&test_config(false), Arc::clone(&factory));
    let mut client = TestClient::connect(&service.path).await;
    start_a_stuck_run(&mut client, "first").await;
    client
        .send(&ClientMessage::Command(SessionCommand::Start {
            goal: "second".into(),
        }))
        .await;
    // The correction belongs to the pending goal, not to the dying run.
    client
        .send(&ClientMessage::Command(SessionCommand::Correct {
            text: "louder".into(),
        }))
        .await;
    factory.click_gate.notify_one();
    client
        .wait_for_event(|event| {
            matches!(
                event,
                TraceEvent::RunStarted { goal, .. } if goal == "second\nlouder"
            )
        })
        .await;
    service.stop().await;
}

#[tokio::test]
async fn a_second_start_replaces_the_pending_goal() {
    let factory = Arc::new(FakeFactory::new());
    factory.hold_click.store(true, Ordering::Relaxed);
    factory.script(vec![click_step()]);
    let service = Service::start(&test_config(false), Arc::clone(&factory));
    let mut client = TestClient::connect(&service.path).await;
    start_a_stuck_run(&mut client, "first").await;
    client
        .send(&ClientMessage::Command(SessionCommand::Start {
            goal: "second".into(),
        }))
        .await;
    client
        .send(&ClientMessage::Command(SessionCommand::Start {
            goal: "third".into(),
        }))
        .await;
    factory.click_gate.notify_one();
    client
        .wait_for_event(
            |event| matches!(event, TraceEvent::RunStarted { goal, .. } if goal == "third"),
        )
        .await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(
        !client.messages().iter().any(|message| matches!(
            message,
            ServerMessage::Event(SessionEvent::Trace {
                event: TraceEvent::RunStarted { goal, .. }
            }) if goal == "second"
        )),
        "a replaced pending goal must never start"
    );
    service.stop().await;
}

#[tokio::test]
async fn a_failed_start_reaches_the_clients() {
    let factory = Arc::new(FakeFactory::new());
    factory.fail_recorder.store(true, Ordering::Relaxed);
    let service = Service::start(&test_config(false), Arc::clone(&factory));
    let mut client = TestClient::connect(&service.path).await;
    client
        .send(&ClientMessage::Command(SessionCommand::Start {
            goal: "doomed".into(),
        }))
        .await;
    client
        .wait_for_status(|status| {
            matches!(status, SessionStatus::Failed { reason } if reason.contains("fake recorder"))
        })
        .await;
    service.stop().await;
}

#[tokio::test]
async fn a_failed_start_leaves_no_recorder_behind() {
    let factory = Arc::new(FakeFactory::new());
    factory.fail_backend.store(true, Ordering::Relaxed);
    let service = Service::start(&test_config(false), Arc::clone(&factory));
    let mut client = TestClient::connect(&service.path).await;
    client
        .send(&ClientMessage::Command(SessionCommand::Start {
            goal: "doomed".into(),
        }))
        .await;
    client
        .wait_for_status(|status| matches!(status, SessionStatus::Failed { .. }))
        .await;
    assert_eq!(
        factory.recorder_calls.load(Ordering::Relaxed),
        0,
        "a failed start must not create a run directory"
    );
    service.stop().await;
}

#[tokio::test]
async fn a_panicking_run_reports_failure() {
    let factory = Arc::new(FakeFactory::new());
    factory.panic_on_step.store(true, Ordering::Relaxed);
    let service = Service::start(&test_config(false), Arc::clone(&factory));
    let mut client = TestClient::connect(&service.path).await;
    client
        .send(&ClientMessage::Command(SessionCommand::Start {
            goal: "boom".into(),
        }))
        .await;
    // Clients must not sit on Running for ever when the run task dies.
    client
        .wait_for_status(|status| matches!(status, SessionStatus::Failed { .. }))
        .await;
    service.stop().await;
}

#[tokio::test]
async fn stopping_cancels_the_live_run() {
    let factory = Arc::new(FakeFactory::new());
    factory.script(vec![risky_click_step()]);
    let service = Service::start(&test_config(false), Arc::clone(&factory));
    let mut client = TestClient::connect(&service.path).await;
    client
        .send(&ClientMessage::Command(SessionCommand::Start {
            goal: "dangerous".into(),
        }))
        .await;
    client
        .wait_for_status(|status| matches!(status, SessionStatus::AwaitingConfirmation { .. }))
        .await;
    service.stop().await;
    // The run was cancelled on the way out, and the recorder saw it; a plain
    // drop would leave the run open and the input possibly held.
    let events = factory.recorder_events.lock().unwrap();
    assert!(
        events.iter().any(|event| matches!(
            event,
            TraceEvent::RunFinished { outcome, .. } if outcome == "cancelled"
        )),
        "stopping the service must cancel the live run"
    );
}

#[tokio::test]
async fn a_second_stop_signal_exits_at_once() {
    let factory = Arc::new(FakeFactory::new());
    factory.hold_click.store(true, Ordering::Relaxed);
    factory.script(vec![click_step()]);
    let mut service = Service::start(&test_config(false), Arc::clone(&factory));
    let mut client = TestClient::connect(&service.path).await;
    start_a_stuck_run(&mut client, "stuck").await;

    let sender = service.stop.clone();
    sender.send(()).await.unwrap(); // The first signal: an orderly end.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        !service.task.as_ref().unwrap().is_finished(),
        "the first signal must start an orderly end, not end the service at once"
    );
    assert!(service.path.exists(), "the socket stays until the run ends");

    sender.send(()).await.unwrap(); // The second signal: at once.
    let result = tokio::time::timeout(Duration::from_secs(2), service.task.take().unwrap()).await;
    let joined =
        result.unwrap_or_else(|error| panic!("the service outlived the second signal: {error}"));
    // First unwrap: the task did not panic. Second: serve_inner succeeded.
    let exit = joined.unwrap().unwrap();
    assert_eq!(exit, 0);
    assert!(!service.path.exists());
}

#[tokio::test]
async fn stopping_stops_the_microphone() {
    let factory = Arc::new(FakeFactory::new());
    let service = Service::start(&test_config(true), Arc::clone(&factory));
    let mut client = TestClient::connect(&service.path).await;
    client
        .send(&ClientMessage::Control(ControlMessage::Microphone {
            on: true,
        }))
        .await;
    client.wait_for(3).await; // The snapshot plus on: true.
    service.stop().await;
    for _ in 0..100 {
        if factory.voice.stopped.load(Ordering::Relaxed) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        factory.voice.stopped.load(Ordering::Relaxed),
        "stopping the service must stop the microphone"
    );
}

#[tokio::test]
async fn off_wins_over_a_slow_connect() {
    let factory = Arc::new(FakeFactory::new());
    factory.voice.hold_connect.store(true, Ordering::Relaxed);
    let service = Service::start(&test_config(true), Arc::clone(&factory));
    let mut client = TestClient::connect(&service.path).await;
    client.wait_for(2).await; // The snapshot.
    // The connect starts and hangs; the Off must win over it.
    client
        .send(&ClientMessage::Control(ControlMessage::Microphone {
            on: true,
        }))
        .await;
    client
        .send(&ClientMessage::Control(ControlMessage::Microphone {
            on: false,
        }))
        .await;
    // States: off, on-connecting, off again; the connect never opened.
    client.wait_for_states(3).await;
    assert_eq!(
        client.microphone_states(),
        vec![false, true, false],
        "an Off during the connect must be seen at once"
    );
    service.stop().await;
}

#[tokio::test]
async fn off_wins_over_a_stalled_send() {
    let factory = Arc::new(FakeFactory::new());
    factory.voice.hold_audio.store(true, Ordering::Relaxed);
    let service = Service::start(&test_config(true), Arc::clone(&factory));
    let mut client = TestClient::connect(&service.path).await;
    client
        .send(&ClientMessage::Control(ControlMessage::Microphone {
            on: true,
        }))
        .await;
    client.wait_for_states(3).await; // Off, on-connecting, on-open.
    // The audio reaches the session, which never takes it.
    factory.voice.push_audio(vec![1, 0, 2, 0]).await;
    for _ in 0..100 {
        if factory.voice.audio_started.load(Ordering::Relaxed) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        factory.voice.audio_started.load(Ordering::Relaxed),
        "the audio never reached the session"
    );
    client
        .send(&ClientMessage::Control(ControlMessage::Microphone {
            on: false,
        }))
        .await;
    client.wait_for_states(4).await;
    assert_eq!(
        client.microphone_states(),
        vec![false, true, true, false],
        "an Off during a stalled send must be seen at once"
    );
    service.stop().await;
}

#[tokio::test]
async fn a_failed_microphone_start_is_announced() {
    let factory = Arc::new(FakeFactory::new());
    factory.voice.connect_fails.store(true, Ordering::Relaxed);
    let service = Service::start(&test_config(true), Arc::clone(&factory));
    let mut client = TestClient::connect(&service.path).await;
    client
        .send(&ClientMessage::Control(ControlMessage::Microphone {
            on: true,
        }))
        .await;
    // The failed start is announced after the attempt's budget ran out, so
    // a toggle goes back instead of sticking: the state went to on while
    // the reconnects ran, then back to off.
    client.wait_for_states(3).await;
    assert_eq!(
        client.microphone_states(),
        vec![false, true, false],
        "a failed microphone start must be announced after the retries"
    );
    // And the microphone can still be asked again.
    factory.voice.connect_fails.store(false, Ordering::Relaxed);
    client
        .send(&ClientMessage::Control(ControlMessage::Microphone {
            on: true,
        }))
        .await;
    // States: off, on-connecting, off, on-connecting, on-open.
    client.wait_for_states(5).await;
    assert_eq!(
        client.microphone_states(),
        vec![false, true, false, true, true],
        "the microphone must come back up after a failed start"
    );
    service.stop().await;
}

#[test]
fn backend_choice_follows_the_environment() {
    use cli::BackendChoice;
    // A named display always means X11.
    assert_eq!(
        cli::choose_backend(Some(":0"), Some("wayland-0")),
        BackendChoice::X11
    );
    assert_eq!(cli::choose_backend(Some(":0"), None), BackendChoice::X11);
    // Otherwise a Wayland session means Wayland.
    assert_eq!(
        cli::choose_backend(None, Some("wayland-0")),
        BackendChoice::Wayland
    );
    // And an empty or missing one falls back to X11.
    assert_eq!(cli::choose_backend(None, Some("")), BackendChoice::X11);
    assert_eq!(cli::choose_backend(None, None), BackendChoice::X11);
}

// ------------------------------------------- the Wayland connect problem
//
// `WaylandBackend::connect()` blocks on a runtime of its own, and the
// service would call it from inside tokio. The first two tests prove what
// that does; the rest prove the fix: the connect waits (never blocks) inside
// the run's own task, so a portal consent dialog that takes minutes holds
// that task alone.

#[tokio::test]
async fn a_nested_block_on_panics() {
    // The way to block on a runtime from a task is `Handle::block_on`, and
    // tokio refuses to nest one runtime inside another: the call panics
    // instead of blocking. This is why the service must not call the
    // blocking `WaylandBackend::connect()` from a task at all; it has to
    // hand the connect to a plain thread and await the result.
    let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        // The handle of the runtime this test itself runs on.
        tokio::runtime::Handle::current().block_on(async {})
    }));
    assert!(
        caught.is_err(),
        "blocking on a runtime from inside a task must panic, not hang"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn a_blocking_backend_connect_freezes_the_service() {
    // The other half of the problem: even without a panic, a connect that
    // blocks its worker freezes the runtime scheduled on that worker. The
    // fake below repeats the old mistake on purpose; with one worker, the
    // whole service stops while the "consent dialog" is open.
    let factory = Arc::new(FakeFactory::new());
    factory.hold_backend_block.store(true, Ordering::Relaxed);
    factory.script(vec![click_step(), done_step("done")]);
    let service = Service::start(&test_config(false), Arc::clone(&factory));
    let mut client = TestClient::connect(&service.path).await;
    client.wait_for(2).await; // The snapshot: the hub still works.
    client
        .send(&ClientMessage::Command(SessionCommand::Start {
            goal: "frozen".into(),
        }))
        .await;

    // This body runs on the test's own thread, which keeps going while the
    // one worker is blocked, so it may use plain sleeps and std calls.
    let mut blocked = false;
    for _ in 0..400 {
        if factory.backend_release.lock().unwrap().is_some() {
            blocked = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(blocked, "the fake connect never started");
    std::thread::sleep(Duration::from_millis(200));

    // The service is frozen: the run never reported its start, and a new
    // connection sits in the kernel's backlog, unanswered.
    assert_eq!(
        client.messages().len(),
        2,
        "the frozen service sent nothing past the snapshot"
    );
    let mut stream = std::os::unix::net::UnixStream::connect(&service.path).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_millis(200)))
        .unwrap();
    let mut buf = [0u8; 16];
    assert!(
        stream.read(&mut buf).is_err(),
        "the hub must not serve while the worker is blocked"
    );
    drop(stream);

    // The consent is granted; the service recovers and finishes the run.
    factory
        .backend_release
        .lock()
        .unwrap()
        .take()
        .unwrap()
        .send(())
        .unwrap();
    client
        .wait_for_event(|event| matches!(event, TraceEvent::RunFinished { .. }))
        .await;
    service.stop().await;
}

#[tokio::test]
async fn the_service_stays_responsive_while_the_backend_connects() {
    // The fix: the connect is awaited inside the run's own task, so a
    // portal consent dialog that takes minutes holds that task alone. This
    // runs on the default single-worker runtime on purpose: the service
    // must still answer a second client and take a Cancel while the
    // "consent" below is open.
    let factory = Arc::new(FakeFactory::new());
    factory.hold_backend_await.store(true, Ordering::Relaxed);
    // No scripted steps: the run can only end by being cancelled, so the
    // test does not race the first action against the Cancel.
    let service = Service::start(&test_config(false), Arc::clone(&factory));
    let mut client = TestClient::connect(&service.path).await;
    client.wait_for(2).await;
    client
        .send(&ClientMessage::Command(SessionCommand::Start {
            goal: "slow consent".into(),
        }))
        .await;

    // The connect is held: the run has asked for the backend and is
    // waiting, so it has not started.
    for _ in 0..200 {
        if factory.backend_calls.load(Ordering::Relaxed) > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(
        factory.backend_calls.load(Ordering::Relaxed) > 0,
        "the run never asked for the backend"
    );
    assert!(
        !client.messages().iter().any(|message| matches!(
            message,
            ServerMessage::Event(SessionEvent::Trace {
                event: TraceEvent::RunStarted { .. }
            })
        )),
        "the run must not start before the backend is back"
    );

    // The hub still serves a second client, and the supervisor still takes
    // commands while the connect is open.
    let second = TestClient::connect(&service.path).await;
    second.wait_for(2).await;
    client
        .send(&ClientMessage::Command(SessionCommand::Cancel))
        .await;

    // The Cancel ends the attempt at once, while the connect is still
    // open: the clients see the cancelled status without waiting for the
    // consent dialog.
    client
        .wait_for_status(|status| matches!(status, SessionStatus::Cancelled))
        .await;
    assert!(
        !client.messages().iter().any(|message| matches!(
            message,
            ServerMessage::Event(SessionEvent::Trace {
                event: TraceEvent::RunStarted { .. }
            })
        )),
        "the cancelled run must not have started"
    );
    // The consent is granted late; the connect still settles and is kept,
    // but no run uses it and no action happens.
    factory.backend_gate.notify_one();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(
        !client.messages().iter().any(|message| matches!(
            message,
            ServerMessage::Event(SessionEvent::Trace {
                event: TraceEvent::ActionExec { .. }
            })
        )),
        "the cancelled run must not have acted"
    );
    service.stop().await;
}

#[tokio::test]
async fn cancel_during_connect_reports_cancelled_within_a_second() {
    // The consent dialog is open; the Cancel must end the attempt at once,
    // not sit in the channel behind it. The clients also see the service
    // waiting for the desktop's permission.
    let factory = Arc::new(FakeFactory::new());
    factory.hold_backend_await.store(true, Ordering::Relaxed);
    let service = Service::start(&test_config(false), Arc::clone(&factory));
    let mut client = TestClient::connect(&service.path).await;
    client.wait_for(2).await;
    client
        .send(&ClientMessage::Command(SessionCommand::Start {
            goal: "cancelled consent".into(),
        }))
        .await;
    for _ in 0..200 {
        if factory.backend_calls.load(Ordering::Relaxed) > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(
        factory.backend_calls.load(Ordering::Relaxed) > 0,
        "the run never asked for the backend"
    );
    client
        .wait_for_event(|event| {
            matches!(event, TraceEvent::Notice { text } if text.starts_with("connecting to the desktop"))
        })
        .await;
    client
        .send(&ClientMessage::Command(SessionCommand::Cancel))
        .await;
    let reported = tokio::time::timeout(
        Duration::from_secs(1),
        client.wait_for_status(|status| matches!(status, SessionStatus::Cancelled)),
    )
    .await;
    assert!(
        reported.is_ok(),
        "the Cancel must report Cancelled within a second"
    );
    service.stop().await;
}

#[tokio::test]
async fn accepting_after_cancel_performs_no_backend_action() {
    // If the consent dialog is accepted after a Cancel, no desktop action
    // may happen: the attempt is over, and the settled connect is only
    // kept for a later run.
    let factory = Arc::new(FakeFactory::new());
    factory.hold_backend_await.store(true, Ordering::Relaxed);
    // A click is scripted: had the run survived the Cancel, it would act
    // on the desktop once the late consent arrived.
    factory.script(vec![click_step(), done_step("done")]);
    let service = Service::start(&test_config(false), Arc::clone(&factory));
    let mut client = TestClient::connect(&service.path).await;
    client.wait_for(2).await;
    client
        .send(&ClientMessage::Command(SessionCommand::Start {
            goal: "late consent".into(),
        }))
        .await;
    for _ in 0..200 {
        if factory.backend_calls.load(Ordering::Relaxed) > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    client
        .send(&ClientMessage::Command(SessionCommand::Cancel))
        .await;
    client
        .wait_for_status(|status| matches!(status, SessionStatus::Cancelled))
        .await;
    // The dialog is accepted after the Cancel.
    factory.backend_gate.notify_one();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        factory.backend_handle.clicks.lock().unwrap().is_empty()
            && factory.backend_handle.typed.lock().unwrap().is_empty(),
        "a late consent must not trigger a desktop action"
    );
    assert_eq!(
        factory.backend_calls.load(Ordering::Relaxed),
        1,
        "the late consent must not open a second connect"
    );
    service.stop().await;
}

#[tokio::test]
async fn start_during_connect_runs_only_the_new_goal() {
    // A Start while the desktop connects cancels the attempt; only the new
    // goal runs, and it joins the one connect in flight.
    let factory = Arc::new(FakeFactory::new());
    factory.hold_backend_await.store(true, Ordering::Relaxed);
    factory.script(vec![done_step("done")]);
    let service = Service::start(&test_config(false), Arc::clone(&factory));
    let mut client = TestClient::connect(&service.path).await;
    client.wait_for(2).await;
    client
        .send(&ClientMessage::Command(SessionCommand::Start {
            goal: "first goal".into(),
        }))
        .await;
    for _ in 0..200 {
        if factory.backend_calls.load(Ordering::Relaxed) > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    client
        .send(&ClientMessage::Command(SessionCommand::Start {
            goal: "second goal".into(),
        }))
        .await;
    // The replacement cancels the attempt first; once the clients see the
    // cancelled status, the consent dialog can be answered.
    client
        .wait_for_status(|status| matches!(status, SessionStatus::Cancelled))
        .await;
    // The consent arrives late; the replacement run joins the one connect.
    factory.backend_gate.notify_one();
    client
        .wait_for_event(
            |event| matches!(event, TraceEvent::RunFinished { outcome, .. } if outcome == "done"),
        )
        .await;
    let started: Vec<String> = client
        .messages()
        .iter()
        .filter_map(|message| match message {
            ServerMessage::Event(SessionEvent::Trace {
                event: TraceEvent::RunStarted { goal, .. },
            }) => Some(goal.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(
        started,
        vec!["second goal".to_owned()],
        "only the new goal may start"
    );
    assert_eq!(
        factory.backend_calls.load(Ordering::Relaxed),
        1,
        "the replacement run must join the connect in flight"
    );
    service.stop().await;
}

#[tokio::test]
async fn correct_during_connect_reaches_the_goal() {
    // A Correct while the desktop connects joins the goal, the way a
    // pending goal is corrected.
    let factory = Arc::new(FakeFactory::new());
    factory.hold_backend_await.store(true, Ordering::Relaxed);
    factory.script(vec![done_step("done")]);
    let service = Service::start(&test_config(false), Arc::clone(&factory));
    let mut client = TestClient::connect(&service.path).await;
    client.wait_for(2).await;
    client
        .send(&ClientMessage::Command(SessionCommand::Start {
            goal: "base goal".into(),
        }))
        .await;
    for _ in 0..200 {
        if factory.backend_calls.load(Ordering::Relaxed) > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    client
        .send(&ClientMessage::Command(SessionCommand::Correct {
            text: "the correction".into(),
        }))
        .await;
    // Let the correction reach the run task while the dialog is still
    // open, then answer the dialog.
    tokio::time::sleep(Duration::from_millis(200)).await;
    factory.backend_gate.notify_one();
    client
        .wait_for_event(|event| matches!(event, TraceEvent::RunStarted { .. }))
        .await;
    let goal = client.messages().iter().find_map(|message| match message {
        ServerMessage::Event(SessionEvent::Trace {
            event: TraceEvent::RunStarted { goal, .. },
        }) => Some(goal.clone()),
        _ => None,
    });
    assert_eq!(
        goal.as_deref(),
        Some("base goal\nthe correction"),
        "the correction must reach the goal the run starts with"
    );
    service.stop().await;
}

#[tokio::test]
async fn forty_commands_during_connect_do_not_block_stop() {
    // The command channel must always be drained, so a queue of commands
    // behind an open consent dialog can never freeze the supervisor.
    let factory = Arc::new(FakeFactory::new());
    factory.hold_backend_await.store(true, Ordering::Relaxed);
    let mut service = Service::start(&test_config(false), Arc::clone(&factory));
    let mut client = TestClient::connect(&service.path).await;
    client.wait_for(2).await;
    client
        .send(&ClientMessage::Command(SessionCommand::Start {
            goal: "busy queue".into(),
        }))
        .await;
    for _ in 0..200 {
        if factory.backend_calls.load(Ordering::Relaxed) > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    for index in 0..40 {
        let command = match index % 3 {
            0 => SessionCommand::Pause,
            1 => SessionCommand::Resume,
            _ => SessionCommand::Confirm { approved: true },
        };
        client.send(&ClientMessage::Command(command)).await;
    }
    let sender = service.stop.clone();
    sender.send(()).await.unwrap();
    let result = tokio::time::timeout(Duration::from_secs(5), service.task.take().unwrap()).await;
    let joined = result.unwrap_or_else(|error| panic!("the service outlived the stop: {error}"));
    assert_eq!(joined.unwrap().unwrap(), 0);
}

#[tokio::test]
async fn two_runs_in_a_row_share_one_connect() {
    // A cancelled run's connect settles anyway and is kept: the next run
    // joins it instead of opening a second consent dialog.
    let factory = Arc::new(FakeFactory::new());
    factory.hold_backend_await.store(true, Ordering::Relaxed);
    factory.script(vec![done_step("done")]);
    let service = Service::start(&test_config(false), Arc::clone(&factory));
    let mut client = TestClient::connect(&service.path).await;
    client.wait_for(2).await;
    client
        .send(&ClientMessage::Command(SessionCommand::Start {
            goal: "first attempt".into(),
        }))
        .await;
    for _ in 0..200 {
        if factory.backend_calls.load(Ordering::Relaxed) > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    client
        .send(&ClientMessage::Command(SessionCommand::Cancel))
        .await;
    client
        .wait_for_status(|status| matches!(status, SessionStatus::Cancelled))
        .await;
    client
        .send(&ClientMessage::Command(SessionCommand::Start {
            goal: "second attempt".into(),
        }))
        .await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(
        factory.backend_calls.load(Ordering::Relaxed),
        1,
        "the second run must join the connect in flight"
    );
    // The consent arrives late; the second run uses the settled connect.
    factory.backend_gate.notify_one();
    client
        .wait_for_event(
            |event| matches!(event, TraceEvent::RunFinished { outcome, .. } if outcome == "done"),
        )
        .await;
    assert_eq!(
        factory.backend_calls.load(Ordering::Relaxed),
        1,
        "the settled connect must be reused, not repeated"
    );
    service.stop().await;
}

#[tokio::test]
async fn stopping_exits_at_once_while_the_backend_connects() {
    // Shutdown must keep working while the portal consent dialog is open:
    // the stop signal cancels the run's connect attempt at once, so the
    // service exits even though the dialog was never answered.
    let factory = Arc::new(FakeFactory::new());
    factory.hold_backend_await.store(true, Ordering::Relaxed);
    let mut service = Service::start(&test_config(false), Arc::clone(&factory));
    let mut client = TestClient::connect(&service.path).await;
    client.wait_for(2).await;
    client
        .send(&ClientMessage::Command(SessionCommand::Start {
            goal: "never consented".into(),
        }))
        .await;
    for _ in 0..200 {
        if factory.backend_calls.load(Ordering::Relaxed) > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(
        factory.backend_calls.load(Ordering::Relaxed) > 0,
        "the run never asked for the backend"
    );

    let sender = service.stop.clone();
    sender.send(()).await.unwrap(); // The stop signal: the attempt ends at once.
    let result = tokio::time::timeout(Duration::from_secs(5), service.task.take().unwrap()).await;
    let joined =
        result.unwrap_or_else(|error| panic!("the service outlived the stop signal: {error}"));
    // First unwrap: the task did not panic. Second: serve_inner succeeded.
    let exit = joined.unwrap().unwrap();
    assert_eq!(exit, 0);
    assert!(!service.path.exists());
}

#[tokio::test]
async fn a_failed_run_forgets_the_backend_so_the_next_run_reconnects() {
    // The "session closed" case: every capture fails, so the run fails.
    // The failed run must tell the factory to forget the backend, and the
    // next run must ask for it again.
    let factory = Arc::new(FakeFactory::new());
    factory.fail_capture.store(true, Ordering::Relaxed);
    let service = Service::start(&test_config(false), Arc::clone(&factory));
    let mut client = TestClient::connect(&service.path).await;
    client
        .send(&ClientMessage::Command(SessionCommand::Start {
            goal: "doomed".into(),
        }))
        .await;
    client
        .wait_for_status(|status| matches!(status, SessionStatus::Failed { .. }))
        .await;
    assert!(
        factory.forget_calls.load(Ordering::Relaxed) >= 1,
        "a failed run must drop the cached backend"
    );

    // The next run asks the factory for the backend again: that is the
    // reconnect, and with the desktop back it works.
    factory.fail_capture.store(false, Ordering::Relaxed);
    let calls_before = factory.backend_calls.load(Ordering::Relaxed);
    factory.script(vec![done_step("done")]);
    client
        .send(&ClientMessage::Command(SessionCommand::Start {
            goal: "retry".into(),
        }))
        .await;
    client
        .wait_for_event(
            |event| matches!(event, TraceEvent::RunFinished { outcome, .. } if outcome == "done"),
        )
        .await;
    assert!(
        factory.backend_calls.load(Ordering::Relaxed) > calls_before,
        "the retry must ask for the backend again"
    );
    service.stop().await;
}

#[test]
fn the_backend_cache_reuses_one_connection_and_can_drop_it() {
    let cache = cli::serve::factory::BackendCache::new();
    assert!(cache.get().is_none(), "an empty cache has no backend");
    let backend = FakeBackend::make(
        Arc::new(AtomicBool::new(false)),
        Arc::new(Notify::new()),
        Arc::new(AtomicBool::new(false)),
    );
    cache.put(Arc::clone(&backend));
    let cached = cache.get().expect("the cache must hold the backend");
    assert!(
        Arc::ptr_eq(&cached, &backend),
        "the cache must hand back the same connection"
    );
    cache.clear();
    assert!(cache.get().is_none(), "clear must drop the cached backend");
}

#[cfg(not(feature = "wayland"))]
#[tokio::test]
async fn the_wayland_message_names_the_command_to_build_with() {
    // Setting variables is unsafe in edition 2024; this test owns
    // WAYLAND_DISPLAY for its duration and no other test reads it. With the
    // feature on, this connect would reach for a real session, so the test
    // is compiled out there.
    #[allow(unsafe_code)]
    unsafe {
        std::env::set_var("WAYLAND_DISPLAY", "wayland-0");
    }
    let error = cli::connect_backend(None)
        .await
        .err()
        .expect("the connect must fail without the feature");
    let message = format!("{error:#}");
    assert!(
        message.contains("just agent-wayland"),
        "the message must name the build command: {message}"
    );
    #[allow(unsafe_code)]
    unsafe {
        std::env::remove_var("WAYLAND_DISPLAY");
    }
}

/// The service and the run command build the policy through one function, so
/// this covers both: the config decides direct or split, and the decider kind
/// decides which decider the split policy gets. Building the clients makes no
/// request, so this needs no server.
#[test]
fn the_factory_builds_the_policy_the_config_asks_for() {
    use agent_types::config::{DeciderKind, EnginePolicy};

    let factory = cli::serve::factory::RealFactory::new();

    // Direct, pinned explicitly: the default policy is "growing" now, and
    // this half of the test checks the factory honours a direct config.
    let mut config = Config::default();
    config.engine.policy = EnginePolicy::Direct;
    let policy = factory.policy(&config).unwrap();
    assert_eq!(policy.name(), "direct");

    // Split with the chat decider: the decider rides on the planner client.
    let mut config = Config::default();
    config.engine.policy = EnginePolicy::Split;
    config.decider.kind = DeciderKind::Chat;
    assert_eq!(factory.policy(&config).unwrap().name(), "split");

    // Split with valen: the client builds from the [decider] section.
    config.decider.kind = DeciderKind::Valen;
    assert_eq!(factory.policy(&config).unwrap().name(), "split");

    // Split without a decider: one clear sentence naming the setting.
    config.decider.kind = DeciderKind::Off;
    let error = match factory.policy(&config) {
        Ok(_) => panic!("split without a decider must not build a policy"),
        Err(error) => error.to_string(),
    };
    assert!(error.contains("[decider]"), "{error}");
}
