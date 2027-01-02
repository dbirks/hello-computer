//! Headless CLI for `hello-computer` v3 (`cargo run -p hello-core --bin hello_cli`).
//!
//! Developer + E2E / Layer 4 harness entry point. The runtime commands use
//! the same event bus and episode runner as the desktop application.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Context;
use clap::{Parser, Subcommand, ValueEnum};
use serde::Serialize;

use hello_core::config::{resolve_env_secret, AppConfig};
use hello_core::core::bus::{AppCommand, AppEvent, EventBus};
use hello_core::core::loop_runner::{EpisodeOutcome, EpisodeRunner, EpisodeState};
use hello_core::core::recorder::{summarize, FlightRecorder, TraceRecord, TraceSummary};
use hello_core::core::routing::RoutingTracker;
use hello_core::core::safety::{SafetyDecision, SafetyGate};
use hello_core::core::skycua::{SkyCuaClient, SkyCuaDomain, SkyCuaMode};
use hello_core::core::voice::minicpm::{
    probe_and_replay_with_options, MiniCpmVoiceClient, PcmRingBuffer, WavReplaySource, UNIT_SAMPLES,
};
use hello_core::core::voice::{MiniCpmDialect, VoiceController};
use hello_core::platform::linux::{
    NoopWindowControl, X11InputActuator, X11ScreenCapture, X11TakeoverWatcher,
};
use tokio::sync::broadcast::error::{RecvError, TryRecvError};
use tokio::sync::{mpsc, Mutex};

#[derive(Debug, Parser)]
#[command(name = "hello_cli", version, about = "Headless hello-computer v3 CLI")]
struct Cli {
    /// TOML config path; defaults to `AppConfig::load_default()`.
    #[arg(long, global = true, value_name = "PATH")]
    config: Option<PathBuf>,
    /// Override `config.skycua.base_url`.
    #[arg(long, global = true, value_name = "URL")]
    skycua_url: Option<String>,
    /// Override `config.voice.minicpm_ws_url`.
    #[arg(long, global = true, value_name = "URL")]
    minicpm_ws_url: Option<String>,
    /// Override `config.recorder.output_path`.
    #[arg(long, global = true, value_name = "PATH")]
    trace: Option<PathBuf>,
    /// Force dry-run mode (`safety.watch_only = true`).
    #[arg(long, global = true)]
    watch_only: bool,
    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Probe `GET /readyz` on the SkyCUA server; exit 0 only when ready.
    ProbeSkycua,
    /// Report platform capabilities and config validity as JSON.
    Doctor,
    /// Evaluate one action against the deterministic safety gate.
    CheckSafety {
        #[arg(long, value_enum)]
        kind: SafetyKind,
        #[arg(long)]
        value: String,
    },
    /// Run one goal through the real SkyCUA episode loop.
    RunGoal {
        #[arg(long)]
        goal: String,
        #[arg(long, value_enum)]
        mode: Option<CliMode>,
        #[arg(long, value_enum)]
        domain: Option<CliDomain>,
        #[arg(long, value_name = "N")]
        max_steps: Option<u32>,
        #[arg(long, default_value_t = 45, value_name = "N")]
        max_secs: u64,
        /// Explicitly permit actuation on the host desktop (unsafe outside a sandbox).
        #[arg(long)]
        allow_host_desktop: bool,
    },
    /// Probe MiniCPM-o 5.5 and replay a WAV fixture.
    ProbeMinicpm {
        #[arg(
            long,
            default_value = "eval/audio_fixtures/request-01-af_heart.wav",
            value_name = "PATH"
        )]
        wav: PathBuf,
        #[arg(long, value_enum, default_value = "openbmb")]
        dialect: CliDialect,
        #[arg(long, default_value_t = 3, value_name = "N")]
        drain_secs: u64,
        /// Skip the bearer token for an unauthenticated endpoint.
        #[arg(long)]
        no_auth: bool,
    },
    /// Connect MiniCPM-o and the SkyCUA command loop on one event bus.
    RunVoiceE2e {
        #[arg(long, value_name = "PATH")]
        wav: Option<PathBuf>,
        #[arg(long, value_enum, default_value = "openbmb")]
        dialect: CliDialect,
        #[arg(long, default_value_t = 18, value_name = "N")]
        max_secs: u64,
        /// Explicitly permit actuation on the host desktop (unsafe outside a sandbox).
        #[arg(long)]
        allow_host_desktop: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
#[value(rename_all = "snake_case")]
enum CliMode {
    Dual,
    Fast,
    Think,
    NoThink,
}

impl CliMode {
    fn to_sky_cua_mode(self) -> SkyCuaMode {
        match self {
            Self::Dual => SkyCuaMode::SkycuaDual,
            Self::Fast => SkyCuaMode::SkycuaFast,
            Self::Think => SkyCuaMode::NativeThink,
            Self::NoThink => SkyCuaMode::NativeNoThink,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
#[value(rename_all = "snake_case")]
enum CliDomain {
    Desktop,
    Browser,
    Mobile,
}

impl CliDomain {
    fn to_sky_cua_domain(self) -> SkyCuaDomain {
        match self {
            Self::Desktop => SkyCuaDomain::Desktop,
            Self::Browser => SkyCuaDomain::Browser,
            Self::Mobile => SkyCuaDomain::Mobile,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
#[value(rename_all = "snake_case")]
enum CliDialect {
    Openbmb,
    Openai,
}

impl CliDialect {
    fn to_minicpm_dialect(self) -> MiniCpmDialect {
        match self {
            Self::Openbmb => MiniCpmDialect::OpenbmbFcDuplex,
            Self::Openai => MiniCpmDialect::OpenaiCompat,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
#[value(rename_all = "snake_case")]
enum SafetyKind {
    Click,
    Hotkey,
    Type,
}

#[derive(Debug, Serialize)]
struct ProbeReport {
    ok: bool,
    ready: bool,
    backend: String,
    supported_modes: Vec<SkyCuaMode>,
    protocol_version: Option<u32>,
    roundtrip_ms: u64,
}

impl ProbeReport {
    fn not_ready(roundtrip_ms: u64) -> Self {
        Self {
            ok: false,
            ready: false,
            backend: String::new(),
            supported_modes: Vec::new(),
            protocol_version: None,
            roundtrip_ms,
        }
    }
}

#[derive(Debug, Serialize)]
struct DoctorReport {
    ok: bool,
    config_valid: bool,
    config_error: Option<String>,
    display: bool,
    wayland_display: bool,
    display_server: &'static str,
    hello_sandbox: bool,
    xdotool_in_path: bool,
    watch_only: bool,
    skycua_base_url: Option<String>,
    minicpm_ws_url: Option<String>,
}

/// Mask values of sensitive query parameters (`token`, `api_key`, `key`,
/// `auth`, `password`, `secret`, ...) anywhere in `text`, e.g. URLs or
/// error strings. Never use this to *unmask* anything; display only.
fn redact_sensitive_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(idx) = rest.find(['?', '&']) {
        out.push_str(&rest[..=idx]);
        rest = &rest[idx + 1..];
        let end = rest.find(['&', ' ', '\n', '"', '\'']).unwrap_or(rest.len());
        let (pair, tail) = rest.split_at(end);
        match pair.split_once('=') {
            Some((key, _)) if is_sensitive_key(key) => {
                out.push_str(key);
                out.push_str("=***");
            }
            _ => out.push_str(pair),
        }
        rest = tail;
    }
    out.push_str(rest);
    out
}

fn redact_url(url: &str) -> String {
    redact_sensitive_text(url)
}

fn is_sensitive_key(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    [
        "token",
        "api_key",
        "apikey",
        "key",
        "auth",
        "authorization",
        "password",
        "passwd",
        "secret",
        "access_token",
        "bearer",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

fn env_present(name: &str) -> bool {
    std::env::var(name)
        .map(|v| !v.trim().is_empty())
        .unwrap_or(false)
}

fn is_sandbox() -> bool {
    std::env::var("HELLO_SANDBOX")
        .map(|v| v.trim() == "1")
        .unwrap_or(false)
}

#[cfg(unix)]
fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path)
        .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

#[cfg(not(unix))]
fn is_executable(path: &Path) -> bool {
    path.is_file()
}

fn find_in_path(name: &str) -> bool {
    let Some(paths) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&paths)
        .map(|dir| dir.join(name))
        .any(|path| is_executable(&path))
}

fn load_config(cli: &Cli) -> anyhow::Result<AppConfig> {
    let mut cfg = match &cli.config {
        Some(path) => AppConfig::load_from_path(path)?,
        None => AppConfig::load_default()?,
    };
    if let Some(url) = &cli.skycua_url {
        cfg.skycua.base_url = url.clone();
    }
    if let Some(url) = &cli.minicpm_ws_url {
        cfg.voice.minicpm_ws_url = url.clone();
    }
    if let Some(path) = &cli.trace {
        cfg.recorder.output_path = path.to_string_lossy().into_owned();
    }
    if cli.watch_only {
        cfg.safety.watch_only = true;
    }
    cfg.validate()?;
    Ok(cfg)
}

/// Probe `GET /readyz`. Returns the report plus an optional redacted
/// error message; never includes bearer tokens or raw sensitive URLs.
async fn probe_readyz(
    base_url: &str,
    bearer_token: Option<String>,
) -> (ProbeReport, Option<String>) {
    let start = Instant::now();
    let elapsed_ms = || start.elapsed().as_millis() as u64;
    let client = match SkyCuaClient::new(base_url, bearer_token) {
        Ok(client) => client,
        Err(err) => {
            return (
                ProbeReport::not_ready(elapsed_ms()),
                Some(redact_sensitive_text(&err.to_string())),
            );
        }
    };
    match client.readyz().await {
        Ok(resp) => (
            ProbeReport {
                ok: resp.ready,
                ready: resp.ready,
                backend: resp.backend,
                supported_modes: resp.supported_modes,
                protocol_version: resp.protocol_version,
                roundtrip_ms: elapsed_ms(),
            },
            None,
        ),
        Err(err) => (
            ProbeReport::not_ready(elapsed_ms()),
            Some(redact_sensitive_text(&err.to_string())),
        ),
    }
}

fn doctor_report(cfg: Option<&AppConfig>, config_error: Option<String>) -> DoctorReport {
    let display = env_present("DISPLAY");
    let wayland_display = env_present("WAYLAND_DISPLAY");
    let display_server = if wayland_display {
        "wayland"
    } else if display {
        "x11"
    } else {
        "none"
    };
    DoctorReport {
        ok: cfg.is_some(),
        config_valid: cfg.is_some(),
        config_error,
        display,
        wayland_display,
        display_server,
        hello_sandbox: is_sandbox(),
        xdotool_in_path: find_in_path("xdotool"),
        watch_only: cfg.is_some_and(|c| c.safety.watch_only),
        skycua_base_url: cfg.map(|c| redact_url(&c.skycua.base_url)),
        minicpm_ws_url: cfg.map(|c| redact_url(&c.voice.minicpm_ws_url)),
    }
}

fn evaluate_safety(
    cfg: &AppConfig,
    kind: SafetyKind,
    value: &str,
) -> anyhow::Result<SafetyDecision> {
    let gate = SafetyGate::from_config(&cfg.safety).context("building safety gate")?;
    Ok(match kind {
        SafetyKind::Click => gate.check_target_click(value),
        SafetyKind::Hotkey => gate.check_hotkey(value),
        SafetyKind::Type => gate.check_typed_text(value),
    })
}

#[derive(Debug, Serialize)]
struct RunGoalReport {
    ok: bool,
    outcome: String,
    steps: usize,
    fast_steps: usize,
    native_steps: usize,
    stalls: usize,
    takeover_detected: bool,
    median_rtt_ms: u64,
    p95_rtt_ms: u64,
}

#[derive(Debug, Serialize)]
struct MiniCpmProbeOutput {
    ok: bool,
    session_id: Option<String>,
    dialect: MiniCpmDialect,
    units_sent: u64,
    tool_calls: u32,
    text_replies: usize,
    max_tick_stall_ms: u64,
}

impl MiniCpmProbeOutput {
    fn failed(dialect: CliDialect) -> Self {
        Self {
            ok: false,
            session_id: None,
            dialect: dialect.to_minicpm_dialect(),
            units_sent: 0,
            tool_calls: 0,
            text_replies: 0,
            max_tick_stall_ms: 0,
        }
    }
}

#[derive(Debug, Serialize)]
struct VoiceE2eReport {
    ok: bool,
    voice_events: usize,
    steps_executed: usize,
    episodes_completed: usize,
}

#[derive(Debug, Clone, Default)]
struct VoiceRunStats {
    voice_events: usize,
    steps_executed: usize,
    episodes_completed: usize,
}

struct Wave2Output {
    value: serde_json::Value,
    ok: bool,
    error: Option<String>,
}

fn wave2_output<T: Serialize>(report: &T, ok: bool) -> anyhow::Result<Wave2Output> {
    Ok(Wave2Output {
        value: serde_json::to_value(report)?,
        ok,
        error: None,
    })
}

#[derive(Debug, thiserror::Error)]
#[error(
    "refusing host-desktop actuation; set HELLO_SANDBOX=1 or pass --allow-host-desktop explicitly"
)]
struct SandboxGuardError;

fn require_sandbox(allow_host: bool) -> anyhow::Result<()> {
    if !allow_host && !is_sandbox() {
        return Err(SandboxGuardError.into());
    }
    Ok(())
}

fn stop_x11_watcher(watcher: &mut Arc<X11TakeoverWatcher>) {
    if let Some(inner) = Arc::get_mut(watcher) {
        inner.stop();
    } else {
        tracing::warn!("X11 takeover watcher is still shared; cannot join it cleanly");
    }
}

#[derive(Default)]
struct RunEventLog {
    events: Vec<AppEvent>,
    episode_states: BTreeMap<String, usize>,
    takeover_events: usize,
}

impl RunEventLog {
    fn push(&mut self, event: AppEvent) {
        match &event {
            AppEvent::EpisodeStateChanged { state, .. } => {
                *self.episode_states.entry(state.clone()).or_insert(0) += 1;
            }
            AppEvent::TakeoverDetected { .. } => self.takeover_events += 1,
            _ => {}
        }
        self.events.push(event);
    }

    fn finish(self) -> (TraceSummary, bool, bool) {
        let Self {
            events,
            episode_states,
            takeover_events,
        } = self;
        let paused_takeover = episode_states
            .get(EpisodeState::PausedTakeover.as_str())
            .copied()
            .unwrap_or(0)
            > 0;
        let takeover_detected = takeover_events > 0 || paused_takeover;
        // Timestamps are irrelevant to the aggregate telemetry calculation.
        let records = events
            .into_iter()
            .map(|event| TraceRecord { ts_ms: 0, event })
            .collect::<Vec<_>>();
        (summarize(&records), paused_takeover, takeover_detected)
    }
}

fn build_episode_runner(
    cfg: &AppConfig,
    bus: EventBus,
    trace_enabled: bool,
) -> anyhow::Result<(EpisodeRunner, Arc<X11TakeoverWatcher>)> {
    let recorder = if trace_enabled {
        FlightRecorder::open(Path::new(&cfg.recorder.output_path))
            .context("opening flight recorder")?
    } else {
        FlightRecorder::noop()
    };
    let client = SkyCuaClient::new(
        cfg.skycua.base_url.clone(),
        resolve_env_secret(&cfg.skycua.api_key_env),
    )
    .context("building SkyCUA client")?;
    let tracker = RoutingTracker::new(cfg.skycua.verify_before_finish).with_thresholds(
        cfg.skycua.frame_diff_threshold,
        cfg.skycua.repeat_coord_epsilon,
        cfg.skycua.max_escalations,
    );
    let safety = SafetyGate::from_config(&cfg.safety).context("building safety gate")?;
    let capture = X11ScreenCapture::new().context("connecting X11 screen capture")?;

    let mut watcher = X11TakeoverWatcher::new(
        bus.clone(),
        cfg.safety.takeover_mouse_px,
        cfg.safety.double_esc_abort,
    );
    // The watcher must be started before it is shared with the actuator.
    watcher.start().context("starting X11 takeover watcher")?;
    let takeover_flag = watcher.takeover_flag();
    let watcher = Arc::new(watcher);
    let actuator = X11InputActuator::new(Some(Arc::clone(&watcher)))
        .context("connecting X11 input actuator")?;
    let runner = EpisodeRunner::new(
        cfg.clone(),
        client,
        tracker,
        safety,
        recorder,
        bus,
        Box::new(capture),
        Box::new(actuator),
        Box::new(NoopWindowControl::new()),
        takeover_flag,
    );
    Ok((runner, watcher))
}

async fn wait_for_paused_takeover(flag: &AtomicBool) {
    while !flag.load(Ordering::Acquire) {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn execute_run_goal(
    cli: &Cli,
    goal: String,
    mode: Option<CliMode>,
    domain: Option<CliDomain>,
    max_steps: Option<u32>,
    max_secs: u64,
    allow_host_desktop: bool,
) -> anyhow::Result<RunGoalReport> {
    require_sandbox(allow_host_desktop)?;
    let mut cfg = load_config(cli)?;
    let mode_override = mode.map(CliMode::to_sky_cua_mode);
    if let Some(mode) = mode_override {
        cfg.skycua.default_mode = mode;
    }
    if let Some(domain) = domain {
        cfg.skycua.default_domain = domain.to_sky_cua_domain();
    }
    if let Some(max_steps) = max_steps {
        cfg.skycua.max_steps = max_steps;
    }
    cfg.validate().context("validating run-goal overrides")?;

    let (bus, mut cmds_rx) = EventBus::new();
    let mut events_rx = bus.subscribe();
    let (mut runner, mut watcher) = build_episode_runner(&cfg, bus.clone(), cli.trace.is_some())?;
    // Use the runner's latch as well as the state event: it remains visible
    // even if a broadcast receiver falls behind during a busy episode.
    let paused_flag = runner.takeover_flag.clone();
    let collector_paused_flag = Arc::clone(&paused_flag);
    let collector = tokio::spawn(async move {
        let mut log = RunEventLog::default();
        loop {
            match events_rx.recv().await {
                Ok(event) => {
                    if matches!(
                        &event,
                        AppEvent::EpisodeStateChanged { state, .. }
                            if state == "paused_takeover"
                    ) {
                        collector_paused_flag.store(true, Ordering::Release);
                    }
                    log.push(event);
                }
                Err(RecvError::Lagged(_)) => continue,
                Err(RecvError::Closed) => break,
            }
        }
        log
    });

    let run_result = tokio::time::timeout(Duration::from_secs(max_secs), async {
        tokio::select! {
            biased;
            result = runner.run_single_episode(goal, mode_override, &mut cmds_rx) => Some(result),
            _ = wait_for_paused_takeover(&paused_flag) => None,
        }
    })
    .await;
    let snapshot = runner.snapshot();
    drop(runner);
    stop_x11_watcher(&mut watcher);
    drop(watcher);
    // Closing every event sender lets the collector finish without a shared
    // mutex or a detached subscriber task.
    drop(bus);
    let log = collector.await.context("event collector task failed")?;
    let (trace, paused_event, takeover_detected) = log.finish();
    let paused_takeover = paused_event || snapshot.state == EpisodeState::PausedTakeover;

    let (outcome, ok) = match run_result {
        Ok(Some(Ok(EpisodeOutcome::Completed))) => ("completed", true),
        Ok(Some(Ok(EpisodeOutcome::Paused))) if paused_takeover => ("paused_takeover", true),
        Ok(Some(Ok(EpisodeOutcome::Paused))) => ("paused", false),
        Ok(Some(Ok(EpisodeOutcome::Stopped))) => ("stopped", false),
        Ok(Some(Ok(EpisodeOutcome::Error))) => ("error", false),
        Ok(Some(Ok(EpisodeOutcome::NeedsUser))) => ("needs_user", false),
        Ok(Some(Ok(EpisodeOutcome::MaxSteps))) => ("max_steps", false),
        Ok(Some(Err(_))) => {
            // Do not include endpoint URLs, credentials, or response bodies in logs.
            tracing::warn!("SkyCUA episode failed");
            ("error", false)
        }
        Ok(None) => ("paused_takeover", true),
        Err(_) => ("timeout", false),
    };

    Ok(RunGoalReport {
        ok,
        outcome: outcome.to_string(),
        steps: trace.total_steps,
        fast_steps: trace.fast_steps,
        native_steps: trace.native_steps,
        stalls: trace.stall_events,
        takeover_detected,
        median_rtt_ms: trace.median_rtt_ms,
        p95_rtt_ms: trace.p95_rtt_ms,
    })
}

async fn execute_probe_minicpm(
    cli: &Cli,
    wav: &Path,
    dialect: CliDialect,
    drain_secs: u64,
    no_auth: bool,
) -> anyhow::Result<MiniCpmProbeOutput> {
    let cfg = load_config(cli)?;
    let bearer_token = if no_auth {
        None
    } else {
        resolve_env_secret(&cfg.voice.minicpm_api_key_env)
    };
    let source = WavReplaySource::from_wav_file(wav).context("opening WAV replay source")?;
    let (bus, _cmds_rx) = EventBus::new();
    let report = probe_and_replay_with_options(
        cfg.voice.minicpm_ws_url.clone(),
        bearer_token,
        dialect.to_minicpm_dialect(),
        source,
        None,
        bus,
        Duration::from_secs(drain_secs),
    )
    .await
    .context("MiniCPM probe failed")?;
    let text_replies = report.text_replies.len();
    Ok(MiniCpmProbeOutput {
        ok: report.connected,
        session_id: report.session_id,
        dialect: report.dialect,
        units_sent: report.units_sent,
        tool_calls: report.tool_calls,
        text_replies,
        max_tick_stall_ms: report.max_tick_stall_ms,
    })
}

async fn handle_voice_event(
    event: AppEvent,
    voice: &Arc<Mutex<MiniCpmVoiceClient>>,
    stats: &Arc<Mutex<VoiceRunStats>>,
) {
    let should_notify = match &event {
        AppEvent::EpisodeStateChanged { state, .. } => {
            matches!(state.as_str(), "completed" | "paused_takeover" | "error")
        }
        AppEvent::TakeoverDetected { .. } | AppEvent::SafetyConfirmRequested { .. } => true,
        _ => false,
    };
    if should_notify {
        let result = voice.lock().await.notify_cua_event(&event).await;
        if result.is_err() {
            tracing::warn!("MiniCPM CUA notification failed");
        }
    }

    let mut stats = stats.lock().await;
    match event {
        AppEvent::StepTelemetry { .. } => stats.steps_executed += 1,
        AppEvent::VoiceEvent { .. } => stats.voice_events += 1,
        AppEvent::EpisodeStateChanged { state, .. } if state == "completed" => {
            stats.episodes_completed += 1;
        }
        _ => {}
    }
}

async fn execute_voice_e2e(
    cli: &Cli,
    wav: Option<&Path>,
    dialect: CliDialect,
    max_secs: u64,
    allow_host_desktop: bool,
) -> anyhow::Result<VoiceE2eReport> {
    require_sandbox(allow_host_desktop)?;
    let cfg = load_config(cli)?;
    let mut audio_source = match wav {
        Some(path) => {
            Some(WavReplaySource::from_wav_file(path).context("opening WAV replay source")?)
        }
        None => None,
    };

    let (bus, cmds_rx) = EventBus::new();
    let (mut runner, mut watcher) = build_episode_runner(&cfg, bus.clone(), cli.trace.is_some())?;
    let voice = Arc::new(Mutex::new(MiniCpmVoiceClient::new(
        cfg.voice.minicpm_ws_url.clone(),
        resolve_env_secret(&cfg.voice.minicpm_api_key_env),
        dialect.to_minicpm_dialect(),
        "You are a concise Linux desktop companion. Answer in one short sentence or call a CUA tool.",
        bus.clone(),
        PcmRingBuffer::new(),
    )));
    let stats = Arc::new(Mutex::new(VoiceRunStats::default()));
    let mut events_rx = bus.subscribe();

    // There is exactly one command-loop consumer for this bus.
    let mut runner_task = tokio::spawn(async move {
        runner.run_command_loop(cmds_rx).await;
    });
    let (shutdown_tx, shutdown_rx) = mpsc::channel(1);
    let voice_for_events = Arc::clone(&voice);
    let stats_for_events = Arc::clone(&stats);
    let forwarding_task = tokio::spawn(async move {
        let mut shutdown_rx = shutdown_rx;
        loop {
            tokio::select! {
                biased;
                _ = shutdown_rx.recv() => {
                    // Drain events already queued before shutting down so the
                    // final episode state is not lost from the summary.
                    loop {
                        match events_rx.try_recv() {
                            Ok(event) => {
                                handle_voice_event(
                                    event,
                                    &voice_for_events,
                                    &stats_for_events,
                                )
                                .await;
                            }
                            Err(TryRecvError::Lagged(_)) => continue,
                            Err(TryRecvError::Empty) | Err(TryRecvError::Closed) => break,
                        }
                    }
                    break;
                }
                result = events_rx.recv() => {
                    match result {
                        Ok(event) => {
                            handle_voice_event(
                                event,
                                &voice_for_events,
                                &stats_for_events,
                            )
                            .await;
                        }
                        Err(RecvError::Lagged(_)) => continue,
                        Err(RecvError::Closed) => break,
                    }
                }
            }
        }
    });

    let start_result = voice.lock().await.start().await;
    if let Err(err) = start_result {
        runner_task.abort();
        let _ = runner_task.await;
        forwarding_task.abort();
        let _ = forwarding_task.await;
        stop_x11_watcher(&mut watcher);
        return Err(err);
    }

    let deadline = tokio::time::Instant::now() + Duration::from_secs(max_secs);
    while tokio::time::Instant::now() < deadline {
        if stats.lock().await.episodes_completed > 0 {
            break;
        }
        let chunk = match audio_source.as_mut() {
            Some(source) => source
                .next_chunk()
                .unwrap_or_else(|| vec![0.0_f32; UNIT_SAMPLES]),
            None => vec![0.0_f32; UNIT_SAMPLES],
        };
        voice.lock().await.submit_audio(chunk);
        let next_tick = tokio::time::Instant::now() + Duration::from_secs(1);
        tokio::time::sleep_until(std::cmp::min(next_tick, deadline)).await;
    }

    // Stop producing runner events first, then drain the forwarding subscriber
    // while the voice session can still accept the final notification.
    let _ = bus.cmds_tx.try_send(AppCommand::Stop);
    if tokio::time::timeout(Duration::from_millis(250), &mut runner_task)
        .await
        .is_err()
    {
        runner_task.abort();
    }
    let _ = runner_task.await;
    stop_x11_watcher(&mut watcher);
    drop(watcher);
    let _ = shutdown_tx.try_send(());
    let _ = forwarding_task.await;
    let stop_result = voice.lock().await.stop().await;
    drop(voice);
    drop(bus);
    stop_result?;

    let stats = stats.lock().await.clone();
    Ok(VoiceE2eReport {
        ok: true,
        voice_events: stats.voice_events,
        steps_executed: stats.steps_executed,
        episodes_completed: stats.episodes_completed,
    })
}

async fn execute_wave2_command(cli: &Cli, command: &Commands) -> anyhow::Result<Wave2Output> {
    match command {
        Commands::RunGoal {
            goal,
            mode,
            domain,
            max_steps,
            max_secs,
            allow_host_desktop,
        } => {
            let report = execute_run_goal(
                cli,
                goal.clone(),
                *mode,
                *domain,
                *max_steps,
                *max_secs,
                *allow_host_desktop,
            )
            .await?;
            let ok = report.ok;
            wave2_output(&report, ok)
        }
        Commands::ProbeMinicpm {
            wav,
            dialect,
            drain_secs,
            no_auth,
        } => {
            let (report, error) =
                match execute_probe_minicpm(cli, wav, *dialect, *drain_secs, *no_auth).await {
                    Ok(report) => (report, None),
                    Err(_) => (
                        MiniCpmProbeOutput::failed(*dialect),
                        Some("MiniCPM probe failed; details suppressed".to_string()),
                    ),
                };
            let ok = report.ok;
            let mut output = wave2_output(&report, ok)?;
            output.error = error;
            Ok(output)
        }
        Commands::RunVoiceE2e {
            wav,
            dialect,
            max_secs,
            allow_host_desktop,
        } => {
            let report = execute_voice_e2e(
                cli,
                wav.as_deref(),
                *dialect,
                *max_secs,
                *allow_host_desktop,
            )
            .await?;
            let ok = report.ok;
            wave2_output(&report, ok)
        }
        _ => anyhow::bail!("unsupported wave 2 command"),
    }
}

fn error_exit_code(error: &anyhow::Error) -> ExitCode {
    if error.downcast_ref::<SandboxGuardError>().is_some() {
        ExitCode::from(2)
    } else {
        ExitCode::FAILURE
    }
}

#[tokio::main]
async fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();
    let cli = Cli::parse();
    match &cli.command {
        Commands::ProbeSkycua => match load_config(&cli) {
            Ok(cfg) => {
                let token = resolve_env_secret(&cfg.skycua.api_key_env);
                let (report, err) = probe_readyz(&cfg.skycua.base_url, token).await;
                let mut value = match serde_json::to_value(&report) {
                    Ok(v) => v,
                    Err(err) => {
                        eprintln!("error: failed to serialize probe report: {err}");
                        return ExitCode::FAILURE;
                    }
                };
                if let Some(err) = err {
                    value["error"] = serde_json::Value::String(err);
                }
                println!(
                    "{}",
                    serde_json::to_string(&value).unwrap_or_else(|_| r#"{"ok":false}"#.into())
                );
                if report.ok {
                    ExitCode::SUCCESS
                } else {
                    ExitCode::FAILURE
                }
            }
            Err(err) => {
                let mut value = serde_json::to_value(ProbeReport::not_ready(0))
                    .unwrap_or_else(|_| serde_json::json!({"ok": false}));
                value["error"] = serde_json::Value::String(redact_sensitive_text(&err.to_string()));
                println!(
                    "{}",
                    serde_json::to_string(&value).unwrap_or_else(|_| r#"{"ok":false}"#.into())
                );
                ExitCode::FAILURE
            }
        },
        Commands::Doctor => {
            let (cfg, error) = match load_config(&cli) {
                Ok(cfg) => (Some(cfg), None),
                Err(err) => (None, Some(redact_sensitive_text(&err.to_string()))),
            };
            let report = doctor_report(cfg.as_ref(), error);
            match serde_json::to_string_pretty(&report) {
                Ok(json) => println!("{json}"),
                Err(err) => {
                    eprintln!("error: failed to serialize doctor report: {err}");
                    return ExitCode::FAILURE;
                }
            }
            if report.config_valid {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Commands::CheckSafety { kind, value } => match load_config(&cli) {
            Ok(cfg) => match evaluate_safety(&cfg, *kind, value.as_str()) {
                Ok(decision) => match serde_json::to_string(&decision) {
                    Ok(json) => {
                        println!("{json}");
                        ExitCode::SUCCESS
                    }
                    Err(err) => {
                        eprintln!("error: failed to serialize safety decision: {err}");
                        ExitCode::FAILURE
                    }
                },
                Err(err) => {
                    eprintln!("error: {err}");
                    ExitCode::FAILURE
                }
            },
            Err(err) => {
                eprintln!("error: {err}");
                ExitCode::FAILURE
            }
        },
        cmd @ (Commands::RunGoal { .. }
        | Commands::ProbeMinicpm { .. }
        | Commands::RunVoiceE2e { .. }) => match execute_wave2_command(&cli, cmd).await {
            Ok(output) => {
                if let Some(error) = output.error {
                    eprintln!("error: {error}");
                }
                match serde_json::to_string(&output.value) {
                    Ok(json) => println!("{json}"),
                    Err(err) => {
                        eprintln!("error: failed to serialize command report: {err}");
                        return ExitCode::FAILURE;
                    }
                }
                if output.ok {
                    ExitCode::SUCCESS
                } else {
                    ExitCode::FAILURE
                }
            }
            Err(err) => {
                let code = error_exit_code(&err);
                eprintln!("error: {}", redact_sensitive_text(&err.to_string()));
                code
            }
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    fn parse(args: &[&str]) -> Cli {
        Cli::try_parse_from(args).unwrap()
    }

    #[test]
    fn parses_probe_skycua_and_global_flags() {
        let cli = parse(&[
            "hello_cli",
            "--config",
            "/tmp/c.toml",
            "--skycua-url",
            "http://127.0.0.1:18000",
            "--minicpm-ws-url",
            "ws://127.0.0.1:18001/v1/realtime",
            "--trace",
            "/tmp/trace.jsonl",
            "--watch-only",
            "probe-skycua",
        ]);
        assert!(matches!(cli.command, Commands::ProbeSkycua));
        assert_eq!(cli.config.as_deref(), Some(Path::new("/tmp/c.toml")));
        assert_eq!(cli.skycua_url.as_deref(), Some("http://127.0.0.1:18000"));
        assert_eq!(
            cli.minicpm_ws_url.as_deref(),
            Some("ws://127.0.0.1:18001/v1/realtime")
        );
        assert_eq!(cli.trace.as_deref(), Some(Path::new("/tmp/trace.jsonl")));
        assert!(cli.watch_only);
    }

    #[test]
    fn parses_doctor() {
        assert!(matches!(
            parse(&["hello_cli", "doctor"]).command,
            Commands::Doctor
        ));
    }

    #[test]
    fn parses_check_safety_kinds() {
        for (kind_arg, expected) in [
            ("click", SafetyKind::Click),
            ("hotkey", SafetyKind::Hotkey),
            ("type", SafetyKind::Type),
        ] {
            let cli = parse(&[
                "hello_cli",
                "check-safety",
                "--kind",
                kind_arg,
                "--value",
                "Send button",
            ]);
            match cli.command {
                Commands::CheckSafety { kind, value } => {
                    assert_eq!(kind, expected);
                    assert_eq!(value, "Send button");
                }
                _ => panic!("expected CheckSafety"),
            }
        }
        assert!(Cli::try_parse_from([
            "hello_cli",
            "check-safety",
            "--kind",
            "bogus",
            "--value",
            "x"
        ])
        .is_err());
    }

    #[test]
    fn parses_run_goal_defaults_and_explicit_options() {
        let cli = parse(&["hello_cli", "run-goal", "--goal", "open mail"]);
        match cli.command {
            Commands::RunGoal {
                goal,
                mode,
                domain,
                max_steps,
                max_secs,
                allow_host_desktop,
            } => {
                assert_eq!(goal, "open mail");
                assert_eq!(mode, None);
                assert_eq!(domain, None);
                assert_eq!(max_steps, None);
                assert_eq!(max_secs, 45);
                assert!(!allow_host_desktop);
            }
            _ => panic!("expected RunGoal"),
        }
        let cli = parse(&[
            "hello_cli",
            "run-goal",
            "--goal",
            "g",
            "--mode",
            "no_think",
            "--domain",
            "mobile",
            "--max-steps",
            "7",
        ]);
        match cli.command {
            Commands::RunGoal {
                mode,
                domain,
                max_steps,
                ..
            } => {
                assert_eq!(mode, Some(CliMode::NoThink));
                assert_eq!(domain, Some(CliDomain::Mobile));
                assert_eq!(max_steps, Some(7));
            }
            _ => panic!("expected RunGoal"),
        }
    }

    #[test]
    fn parses_all_mode_and_domain_values_and_rejects_unknown() {
        for (arg, expected) in [
            ("dual", CliMode::Dual),
            ("fast", CliMode::Fast),
            ("think", CliMode::Think),
            ("no_think", CliMode::NoThink),
        ] {
            let cli = parse(&["hello_cli", "run-goal", "--goal", "g", "--mode", arg]);
            match cli.command {
                Commands::RunGoal { mode, .. } => assert_eq!(mode, Some(expected)),
                _ => panic!("expected RunGoal"),
            }
            assert_eq!(expected.to_sky_cua_mode(), {
                match expected {
                    CliMode::Dual => SkyCuaMode::SkycuaDual,
                    CliMode::Fast => SkyCuaMode::SkycuaFast,
                    CliMode::Think => SkyCuaMode::NativeThink,
                    CliMode::NoThink => SkyCuaMode::NativeNoThink,
                }
            });
        }
        for (arg, expected) in [
            ("desktop", CliDomain::Desktop),
            ("browser", CliDomain::Browser),
            ("mobile", CliDomain::Mobile),
        ] {
            let cli = parse(&["hello_cli", "run-goal", "--goal", "g", "--domain", arg]);
            match cli.command {
                Commands::RunGoal { domain, .. } => assert_eq!(domain, Some(expected)),
                _ => panic!("expected RunGoal"),
            }
        }
        assert!(
            Cli::try_parse_from(["hello_cli", "run-goal", "--goal", "g", "--mode", "bogus"])
                .is_err()
        );
        assert!(Cli::try_parse_from([
            "hello_cli",
            "run-goal",
            "--goal",
            "g",
            "--domain",
            "grounding"
        ])
        .is_err());
    }

    #[test]
    fn parses_probe_minicpm() {
        match parse(&["hello_cli", "probe-minicpm"]).command {
            Commands::ProbeMinicpm {
                wav,
                dialect,
                drain_secs,
                no_auth,
            } => {
                assert_eq!(
                    wav,
                    PathBuf::from("eval/audio_fixtures/request-01-af_heart.wav")
                );
                assert_eq!(dialect, CliDialect::Openbmb);
                assert_eq!(drain_secs, 3);
                assert!(!no_auth);
            }
            _ => panic!("expected ProbeMinicpm"),
        }
    }

    #[test]
    fn parses_run_voice_e2e_and_allow_host_desktop() {
        let cli = parse(&["hello_cli", "run-voice-e2e"]);
        match cli.command {
            Commands::RunVoiceE2e {
                wav,
                dialect,
                max_secs,
                allow_host_desktop,
            } => {
                assert_eq!(wav, None);
                assert_eq!(dialect, CliDialect::Openbmb);
                assert_eq!(max_secs, 18);
                assert!(!allow_host_desktop);
            }
            _ => panic!("expected RunVoiceE2e"),
        }

        let cli = parse(&[
            "hello_cli",
            "run-voice-e2e",
            "--wav",
            "/tmp/voice.wav",
            "--dialect",
            "openai",
            "--max-secs",
            "9",
            "--allow-host-desktop",
        ]);
        match cli.command {
            Commands::RunVoiceE2e {
                wav,
                dialect,
                max_secs,
                allow_host_desktop,
            } => {
                assert_eq!(wav, Some(PathBuf::from("/tmp/voice.wav")));
                assert_eq!(dialect, CliDialect::Openai);
                assert_eq!(max_secs, 9);
                assert!(allow_host_desktop);
            }
            _ => panic!("expected RunVoiceE2e"),
        }
    }

    #[test]
    fn parses_run_goal_allow_host_desktop() {
        let cli = parse(&[
            "hello_cli",
            "run-goal",
            "--goal",
            "g",
            "--allow-host-desktop",
        ]);
        assert!(matches!(
            cli.command,
            Commands::RunGoal {
                allow_host_desktop: true,
                ..
            }
        ));
    }

    #[test]
    fn parses_probe_minicpm_no_auth_and_options() {
        let cli = parse(&[
            "hello_cli",
            "probe-minicpm",
            "--wav",
            "/tmp/probe.wav",
            "--dialect",
            "openai",
            "--drain-secs",
            "7",
            "--no-auth",
        ]);
        match cli.command {
            Commands::ProbeMinicpm {
                wav,
                dialect,
                drain_secs,
                no_auth,
            } => {
                assert_eq!(wav, PathBuf::from("/tmp/probe.wav"));
                assert_eq!(dialect, CliDialect::Openai);
                assert_eq!(drain_secs, 7);
                assert!(no_auth);
            }
            _ => panic!("expected ProbeMinicpm"),
        }
    }

    #[test]
    fn redacts_sensitive_query_params_only() {
        assert_eq!(
            redact_url("ws://h:1/v1/realtime?model=minicpm-o-5-5&api_key=sekret&mode=omni"),
            "ws://h:1/v1/realtime?model=minicpm-o-5-5&api_key=***&mode=omni"
        );
        assert_eq!(redact_url("http://h:1/readyz"), "http://h:1/readyz");
        assert!(redact_sensitive_text("failed http://h/?token=abc").contains("token=***"));
    }

    #[test]
    fn evaluates_safety_decisions_from_default_config() {
        let cfg = AppConfig::default();
        assert!(matches!(
            evaluate_safety(&cfg, SafetyKind::Click, "Send button").unwrap(),
            SafetyDecision::Confirm { .. }
        ));
        assert!(matches!(
            evaluate_safety(&cfg, SafetyKind::Hotkey, "Ctrl+C").unwrap(),
            SafetyDecision::Allow
        ));
        assert!(matches!(
            evaluate_safety(&cfg, SafetyKind::Type, "rm -rf /tmp/foo").unwrap(),
            SafetyDecision::Deny { .. }
        ));
    }

    /// Serve exactly one `/readyz` request with `body`, returning its URL.
    async fn serve_readyz_once(body: &str) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let body = body.to_string();
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buf = Vec::new();
            let mut chunk = [0u8; 1024];
            loop {
                match stream.read(&mut chunk).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        buf.extend_from_slice(&chunk[..n]);
                        if buf.windows(4).any(|w| w == b"\r\n\r\n") {
                            break;
                        }
                    }
                }
            }
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(response.as_bytes()).await;
            let _ = stream.flush().await;
        });
        format!("http://{addr}")
    }

    #[tokio::test]
    async fn probe_readyz_reports_ready_server() {
        let url = serve_readyz_once(
            r#"{"ready":true,"status":"ok","backend":"skycua-27b","supported_modes":["skycua_fast","skycua_dual","native_think","native_no_think"],"protocol_version":1}"#,
        )
        .await;
        let (report, err) = probe_readyz(&url, None).await;
        assert!(err.is_none(), "unexpected error: {err:?}");
        assert!(report.ok && report.ready);
        assert_eq!(report.backend, "skycua-27b");
        assert_eq!(report.protocol_version, Some(1));
        assert_eq!(report.supported_modes.len(), 4);
        assert_eq!(
            serde_json::to_value(&report.supported_modes).unwrap(),
            serde_json::json!([
                "skycua_fast",
                "skycua_dual",
                "native_think",
                "native_no_think"
            ])
        );
    }

    #[tokio::test]
    async fn probe_readyz_reports_not_ready_server() {
        let url =
            serve_readyz_once(r#"{"ready":false,"status":"loading","backend":"skycua-27b"}"#).await;
        let (report, err) = probe_readyz(&url, None).await;
        assert!(err.is_none());
        assert!(!report.ok && !report.ready);
        assert_eq!(report.backend, "skycua-27b");
        assert_eq!(report.protocol_version, None);
    }

    #[tokio::test]
    async fn probe_readyz_reports_transport_error_without_panic() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        drop(listener);
        let (report, err) = probe_readyz(&format!("http://{addr}"), None).await;
        assert!(!report.ok);
        assert!(err.is_some());
    }
}
