use anyhow::{anyhow, Context, Result};
use clap::{Parser, Subcommand};
use hello_computer::{
    capture::{
        audio::WavAudioSource, AudioSink, AudioSource, NullAudioSink, SilentAudioSource,
        StaticFrameSource,
    },
    config::AppConfig,
    cua::{
        mcp_client::run_doctor,
        safety::{send_control_command, ControlCommand},
    },
    minicpm::client::{probe_endpoint, ProbeResult},
    runtime::{load_static_frame, run_companion, RuntimeOptions},
    ui::{ConfirmDecision, HeadlessPillUi, PillUi},
};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};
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

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let cli = Cli::parse();
    let mut cfg = AppConfig::load(cli.config.as_deref())?;

    // Fast-path kill switch: send the abort command over the UNIX control
    // socket and exit immediately, never touching GUI or audio init.
    if let Some(Command::Abort { socket }) = &cli.command {
        let sock_path = socket
            .clone()
            .or_else(|| cli.control_socket.clone())
            .unwrap_or_else(|| cfg.resolved_control_socket());
        tracing::info!(path = %sock_path.display(), "abort command requested");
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
        return Ok(());
    }

    apply_overrides(&cli, &mut cfg);
    cfg.validate()
        .context("invalid configuration after CLI overrides")?;

    if cli.doctor {
        return run_doctor_command(&cfg).await;
    }
    if cli.probe_endpoint {
        return run_probe_command(&cfg, cli.save_wire_sample.as_deref()).await;
    }

    tracing::info!(
        headless = cli.headless,
        probe = cli.probe_endpoint,
        tts = cfg.minicpm.tts_enabled,
        "hello-computer initialized"
    );
    run_configured_companion(&cli, cfg).await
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
    }
}

async fn static_frame_source(frame_path: Option<&Path>) -> Result<StaticFrameSource> {
    match frame_path {
        Some(path) => Ok(StaticFrameSource::new(load_static_frame(path).await?)),
        None => Ok(StaticFrameSource::blank(1280, 800)),
    }
}

async fn run_configured_companion(cli: &Cli, cfg: AppConfig) -> Result<()> {
    let headless = cli.headless || !cfg!(feature = "gui") || cli.replay.is_some();
    if !headless {
        // M5 owns the GTK pill and live screen backend. Keep the command
        // runnable without silently pretending that a desktop pill exists.
        tracing::warn!(
            "GTK4 pill and live screen capture are not implemented yet; using headless I/O"
        );
    }

    let frames = Arc::new(static_frame_source(cli.frame.as_deref()).await?);
    let ui: Arc<dyn PillUi> = Arc::new(HeadlessPillUi::new(ConfirmDecision::Denied));
    let audio_out: Arc<dyn AudioSink> = Arc::new(NullAudioSink::default());
    let audio_in: Arc<dyn AudioSource> = match cli.replay.as_deref() {
        Some(wav) => Arc::new(
            WavAudioSource::from_wav(wav, false)
                .with_context(|| format!("failed to load replay WAV {}", wav.display()))?,
        ),
        None => Arc::new(SilentAudioSource::new(cfg.capture.start_muted)),
    };
    let opts = runtime_options(cli, headless);
    run_companion(cfg, opts, ui, frames, audio_in, audio_out).await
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
