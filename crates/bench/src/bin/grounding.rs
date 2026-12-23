//! Grounding dataset scorer.

#[path = "../grounding/mod.rs"]
mod grounding;

use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::Result;
use clap::{Parser, Subcommand, ValueEnum};

#[derive(Clone, Copy, Debug, ValueEnum)]
enum DeciderKind {
    Chat,
    Valen,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Print saved grounding results as a Markdown comparison table.
    Table { files: Vec<PathBuf> },
}

#[derive(Debug, Parser)]
#[command(name = "grounding", about = "Scores labelled screenshot grounding")]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
    /// Directory containing PNGs and targets.jsonl.
    #[arg(long)]
    data: Option<PathBuf>,
    /// Decision backend.
    #[arg(long, value_enum, default_value_t = DeciderKind::Chat)]
    decider: DeciderKind,
    /// Planner model name for the chat backend.
    #[arg(long)]
    model: Option<String>,
    /// Maximum number of targets to score.
    #[arg(long, default_value_t = 150)]
    sample: usize,
    /// Seed for the deterministic, image-balanced sample.
    #[arg(long, default_value_t = 1)]
    seed: u64,
    /// Number of Locate questions per model request.
    #[arg(long, default_value_t = 1)]
    batch: usize,
    /// Maximum simultaneous model requests.
    #[arg(long, default_value_t = 2)]
    concurrency: usize,
    /// Optional config file; config.toml is the default.
    #[arg(long)]
    config: Option<PathBuf>,
    /// Where to write the JSON result.
    #[arg(long)]
    out: Option<PathBuf>,
}

#[tokio::main]
async fn main() -> ExitCode {
    match dispatch(Cli::parse()).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("grounding: {error:#}");
            ExitCode::FAILURE
        }
    }
}

async fn dispatch(cli: Cli) -> Result<()> {
    match cli.command {
        Some(Command::Table { files }) => grounding::print_table(&files),
        None => {
            let options = grounding::RunOptions {
                data: cli
                    .data
                    .ok_or_else(|| anyhow::anyhow!("--data is required"))?,
                backend: match cli.decider {
                    DeciderKind::Chat => grounding::Backend::Chat,
                    DeciderKind::Valen => grounding::Backend::Valen,
                },
                model: cli
                    .model
                    .ok_or_else(|| anyhow::anyhow!("--model is required"))?,
                sample: cli.sample,
                seed: cli.seed,
                batch: cli.batch,
                concurrency: cli.concurrency,
                config: cli.config.unwrap_or_else(|| PathBuf::from("config.toml")),
                out: cli
                    .out
                    .ok_or_else(|| anyhow::anyhow!("--out is required"))?,
            };
            grounding::run(options).await
        }
    }
}
