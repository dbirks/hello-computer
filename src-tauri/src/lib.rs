use std::{error::Error, io::Write as _, time::Duration};

#[cfg(target_os = "linux")]
use std::sync::Arc;

use anyhow::{anyhow, Result};
#[cfg(target_os = "linux")]
use hello_core::{
    config::{resolve_env_secret, AppConfig},
    core::{
        loop_runner::EpisodeRunner, recorder::FlightRecorder, routing::RoutingTracker,
        safety::SafetyGate, skycua::SkyCuaClient,
    },
    platform::linux::{
        set_overlay_tree_click_through, set_window_tree_input_rect, X11InputActuator,
        X11ScreenCapture, X11TakeoverWatcher,
    },
};
use hello_core::{
    core::{
        bus::{AppCommand, AppEvent, EventBus},
        skycua::SkyCuaMode,
    },
    platform::WindowControl,
};
use serde_json::{json, Value};
use tauri::{
    App, AppHandle, Emitter, LogicalPosition, LogicalSize, Manager, PhysicalPosition, PhysicalSize,
    State, WebviewWindow,
};
use tokio::sync::{broadcast, mpsc};

const PILL_WIDTH: u32 = 468;
const PILL_COLLAPSED_HEIGHT: u32 = 56;
const PILL_EXPANDED_HEIGHT: u32 = 96;

/// Command-line overrides for the desktop binary.
#[derive(Debug, Clone, Default)]
pub struct CliOptions {
    pub spike_exit_secs: Option<u64>,
    pub run_goal: Option<String>,
    pub skycua_url: Option<String>,
    pub mode: Option<SkyCuaMode>,
    pub trace: Option<String>,
    pub watch_only: bool,
    pub exit_on_complete: bool,
    pub max_secs: Option<u64>,
}

/// State shared with the frontend IPC commands.
#[derive(Clone)]
pub struct AppState {
    pub bus: EventBus,
    pub sentinel_mode: bool,
}

/// Holds the command receiver until the episode runner is attached.
pub struct CommandReceiverState {
    receiver: std::sync::Mutex<Option<mpsc::Receiver<AppCommand>>>,
}

impl CommandReceiverState {
    pub fn new(receiver: mpsc::Receiver<AppCommand>) -> Self {
        Self {
            receiver: std::sync::Mutex::new(Some(receiver)),
        }
    }

    pub fn take(&self) -> Option<mpsc::Receiver<AppCommand>> {
        match self.receiver.lock() {
            Ok(mut receiver) => receiver.take(),
            Err(_) => None,
        }
    }
}

const OVERLAY_WINDOW_TITLES: &[&str] = &["hello-computer-overlay", "hello-computer overlay"];
const PILL_WINDOW_TITLES: &[&str] = &["hello-computer-pill", "hello-computer pill"];

/// Tauri-backed capture exclusion for the core episode runner.
#[derive(Clone)]
pub struct TauriWindowControl {
    app: AppHandle,
    pill_position: LogicalPosition<f64>,
}

impl TauriWindowControl {
    pub fn new(app: AppHandle, pill_position: LogicalPosition<f64>) -> Self {
        Self { app, pill_position }
    }

    fn window(&self, label: &str) -> Result<WebviewWindow> {
        self.app
            .get_webview_window(label)
            .ok_or_else(|| anyhow!("window `{label}` not found"))
    }
}

impl WindowControl for TauriWindowControl {
    fn hide_for_capture(&self) -> Result<()> {
        let pill = self.window("pill")?;
        let overlay = self.window("overlay")?;
        pill.hide()
            .map_err(|error| anyhow!("failed to hide pill for capture: {error}"))?;
        overlay
            .hide()
            .map_err(|error| anyhow!("failed to hide overlay for capture: {error}"))?;
        Ok(())
    }

    fn restore_after_capture(&self) -> Result<()> {
        let pill = self.window("pill")?;
        let overlay = self.window("overlay")?;
        // Showing the pill must not take focus away from the target app, and
        // re-asserting its position + input shape prevents Openbox / WebKit2GTK
        // from shifting it or leaving an invisible 200px click-swallowing zone.
        pill.show()
            .map_err(|error| anyhow!("failed to restore pill: {error}"))?;
        let _ = pill.set_position(self.pill_position);
        // The overlay must be mapped before Linux click-through is changed.
        overlay
            .show()
            .map_err(|error| anyhow!("failed to restore overlay: {error}"))?;
        overlay
            .set_ignore_cursor_events(true)
            .map_err(|error| anyhow!("failed to restore overlay click-through: {error}"))?;
        #[cfg(target_os = "linux")]
        refresh_linux_window_shapes(PILL_COLLAPSED_HEIGHT as u16);
        Ok(())
    }
}

#[cfg(target_os = "linux")]
fn refresh_linux_window_shapes(pill_height: u16) {
    let apply = move || {
        if let Err(error) =
            set_window_tree_input_rect(PILL_WINDOW_TITLES, PILL_WIDTH as u16, pill_height)
        {
            tracing::debug!(%error, "XShape pill input-rect refresh skipped");
        }
        if let Err(error) = set_overlay_tree_click_through(OVERLAY_WINDOW_TITLES) {
            tracing::debug!(%error, "XShape overlay click-through refresh skipped");
        }
    };
    apply();
    // Re-apply shortly after show/map so reparenting WMs (e.g. Openbox) that
    // create or remap their frame asynchronously also get the clipped INPUT shape.
    let _refresh_task = tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_millis(30)).await;
        apply();
    });
}

fn setup(app: &mut App, options: CliOptions) -> std::result::Result<(), Box<dyn Error>> {
    let pill = app
        .get_webview_window("pill")
        .ok_or("pill window not found")?;
    let overlay = app
        .get_webview_window("overlay")
        .ok_or("overlay window not found")?;
    let debug = app
        .get_webview_window("debug")
        .ok_or("debug window not found")?;

    let monitor = app.primary_monitor()?.ok_or("primary monitor not found")?;
    let monitor_size = monitor.size();
    let monitor_position = monitor.position();
    let scale_factor = monitor.scale_factor();
    let scale_factor = if scale_factor.is_finite() && scale_factor > 0.0 {
        scale_factor
    } else {
        1.0
    };
    let monitor_width = (f64::from(monitor_size.width) / scale_factor).round() as i32;
    let origin_x = (f64::from(monitor_position.x) / scale_factor).round() as i32;
    let origin_y = (f64::from(monitor_position.y) / scale_factor).round() as i32;
    let pill_x = origin_x + (monitor_width - PILL_WIDTH as i32) / 2;

    let pill_position = LogicalPosition::new(f64::from(pill_x), f64::from(origin_y) + 14.0);

    // Do not call set_focus here: the pill must never take keyboard focus.
    let _ = pill.set_min_size(Some(LogicalSize::new(1.0, 1.0)));
    let _ = pill.set_size(LogicalSize::new(
        f64::from(PILL_WIDTH),
        f64::from(PILL_COLLAPSED_HEIGHT),
    ));
    pill.set_position(pill_position)?;
    #[cfg(target_os = "linux")]
    if let Err(error) = set_window_tree_input_rect(
        PILL_WINDOW_TITLES,
        PILL_WIDTH as u16,
        PILL_COLLAPSED_HEIGHT as u16,
    ) {
        tracing::debug!(%error, "initial XShape pill input-rect skipped");
    }

    overlay.set_size(PhysicalSize::new(monitor_size.width, monitor_size.height))?;
    overlay.set_position(PhysicalPosition::new(
        monitor_position.x,
        monitor_position.y,
    ))?;
    // Linux/GTK requires show/map before set_ignore_cursor_events. Keep this
    // order in both initial setup and capture restoration.
    overlay.show()?;
    overlay.set_ignore_cursor_events(true)?;
    #[cfg(target_os = "linux")]
    if let Err(error) = set_overlay_tree_click_through(OVERLAY_WINDOW_TITLES) {
        tracing::debug!(%error, "initial XShape overlay click-through skipped");
    }

    // The debug window stays hidden during normal use, but the spike must
    // instantiate and map all three windows for the Xvfb smoke test.
    if options.spike_exit_secs.is_some() {
        debug.show()?;
    }

    let sentinel_mode = std::env::var("HELLO_COMPUTER_TEST_SENTINEL").as_deref() == Ok("1");
    let (bus, command_rx) = EventBus::new();
    let app_handle = app.handle().clone();
    app.manage(AppState {
        bus: bus.clone(),
        sentinel_mode,
    });
    app.manage(CommandReceiverState::new(command_rx));
    app_handle.emit("sentinel-mode", &json!({ "sentinel": sentinel_mode }))?;

    let events = bus.subscribe();
    let event_app = app_handle.clone();
    let _event_forwarder = tauri::async_runtime::spawn(async move {
        forward_app_events(events, event_app).await;
    });

    if options.exit_on_complete && options.spike_exit_secs.is_none() {
        let exit_events = bus.subscribe();
        let exit_app = app_handle.clone();
        let _exit_watcher = tauri::async_runtime::spawn(async move {
            watch_episode_exit(exit_events, exit_app).await;
        });
    }

    #[cfg(target_os = "linux")]
    {
        if options.spike_exit_secs.is_none() {
            let mut config = load_app_config(&options)?;
            // Give the compositor time to finish unmapping both capture-excluded
            // windows before the X11 root-window grab.
            config.safety.capture_hide_ui_ms = config.safety.capture_hide_ui_ms.max(50);
            let command_rx = app
                .state::<CommandReceiverState>()
                .inner()
                .take()
                .ok_or("episode command receiver is unavailable")?;
            let run_goal = options.run_goal.clone();
            let mode = options.mode;
            let error_bus = bus.clone();
            let error_mode = config.skycua.default_mode;
            let episode_app = app_handle.clone();
            let _episode_task = tauri::async_runtime::spawn(async move {
                if let Err(error) = run_episode(
                    config,
                    run_goal,
                    mode,
                    bus,
                    command_rx,
                    episode_app,
                    pill_position,
                )
                .await
                {
                    let detail = episode_error_detail(&error);
                    tracing::warn!(%detail, "episode runner failed");
                    error_bus.emit(AppEvent::EpisodeStateChanged {
                        episode_id: None,
                        state: "error".to_string(),
                        mode: error_mode,
                        detail: Some(detail),
                    });
                }
            });
        }
    }

    if let Some(seconds) = options.spike_exit_secs {
        let spike_app = app_handle.clone();
        let _spike_timer = tauri::async_runtime::spawn(async move {
            tokio::time::sleep(Duration::from_secs(seconds)).await;
            match verify_spike(&spike_app) {
                Ok(()) => {
                    println!("SPIKE_OK");
                    if let Err(error) = std::io::stdout().flush() {
                        eprintln!("failed to flush SPIKE_OK: {error}");
                    }
                    spike_app.exit(0);
                }
                Err(error) => {
                    eprintln!("SPIKE_ERROR: {error}");
                    spike_app.exit(1);
                }
            }
        });
    }

    if let Some(seconds) = options.max_secs {
        let timeout_app = app_handle.clone();
        let _timeout_task = tauri::async_runtime::spawn(async move {
            tokio::time::sleep(Duration::from_secs(seconds)).await;
            exit_with_marker(&timeout_app, "EPISODE_TIMEOUT", 1);
        });
    }

    Ok(())
}

fn emit_app_event(app: &AppHandle, event: &AppEvent) {
    if let Err(error) = app.emit("hello-event", event) {
        tracing::warn!(%error, "failed to forward application event");
    }
}

async fn forward_app_events(mut events: broadcast::Receiver<AppEvent>, app: AppHandle) {
    loop {
        match events.recv().await {
            Ok(event) => emit_app_event(&app, &event),
            Err(broadcast::error::RecvError::Lagged(skipped)) => {
                tracing::warn!(skipped, "application event receiver lagged");
            }
            Err(broadcast::error::RecvError::Closed) => break,
        }
    }
}

async fn watch_episode_exit(mut events: broadcast::Receiver<AppEvent>, app: AppHandle) {
    let mut episode_started = false;
    loop {
        let event = match events.recv().await {
            Ok(event) => event,
            Err(broadcast::error::RecvError::Lagged(skipped)) => {
                tracing::warn!(skipped, "episode exit receiver lagged");
                continue;
            }
            Err(broadcast::error::RecvError::Closed) => break,
        };
        if let AppEvent::EpisodeStateChanged {
            episode_id,
            state,
            detail,
            ..
        } = event
        {
            // An episode id is assigned only when StartTask begins an episode.
            if episode_id.is_some() {
                episode_started = true;
            }
            // Initialization errors must also fail a CI run, but completed and
            // takeover events before StartTask must not exit the application.
            if state != "error" && !episode_started {
                continue;
            }
            match state.as_str() {
                "completed" | "paused_takeover" => {
                    // Let the recorder flush the terminal event before exiting.
                    tokio::time::sleep(Duration::from_millis(150)).await;
                    exit_with_marker(&app, &format!("EPISODE_DONE:{state}"), 0);
                    return;
                }
                "error" => {
                    let detail = detail.unwrap_or_else(|| "unknown episode error".to_string());
                    exit_with_marker(&app, &format!("EPISODE_ERROR:{detail}"), 1);
                    return;
                }
                _ => {}
            }
        }
    }
}

fn exit_with_marker(app: &AppHandle, marker: &str, code: i32) {
    println!("{marker}");
    if let Err(error) = std::io::stdout().flush() {
        eprintln!("failed to flush episode output: {error}");
        app.exit(1);
        return;
    }
    app.exit(code);
}

#[cfg(target_os = "linux")]
fn load_app_config(options: &CliOptions) -> Result<AppConfig> {
    let mut config = AppConfig::load_default()?;
    if let Some(url) = &options.skycua_url {
        config.skycua.base_url = url.clone();
    }
    if let Some(mode) = options.mode {
        config.skycua.default_mode = mode;
    }
    if let Some(trace) = &options.trace {
        config.recorder.output_path = trace.clone();
    }
    if options.watch_only {
        config.safety.watch_only = true;
    }
    config.validate()?;
    Ok(config)
}

#[cfg(target_os = "linux")]
async fn run_episode(
    config: AppConfig,
    run_goal: Option<String>,
    mode: Option<SkyCuaMode>,
    bus: EventBus,
    command_rx: mpsc::Receiver<AppCommand>,
    app: AppHandle,
    pill_position: LogicalPosition<f64>,
) -> Result<()> {
    let client = SkyCuaClient::new(
        config.skycua.base_url.clone(),
        resolve_env_secret(&config.skycua.api_key_env),
    )?;
    let tracker = RoutingTracker::new(config.skycua.verify_before_finish).with_thresholds(
        config.skycua.frame_diff_threshold,
        config.skycua.repeat_coord_epsilon,
        config.skycua.max_escalations,
    );
    let safety = SafetyGate::from_config(&config.safety)?;
    let recorder = if config.recorder.output_path.is_empty() {
        FlightRecorder::noop()
    } else {
        FlightRecorder::open(config.recorder.output_path.as_str())?
    };

    // Record TakeoverDetected directly from the event bus so the flight
    // recorder captures the exact millisecond the watcher detects physical
    // input, independent of any in-flight HTTP step.
    let mut takeover_events = bus.subscribe();
    let takeover_recorder = recorder.clone();
    let _takeover_log_task = tauri::async_runtime::spawn(async move {
        loop {
            match takeover_events.recv().await {
                Ok(event @ AppEvent::TakeoverDetected { .. }) => {
                    let _ = takeover_recorder.record_event(&event);
                }
                Ok(_) => {}
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    });

    // Each backend owns its own X11 connection; the watcher and actuator share
    // only the synthetic-pointer filter and takeover latch.
    let capture = X11ScreenCapture::new()?;
    let mut watcher = X11TakeoverWatcher::new(
        bus.clone(),
        config.safety.takeover_mouse_px,
        config.safety.double_esc_abort,
    );
    watcher.start()?;
    let takeover_flag = watcher.takeover_flag();
    let watcher = Arc::new(watcher);
    let actuator = X11InputActuator::new(Some(Arc::clone(&watcher)))?;

    let mut runner = EpisodeRunner::new(
        config,
        client,
        tracker,
        safety,
        recorder,
        bus.clone(),
        Box::new(capture),
        Box::new(actuator),
        Box::new(TauriWindowControl::new(app, pill_position)),
        takeover_flag,
    )
    .with_post_action_settle(Duration::from_millis(120));

    if let Some(goal) = run_goal {
        // Allow all three WebViews to map and render before the first grab.
        tokio::time::sleep(Duration::from_millis(400)).await;
        bus.cmds_tx
            .send(AppCommand::StartTask { goal, mode })
            .await
            .map_err(|_| anyhow!("failed to queue initial episode"))?;
    }
    runner.run_command_loop(command_rx).await;
    Ok(())
}

#[cfg(target_os = "linux")]
fn episode_error_detail(error: &anyhow::Error) -> String {
    let message = format!("{error:#}");
    let lowercase = message.to_ascii_lowercase();
    let sensitive = lowercase.contains("://")
        || lowercase.contains("localhost")
        || lowercase.contains(".ts.net")
        || lowercase.contains(".internal")
        || lowercase.contains(".local")
        || lowercase.contains("api_key")
        || lowercase.contains("apikey")
        || lowercase.contains("api-key")
        || lowercase.contains("authorization")
        || lowercase.contains("bearer ")
        || lowercase.contains("password")
        || lowercase.contains("passwd")
        || lowercase.contains("secret")
        || lowercase.contains("token")
        || lowercase.contains("cookie");
    if sensitive {
        "Episode runner failed (sensitive diagnostic suppressed)".to_string()
    } else {
        message
    }
}

fn verify_spike(app: &AppHandle) -> Result<()> {
    for label in ["pill", "overlay", "debug"] {
        let window = app
            .get_webview_window(label)
            .ok_or_else(|| anyhow!("missing `{label}` window"))?;
        let visible = window
            .is_visible()
            .map_err(|error| anyhow!("failed to inspect `{label}` window: {error}"))?;
        if !visible {
            return Err(anyhow!("`{label}` window is not visible"));
        }
    }

    let overlay = app
        .get_webview_window("overlay")
        .ok_or_else(|| anyhow!("missing `overlay` window"))?;
    overlay
        .set_ignore_cursor_events(true)
        .map_err(|error| anyhow!("failed to verify overlay click-through: {error}"))?;
    Ok(())
}

impl CliOptions {
    fn parse<I>(args: I) -> Result<Self>
    where
        I: IntoIterator<Item = String>,
    {
        let mut options = Self::default();
        let mut args = args.into_iter();
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--spike-exit-secs" => {
                    let value = next_cli_value(&mut args, "--spike-exit-secs")?;
                    options.spike_exit_secs = Some(parse_cli_u64(&value, "--spike-exit-secs")?);
                }
                "--run-goal" => {
                    options.run_goal = Some(next_cli_value(&mut args, "--run-goal")?);
                }
                "--skycua-url" => {
                    options.skycua_url = Some(next_cli_value(&mut args, "--skycua-url")?);
                }
                "--mode" => {
                    let value = next_cli_value(&mut args, "--mode")?;
                    options.mode = Some(parse_cli_mode(&value)?);
                }
                "--trace" => {
                    options.trace = Some(next_cli_value(&mut args, "--trace")?);
                }
                "--watch-only" => options.watch_only = true,
                "--exit-on-complete" => options.exit_on_complete = true,
                "--max-secs" => {
                    let value = next_cli_value(&mut args, "--max-secs")?;
                    options.max_secs = Some(parse_cli_u64(&value, "--max-secs")?);
                }
                _ => return Err(anyhow!("unrecognized argument `{arg}`")),
            }
        }
        Ok(options)
    }
}

fn next_cli_value<I>(args: &mut I, flag: &str) -> Result<String>
where
    I: Iterator<Item = String>,
{
    args.next()
        .ok_or_else(|| anyhow!("{flag} requires a value"))
}

fn parse_cli_u64(value: &str, flag: &str) -> Result<u64> {
    value
        .parse::<u64>()
        .map_err(|error| anyhow!("invalid {flag} value `{value}`: {error}"))
}

fn parse_cli_mode(value: &str) -> Result<SkyCuaMode> {
    match value {
        "dual" => Ok(SkyCuaMode::SkycuaDual),
        "fast" => Ok(SkyCuaMode::SkycuaFast),
        "think" => Ok(SkyCuaMode::NativeThink),
        "no_think" => Ok(SkyCuaMode::NativeNoThink),
        _ => Err(anyhow!(
            "invalid --mode value `{value}`; expected dual, fast, think, or no_think"
        )),
    }
}

fn init_tracing() {
    let filter = match tracing_subscriber::EnvFilter::try_from_default_env() {
        Ok(filter) => filter,
        Err(_) => tracing_subscriber::EnvFilter::new("info"),
    };
    let _ = tracing_subscriber::fmt().with_env_filter(filter).try_init();
}

fn command_window(app: &AppHandle, label: &str) -> std::result::Result<WebviewWindow, String> {
    app.get_webview_window(label)
        .ok_or_else(|| format!("window `{label}` not found"))
}

fn dispatch(state: &AppState, command: AppCommand) -> std::result::Result<(), String> {
    state
        .bus
        .cmds_tx
        .try_send(command)
        .map_err(|error| format!("could not queue application command: {error}"))
}

#[tauri::command]
fn start_task(
    state: State<'_, AppState>,
    goal: String,
    mode: Option<SkyCuaMode>,
) -> std::result::Result<(), String> {
    dispatch(state.inner(), AppCommand::StartTask { goal, mode })
}

#[tauri::command]
fn update_goal(state: State<'_, AppState>, goal: String) -> std::result::Result<(), String> {
    dispatch(state.inner(), AppCommand::UpdateGoal { goal })
}

#[tauri::command]
fn set_mode(state: State<'_, AppState>, mode: SkyCuaMode) -> std::result::Result<(), String> {
    dispatch(state.inner(), AppCommand::SetMode { mode })
}

#[tauri::command]
fn pause_task(state: State<'_, AppState>) -> std::result::Result<(), String> {
    dispatch(state.inner(), AppCommand::Pause)
}

#[tauri::command]
fn resume_task(state: State<'_, AppState>) -> std::result::Result<(), String> {
    dispatch(state.inner(), AppCommand::Resume)
}

#[tauri::command]
fn stop_task(state: State<'_, AppState>) -> std::result::Result<(), String> {
    dispatch(state.inner(), AppCommand::Stop)
}

#[tauri::command]
fn confirm_decision(state: State<'_, AppState>, approved: bool) -> std::result::Result<(), String> {
    dispatch(state.inner(), AppCommand::ConfirmDecision { approved })
}

#[tauri::command]
fn set_watch_only(state: State<'_, AppState>, enabled: bool) -> std::result::Result<(), String> {
    dispatch(state.inner(), AppCommand::SetWatchOnly { enabled })
}

#[tauri::command]
fn toggle_voice_live(state: State<'_, AppState>, enabled: bool) -> std::result::Result<(), String> {
    dispatch(state.inner(), AppCommand::ToggleVoiceLive { enabled })
}

#[tauri::command]
fn toggle_tts(state: State<'_, AppState>, enabled: bool) -> std::result::Result<(), String> {
    dispatch(state.inner(), AppCommand::ToggleTts { enabled })
}

#[tauri::command]
fn toggle_debug_window(app: AppHandle) -> std::result::Result<(), String> {
    let debug = command_window(&app, "debug")?;
    if debug.is_visible().map_err(|error| error.to_string())? {
        debug.hide().map_err(|error| error.to_string())?;
    } else {
        debug.show().map_err(|error| error.to_string())?;
    }
    Ok(())
}

#[tauri::command]
fn resize_pill(app: AppHandle, expanded: bool) -> std::result::Result<(), String> {
    let pill = command_window(&app, "pill")?;
    let height = if expanded {
        PILL_EXPANDED_HEIGHT
    } else {
        PILL_COLLAPSED_HEIGHT
    };
    pill.set_size(LogicalSize::new(f64::from(PILL_WIDTH), f64::from(height)))
        .map_err(|error| error.to_string())?;
    #[cfg(target_os = "linux")]
    let _ = set_window_tree_input_rect(PILL_WINDOW_TITLES, PILL_WIDTH as u16, height as u16);
    Ok(())
}

#[tauri::command]
fn get_runtime_flags(state: State<'_, AppState>) -> Value {
    json!({
        "sentinel": state.inner().sentinel_mode,
        "watch_only": false,
        "voice_live": false,
        "mode": "skycua_dual",
    })
}

/// Build and run the three-window Tauri application.
pub fn run() -> Result<()> {
    init_tracing();
    let options = CliOptions::parse(std::env::args().skip(1))?;

    tauri::Builder::default()
        .setup(move |app| setup(app, options))
        .invoke_handler(tauri::generate_handler![
            start_task,
            update_goal,
            set_mode,
            pause_task,
            resume_task,
            stop_task,
            confirm_decision,
            set_watch_only,
            toggle_voice_live,
            toggle_tts,
            toggle_debug_window,
            resize_pill,
            get_runtime_flags,
        ])
        .run(tauri::generate_context!())
        .map_err(|error| anyhow!("Tauri runtime failed: {error}"))
}
