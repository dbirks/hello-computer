//! See docs/ARCHITECTURE.md.

mod compare;
mod health;
mod lint;
mod ops;
mod oracle;
mod recipe;
mod runner;
mod sandbox;
mod scenario;
mod scorecard;

use std::process::ExitCode;

use anyhow::Result;
use clap::{Parser, Subcommand};

#[derive(Parser, Debug)]
#[command(
    name = "bench",
    version,
    about = "Runs benchmark scenarios in the sandbox and scores them."
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand, Debug)]
enum Command {
    /// Run scenarios against the sandbox and write a scorecard.
    Run {
        /// Directory holding the scenario files.
        #[arg(long)]
        scenarios: std::path::PathBuf,
        /// Only these scenario ids, comma separated.
        #[arg(long, value_delimiter = ',')]
        only: Vec<String>,
        /// How many times to run every scenario.
        #[arg(long, default_value_t = 3)]
        repeats: u32,
        /// Name recorded in the scorecard.
        #[arg(long, default_value = "bench")]
        label: String,
        /// Where to write the scorecard JSON.
        #[arg(long)]
        out: Option<std::path::PathBuf>,
        /// Config file to build the engine from.
        #[arg(long)]
        config: Option<std::path::PathBuf>,
        /// Policy to run: direct, split, growing or replay. Overrides engine.policy.
        #[arg(long, value_name = "direct|split|growing|replay")]
        policy: Option<String>,
        /// Directory containing <scenario id>.json recipes, for the replay
        /// policy.
        #[arg(long)]
        recipes: Option<std::path::PathBuf>,
        /// Directory containing <scenario id>.json tool libraries: saved
        /// stretches the planner may call by name. Runs the replay policy
        /// without a recipe around the growing policy; cannot be given
        /// with --recipes.
        #[arg(long)]
        tools: Option<std::path::PathBuf>,
        /// Store and print totals only, for the holdout set.
        #[arg(long)]
        hide_details: bool,
    },
    /// Convert a passing trace into a replay recipe.
    Recipe {
        /// Passing run's trace.jsonl.
        #[arg(long)]
        trace: std::path::PathBuf,
        /// Destination recipe JSON.
        #[arg(long)]
        out: std::path::PathBuf,
    },
    /// Compare two scorecards side by side.
    Compare {
        /// The baseline scorecard.
        base: std::path::PathBuf,
        /// The candidate scorecard.
        candidate: std::path::PathBuf,
    },
    /// Check the spec's hard prompt limits (handoff.md 7.4).
    Lint,
    /// Join shard scorecards into one and recompute the totals.
    Merge {
        /// Where to write the merged scorecard.
        out: std::path::PathBuf,
        /// The shard scorecards to join.
        #[arg(required = true)]
        inputs: Vec<std::path::PathBuf>,
    },
    /// Parse and validate every scenario file.
    Validate {
        /// Directory holding the scenario files.
        #[arg(long)]
        scenarios: std::path::PathBuf,
    },
    /// Check a scenario's checks against the app's current state in the sandbox.
    Oracle {
        /// The scenario to check.
        id: String,
        /// Directory holding the scenario files.
        #[arg(long)]
        scenarios: std::path::PathBuf,
    },
}

#[tokio::main]
async fn main() -> ExitCode {
    init_tracing();
    let cli = Cli::parse();
    match dispatch(cli).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("bench: {error:#}");
            ExitCode::FAILURE
        }
    }
}

fn init_tracing() {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn"));
    tracing_subscriber::fmt().with_env_filter(filter).init();
}

async fn dispatch(cli: Cli) -> Result<()> {
    match cli.command {
        Command::Run {
            scenarios,
            only,
            repeats,
            label,
            out,
            config,
            policy,
            recipes,
            tools,
            hide_details,
        } => {
            runner::run_command(runner::RunOptions {
                scenarios_dir: scenarios,
                only,
                repeats,
                label,
                out,
                config_path: config,
                policy,
                recipes,
                tools,
                hide_details,
            })
            .await
        }
        Command::Recipe { trace, out } => recipe::command(&trace, &out),
        Command::Compare { base, candidate } => compare_command(&base, &candidate),
        Command::Merge { out, inputs } => merge_command(&out, &inputs),
        Command::Lint => lint_command(),
        Command::Validate { scenarios } => {
            let scenarios = scenario::load_scenarios(&scenarios)?;
            println!("{} scenarios valid", scenarios.len());
            Ok(())
        }
        Command::Oracle { id, scenarios } => {
            let passed = oracle::run(&id, &scenarios).await?;
            if passed {
                Ok(())
            } else {
                anyhow::bail!("{id}: the current state does not pass the scenario checks")
            }
        }
    }
}

fn compare_command(base: &std::path::Path, candidate: &std::path::Path) -> Result<()> {
    let base = load_scorecard(base)?;
    let candidate = load_scorecard(candidate)?;
    print!("{}", compare::render(&base, &candidate));
    Ok(())
}

fn merge_command(out: &std::path::Path, inputs: &[std::path::PathBuf]) -> Result<()> {
    if inputs.is_empty() {
        anyhow::bail!("merge needs at least one scorecard");
    }
    let mut cards = Vec::with_capacity(inputs.len());
    for input in inputs {
        cards.push(load_scorecard(input)?);
    }
    let merged = scorecard::merge_cards(&cards)?;
    if let Some(parent) = out.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .map_err(|error| anyhow::anyhow!("could not create {}: {error}", parent.display()))?;
    }
    let json = serde_json::to_vec_pretty(&merged)
        .map_err(|error| anyhow::anyhow!("could not encode the scorecard: {error}"))?;
    std::fs::write(out, json)
        .map_err(|error| anyhow::anyhow!("could not write {}: {error}", out.display()))?;
    print!("{}", scorecard::render_table(&merged));
    eprintln!("merged scorecard written to {}", out.display());
    Ok(())
}

fn load_scorecard(path: &std::path::Path) -> Result<scorecard::Scorecard> {
    let text = std::fs::read_to_string(path)
        .map_err(|error| anyhow::anyhow!("could not read {}: {error}", path.display()))?;
    serde_json::from_str(&text)
        .map_err(|error| anyhow::anyhow!("could not parse {}: {error}", path.display()))
}

fn lint_command() -> Result<()> {
    let config = agent_types::config::Config::load(std::path::Path::new("config.toml"))
        .map_err(|error| anyhow::anyhow!("could not load config: {error}"))?;
    let reasons = lint::lint_built_in(&config);
    if reasons.is_empty() {
        println!("lint: all hard limits pass");
        return Ok(());
    }
    for reason in &reasons {
        eprintln!("lint: {reason}");
    }
    anyhow::bail!("{} lint reason(s)", reasons.len())
}
