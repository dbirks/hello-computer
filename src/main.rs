use anyhow::Result;
use clap::{Parser, Subcommand};
use hello_computer::config::AppConfig;
use std::path::PathBuf;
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
    let cfg = AppConfig::load(cli.config.as_deref())?;

    if let Some(Command::Abort { socket }) = cli.command {
        let sock_path = socket.unwrap_or_else(|| cfg.resolved_control_socket());
        tracing::info!(path = %sock_path.display(), "abort command requested");
        return Ok(());
    }

    tracing::info!(
        headless = cli.headless,
        doctor = cli.doctor,
        probe = cli.probe_endpoint,
        tts = cfg.minicpm.tts_enabled,
        "hello-computer initialized"
    );
    Ok(())
}
