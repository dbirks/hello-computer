use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use hello_computer::config::AppConfig;
use hello_computer::cua::mcp_client::run_doctor;
use hello_computer::cua::safety::{send_control_command, ControlCommand};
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

    // Fast-path kill switch: send the abort command over the UNIX control
    // socket and exit immediately, never touching GUI or audio init.
    if let Some(Command::Abort { socket }) = cli.command {
        let sock_path = socket.unwrap_or_else(|| cfg.resolved_control_socket());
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

    if cli.doctor {
        return run_doctor_command(&cfg).await;
    }

    tracing::info!(
        headless = cli.headless,
        probe = cli.probe_endpoint,
        tts = cfg.minicpm.tts_enabled,
        "hello-computer initialized"
    );
    Ok(())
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
}
