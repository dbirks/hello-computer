use anyhow::{anyhow, Context, Result};
use clap::{Parser, Subcommand};
#[cfg(feature = "audio")]
use hello_computer::capture::audio::{LiveAudioInput, LiveAudioOutput};
use hello_computer::{
    capture::{
        audio::WavAudioSource,
        screen::{build_frame_source, resolve_screen_backend},
        AudioSink, AudioSource, FrameSource, NullAudioSink, SilentAudioSource, StaticFrameSource,
    },
    config::{AppConfig, ScreenBackend},
    cua::{
        mcp_client::{run_doctor, McpTransport, MockMcpClient, StdioMcpClient},
        safety::{send_control_command, ControlCommand},
    },
    minicpm::client::{probe_endpoint, ProbeResult},
    runtime::{load_static_frame, run_companion, RuntimeOptions},
    ui::{ConfirmDecision, HeadlessPillUi, PillUi},
};
#[cfg(feature = "gui")]
use hello_computer::{
    cua::safety::KillSwitch,
    ui::{
        gtk_pill::{create_pill_channel, run_gtk_pill, DemoPillState, PillUserEvent},
        ConfirmPrompt, PillStatus,
    },
};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
#[cfg(feature = "gui")]
use tokio_util::sync::CancellationToken;
use tracing_subscriber::EnvFilter;

#[derive(Debug, Parser)]
#[command(
    name = "hello-computer",
    version,
    about = "Linux desktop companion over MiniCPM-o 5.5 and computer-use-linux"
)]
struct Cli {
    /// Path to TOML configuration file.
    #[arg(long, global = true)]
    config: Option<PathBuf>,

    /// Run without GTK4 pill UI (headless mode for Docker / tests).
    #[arg(long)]
    headless: bool,

    /// Run desktop readiness check via `computer-use-linux doctor`.
    #[arg(long)]
    doctor: bool,

    /// Probe the configured MiniCPM-o 5.5 WebSocket endpoint.
    #[arg(long)]
    probe_endpoint: bool,

    /// Optional path to save sanitized wire sample during --probe-endpoint.
    #[arg(long)]
    save_wire_sample: Option<PathBuf>,

    /// Replay a 16 kHz mono WAV fixture instead of live microphone audio.
    #[arg(long)]
    replay: Option<PathBuf>,

    /// Optional static image path to feed alongside --replay.
    #[arg(long)]
    frame: Option<PathBuf>,

    /// Override the configured MiniCPM WebSocket URL.
    #[arg(long)]
    ws_url: Option<String>,

    /// Override the JSONL trace output path.
    #[arg(long)]
    trace: Option<PathBuf>,

    /// Stop the runtime after this many seconds.
    #[arg(long)]
    max_secs: Option<u64>,

    /// Launch the GTK pill in a deterministic visual demo mode.
    #[arg(long)]
    demo_pill: bool,

    /// Show the amber confirmation banner in --demo-pill mode.
    #[arg(long)]
    demo_confirm: bool,

    /// Automatically close --demo-pill after this many seconds.
    #[arg(long, value_name = "SECS")]
    demo_exit_secs: Option<u64>,

    /// Run one duplex session instead of reconnecting indefinitely.
    #[arg(long)]
    once: bool,

    /// Override the local UNIX control socket path.
    #[arg(long)]
    control_socket: Option<PathBuf>,

    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Send an immediate abort command over the local UNIX control socket.
    Abort {
        /// Override the control socket path.
        #[arg(long)]
        socket: Option<PathBuf>,
    },
}

fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let cli = Cli::parse();
    validate_demo_flags(&cli)?;

    // The demo is deliberately handled before loading config or starting any
    // companion services: it needs only GTK and the local pill channel.
    if cli.demo_pill {
        #[cfg(not(feature = "gui"))]
        return Err(anyhow!(
            "--demo-pill requires the `gui` feature; rebuild with default features or --features gui"
        ));
        #[cfg(feature = "gui")]
        return run_demo_pill(&cli);
    }

    let mut cfg = AppConfig::load(cli.config.as_deref())?;

    // Fast-path kill switch: send the abort command over the UNIX control
    // socket and exit immediately, never touching GUI or audio init.
    if let Some(Command::Abort { socket }) = &cli.command {
        let sock_path = socket
            .clone()
            .or_else(|| cli.control_socket.clone())
            .unwrap_or_else(|| cfg.resolved_control_socket());
        tracing::info!(path = %sock_path.display(), "abort command requested");
        let runtime = new_tokio_runtime()?;
        return runtime.block_on(async move {
            send_control_command(&sock_path, ControlCommand::Abort)
                .await
                .with_context(|| {
                    format!(
                        "failed to send abort over control socket {}; \
                         is the daemon running?",
                        sock_path.display()
                    )
                })?;
            println!("abort sent to {}", sock_path.display());
            Ok(())
        });
    }

    apply_overrides(&cli, &mut cfg);
    cfg.validate()
        .context("invalid configuration after CLI overrides")?;

    if cli.doctor {
        let runtime = new_tokio_runtime()?;
        return runtime.block_on(run_doctor_command(&cfg));
    }
    if cli.probe_endpoint {
        let runtime = new_tokio_runtime()?;
        return runtime.block_on(run_probe_command(&cfg, cli.save_wire_sample.as_deref()));
    }

    let headless = cli.headless || cli.replay.is_some() || !cfg!(feature = "gui");
    tracing::info!(
        headless,
        probe = cli.probe_endpoint,
        tts = cfg.minicpm.tts_enabled,
        "hello-computer initialized"
    );
    if headless {
        return run_headless_companion(cli, cfg);
    }

    #[cfg(feature = "gui")]
    {
        run_gtk_companion(cli, cfg)
    }
    #[cfg(not(feature = "gui"))]
    {
        let _ = (cli, cfg);
        Err(anyhow!("GUI support is disabled"))
    }
}

fn validate_demo_flags(cli: &Cli) -> Result<()> {
    if !cli.demo_pill && (cli.demo_confirm || cli.demo_exit_secs.is_some()) {
        return Err(anyhow!(
            "--demo-confirm and --demo-exit-secs require --demo-pill"
        ));
    }
    if cli.demo_pill
        && (cli.headless
            || cli.doctor
            || cli.probe_endpoint
            || cli.replay.is_some()
            || cli.command.is_some())
    {
        return Err(anyhow!(
            "--demo-pill cannot be combined with headless or CLI runtime modes"
        ));
    }
    Ok(())
}

fn new_tokio_runtime() -> Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("failed to build Tokio runtime")
}

fn run_headless_companion(cli: Cli, cfg: AppConfig) -> Result<()> {
    let runtime = new_tokio_runtime()?;
    let ui: Arc<dyn PillUi> = Arc::new(HeadlessPillUi::new(ConfirmDecision::Denied));
    runtime.block_on(run_configured_companion(&cli, cfg, ui, true, None))
}

fn apply_overrides(cli: &Cli, cfg: &mut AppConfig) {
    if let Some(url) = cli.ws_url.as_deref() {
        cfg.minicpm.ws_url = url.to_owned();
    }
    if let Some(path) = cli.trace.as_ref() {
        cfg.trace.output_path = path.to_string_lossy().into_owned();
    }
    if let Some(path) = cli.control_socket.as_ref() {
        cfg.safety.control_socket = path.to_string_lossy().into_owned();
    }
}

fn runtime_options(cli: &Cli, headless: bool) -> RuntimeOptions {
    RuntimeOptions {
        headless,
        replay_wav: cli.replay.clone(),
        frame_path: cli.frame.clone(),
        max_duration_secs: cli.max_secs,
        single_session: cli.once || cli.replay.is_some(),
        kill_switch: None,
        shutdown: None,
    }
}

async fn static_frame_source(frame_path: Option<&Path>) -> Result<StaticFrameSource> {
    match frame_path {
        Some(path) => Ok(StaticFrameSource::new(load_static_frame(path).await?)),
        None => Ok(StaticFrameSource::blank(1280, 800)),
    }
}

async fn frame_source(cli: &Cli, cfg: &AppConfig) -> Result<Arc<dyn FrameSource>> {
    // An explicit frame is static; otherwise use the configured live X11,
    // grim, MCP screenshot, or mock backend in every companion mode.
    if cli.frame.is_some() {
        return Ok(Arc::new(static_frame_source(cli.frame.as_deref()).await?));
    }

    let backend = resolve_screen_backend(cfg.capture.screen_backend);
    let mcp: Arc<dyn McpTransport> = if backend == ScreenBackend::Mcp {
        Arc::new(
            StdioMcpClient::spawn(&cfg.cua.mcp_binary, cfg.cua.tool_timeout_ms)
                .await
                .with_context(|| {
                    format!(
                        "failed to spawn MCP screenshot client {}",
                        cfg.cua.mcp_binary
                    )
                })?,
        )
    } else {
        // build_frame_source ignores this transport for X11, grim, and mock.
        Arc::new(MockMcpClient::new())
    };
    Ok(build_frame_source(&cfg.capture, mcp)?)
}

#[cfg(feature = "audio")]
fn desktop_audio(cfg: &AppConfig) -> Result<(Arc<dyn AudioSource>, Arc<dyn AudioSink>)> {
    let input = Arc::new(LiveAudioInput::new().context("failed to initialize live audio input")?);
    input.set_muted(cfg.capture.start_muted);
    let output =
        Arc::new(LiveAudioOutput::new().context("failed to initialize live audio output")?);
    Ok((input, output))
}

#[cfg(not(feature = "audio"))]
fn desktop_audio(cfg: &AppConfig) -> Result<(Arc<dyn AudioSource>, Arc<dyn AudioSink>)> {
    tracing::warn!("audio feature is disabled; using silent audio");
    Ok((
        Arc::new(SilentAudioSource::new(cfg.capture.start_muted)),
        Arc::new(NullAudioSink::default()),
    ))
}

async fn run_configured_companion(
    cli: &Cli,
    cfg: AppConfig,
    ui: Arc<dyn PillUi>,
    headless: bool,
    opts_override: Option<RuntimeOptions>,
) -> Result<()> {
    let frames = frame_source(cli, &cfg).await?;
    let (audio_in, audio_out): (Arc<dyn AudioSource>, Arc<dyn AudioSink>) =
        if let Some(wav) = cli.replay.as_deref() {
            (
                Arc::new(
                    WavAudioSource::from_wav(wav, false)
                        .with_context(|| format!("failed to load replay WAV {}", wav.display()))?,
                ),
                Arc::new(NullAudioSink::default()),
            )
        } else if headless {
            (
                Arc::new(SilentAudioSource::new(cfg.capture.start_muted)),
                Arc::new(NullAudioSink::default()),
            )
        } else {
            desktop_audio(&cfg)?
        };
    let opts = opts_override.unwrap_or_else(|| runtime_options(cli, headless));
    run_companion(cfg, opts, ui, frames, audio_in, audio_out).await
}

#[cfg(feature = "gui")]
fn run_demo_pill(cli: &Cli) -> Result<()> {
    let (handle, pill_rx, user_rx) = create_pill_channel();
    let demo = DemoPillState {
        status: if cli.demo_confirm {
            PillStatus::Confirm
        } else {
            PillStatus::Listening
        },
        reply: if cli.demo_confirm {
            "Safety confirmation required".to_owned()
        } else {
            "Demo reply: Hello from hello-computer".to_owned()
        },
        confirm_prompt: if cli.demo_confirm {
            Some(ConfirmPrompt {
                action_summary: "Delete Account".to_owned(),
                reason: "target contains a risky action word".to_owned(),
                timeout_secs: 60,
            })
        } else {
            None
        },
        auto_close_secs: cli.demo_exit_secs,
    };

    let result = run_gtk_pill(
        pill_rx,
        handle.user_sender(),
        KillSwitch::new(),
        8,
        Some(demo),
    )
    .map_err(|error| anyhow!(error));
    // Keep both channel endpoints alive for the whole GTK loop. In particular,
    // dropping the handle would disconnect the command receiver and quit early.
    drop(user_rx);
    drop(handle);
    result
}

#[cfg(feature = "gui")]
async fn bridge_pill_events(
    mut events: tokio::sync::mpsc::UnboundedReceiver<PillUserEvent>,
    socket_path: PathBuf,
) {
    while let Some(event) = events.recv().await {
        // Stop already triggers the shared in-process KillSwitch directly on
        // the GTK thread without waiting on socket I/O; forward Mute/TTS
        // toggles over the control socket.
        let command = match event {
            PillUserEvent::ToggleMute(_) => ControlCommand::ToggleMute,
            PillUserEvent::ToggleTts(_) => ControlCommand::ToggleTts,
            PillUserEvent::Stop => continue,
        };
        if let Err(error) = send_control_command(&socket_path, command).await {
            tracing::warn!(%error, "failed to forward pill control event");
        }
    }
}

#[cfg(feature = "gui")]
fn run_gtk_companion(cli: Cli, cfg: AppConfig) -> Result<()> {
    let (handle, pill_rx, user_rx) = create_pill_channel();
    let gtk_handle = handle.clone();
    let runtime_handle = handle;
    let runtime_quit_handle = runtime_handle.clone();
    let idle_fade_secs = cfg.ui.idle_fade_secs;
    let socket_path = cfg.resolved_control_socket();
    let kill_switch = KillSwitch::new();
    let runtime_kill_switch = kill_switch.clone();
    let shutdown = CancellationToken::new();
    let runtime_shutdown = shutdown.clone();

    let runtime_thread = std::thread::Builder::new()
        .name("tokio-runtime".to_owned())
        .spawn(move || -> Result<()> {
            let result = match new_tokio_runtime() {
                Ok(runtime) => {
                    let result = runtime.block_on(async move {
                        let ui: Arc<dyn PillUi> = Arc::new(runtime_handle);
                        let mut opts = runtime_options(&cli, false);
                        opts.kill_switch = Some(runtime_kill_switch);
                        opts.shutdown = Some(runtime_shutdown.clone());
                        let companion = run_configured_companion(&cli, cfg, ui, false, Some(opts));
                        tokio::pin!(companion);
                        let event_task = tokio::spawn(bridge_pill_events(user_rx, socket_path));
                        let result = tokio::select! {
                            result = &mut companion => result,
                            _ = runtime_shutdown.cancelled() => Ok(()),
                        };
                        event_task.abort();
                        let _ = event_task.await;
                        result
                    });
                    // Cap teardown so a wedged MCP or audio task can never hang GTK exit.
                    runtime.shutdown_timeout(Duration::from_secs(2));
                    result
                }
                Err(error) => Err(error),
            };
            // If setup or the companion fails, close GTK rather than leaving
            // the OS main thread stuck in its event loop.
            runtime_quit_handle.quit();
            result
        })
        .context("failed to spawn tokio-runtime thread")?;

    let gtk_result = run_gtk_pill(
        pill_rx,
        gtk_handle.user_sender(),
        kill_switch,
        idle_fade_secs,
        None,
    )
    .map_err(|error| anyhow!(error));
    shutdown.cancel();
    let runtime_result = runtime_thread
        .join()
        .map_err(|_| anyhow!("tokio-runtime thread panicked"))?;
    drop(gtk_handle);

    match (gtk_result, runtime_result) {
        (Ok(()), Ok(())) => Ok(()),
        (Err(error), Ok(())) | (Ok(()), Err(error)) => Err(error),
        (Err(gtk_error), Err(runtime_error)) => Err(anyhow!(
            "GTK pill failed: {gtk_error}; tokio-runtime failed: {runtime_error}"
        )),
    }
}

async fn run_probe_command(cfg: &AppConfig, save_wire_sample: Option<&Path>) -> Result<()> {
    let probe = match probe_endpoint(&cfg.minicpm, save_wire_sample).await {
        Ok(probe) => probe,
        Err(error) => ProbeResult {
            connected: false,
            dialect: cfg.minicpm.dialect,
            received_events: Vec::new(),
            roundtrip_ms: 0,
            error: Some(error.to_string()),
        },
    };
    println!(
        "{}",
        serde_json::to_string_pretty(&probe).context("failed to serialize probe result")?
    );
    if probe.connected {
        Ok(())
    } else {
        Err(anyhow!("MiniCPM endpoint probe did not connect"))
    }
}

/// Run `computer-use-linux doctor` and print a structured readiness summary.
///
/// Exits successfully as long as the doctor command itself succeeds; the
/// readiness details (headless shells may report unavailable desktop
/// capabilities) are carried in the printed JSON.
async fn run_doctor_command(cfg: &AppConfig) -> Result<()> {
    let report = run_doctor(&cfg.cua.mcp_binary)
        .await
        .with_context(|| format!("`{} doctor` failed", cfg.cua.mcp_binary))?;

    let summary = serde_json::json!({
        "mcp_binary": cfg.cua.mcp_binary,
        "control_socket": cfg.resolved_control_socket(),
        "grounder_enabled": cfg.grounder.enabled,
        "tts_enabled": cfg.minicpm.tts_enabled,
        "computer_use_linux": report,
    });
    println!(
        "{}",
        serde_json::to_string_pretty(&summary).context("failed to serialize doctor summary")?
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Cli {
        Cli::try_parse_from(args).unwrap()
    }

    #[test]
    fn parses_doctor_flag() {
        let cli = parse(&["hello-computer", "--doctor"]);
        assert!(cli.doctor);
        assert!(!cli.headless);
        assert!(cli.command.is_none());
    }

    #[test]
    fn parses_headless_flag() {
        let cli = parse(&["hello-computer", "--headless"]);
        assert!(cli.headless);
        assert!(!cli.doctor);
        assert!(cli.command.is_none());
    }

    #[test]
    fn parses_abort_with_socket_override() {
        let cli = parse(&["hello-computer", "abort", "--socket", "/tmp/x.sock"]);
        match cli.command {
            Some(Command::Abort { socket }) => {
                assert_eq!(socket, Some(PathBuf::from("/tmp/x.sock")));
            }
            other => panic!("expected abort subcommand, got {other:?}"),
        }
    }

    #[test]
    fn parses_abort_without_socket() {
        let cli = parse(&["hello-computer", "abort"]);
        match cli.command {
            Some(Command::Abort { socket }) => assert_eq!(socket, None),
            other => panic!("expected abort subcommand, got {other:?}"),
        }
    }

    #[test]
    fn parses_probe_endpoint_with_wire_sample() {
        let cli = parse(&[
            "hello-computer",
            "--probe-endpoint",
            "--save-wire-sample",
            "/tmp/w.jsonl",
        ]);
        assert!(cli.probe_endpoint);
        assert_eq!(cli.save_wire_sample, Some(PathBuf::from("/tmp/w.jsonl")));
    }

    #[test]
    fn parses_config_flag_globally() {
        let cli = parse(&["hello-computer", "--config", "/tmp/c.toml", "--headless"]);
        assert_eq!(cli.config, Some(PathBuf::from("/tmp/c.toml")));
        assert!(cli.headless);
    }

    #[test]
    fn parses_ws_url_override() {
        let cli = parse(&[
            "hello-computer",
            "--ws-url",
            "ws://localhost:9000/v1/realtime",
        ]);
        assert_eq!(
            cli.ws_url.as_deref(),
            Some("ws://localhost:9000/v1/realtime")
        );
    }

    #[test]
    fn parses_trace_override() {
        let cli = parse(&["hello-computer", "--trace", "/tmp/trace.jsonl"]);
        assert_eq!(cli.trace, Some(PathBuf::from("/tmp/trace.jsonl")));
    }

    #[test]
    fn parses_max_secs_override() {
        let cli = parse(&["hello-computer", "--max-secs", "12"]);
        assert_eq!(cli.max_secs, Some(12));
    }

    #[test]
    fn parses_once_flag() {
        let cli = parse(&["hello-computer", "--once"]);
        assert!(cli.once);
    }

    #[test]
    fn parses_control_socket_override() {
        let cli = parse(&["hello-computer", "--control-socket", "/tmp/control.sock"]);
        assert_eq!(cli.control_socket, Some(PathBuf::from("/tmp/control.sock")));
    }

    #[test]
    fn parses_demo_pill_flag() {
        let cli = parse(&["hello-computer", "--demo-pill"]);
        assert!(cli.demo_pill);
        assert!(!cli.demo_confirm);
        assert_eq!(cli.demo_exit_secs, None);
    }

    #[test]
    fn parses_demo_confirm_flag() {
        let cli = parse(&["hello-computer", "--demo-pill", "--demo-confirm"]);
        assert!(cli.demo_pill);
        assert!(cli.demo_confirm);
    }

    #[test]
    fn parses_demo_exit_secs() {
        let cli = parse(&["hello-computer", "--demo-pill", "--demo-exit-secs", "4"]);
        assert_eq!(cli.demo_exit_secs, Some(4));
    }

    #[test]
    fn replay_defaults_to_one_session_and_applies_overrides() {
        let cli = parse(&[
            "hello-computer",
            "--replay",
            "/tmp/input.wav",
            "--ws-url",
            "ws://localhost:9000/v1/realtime",
            "--trace",
            "/tmp/trace.jsonl",
            "--control-socket",
            "/tmp/control.sock",
        ]);
        let opts = runtime_options(&cli, true);
        assert!(opts.single_session);
        assert_eq!(opts.replay_wav, Some(PathBuf::from("/tmp/input.wav")));

        let mut cfg = AppConfig::default();
        apply_overrides(&cli, &mut cfg);
        assert_eq!(cfg.minicpm.ws_url, "ws://localhost:9000/v1/realtime");
        assert_eq!(cfg.trace.output_path, "/tmp/trace.jsonl");
        assert_eq!(cfg.safety.control_socket, "/tmp/control.sock");
    }
}
