use std::{error::Error, io::Write as _, time::Duration};

use anyhow::{anyhow, Result};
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

/// Tauri-backed capture exclusion for the core episode runner.
#[derive(Clone)]
pub struct TauriWindowControl {
    app: AppHandle,
}

impl TauriWindowControl {
    pub fn new(app: AppHandle) -> Self {
        Self { app }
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
        pill.show()
            .map_err(|error| anyhow!("failed to restore pill: {error}"))?;
        // The overlay must be mapped before Linux click-through is changed.
        overlay
            .show()
            .map_err(|error| anyhow!("failed to restore overlay: {error}"))?;
        overlay
            .set_ignore_cursor_events(true)
            .map_err(|error| anyhow!("failed to restore overlay click-through: {error}"))?;
        Ok(())
    }
}

fn setup(app: &mut App, spike_exit_secs: Option<u64>) -> std::result::Result<(), Box<dyn Error>> {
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

    // Do not call set_focus here: the pill must never take keyboard focus.
    pill.set_position(LogicalPosition::new(
        f64::from(pill_x),
        f64::from(origin_y) + 14.0,
    ))?;

    overlay.set_size(PhysicalSize::new(monitor_size.width, monitor_size.height))?;
    overlay.set_position(PhysicalPosition::new(
        monitor_position.x,
        monitor_position.y,
    ))?;
    // Linux/GTK requires show/map before set_ignore_cursor_events. Keep this
    // order in both initial setup and capture restoration.
    overlay.show()?;
    overlay.set_ignore_cursor_events(true)?;

    // The debug window stays hidden during normal use, but the spike must
    // instantiate and map all three windows for the Xvfb smoke test.
    if spike_exit_secs.is_some() {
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

    if let Some(seconds) = spike_exit_secs {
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

fn parse_spike_exit_secs() -> Result<Option<u64>> {
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--spike-exit-secs" {
            let value = args
                .next()
                .ok_or_else(|| anyhow!("--spike-exit-secs requires a value"))?;
            let seconds = value
                .parse::<u64>()
                .map_err(|error| anyhow!("invalid --spike-exit-secs value `{value}`: {error}"))?;
            return Ok(Some(seconds));
        }
    }
    Ok(None)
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
        .map_err(|error| error.to_string())
}

#[tauri::command]
fn get_runtime_flags(state: State<'_, AppState>) -> Value {
    json!({ "sentinel": state.inner().sentinel_mode })
}

/// Build and run the three-window Tauri application.
pub fn run() -> Result<()> {
    init_tracing();
    let spike_exit_secs = parse_spike_exit_secs()?;

    tauri::Builder::default()
        .setup(move |app| setup(app, spike_exit_secs))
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
