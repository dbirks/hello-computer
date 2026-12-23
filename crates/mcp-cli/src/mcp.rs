//! `agent-mcp`: the stdio MCP server. See docs/ARCHITECTURE.md.
//!
//! The server never drives the desktop itself. It is one more client of
//! `agent serve`: every tool either talks to the service over its Unix
//! socket or reads the run directories the recorder writes. Only MCP
//! messages go to stdout; logs go to stderr.

// The bin root is `src/mcp.rs`, so bare `mod runs;` would look for
// `src/runs.rs`. The `#[path]` attributes keep the modules in `src/mcp/`.
#[path = "mcp/runs.rs"]
mod runs;
#[path = "mcp/service.rs"]
mod service;
#[path = "mcp/timeline.rs"]
mod timeline;
#[path = "mcp/tools.rs"]
mod tools;

use std::path::PathBuf;

use agent_types::Config;
use clap::Parser;
use rmcp::{serve_server, transport};
use tracing_subscriber::EnvFilter;

use tools::AgentMcp;

/// A window onto a running `agent serve`, for other agents to drive and
/// inspect it.
#[derive(Parser)]
#[command(
    name = "agent-mcp",
    version,
    about = "Serve the desktop agent over MCP on stdin and stdout."
)]
struct Cli {
    /// Path to the config file. Its recorder directory holds the run directories.
    #[arg(long, value_name = "PATH", default_value = "config.toml")]
    config: PathBuf,

    /// Write log lines to stderr. RUST_LOG wins over this.
    #[arg(short = 'v')]
    verbose: bool,
}

#[tokio::main]
async fn main() -> std::process::ExitCode {
    let cli = Cli::parse();
    init_logging(cli.verbose);
    let config = match Config::load(&cli.config) {
        Ok(config) => config,
        Err(error) => {
            eprintln!(
                "agent-mcp: {error}. Check {} against config.example.toml, then try again.",
                cli.config.display()
            );
            return std::process::ExitCode::FAILURE;
        }
    };
    let server = AgentMcp::new(config.recorder.dir.into());
    match serve_server(server, transport::stdio()).await {
        Ok(running) => {
            // The service loop ends when the client closes stdin.
            let _ = running.waiting().await;
            std::process::ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("agent-mcp: could not serve MCP over stdio: {error}");
            std::process::ExitCode::FAILURE
        }
    }
}

/// Logs to stderr; stdout is reserved for MCP messages. RUST_LOG wins;
/// without it, `-v` means info and nothing else is logged.
fn init_logging(verbose: bool) {
    let filter = match std::env::var("RUST_LOG") {
        Ok(filter) => EnvFilter::new(filter),
        Err(_) if verbose => EnvFilter::new("info"),
        Err(_) => return,
    };
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        // stdout belongs to the MCP messages; logs go to stderr. The fmt
        // layer writes to stdout unless told otherwise.
        .with_writer(std::io::stderr)
        .init();
}
