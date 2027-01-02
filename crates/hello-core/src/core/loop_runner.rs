//! Episode execution loop and its fail-closed state machine.
//!
//! The runner deliberately keeps all OS interaction behind the platform traits.
//! In particular, a turn is added to SkyCUA's history only after every action in
//! that turn has actually been executed (and watch-only mode was not active).

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::time::{Duration, Instant as StdInstant};

use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::sync::mpsc;
use tokio::sync::mpsc::error::TryRecvError;

use super::bus::{AppCommand, AppEvent, EventBus};
use super::recorder::FlightRecorder;
use super::routing::RoutingTracker;
use super::safety::{SafetyDecision, SafetyGate};
use super::skycua::{
    ActRequest, ActResult, AtomicAction, ObservationMeta, RouteName, SkyCuaClient, SkyCuaError,
    SkyCuaMode, TerminalKind, SKYCUA_PROTOCOL_VERSION,
};
use crate::config::AppConfig;
use crate::platform::{CapturedFrame, InputActuator, ScreenCapture, WindowControl};

/// Public episode states shared with the pill, overlay, and debug windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum EpisodeState {
    #[default]
    Idle,
    FastActing,
    SlowThinking,
    ConfirmRequired,
    PausedTakeover,
    Completed,
    Error,
}

impl EpisodeState {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::FastActing => "fast_acting",
            Self::SlowThinking => "slow_thinking",
            Self::ConfirmRequired => "confirm_required",
            Self::PausedTakeover => "paused_takeover",
            Self::Completed => "completed",
            Self::Error => "error",
        }
    }
}

/// A cheap-to-read snapshot for `get_cua_status` and the debug UI.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EpisodeStatusSnapshot {
    pub episode_id: Option<String>,
    pub goal: Option<String>,
    pub state: EpisodeState,
    pub mode: SkyCuaMode,
    pub step: u32,
    pub last_route: Option<RouteName>,
    pub short_plan: Option<String>,
    pub last_action: Option<String>,
    pub watch_only: bool,
}

impl Default for EpisodeStatusSnapshot {
    fn default() -> Self {
        Self {
            episode_id: None,
            goal: None,
            state: EpisodeState::Idle,
            mode: SkyCuaMode::SkycuaDual,
            step: 0,
            last_route: None,
            short_plan: None,
            last_action: None,
            watch_only: false,
        }
    }
}

/// Normal termination reasons. Transport and platform failures use `LoopError`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EpisodeOutcome {
    Completed,
    Stopped,
    Paused,
    Error,
    NeedsUser,
    MaxSteps,
}

impl EpisodeOutcome {
    pub fn is_success(self) -> bool {
        matches!(self, Self::Completed)
    }

    pub fn is_error(self) -> bool {
        matches!(self, Self::Error | Self::MaxSteps)
    }
}

#[derive(Debug, Error)]
pub enum LoopError {
    #[error("screen capture failed: {0}")]
    Capture(String),
    #[error("window control failed: {0}")]
    Window(String),
    #[error("SkyCUA request failed: {0}")]
    SkyCua(#[from] SkyCuaError),
    #[error("SkyCUA returned an error: {0}")]
    ActStatus(String),
    #[error("input actuation failed: {0}")]
    Actuator(String),
    #[error("safety denied the action: {0}")]
    SafetyDenied(String),
    #[error("safety confirmation was denied")]
    ConfirmationDenied,
    #[error("safety confirmation timed out")]
    ConfirmationTimeout,
    #[error("episode has no active goal")]
    NoActiveGoal,
    #[error("episode has no active episode id")]
    NoActiveEpisode,
    #[error("maximum episode steps ({0}) reached")]
    MaxSteps(u32),
}

/// A std lock is intentional: status readers never have to wait on the async
/// episode task, and each critical section only clones a small snapshot.
pub type SharedEpisodeStatus = Arc<RwLock<EpisodeStatusSnapshot>>;

fn read_status(status: &SharedEpisodeStatus) -> RwLockReadGuard<'_, EpisodeStatusSnapshot> {
    match status.read() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

fn write_status(status: &SharedEpisodeStatus) -> RwLockWriteGuard<'_, EpisodeStatusSnapshot> {
    match status.write() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

fn update_status(status: &SharedEpisodeStatus, update: impl FnOnce(&mut EpisodeStatusSnapshot)) {
    update(&mut write_status(status));
}

fn snapshot(status: &SharedEpisodeStatus) -> EpisodeStatusSnapshot {
    read_status(status).clone()
}

fn emit_shared(bus: &EventBus, recorder: &FlightRecorder, event: AppEvent) {
    bus.emit(event.clone());
    if recorder.record_event(&event).is_err() {
        // Recording is best-effort and must never interrupt the safety loop.
        tracing::warn!("failed to append a flight-recorder event");
    }
}

fn transition_shared(
    status: &SharedEpisodeStatus,
    bus: &EventBus,
    recorder: &FlightRecorder,
    state: EpisodeState,
    detail: Option<String>,
) {
    let (episode_id, mode) = {
        let mut current = write_status(status);
        current.state = state;
        (current.episode_id.clone(), current.mode)
    };
    emit_shared(
        bus,
        recorder,
        AppEvent::EpisodeStateChanged {
            episode_id,
            state: state.as_str().to_string(),
            mode,
            detail,
        },
    );
}

fn action_summary(action: &AtomicAction) -> String {
    match action.point.or(action.end_point) {
        Some([x, y]) => format!("{} ({x:.3}, {y:.3})", action.kind),
        None => action.kind.clone(),
    }
}

/// Applies commands which do not invalidate an in-flight inference request.
/// The request already carries its old goal/mode; the updated snapshot is used
/// by the next request. Cancellation commands are returned to the episode loop.
#[allow(clippy::too_many_arguments)]
fn apply_non_cancelling_command(
    status: &SharedEpisodeStatus,
    bus: &EventBus,
    recorder: &FlightRecorder,
    takeover_flag: &Arc<AtomicBool>,
    command: AppCommand,
) -> Option<AppCommand> {
    match command {
        AppCommand::UpdateGoal { goal } => {
            update_status(status, |current| current.goal = Some(goal));
            None
        }
        AppCommand::SetMode { mode } => {
            update_status(status, |current| current.mode = mode);
            let state = snapshot(status).state;
            transition_shared(
                status,
                bus,
                recorder,
                state,
                Some("Mode changed".to_string()),
            );
            None
        }
        AppCommand::SetWatchOnly { enabled } => {
            update_status(status, |current| current.watch_only = enabled);
            let state = snapshot(status).state;
            transition_shared(
                status,
                bus,
                recorder,
                state,
                Some(if enabled {
                    "Watch-only enabled".to_string()
                } else {
                    "Watch-only disabled".to_string()
                }),
            );
            None
        }
        AppCommand::Resume => {
            takeover_flag.store(false, Ordering::SeqCst);
            None
        }
        AppCommand::ConfirmDecision { .. }
        | AppCommand::ToggleVoiceLive { .. }
        | AppCommand::ToggleTts { .. } => None,
        AppCommand::StartTask { goal, mode } => Some(AppCommand::StartTask { goal, mode }),
        AppCommand::Pause => Some(AppCommand::Pause),
        AppCommand::Stop => Some(AppCommand::Stop),
    }
}

#[derive(Debug)]
enum CommandEffect {
    None,
    Stop,
    Pause,
    Resume,
    Restart {
        goal: String,
        mode: Option<SkyCuaMode>,
    },
}

#[derive(Debug)]
enum StepExit {
    Done(EpisodeOutcome),
    Pause,
    Restart {
        goal: String,
        mode: Option<SkyCuaMode>,
    },
}

#[derive(Debug)]
enum RequestExit {
    Response(Box<Result<ActResult, SkyCuaError>>),
    Command(AppCommand),
    Pause,
    Disconnected,
}

#[derive(Debug)]
enum CaptureExit {
    Frame(CapturedFrame),
    Pause,
    Stop,
    Restart {
        goal: String,
        mode: Option<SkyCuaMode>,
    },
    Disconnected,
}

#[derive(Debug)]
enum ConfirmExit {
    Approved,
    Denied,
    Timeout,
    Pause,
    Stop,
    Restart {
        goal: String,
        mode: Option<SkyCuaMode>,
    },
}

#[derive(Debug)]
enum ResumeExit {
    Resume,
    Stop,
    Restart {
        goal: String,
        mode: Option<SkyCuaMode>,
    },
}

#[derive(Debug)]
struct PendingTurn {
    frame: CapturedFrame,
    result: ActResult,
    step: u32,
    next_action: usize,
    turn_watch_only: bool,
}

#[derive(Debug)]
enum TurnExit {
    Next,
    Done(EpisodeOutcome),
    Pause,
    Restart {
        goal: String,
        mode: Option<SkyCuaMode>,
    },
}

/// Moves (rather than clones) a pending turn on Pause so screenshot buffers are
/// not copied on the takeover hot path.
fn map_turn_step_exit(
    exit: StepExit,
    turn: PendingTurn,
    pending: &mut Option<PendingTurn>,
) -> TurnExit {
    if matches!(&exit, StepExit::Pause) {
        *pending = Some(turn);
    }
    match exit {
        StepExit::Done(outcome) => TurnExit::Done(outcome),
        StepExit::Pause => TurnExit::Pause,
        StepExit::Restart { goal, mode } => TurnExit::Restart { goal, mode },
    }
}

/// Owns one SkyCUA episode runner and all of its platform dependencies.
pub struct EpisodeRunner {
    pub config: AppConfig,
    pub client: SkyCuaClient,
    pub tracker: RoutingTracker,
    pub safety: SafetyGate,
    pub recorder: FlightRecorder,
    pub bus: EventBus,
    pub capture: Box<dyn ScreenCapture>,
    pub actuator: Box<dyn InputActuator>,
    pub window_control: Box<dyn WindowControl>,
    pub takeover_flag: Arc<AtomicBool>,
    /// Paint settle window applied after every executed, recorded,
    /// non-watch-only turn. Preemptible; see `wait_post_action_settle`.
    pub post_action_settle: Duration,
    pub status: SharedEpisodeStatus,
}

impl EpisodeRunner {
    /// Constructs a runner with a fresh, idle status snapshot.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        config: AppConfig,
        client: SkyCuaClient,
        tracker: RoutingTracker,
        safety: SafetyGate,
        recorder: FlightRecorder,
        bus: EventBus,
        capture: Box<dyn ScreenCapture>,
        actuator: Box<dyn InputActuator>,
        window_control: Box<dyn WindowControl>,
        takeover_flag: Arc<AtomicBool>,
    ) -> Self {
        let mode = config.skycua.default_mode;
        let watch_only = config.safety.watch_only;
        let status = Arc::new(RwLock::new(EpisodeStatusSnapshot {
            mode,
            watch_only,
            ..EpisodeStatusSnapshot::default()
        }));
        Self::new_with_status(
            config,
            client,
            tracker,
            safety,
            recorder,
            bus,
            capture,
            actuator,
            window_control,
            takeover_flag,
            status,
        )
    }

    /// Variant for embedders that already own a shared status handle.
    #[allow(clippy::too_many_arguments)]
    pub fn new_with_status(
        config: AppConfig,
        client: SkyCuaClient,
        tracker: RoutingTracker,
        safety: SafetyGate,
        recorder: FlightRecorder,
        bus: EventBus,
        capture: Box<dyn ScreenCapture>,
        actuator: Box<dyn InputActuator>,
        window_control: Box<dyn WindowControl>,
        takeover_flag: Arc<AtomicBool>,
        status: SharedEpisodeStatus,
    ) -> Self {
        Self {
            config,
            client,
            tracker,
            safety,
            recorder,
            bus,
            capture,
            actuator,
            window_control,
            takeover_flag,
            post_action_settle: Duration::from_millis(0),
            status,
        }
    }

    /// Configures the post-action paint settle window applied after every
    /// executed, recorded, non-watch-only turn before the next capture.
    pub fn with_post_action_settle(mut self, settle: Duration) -> Self {
        self.post_action_settle = settle;
        self
    }

    pub fn status_handle(&self) -> SharedEpisodeStatus {
        Arc::clone(&self.status)
    }

    pub fn snapshot(&self) -> EpisodeStatusSnapshot {
        snapshot(&self.status)
    }

    fn emit(&self, event: AppEvent) {
        emit_shared(&self.bus, &self.recorder, event);
    }

    fn transition(&self, state: EpisodeState, detail: Option<String>) {
        transition_shared(&self.status, &self.bus, &self.recorder, state, detail);
    }

    fn refresh_state(&self, detail: Option<String>) {
        let state = self.snapshot().state;
        self.transition(state, detail);
    }

    fn sync_live_settings(&mut self) {
        // Mode changes and overrides are scoped to an episode. Watch-only is a
        // global dry-run setting, so retain live changes for the next episode.
        self.config.safety.watch_only = self.snapshot().watch_only;
    }

    fn begin_episode(&mut self, goal: String, mode_override: Option<SkyCuaMode>) {
        self.tracker.reset();
        self.takeover_flag.store(false, Ordering::SeqCst);
        let mode = mode_override.unwrap_or(self.config.skycua.default_mode);
        let watch_only = self.config.safety.watch_only;
        let episode_id = uuid::Uuid::new_v4().to_string();
        update_status(&self.status, |current| {
            current.episode_id = Some(episode_id);
            current.goal = Some(goal);
            current.state = EpisodeState::Idle;
            current.mode = mode;
            current.step = 0;
            current.last_route = None;
            current.short_plan = None;
            current.last_action = None;
            current.watch_only = watch_only;
        });
        self.transition(EpisodeState::FastActing, Some("Starting...".to_string()));
    }

    /// Applies a command without disturbing routing history. `active` is false
    /// when the command loop is idle and only mode/watch settings are relevant.
    fn apply_command(&mut self, command: AppCommand, active: bool) -> CommandEffect {
        match command {
            AppCommand::StartTask { goal, mode } => CommandEffect::Restart { goal, mode },
            AppCommand::UpdateGoal { goal } => {
                update_status(&self.status, |current| current.goal = Some(goal));
                CommandEffect::None
            }
            AppCommand::SetMode { mode } => {
                if !active {
                    self.config.skycua.default_mode = mode;
                }
                update_status(&self.status, |current| current.mode = mode);
                self.refresh_state(Some("Mode changed".to_string()));
                CommandEffect::None
            }
            AppCommand::SetWatchOnly { enabled } => {
                self.config.safety.watch_only = enabled;
                update_status(&self.status, |current| current.watch_only = enabled);
                self.refresh_state(Some(if enabled {
                    "Watch-only enabled".to_string()
                } else {
                    "Watch-only disabled".to_string()
                }));
                CommandEffect::None
            }
            AppCommand::Pause => {
                if active {
                    self.transition(
                        EpisodeState::PausedTakeover,
                        Some("Paused by user".to_string()),
                    );
                    CommandEffect::Pause
                } else {
                    CommandEffect::None
                }
            }
            AppCommand::Resume => {
                self.takeover_flag.store(false, Ordering::SeqCst);
                if active && self.snapshot().state == EpisodeState::PausedTakeover {
                    self.transition(EpisodeState::FastActing, Some("Resumed".to_string()));
                }
                CommandEffect::Resume
            }
            AppCommand::Stop => {
                self.transition(EpisodeState::Idle, Some("Stopped".to_string()));
                if active {
                    CommandEffect::Stop
                } else {
                    CommandEffect::None
                }
            }
            AppCommand::ConfirmDecision { .. }
            | AppCommand::ToggleVoiceLive { .. }
            | AppCommand::ToggleTts { .. } => CommandEffect::None,
        }
    }

    /// Drains all currently pending commands. Non-cancelling commands are
    /// applied in order; the first Pause/Stop/StartTask wins.
    fn poll_active_commands(
        &mut self,
        cmds_rx: &mut mpsc::Receiver<AppCommand>,
    ) -> Option<StepExit> {
        loop {
            if self.takeover_flag.load(Ordering::SeqCst) {
                self.transition(
                    EpisodeState::PausedTakeover,
                    Some("Human takeover".to_string()),
                );
                return Some(StepExit::Pause);
            }
            match cmds_rx.try_recv() {
                Ok(command) => match self.apply_command(command, true) {
                    CommandEffect::None | CommandEffect::Resume => continue,
                    CommandEffect::Stop => {
                        return Some(StepExit::Done(EpisodeOutcome::Stopped));
                    }
                    CommandEffect::Pause => return Some(StepExit::Pause),
                    CommandEffect::Restart { goal, mode } => {
                        return Some(StepExit::Restart { goal, mode });
                    }
                },
                Err(TryRecvError::Empty) => return None,
                Err(TryRecvError::Disconnected) => {
                    self.transition(
                        EpisodeState::Idle,
                        Some("Command channel closed".to_string()),
                    );
                    return Some(StepExit::Done(EpisodeOutcome::Stopped));
                }
            }
        }
    }

    fn restore_window(&self) -> Result<(), LoopError> {
        self.window_control
            .restore_after_capture()
            .map_err(|error| LoopError::Window(error.to_string()))
    }

    /// Hides UI, captures, and restores in that order. Restore is deliberately
    /// outside the capture error path so a failed capture cannot leave UI hidden.
    /// The hide settle interval is interruptible so even a long configured delay
    /// cannot postpone a human takeover or Stop.
    async fn capture_frame(
        &mut self,
        cmds_rx: &mut mpsc::Receiver<AppCommand>,
    ) -> Result<CaptureExit, LoopError> {
        self.emit(AppEvent::OverlayClear);
        let hide_result = self.window_control.hide_for_capture();
        let hide_ms = self.config.safety.capture_hide_ui_ms;
        if hide_ms > 0 {
            let deadline = tokio::time::Instant::now() + Duration::from_millis(hide_ms);
            loop {
                if self.takeover_flag.load(Ordering::SeqCst) {
                    self.transition(
                        EpisodeState::PausedTakeover,
                        Some("Human takeover".to_string()),
                    );
                    self.restore_window()?;
                    return Ok(CaptureExit::Pause);
                }
                match cmds_rx.try_recv() {
                    Ok(command) => match self.apply_command(command, true) {
                        CommandEffect::None | CommandEffect::Resume => {}
                        CommandEffect::Stop => {
                            self.restore_window()?;
                            return Ok(CaptureExit::Stop);
                        }
                        CommandEffect::Pause => {
                            self.restore_window()?;
                            return Ok(CaptureExit::Pause);
                        }
                        CommandEffect::Restart { goal, mode } => {
                            self.restore_window()?;
                            return Ok(CaptureExit::Restart { goal, mode });
                        }
                    },
                    Err(TryRecvError::Empty) => {}
                    Err(TryRecvError::Disconnected) => {
                        self.restore_window()?;
                        return Ok(CaptureExit::Disconnected);
                    }
                }
                let now = tokio::time::Instant::now();
                if now >= deadline {
                    break;
                }
                let remaining = deadline.saturating_duration_since(now);
                tokio::time::sleep(Duration::from_millis(20).min(remaining)).await;
            }
        }
        let capture_result = self.capture.capture_active_monitor();
        let restore_result = self.restore_window();

        // All three operations have already been attempted at this point.
        let frame = capture_result.map_err(|error| LoopError::Capture(error.to_string()))?;
        hide_result.map_err(|error| LoopError::Window(error.to_string()))?;
        restore_result?;
        Ok(CaptureExit::Frame(frame))
    }

    fn build_request(
        &mut self,
        frame: &CapturedFrame,
        step: u32,
    ) -> Result<(ActRequest, Vec<Vec<u8>>, f32), LoopError> {
        let current = self.snapshot();
        let goal = current.goal.ok_or(LoopError::NoActiveGoal)?;
        if goal.trim().is_empty() {
            return Err(LoopError::NoActiveGoal);
        }
        let episode_id = current.episode_id.ok_or(LoopError::NoActiveEpisode)?;
        let mode = current.mode;
        let (routing, diff_ratio) = self
            .tracker
            .evaluate_before_request(&frame.luma_thumb, mode);
        let (history, history_frames, history_pngs) = self.tracker.build_wire_history();
        let screen_unchanged = diff_ratio < self.config.skycua.frame_diff_threshold;
        let mut context = BTreeMap::new();
        context.insert(
            "slow_plan_handoff".to_string(),
            serde_json::Value::Bool(self.config.skycua.slow_plan_handoff),
        );
        context.insert(
            "screen_unchanged".to_string(),
            serde_json::Value::Bool(screen_unchanged),
        );
        let request = ActRequest {
            version: SKYCUA_PROTOCOL_VERSION,
            task: goal,
            domain: self.config.skycua.default_domain,
            mode,
            request_id: uuid::Uuid::new_v4().to_string(),
            episode_id,
            step,
            profile: "default".to_string(),
            observation: ObservationMeta::png(
                frame.geometry.width,
                frame.geometry.height,
                "current",
            ),
            history,
            history_frames,
            context,
            routing,
            capabilities: None,
            max_new_tokens: None,
        };
        Ok((request, history_pngs, diff_ratio))
    }

    /// Races inference against a 20 ms control poll. Dropping the request future
    /// on Pause/Stop/StartTask cancels the HTTP wait without executing a plan.
    #[allow(clippy::too_many_arguments)]
    async fn request_with_cancellation(
        client: &SkyCuaClient,
        recorder: &FlightRecorder,
        bus: &EventBus,
        status: &SharedEpisodeStatus,
        takeover_flag: &Arc<AtomicBool>,
        request: &ActRequest,
        current_png: Vec<u8>,
        history_pngs: &[Vec<u8>],
        cmds_rx: &mut mpsc::Receiver<AppCommand>,
    ) -> RequestExit {
        let act = client.act(request, current_png, history_pngs);
        tokio::pin!(act);
        let thinking_timer =
            tokio::time::sleep_until(tokio::time::Instant::now() + Duration::from_secs(1));
        tokio::pin!(thinking_timer);
        let mut thinking = false;
        loop {
            tokio::select! {
                biased;
                _ = &mut thinking_timer, if !thinking => {
                    thinking = true;
                    transition_shared(
                        status,
                        bus,
                        recorder,
                        EpisodeState::SlowThinking,
                        Some("Thinking...".to_string()),
                    );
                }
                response = &mut act => {
                    return RequestExit::Response(Box::new(response));
                }
                _ = tokio::time::sleep(Duration::from_millis(20)) => {
                    if takeover_flag.load(Ordering::SeqCst) {
                        transition_shared(
                            status,
                            bus,
                            recorder,
                            EpisodeState::PausedTakeover,
                            Some("Human takeover".to_string()),
                        );
                        return RequestExit::Pause;
                    }
                    match cmds_rx.try_recv() {
                        Ok(command) => {
                            if let Some(command) = apply_non_cancelling_command(
                                status,
                                bus,
                                recorder,
                                takeover_flag,
                                command,
                            ) {
                                return RequestExit::Command(command);
                            }
                        }
                        Err(TryRecvError::Empty) => {}
                        Err(TryRecvError::Disconnected) => {
                            return RequestExit::Disconnected;
                        }
                    }
                }
            }
        }
    }

    /// Waits for an explicit safety decision. No decision is ever inferred from
    /// voice, telemetry, or a timeout.
    async fn wait_for_confirmation(
        &mut self,
        cmds_rx: &mut mpsc::Receiver<AppCommand>,
        action: &AtomicAction,
        reason: String,
    ) -> ConfirmExit {
        let timeout_secs = self.config.safety.confirm_timeout_secs;
        self.transition(EpisodeState::ConfirmRequired, Some(reason.clone()));
        self.emit(AppEvent::SafetyConfirmRequested {
            reason,
            action_summary: action_summary(action),
            timeout_secs,
        });
        let deadline = tokio::time::Instant::now() + Duration::from_secs(timeout_secs);
        loop {
            if self.takeover_flag.load(Ordering::SeqCst) {
                self.transition(
                    EpisodeState::PausedTakeover,
                    Some("Human takeover".to_string()),
                );
                return ConfirmExit::Pause;
            }
            if tokio::time::Instant::now() >= deadline {
                self.transition(
                    EpisodeState::Error,
                    Some("Safety confirmation timed out".to_string()),
                );
                return ConfirmExit::Timeout;
            }
            match cmds_rx.try_recv() {
                Ok(AppCommand::ConfirmDecision { approved }) => {
                    return if approved {
                        ConfirmExit::Approved
                    } else {
                        ConfirmExit::Denied
                    };
                }
                Ok(AppCommand::Stop) => {
                    self.transition(EpisodeState::Idle, Some("Stopped".to_string()));
                    return ConfirmExit::Stop;
                }
                Ok(AppCommand::Pause) => {
                    self.transition(
                        EpisodeState::PausedTakeover,
                        Some("Paused by user".to_string()),
                    );
                    return ConfirmExit::Pause;
                }
                Ok(AppCommand::StartTask { goal, mode }) => {
                    return ConfirmExit::Restart { goal, mode };
                }
                Ok(command) => match self.apply_command(command, true) {
                    CommandEffect::None | CommandEffect::Resume => {}
                    CommandEffect::Stop => {
                        return ConfirmExit::Stop;
                    }
                    CommandEffect::Pause => return ConfirmExit::Pause,
                    CommandEffect::Restart { goal, mode } => {
                        return ConfirmExit::Restart { goal, mode };
                    }
                },
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    self.transition(
                        EpisodeState::Idle,
                        Some("Command channel closed".to_string()),
                    );
                    return ConfirmExit::Stop;
                }
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// While paused, no capture, inference, safety approval, or actuation is
    /// allowed. Resume explicitly clears the takeover latch.
    async fn wait_for_resume(&mut self, cmds_rx: &mut mpsc::Receiver<AppCommand>) -> ResumeExit {
        loop {
            match cmds_rx.recv().await {
                Some(AppCommand::Resume) => {
                    self.takeover_flag.store(false, Ordering::SeqCst);
                    self.transition(EpisodeState::FastActing, Some("Resumed".to_string()));
                    return ResumeExit::Resume;
                }
                Some(AppCommand::Stop) => {
                    self.transition(EpisodeState::Idle, Some("Stopped".to_string()));
                    return ResumeExit::Stop;
                }
                Some(AppCommand::StartTask { goal, mode }) => {
                    return ResumeExit::Restart { goal, mode };
                }
                Some(command) => match self.apply_command(command, true) {
                    CommandEffect::None | CommandEffect::Resume | CommandEffect::Pause => {}
                    CommandEffect::Stop => {
                        self.transition(EpisodeState::Idle, Some("Stopped".to_string()));
                        return ResumeExit::Stop;
                    }
                    CommandEffect::Restart { goal, mode } => {
                        return ResumeExit::Restart { goal, mode };
                    }
                },
                None => {
                    self.transition(
                        EpisodeState::Idle,
                        Some("Command channel closed".to_string()),
                    );
                    return ResumeExit::Stop;
                }
            }
        }
    }

    async fn run_active_episode(
        &mut self,
        cmds_rx: &mut mpsc::Receiver<AppCommand>,
    ) -> Result<EpisodeOutcome, LoopError> {
        let mut last_point = None;
        let mut pending_turn = None;
        loop {
            match self
                .episode_step_loop(cmds_rx, &mut last_point, &mut pending_turn)
                .await?
            {
                StepExit::Done(outcome) => return Ok(outcome),
                StepExit::Pause => match self.wait_for_resume(cmds_rx).await {
                    ResumeExit::Resume => continue,
                    ResumeExit::Stop => return Ok(EpisodeOutcome::Stopped),
                    ResumeExit::Restart { goal, mode } => {
                        self.begin_episode(goal, mode);
                        last_point = None;
                        pending_turn = None;
                    }
                },
                StepExit::Restart { goal, mode } => {
                    self.begin_episode(goal, mode);
                    last_point = None;
                    pending_turn = None;
                }
            }
        }
    }

    async fn episode_step_loop(
        &mut self,
        cmds_rx: &mut mpsc::Receiver<AppCommand>,
        last_point: &mut Option<[f32; 2]>,
        pending_turn: &mut Option<PendingTurn>,
    ) -> Result<StepExit, LoopError> {
        let mut step = self.snapshot().step;
        'steps: loop {
            if let Some(exit) = self.poll_active_commands(cmds_rx) {
                return Ok(exit);
            }
            if let Some(turn) = pending_turn.take() {
                match self
                    .execute_turn(turn, cmds_rx, last_point, pending_turn)
                    .await?
                {
                    TurnExit::Next => {
                        step = self.snapshot().step;
                        continue 'steps;
                    }
                    TurnExit::Done(outcome) => return Ok(StepExit::Done(outcome)),
                    TurnExit::Pause => return Ok(StepExit::Pause),
                    TurnExit::Restart { goal, mode } => {
                        return Ok(StepExit::Restart { goal, mode });
                    }
                }
            }
            if step >= self.config.skycua.max_steps {
                self.transition(
                    EpisodeState::Error,
                    Some("Maximum episode steps reached".to_string()),
                );
                return Ok(StepExit::Done(EpisodeOutcome::MaxSteps));
            }

            self.transition(EpisodeState::FastActing, Some("Capturing".to_string()));
            let frame = match self.capture_frame(cmds_rx).await {
                Ok(CaptureExit::Frame(frame)) => frame,
                Ok(CaptureExit::Pause) => return Ok(StepExit::Pause),
                Ok(CaptureExit::Stop) => {
                    return Ok(StepExit::Done(EpisodeOutcome::Stopped));
                }
                Ok(CaptureExit::Restart { goal, mode }) => {
                    return Ok(StepExit::Restart { goal, mode });
                }
                Ok(CaptureExit::Disconnected) => {
                    self.transition(
                        EpisodeState::Idle,
                        Some("Command channel closed".to_string()),
                    );
                    return Ok(StepExit::Done(EpisodeOutcome::Stopped));
                }
                Err(error) => {
                    if let Some(exit) = self.poll_active_commands(cmds_rx) {
                        return Ok(exit);
                    }
                    self.transition(
                        EpisodeState::Error,
                        Some("Screen capture failed".to_string()),
                    );
                    return Err(error);
                }
            };
            // Capture can take a while; commands and takeover still win before
            // any inference request is built or sent.
            if let Some(exit) = self.poll_active_commands(cmds_rx) {
                return Ok(exit);
            }
            let (request, history_pngs, diff_ratio) = match self.build_request(&frame, step) {
                Ok(parts) => parts,
                Err(error) => {
                    if let Some(exit) = self.poll_active_commands(cmds_rx) {
                        return Ok(exit);
                    }
                    self.transition(
                        EpisodeState::Error,
                        Some("Could not build SkyCUA request".to_string()),
                    );
                    return Err(error);
                }
            };
            let request_started = StdInstant::now();
            let response = Self::request_with_cancellation(
                &self.client,
                &self.recorder,
                &self.bus,
                &self.status,
                &self.takeover_flag,
                &request,
                frame.png_bytes.clone(),
                &history_pngs,
                cmds_rx,
            )
            .await;
            self.sync_live_settings();
            let rtt_ms = request_started.elapsed().as_millis() as u64;

            let result = match response {
                RequestExit::Pause => return Ok(StepExit::Pause),
                RequestExit::Disconnected => {
                    self.transition(
                        EpisodeState::Idle,
                        Some("Command channel closed".to_string()),
                    );
                    return Ok(StepExit::Done(EpisodeOutcome::Stopped));
                }
                RequestExit::Command(command) => match self.apply_command(command, true) {
                    CommandEffect::None | CommandEffect::Resume => continue 'steps,
                    CommandEffect::Stop => {
                        return Ok(StepExit::Done(EpisodeOutcome::Stopped));
                    }
                    CommandEffect::Pause => return Ok(StepExit::Pause),
                    CommandEffect::Restart { goal, mode } => {
                        return Ok(StepExit::Restart { goal, mode });
                    }
                },
                RequestExit::Response(response) => match *response {
                    Ok(result) => result,
                    Err(error) => {
                        if let Some(exit) = self.poll_active_commands(cmds_rx) {
                            return Ok(exit);
                        }
                        self.transition(
                            EpisodeState::Error,
                            Some("SkyCUA request failed".to_string()),
                        );
                        return Err(LoopError::SkyCua(error));
                    }
                },
            };

            // A command queued alongside the response must still win before a
            // terminal transition or any OS action.
            if let Some(exit) = self.poll_active_commands(cmds_rx) {
                return Ok(exit);
            }
            if result.status != "ok" {
                let detail = result
                    .error_message
                    .clone()
                    .unwrap_or_else(|| "SkyCUA returned an error".to_string());
                // Do not persist a server-supplied error body (it may contain a
                // private URL) in the event stream or flight recorder. The error
                // is still returned to the caller for diagnostics.
                self.transition(
                    EpisodeState::Error,
                    Some("SkyCUA returned an error".to_string()),
                );
                return Err(LoopError::ActStatus(detail));
            }

            let route = result.route.accepted;
            let short_plan = result.short_plan();
            let telemetry = AppEvent::StepTelemetry {
                episode_id: request.episode_id.clone(),
                step,
                route,
                rtt_ms,
                diff_ratio,
                routing: request.routing.clone(),
                short_plan: short_plan.clone(),
                actions: result.plan.actions.clone(),
            };
            self.emit(telemetry);
            update_status(&self.status, |current| {
                current.last_route = Some(route);
                current.short_plan = short_plan.clone();
            });
            let response_state = if route.is_slow() {
                EpisodeState::SlowThinking
            } else {
                EpisodeState::FastActing
            };
            self.transition(
                response_state,
                short_plan
                    .clone()
                    .or_else(|| route.is_slow().then(|| "Thinking...".to_string())),
            );

            if let Some(terminal) = result.plan.terminal {
                let terminal_detail = (!result.plan.terminal_message.trim().is_empty())
                    .then(|| result.plan.terminal_message.clone());
                let (state, outcome) = match terminal {
                    TerminalKind::Finished => (EpisodeState::Completed, EpisodeOutcome::Completed),
                    TerminalKind::Infeasible | TerminalKind::GroundingRefusal => {
                        (EpisodeState::Error, EpisodeOutcome::Error)
                    }
                    TerminalKind::NeedsUser => {
                        (EpisodeState::ConfirmRequired, EpisodeOutcome::NeedsUser)
                    }
                };
                update_status(&self.status, |current| {
                    current.step = step.saturating_add(1);
                });
                self.transition(state, terminal_detail);
                return Ok(StepExit::Done(outcome));
            }

            let turn = PendingTurn {
                frame,
                result,
                step,
                next_action: 0,
                turn_watch_only: self.snapshot().watch_only,
            };
            match self
                .execute_turn(turn, cmds_rx, last_point, pending_turn)
                .await?
            {
                TurnExit::Next => {
                    step = self.snapshot().step;
                    continue 'steps;
                }
                TurnExit::Done(outcome) => return Ok(StepExit::Done(outcome)),
                TurnExit::Pause => return Ok(StepExit::Pause),
                TurnExit::Restart { goal, mode } => {
                    return Ok(StepExit::Restart { goal, mode });
                }
            }
        }
    }

    /// Waits out the post-action paint settle window so the target UI can
    /// repaint before the next capture. The wait is deliberately preemptible:
    /// a physical takeover (checked every 10 ms) or an incoming Stop/Pause
    /// command still aborts within the < 100 ms SLA. Returns `None` when the
    /// full window elapsed cleanly, otherwise the preemption's `StepExit`.
    async fn wait_post_action_settle(
        &mut self,
        cmds_rx: &mut mpsc::Receiver<AppCommand>,
    ) -> Option<StepExit> {
        if self.post_action_settle.is_zero() {
            return None;
        }
        let settle = tokio::time::sleep(self.post_action_settle);
        tokio::pin!(settle);
        let mut takeover_ticker = tokio::time::interval(Duration::from_millis(10));
        loop {
            tokio::select! {
                biased;
                _ = takeover_ticker.tick() => {
                    if self.takeover_flag.load(Ordering::SeqCst) {
                        self.transition(
                            EpisodeState::PausedTakeover,
                            Some("Human takeover".to_string()),
                        );
                        return Some(StepExit::Pause);
                    }
                }
                result = cmds_rx.recv() => match result {
                    Some(command) => match self.apply_command(command, true) {
                        CommandEffect::None | CommandEffect::Resume => {}
                        CommandEffect::Stop => {
                            return Some(StepExit::Done(EpisodeOutcome::Stopped));
                        }
                        CommandEffect::Pause => return Some(StepExit::Pause),
                        CommandEffect::Restart { goal, mode } => {
                            return Some(StepExit::Restart { goal, mode });
                        }
                    },
                    None => {
                        self.transition(
                            EpisodeState::Idle,
                            Some("Command channel closed".to_string()),
                        );
                        return Some(StepExit::Done(EpisodeOutcome::Stopped));
                    }
                },
                _ = &mut settle => return None,
            }
        }
    }

    /// Executes a turn, preserving its exact position if a human pauses it.
    /// This prevents duplicate OS input when Resume continues a multi-action plan.
    async fn execute_turn(
        &mut self,
        mut turn: PendingTurn,
        cmds_rx: &mut mpsc::Receiver<AppCommand>,
        last_point: &mut Option<[f32; 2]>,
        pending_turn: &mut Option<PendingTurn>,
    ) -> Result<TurnExit, LoopError> {
        *pending_turn = None;
        let route = turn.result.route.accepted;
        let response_state = if route.is_slow() {
            EpisodeState::SlowThinking
        } else {
            EpisodeState::FastActing
        };
        let short_plan = turn.result.short_plan();
        let mut turn_aborted = false;
        let mut index = turn.next_action;
        while index < turn.result.plan.actions.len() {
            turn.next_action = index;
            if let Some(exit) = self.poll_active_commands(cmds_rx) {
                return Ok(map_turn_step_exit(exit, turn, pending_turn));
            }
            if self.snapshot().watch_only != turn.turn_watch_only {
                turn_aborted = true;
                break;
            }
            let action = turn.result.plan.actions[index].clone();
            match self.safety.check_action(&action, None) {
                SafetyDecision::Allow => {}
                SafetyDecision::Deny { reason } => {
                    self.transition(EpisodeState::Error, Some(reason.clone()));
                    return Err(LoopError::SafetyDenied(reason));
                }
                SafetyDecision::Confirm { reason } => {
                    match self.wait_for_confirmation(cmds_rx, &action, reason).await {
                        ConfirmExit::Approved => {
                            self.transition(response_state, short_plan.clone());
                        }
                        ConfirmExit::Denied => {
                            self.transition(
                                EpisodeState::Error,
                                Some("Safety confirmation denied".to_string()),
                            );
                            return Err(LoopError::ConfirmationDenied);
                        }
                        ConfirmExit::Timeout => {
                            return Err(LoopError::ConfirmationTimeout);
                        }
                        ConfirmExit::Pause => {
                            return Ok(map_turn_step_exit(StepExit::Pause, turn, pending_turn));
                        }
                        ConfirmExit::Stop => {
                            return Ok(TurnExit::Done(EpisodeOutcome::Stopped));
                        }
                        ConfirmExit::Restart { goal, mode } => {
                            return Ok(TurnExit::Restart { goal, mode });
                        }
                    }
                }
            }
            if let Some(exit) = self.poll_active_commands(cmds_rx) {
                return Ok(map_turn_step_exit(exit, turn, pending_turn));
            }
            if self.snapshot().watch_only != turn.turn_watch_only {
                turn_aborted = true;
                break;
            }
            let from = *last_point;
            let target = if action.kind.eq_ignore_ascii_case("drag") {
                action.end_point.or(action.point)
            } else {
                action.point.or(action.end_point)
            };
            update_status(&self.status, |current| {
                current.last_action = Some(action_summary(&action));
            });
            self.emit(AppEvent::OverlayAction {
                from_x: from.map(|point| point[0]),
                from_y: from.map(|point| point[1]),
                action: action.clone(),
                route,
                watch_only: turn.turn_watch_only,
            });
            // The overlay is observable before input; check once more so a
            // takeover cannot slip between visualization and actuation.
            if let Some(exit) = self.poll_active_commands(cmds_rx) {
                return Ok(map_turn_step_exit(exit, turn, pending_turn));
            }
            if self.snapshot().watch_only != turn.turn_watch_only {
                turn_aborted = true;
                break;
            }
            if !turn.turn_watch_only {
                if let Err(error) = self.actuator.execute(&action, turn.frame.geometry) {
                    self.transition(
                        EpisodeState::Error,
                        Some("Input actuation failed".to_string()),
                    );
                    return Err(LoopError::Actuator(error.to_string()));
                }
            }
            if let Some(point) = target {
                *last_point = Some(point);
            }
            index += 1;
            turn.next_action = index;
        }
        if self.snapshot().watch_only != turn.turn_watch_only {
            turn_aborted = true;
        }
        if turn_aborted {
            // A partially executed or dry-run turn never enters history.
            let next_step = turn.step.saturating_add(1);
            update_status(&self.status, |current| current.step = next_step);
            return Ok(TurnExit::Next);
        }
        let recorded = !turn.turn_watch_only;
        if recorded {
            self.tracker.record_executed_turn(
                turn.step,
                turn.frame.geometry.width,
                turn.frame.geometry.height,
                turn.frame.png_bytes.clone(),
                turn.frame.luma_thumb.clone(),
                turn.result.plan.clone(),
                route,
                turn.result.plan.terminal_message.clone(),
            );
        }
        let next_step = turn.step.saturating_add(1);
        update_status(&self.status, |current| current.step = next_step);
        if recorded {
            // Paint settle before the next capture (stale-frame protection),
            // preempted by takeover/Stop/Pause so the < 100 ms SLA holds.
            if let Some(exit) = self.wait_post_action_settle(cmds_rx).await {
                // The turn is fully recorded; on Pause it must NOT be re-queued
                // as pending, or Resume would re-actuate executed actions.
                return Ok(match exit {
                    StepExit::Done(outcome) => TurnExit::Done(outcome),
                    StepExit::Pause => TurnExit::Pause,
                    StepExit::Restart { goal, mode } => TurnExit::Restart { goal, mode },
                });
            }
        }
        Ok(TurnExit::Next)
    }

    /// Runs one explicitly requested episode. A StartTask received while it is
    /// active replaces it with a fresh episode rather than mixing histories.
    pub async fn run_single_episode(
        &mut self,
        goal: String,
        mode_override: Option<SkyCuaMode>,
        cmds_rx: &mut mpsc::Receiver<AppCommand>,
    ) -> Result<EpisodeOutcome, LoopError> {
        self.begin_episode(goal, mode_override);
        self.run_active_episode(cmds_rx).await
    }

    /// Long-lived command-loop entry point used by the Tauri/voice adapter.
    /// Episode errors are contained here so a later StartTask can still run.
    pub async fn run_command_loop(&mut self, mut cmds_rx: mpsc::Receiver<AppCommand>) {
        while let Some(command) = cmds_rx.recv().await {
            match command {
                AppCommand::StartTask { goal, mode } => {
                    self.begin_episode(goal, mode);
                    if self.run_active_episode(&mut cmds_rx).await.is_err() {
                        tracing::warn!("SkyCUA episode ended with an error");
                    }
                }
                other => {
                    self.apply_command(other, false);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::MonitorGeometry;
    use std::sync::Mutex;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};
    use tokio::task::JoinHandle;

    #[derive(Clone)]
    struct MockCapture {
        events: Arc<Mutex<Vec<&'static str>>>,
        luma: Vec<u8>,
        fail: bool,
    }

    impl MockCapture {
        fn new(luma: Vec<u8>) -> Self {
            Self {
                events: Arc::new(Mutex::new(Vec::new())),
                luma,
                fail: false,
            }
        }
    }

    impl ScreenCapture for MockCapture {
        fn capture_active_monitor(&mut self) -> anyhow::Result<CapturedFrame> {
            self.events.lock().unwrap().push("capture");
            if self.fail {
                anyhow::bail!("injected capture failure");
            }
            Ok(CapturedFrame {
                png_bytes: test_png(),
                luma_thumb: self.luma.clone(),
                geometry: MonitorGeometry {
                    origin_x: 0,
                    origin_y: 0,
                    width: 1,
                    height: 1,
                    scale_factor: 1.0,
                },
            })
        }
    }

    #[derive(Clone)]
    struct MockWindow {
        events: Arc<Mutex<Vec<&'static str>>>,
    }

    impl WindowControl for MockWindow {
        fn hide_for_capture(&self) -> anyhow::Result<()> {
            self.events.lock().unwrap().push("hide");
            Ok(())
        }

        fn restore_after_capture(&self) -> anyhow::Result<()> {
            self.events.lock().unwrap().push("restore");
            Ok(())
        }
    }

    #[derive(Clone, Default)]
    struct MockActuator {
        calls: Arc<Mutex<Vec<AtomicAction>>>,
        takeover_flag: Option<Arc<AtomicBool>>,
    }

    impl InputActuator for MockActuator {
        fn execute(&mut self, action: &AtomicAction, _geom: MonitorGeometry) -> anyhow::Result<()> {
            let call_count = {
                let mut calls = self.calls.lock().unwrap();
                calls.push(action.clone());
                calls.len()
            };
            if call_count == 1 {
                if let Some(flag) = &self.takeover_flag {
                    flag.store(true, Ordering::SeqCst);
                }
            }
            Ok(())
        }
    }

    fn test_png() -> Vec<u8> {
        let mut output = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(1, 1, image::Rgb([0, 0, 0])))
            .write_to(&mut output, image::ImageFormat::Png)
            .unwrap();
        output.into_inner()
    }

    fn click(x: f32, y: f32) -> AtomicAction {
        AtomicAction {
            kind: "click".to_string(),
            point: Some([x, y]),
            ..AtomicAction::default()
        }
    }

    #[derive(Clone)]
    struct Reply {
        actions: Vec<AtomicAction>,
        terminal: Option<TerminalKind>,
        route: RouteName,
        delay: Duration,
        raw_text: Option<String>,
    }

    impl Reply {
        fn new(
            actions: Vec<AtomicAction>,
            terminal: Option<TerminalKind>,
            route: RouteName,
        ) -> Self {
            Self {
                actions,
                terminal,
                route,
                delay: Duration::ZERO,
                raw_text: None,
            }
        }

        fn terminal(route: RouteName) -> Self {
            Self::new(Vec::new(), Some(TerminalKind::Finished), route)
        }

        fn delayed(mut self, delay: Duration) -> Self {
            self.delay = delay;
            self
        }
    }

    struct RecordedRequest {
        metadata: ActRequest,
        raw: Vec<u8>,
    }

    fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
        haystack
            .windows(needle.len())
            .position(|window| window == needle)
    }

    async fn read_http_request(stream: &mut TcpStream) -> std::io::Result<Vec<u8>> {
        let mut data = Vec::new();
        let mut expected_len = None;
        let mut buffer = [0u8; 8192];
        loop {
            let count = stream.read(&mut buffer).await?;
            if count == 0 {
                break;
            }
            data.extend_from_slice(&buffer[..count]);
            if expected_len.is_none() {
                if let Some(header_end) = find_bytes(&data, b"\r\n\r\n") {
                    let headers = String::from_utf8_lossy(&data[..header_end]);
                    let content_length = headers
                        .lines()
                        .find_map(|line| {
                            let (name, value) = line.split_once(':')?;
                            name.eq_ignore_ascii_case("content-length")
                                .then(|| value.trim().parse::<usize>().ok())
                                .flatten()
                        })
                        .ok_or_else(|| {
                            std::io::Error::new(
                                std::io::ErrorKind::InvalidData,
                                "missing content length",
                            )
                        })?;
                    expected_len = Some(header_end + 4 + content_length);
                }
            }
            if expected_len.is_some_and(|length| data.len() >= length) {
                break;
            }
        }
        Ok(data)
    }

    fn parse_metadata(raw: &[u8]) -> ActRequest {
        let text = String::from_utf8_lossy(raw);
        let metadata = text.find("name=\"metadata\"").unwrap();
        let json_start = text[metadata..].find("\r\n\r\n").unwrap() + metadata + 4;
        let json_end = text[json_start..].find("\r\n--").unwrap() + json_start;
        serde_json::from_str(&text[json_start..json_end]).unwrap()
    }

    fn response_body(request: &ActRequest, reply: &Reply) -> String {
        serde_json::json!({
            "version": request.version,
            "request_id": request.request_id,
            "status": "ok",
            "plan": {
                "actions": reply.actions.clone(),
                "terminal": reply.terminal,
                "terminal_message": "",
                "raw_text": reply.raw_text.clone(),
                "coordinate_protocol": "normalized_0_1"
            },
            "route": {
                "attempted": [reply.route],
                "accepted": reply.route,
                "reason": "mock",
                "fallback": false
            }
        })
        .to_string()
    }

    async fn spawn_mock_server(
        replies: Vec<Reply>,
    ) -> (String, Arc<Mutex<Vec<RecordedRequest>>>, JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let server_recorded = Arc::clone(&recorded);
        let handle = tokio::spawn(async move {
            let mut request_index = 0usize;
            loop {
                let (mut stream, _) = match listener.accept().await {
                    Ok(connection) => connection,
                    Err(_) => break,
                };
                let raw = match read_http_request(&mut stream).await {
                    Ok(raw) => raw,
                    Err(_) => break,
                };
                let metadata = parse_metadata(&raw);
                server_recorded.lock().unwrap().push(RecordedRequest {
                    metadata: metadata.clone(),
                    raw,
                });
                let reply = replies
                    .get(request_index)
                    .cloned()
                    .or_else(|| replies.last().cloned())
                    .unwrap_or_else(|| Reply::terminal(RouteName::Fast));
                request_index += 1;
                if !reply.delay.is_zero() {
                    tokio::time::sleep(reply.delay).await;
                }
                let body = response_body(&metadata, &reply);
                let header = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let write_result = stream.write_all(header.as_bytes()).await;
                if write_result.is_err() {
                    break;
                }
                if stream.write_all(body.as_bytes()).await.is_err() {
                    break;
                }
            }
        });
        (format!("http://{address}"), recorded, handle)
    }

    fn make_runner(
        base_url: String,
        config: AppConfig,
        capture: MockCapture,
        actuator: MockActuator,
        window: MockWindow,
    ) -> (
        EpisodeRunner,
        mpsc::Receiver<AppCommand>,
        Arc<AtomicBool>,
        EventBus,
    ) {
        let tracker = RoutingTracker::new(config.skycua.verify_before_finish).with_thresholds(
            config.skycua.frame_diff_threshold,
            config.skycua.repeat_coord_epsilon,
            config.skycua.max_escalations,
        );
        let safety = SafetyGate::from_config(&config.safety).unwrap();
        let client = SkyCuaClient::new(base_url, None).unwrap();
        let (bus, commands) = EventBus::new();
        let takeover_flag = actuator
            .takeover_flag
            .clone()
            .unwrap_or_else(|| Arc::new(AtomicBool::new(false)));
        let runner = EpisodeRunner::new(
            config,
            client,
            tracker,
            safety,
            FlightRecorder::noop(),
            bus.clone(),
            Box::new(capture),
            Box::new(actuator),
            Box::new(window),
            Arc::clone(&takeover_flag),
        );
        (runner, commands, takeover_flag, bus)
    }

    fn test_config() -> AppConfig {
        let mut config = AppConfig::default();
        config.skycua.max_steps = 10;
        config.safety.capture_hide_ui_ms = 0;
        config.safety.confirm_timeout_secs = 1;
        config
    }

    #[test]
    fn episode_state_wire_names_are_stable() {
        assert_eq!(EpisodeState::Idle.as_str(), "idle");
        assert_eq!(EpisodeState::FastActing.as_str(), "fast_acting");
        assert_eq!(EpisodeState::SlowThinking.as_str(), "slow_thinking");
        assert_eq!(EpisodeState::ConfirmRequired.as_str(), "confirm_required");
        assert_eq!(EpisodeState::PausedTakeover.as_str(), "paused_takeover");
        assert_eq!(EpisodeState::Completed.as_str(), "completed");
        assert_eq!(EpisodeState::Error.as_str(), "error");
    }

    #[tokio::test]
    async fn happy_path_executes_before_recording_and_restores_capture_ui() {
        let replies = vec![
            Reply::new(vec![click(0.2, 0.2)], None, RouteName::Fast),
            Reply::new(vec![click(0.4, 0.4)], None, RouteName::Fast),
            Reply::terminal(RouteName::Fast),
        ];
        let (url, recorded, server) = spawn_mock_server(replies).await;
        let capture = MockCapture::new(vec![10; 64]);
        let events = Arc::clone(&capture.events);
        let window = MockWindow {
            events: Arc::clone(&events),
        };
        let actuator = MockActuator::default();
        let calls = Arc::clone(&actuator.calls);
        let (mut runner, mut commands, _, _) =
            make_runner(url, test_config(), capture, actuator, window);

        let outcome = runner
            .run_single_episode("click through three steps".to_string(), None, &mut commands)
            .await
            .unwrap();
        server.abort();
        assert_eq!(outcome, EpisodeOutcome::Completed);
        assert_eq!(calls.lock().unwrap().len(), 2);
        assert_eq!(runner.tracker.len(), 2);
        assert_eq!(
            *events.lock().unwrap(),
            vec![
                "hide", "capture", "restore", "hide", "capture", "restore", "hide", "capture",
                "restore"
            ]
        );

        let requests = recorded.lock().unwrap();
        assert_eq!(requests.len(), 3);
        for (index, request) in requests.iter().enumerate() {
            assert_eq!(request.metadata.version, 1);
            assert_eq!(request.metadata.step, index as u32);
            assert_eq!(request.metadata.observation.image, "current");
            assert_eq!(request.metadata.profile, "default");
            assert_eq!(request.metadata.history.len(), index);
            assert_eq!(request.metadata.history_frames.len(), index);
            assert!(request
                .raw
                .windows(b"name=\"current\"".len())
                .any(|window| window == b"name=\"current\""));
        }
        assert!(requests[1]
            .raw
            .windows(b"name=\"history_0\"".len())
            .any(|window| window == b"name=\"history_0\""));
    }

    #[tokio::test]
    async fn capture_failure_still_restores_window() {
        let (url, _, server) = spawn_mock_server(Vec::new()).await;
        let mut capture = MockCapture::new(vec![10; 64]);
        capture.fail = true;
        let events = Arc::clone(&capture.events);
        let window = MockWindow {
            events: Arc::clone(&events),
        };
        let (mut runner, mut commands, _, _) =
            make_runner(url, test_config(), capture, MockActuator::default(), window);
        let result = runner
            .run_single_episode("capture fails".to_string(), None, &mut commands)
            .await;
        server.abort();
        assert!(result.is_err());
        assert_eq!(*events.lock().unwrap(), vec!["hide", "capture", "restore"]);
        assert_eq!(runner.snapshot().state, EpisodeState::Error);
    }

    #[tokio::test]
    async fn identical_frames_escalate_to_native_and_slow_thinking() {
        let second = Reply::terminal(RouteName::Native).delayed(Duration::from_millis(1_100));
        let replies = vec![
            Reply::new(vec![click(0.5, 0.5)], None, RouteName::Fast),
            second,
        ];
        let (url, recorded, server) = spawn_mock_server(replies).await;
        let capture = MockCapture::new(vec![10; 64]);
        let window = MockWindow {
            events: Arc::clone(&capture.events),
        };
        let (mut runner, mut commands, _, bus) =
            make_runner(url, test_config(), capture, MockActuator::default(), window);
        let mut events = bus.subscribe();
        let outcome = runner
            .run_single_episode("stall test".to_string(), None, &mut commands)
            .await
            .unwrap();
        server.abort();
        assert_eq!(outcome, EpisodeOutcome::Completed);
        assert_eq!(runner.snapshot().last_route, Some(RouteName::Native));
        let requests = recorded.lock().unwrap();
        assert!(requests.len() >= 2);
        assert!(requests[1].metadata.routing.stall_detected);
        assert!(requests[1].metadata.routing.same_frame_count >= 1);
        assert_eq!(requests[1].metadata.context["screen_unchanged"], true);
        drop(requests);
        let mut saw_slow_thinking = false;
        while let Ok(event) = events.try_recv() {
            if let AppEvent::EpisodeStateChanged { state, .. } = event {
                saw_slow_thinking |= state == EpisodeState::SlowThinking.as_str();
            }
        }
        assert!(saw_slow_thinking);
    }

    #[tokio::test]
    async fn watch_only_never_actuates_or_populates_history() {
        let replies = vec![
            Reply::new(vec![click(0.5, 0.5)], None, RouteName::Fast),
            Reply::terminal(RouteName::Fast),
        ];
        let (url, recorded, server) = spawn_mock_server(replies).await;
        let capture = MockCapture::new(vec![10; 64]);
        let window = MockWindow {
            events: Arc::clone(&capture.events),
        };
        let actuator = MockActuator::default();
        let calls = Arc::clone(&actuator.calls);
        let mut config = test_config();
        config.safety.watch_only = true;
        let (mut runner, mut commands, _, _) = make_runner(url, config, capture, actuator, window);
        let outcome = runner
            .run_single_episode("dry run".to_string(), None, &mut commands)
            .await
            .unwrap();
        server.abort();
        assert_eq!(outcome, EpisodeOutcome::Completed);
        assert!(calls.lock().unwrap().is_empty());
        assert_eq!(runner.tracker.len(), 0);
        let requests = recorded.lock().unwrap();
        assert_eq!(requests.len(), 2);
        assert!(requests[1].metadata.history.is_empty());
        assert!(requests[1].metadata.history_frames.is_empty());
    }

    #[tokio::test]
    async fn set_mode_applies_to_the_next_request() {
        let replies = vec![
            Reply::new(vec![click(0.2, 0.2)], None, RouteName::Fast)
                .delayed(Duration::from_millis(300)),
            Reply::terminal(RouteName::Fast),
        ];
        let (url, recorded, server) = spawn_mock_server(replies).await;
        let capture = MockCapture::new(vec![10; 64]);
        let window = MockWindow {
            events: Arc::clone(&capture.events),
        };
        let (mut runner, mut commands, _, bus) =
            make_runner(url, test_config(), capture, MockActuator::default(), window);
        let task = tokio::spawn(async move {
            let result = runner
                .run_single_episode("mode test".to_string(), None, &mut commands)
                .await;
            (runner, result)
        });
        tokio::time::timeout(Duration::from_secs(1), async {
            while recorded.lock().unwrap().is_empty() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        bus.cmds_tx
            .send(AppCommand::SetMode {
                mode: SkyCuaMode::NativeThink,
            })
            .await
            .unwrap();
        let (_, result) = tokio::time::timeout(Duration::from_secs(2), task)
            .await
            .unwrap()
            .unwrap();
        server.abort();
        assert_eq!(result.unwrap(), EpisodeOutcome::Completed);
        let requests = recorded.lock().unwrap();
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[1].metadata.mode, SkyCuaMode::NativeThink);
        assert_eq!(requests[1].metadata.routing.max_slow_steps_per_ep, 0);
    }

    #[tokio::test]
    async fn takeover_cancels_inflight_request_within_one_hundred_ms() {
        let replies = vec![Reply::new(vec![click(0.5, 0.5)], None, RouteName::Fast)
            .delayed(Duration::from_secs(5))];
        let (url, recorded, server) = spawn_mock_server(replies).await;
        let capture = MockCapture::new(vec![10; 64]);
        let window = MockWindow {
            events: Arc::clone(&capture.events),
        };
        let actuator = MockActuator::default();
        let calls = Arc::clone(&actuator.calls);
        let (mut runner, mut commands, takeover_flag, bus) =
            make_runner(url, test_config(), capture, actuator, window);
        let status = runner.status_handle();
        let task = tokio::spawn(async move {
            let result = runner
                .run_single_episode("takeover test".to_string(), None, &mut commands)
                .await;
            (runner, result)
        });
        tokio::time::timeout(Duration::from_secs(1), async {
            while recorded.lock().unwrap().is_empty() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        let started = StdInstant::now();
        takeover_flag.store(true, Ordering::SeqCst);
        tokio::time::timeout(Duration::from_millis(100), async {
            loop {
                if status.read().unwrap().state == EpisodeState::PausedTakeover {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        })
        .await
        .unwrap();
        assert!(started.elapsed() < Duration::from_millis(100));
        bus.cmds_tx.send(AppCommand::Stop).await.unwrap();
        let (runner, result) = tokio::time::timeout(Duration::from_millis(200), task)
            .await
            .unwrap()
            .unwrap();
        server.abort();
        assert_eq!(result.unwrap(), EpisodeOutcome::Stopped);
        assert!(calls.lock().unwrap().is_empty());
        assert_eq!(runner.snapshot().state, EpisodeState::Idle);
    }

    #[tokio::test]
    async fn takeover_during_capture_hide_restores_ui_promptly() {
        let (url, _, server) = spawn_mock_server(Vec::new()).await;
        let capture = MockCapture::new(vec![10; 64]);
        let events = Arc::clone(&capture.events);
        let window = MockWindow {
            events: Arc::clone(&events),
        };
        let mut config = test_config();
        config.safety.capture_hide_ui_ms = 5_000;
        let (mut runner, mut commands, takeover_flag, bus) =
            make_runner(url, config, capture, MockActuator::default(), window);
        let status = runner.status_handle();
        let task = tokio::spawn(async move {
            let result = runner
                .run_single_episode("capture takeover".to_string(), None, &mut commands)
                .await;
            (runner, result)
        });
        tokio::time::timeout(Duration::from_secs(1), async {
            while events.lock().unwrap().is_empty() {
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        })
        .await
        .unwrap();
        takeover_flag.store(true, Ordering::SeqCst);
        tokio::time::timeout(Duration::from_millis(100), async {
            loop {
                if status.read().unwrap().state == EpisodeState::PausedTakeover
                    && events.lock().unwrap().len() >= 2
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(*events.lock().unwrap(), vec!["hide", "restore"]);
        bus.cmds_tx.send(AppCommand::Stop).await.unwrap();
        let (_, result) = tokio::time::timeout(Duration::from_millis(200), task)
            .await
            .unwrap()
            .unwrap();
        server.abort();
        assert_eq!(result.unwrap(), EpisodeOutcome::Stopped);
    }

    #[tokio::test]
    async fn resume_continues_multi_action_turn_without_duplicate_input() {
        let replies = vec![
            Reply::new(
                vec![click(0.1, 0.1), click(0.2, 0.2)],
                None,
                RouteName::Fast,
            ),
            Reply::terminal(RouteName::Fast),
        ];
        let (url, recorded, server) = spawn_mock_server(replies).await;
        let capture = MockCapture::new(vec![10; 64]);
        let window = MockWindow {
            events: Arc::clone(&capture.events),
        };
        let takeover_flag = Arc::new(AtomicBool::new(false));
        let actuator = MockActuator {
            calls: Arc::new(Mutex::new(Vec::new())),
            takeover_flag: Some(Arc::clone(&takeover_flag)),
        };
        let calls = Arc::clone(&actuator.calls);
        let (mut runner, mut commands, _, bus) =
            make_runner(url, test_config(), capture, actuator, window);
        let status = runner.status_handle();
        let task = tokio::spawn(async move {
            let result = runner
                .run_single_episode("multi-action pause".to_string(), None, &mut commands)
                .await;
            (runner, result)
        });
        tokio::time::timeout(Duration::from_secs(1), async {
            loop {
                if status.read().unwrap().state == EpisodeState::PausedTakeover {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(calls.lock().unwrap().len(), 1);
        bus.cmds_tx.send(AppCommand::Resume).await.unwrap();
        let (runner, result) = tokio::time::timeout(Duration::from_secs(2), task)
            .await
            .unwrap()
            .unwrap();
        server.abort();
        assert_eq!(result.unwrap(), EpisodeOutcome::Completed);
        let executed = calls.lock().unwrap();
        assert_eq!(executed.len(), 2);
        assert_eq!(executed[0].point, Some([0.1, 0.1]));
        assert_eq!(executed[1].point, Some([0.2, 0.2]));
        drop(executed);
        assert_eq!(runner.tracker.len(), 1);
        let requests = recorded.lock().unwrap();
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[1].metadata.history.len(), 1);
    }

    #[tokio::test]
    async fn update_goal_preserves_history_and_changes_next_task() {
        let replies = vec![
            Reply::new(vec![click(0.2, 0.2)], None, RouteName::Fast),
            Reply::new(vec![click(0.4, 0.4)], None, RouteName::Fast)
                .delayed(Duration::from_millis(500)),
            Reply::terminal(RouteName::Fast),
        ];
        let (url, recorded, server) = spawn_mock_server(replies).await;
        let capture = MockCapture::new(vec![10; 64]);
        let window = MockWindow {
            events: Arc::clone(&capture.events),
        };
        let actuator = MockActuator::default();
        let calls = Arc::clone(&actuator.calls);
        let (mut runner, mut commands, _, bus) =
            make_runner(url, test_config(), capture, actuator, window);
        let task = tokio::spawn(async move {
            let result = runner
                .run_single_episode("original goal".to_string(), None, &mut commands)
                .await;
            (runner, result)
        });
        tokio::time::timeout(Duration::from_secs(1), async {
            while calls.lock().unwrap().is_empty() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        bus.cmds_tx
            .send(AppCommand::UpdateGoal {
                goal: "updated goal".to_string(),
            })
            .await
            .unwrap();
        let (runner, result) = tokio::time::timeout(Duration::from_secs(2), task)
            .await
            .unwrap()
            .unwrap();
        server.abort();
        assert_eq!(result.unwrap(), EpisodeOutcome::Completed);
        let requests = recorded.lock().unwrap();
        assert_eq!(requests.len(), 3);
        assert_eq!(requests[0].metadata.task, "original goal");
        let last = &requests[2];
        assert_eq!(last.metadata.task, "updated goal");
        assert_eq!(last.metadata.history.len(), 2);
        assert_eq!(last.metadata.history_frames.len(), 2);
        assert_eq!(runner.tracker.len(), 2);
    }

    #[derive(Clone)]
    struct TimedCapture {
        capture_times: Arc<Mutex<Vec<StdInstant>>>,
        luma: Vec<u8>,
    }

    impl ScreenCapture for TimedCapture {
        fn capture_active_monitor(&mut self) -> anyhow::Result<CapturedFrame> {
            self.capture_times.lock().unwrap().push(StdInstant::now());
            Ok(CapturedFrame {
                png_bytes: test_png(),
                luma_thumb: self.luma.clone(),
                geometry: MonitorGeometry {
                    origin_x: 0,
                    origin_y: 0,
                    width: 1,
                    height: 1,
                    scale_factor: 1.0,
                },
            })
        }
    }

    #[derive(Clone)]
    struct TimedActuator {
        execute_times: Arc<Mutex<Vec<StdInstant>>>,
    }

    impl InputActuator for TimedActuator {
        fn execute(
            &mut self,
            _action: &AtomicAction,
            _geom: MonitorGeometry,
        ) -> anyhow::Result<()> {
            self.execute_times.lock().unwrap().push(StdInstant::now());
            Ok(())
        }
    }

    #[tokio::test]
    async fn post_action_settle_waits_between_steps() {
        let replies = vec![
            Reply::new(vec![click(0.2, 0.2)], None, RouteName::Fast),
            Reply::terminal(RouteName::Fast),
        ];
        let (url, _recorded, server) = spawn_mock_server(replies).await;
        let capture_times = Arc::new(Mutex::new(Vec::new()));
        let execute_times = Arc::new(Mutex::new(Vec::new()));
        let capture = TimedCapture {
            capture_times: Arc::clone(&capture_times),
            luma: vec![10; 64],
        };
        let actuator = TimedActuator {
            execute_times: Arc::clone(&execute_times),
        };
        let window = MockWindow {
            events: Arc::new(Mutex::new(Vec::new())),
        };
        let config = test_config();
        let tracker = RoutingTracker::new(config.skycua.verify_before_finish).with_thresholds(
            config.skycua.frame_diff_threshold,
            config.skycua.repeat_coord_epsilon,
            config.skycua.max_escalations,
        );
        let safety = SafetyGate::from_config(&config.safety).unwrap();
        let client = SkyCuaClient::new(url, None).unwrap();
        let (bus, mut commands) = EventBus::new();
        let takeover_flag = Arc::new(AtomicBool::new(false));
        let mut runner = EpisodeRunner::new(
            config,
            client,
            tracker,
            safety,
            FlightRecorder::noop(),
            bus,
            Box::new(capture),
            Box::new(actuator),
            Box::new(window),
            takeover_flag,
        )
        .with_post_action_settle(Duration::from_millis(60));

        let outcome = runner
            .run_single_episode("settle test".to_string(), None, &mut commands)
            .await
            .unwrap();
        server.abort();
        assert_eq!(outcome, EpisodeOutcome::Completed);
        let executes = execute_times.lock().unwrap();
        let captures = capture_times.lock().unwrap();
        assert_eq!(executes.len(), 1);
        assert_eq!(captures.len(), 2);
        let gap = captures[1].duration_since(executes[0]);
        assert!(
            gap >= Duration::from_millis(50),
            "expected >= 50 ms paint settle between step 0 actuation and step 1 capture, got {gap:?}"
        );
    }

    #[tokio::test]
    async fn takeover_preempts_post_action_settle_within_one_hundred_ms() {
        let replies = vec![
            Reply::new(vec![click(0.5, 0.5)], None, RouteName::Fast),
            Reply::terminal(RouteName::Fast),
        ];
        let (url, recorded, server) = spawn_mock_server(replies).await;
        let capture = MockCapture::new(vec![10; 64]);
        let window = MockWindow {
            events: Arc::new(Mutex::new(Vec::new())),
        };
        let actuator = MockActuator::default();
        let calls = Arc::clone(&actuator.calls);
        let (runner, mut commands, takeover_flag, bus) =
            make_runner(url, test_config(), capture, actuator, window);
        let mut runner = runner.with_post_action_settle(Duration::from_millis(2_000));
        let status = runner.status_handle();
        let task = tokio::spawn(async move {
            let result = runner
                .run_single_episode("settle takeover".to_string(), None, &mut commands)
                .await;
            (runner, result)
        });
        // Wait until step 0's action has been actuated: the runner is now
        // inside the 2000 ms settle window.
        tokio::time::timeout(Duration::from_secs(1), async {
            while calls.lock().unwrap().is_empty() {
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        })
        .await
        .unwrap();
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert_ne!(
            status.read().unwrap().state,
            EpisodeState::PausedTakeover,
            "the 2 s settle window must still be running before the takeover"
        );
        let started = StdInstant::now();
        takeover_flag.store(true, Ordering::SeqCst);
        tokio::time::timeout(Duration::from_millis(100), async {
            loop {
                if status.read().unwrap().state == EpisodeState::PausedTakeover {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        })
        .await
        .unwrap();
        assert!(started.elapsed() < Duration::from_millis(100));
        // The settle was preempted, so step 1 never captured or actuated.
        assert_eq!(calls.lock().unwrap().len(), 1);
        assert_eq!(recorded.lock().unwrap().len(), 1);
        bus.cmds_tx.send(AppCommand::Stop).await.unwrap();
        let (_, result) = tokio::time::timeout(Duration::from_millis(200), task)
            .await
            .unwrap()
            .unwrap();
        server.abort();
        assert_eq!(result.unwrap(), EpisodeOutcome::Stopped);
    }
}
