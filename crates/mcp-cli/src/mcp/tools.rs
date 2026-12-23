//! The five tools `agent-mcp` serves.
//!
//! Every tool first checks that `agent serve` is running. Then it either
//! talks to the service over the socket (`run_task`, `get_status`,
//! `cancel_task`) or reads the run directories from the config
//! (`inspect_last_trace`, `list_runs`). Answers are plain text: the caller
//! is another model, and one readable block beats a schema it must parse.

use std::{path::Path, path::PathBuf, time::Duration};

use agent_types::{RunSummary, SessionCommand, SessionStatus};
use rmcp::{
    ServerHandler,
    handler::server::wrapper::Parameters,
    model::{CallToolResult, ContentBlock},
    schemars, tool, tool_handler, tool_router,
};

use crate::{runs, service, timeline};

use service::ServiceClient;

/// Tool defaults and limits, stated once.
const DEFAULT_WAIT_SECONDS: u64 = 60;
const MAX_WAIT_SECONDS: u64 = 600;
const DEFAULT_MAX_EVENTS: usize = 40;
const DEFAULT_RUN_LIMIT: usize = 10;
const ACTIONS_SHOWN: usize = 5;

#[derive(serde::Deserialize, schemars::JsonSchema)]
struct RunTaskArgs {
    #[schemars(
        description = "What the agent should do, in words, e.g. \"Open the music app and play the second song\"."
    )]
    goal: String,
    #[schemars(
        description = "How many seconds to wait for the run, 1 to 600. The final status comes back when the run ends; the current one when the wait runs out."
    )]
    #[serde(default)]
    wait_seconds: Option<u64>,
}

#[derive(serde::Deserialize, schemars::JsonSchema)]
struct InspectTraceArgs {
    #[schemars(description = "How many of the newest events to show. Default 40.")]
    #[serde(default)]
    max_events: Option<usize>,
}

#[derive(serde::Deserialize, schemars::JsonSchema)]
struct ListRunsArgs {
    #[schemars(description = "How many runs to list. Default 10.")]
    #[serde(default)]
    limit: Option<usize>,
}

/// The MCP server. It keeps no session state of its own: every tool reads
/// the service or the run directories afresh, so a restart loses nothing.
#[derive(Debug)]
pub struct AgentMcp {
    /// The recorder directory from the config; every run lives below it.
    recorder_dir: PathBuf,
}

impl AgentMcp {
    #[must_use]
    pub fn new(recorder_dir: PathBuf) -> Self {
        Self { recorder_dir }
    }
}

#[tool_router]
impl AgentMcp {
    #[tool(
        description = "Start a goal on the desktop agent and wait for it. The goal is plain words, e.g. \"Open the music app and play the second song\". The tool blocks until the run reaches a final state (done, failed, cancelled, or the agent needs the user), pauses for a confirmation, or wait_seconds pass (default 60, max 600), then returns what happened. It fails when a run is already going: call get_status to see what that run is doing, or cancel_task to stop it. Needs `agent serve` to be running."
    )]
    async fn run_task(&self, Parameters(args): Parameters<RunTaskArgs>) -> CallToolResult {
        let goal = args.goal.trim();
        if goal.is_empty() {
            return tool_error(
                "goal must not be empty. Say what the agent should do, e.g. \"Open the music app\".",
            );
        }
        let wait = args
            .wait_seconds
            .unwrap_or(DEFAULT_WAIT_SECONDS)
            .clamp(1, MAX_WAIT_SECONDS);
        let (mut client, status) = match ServiceClient::connect().await {
            Ok(pair) => pair,
            Err(error) => return tool_error(error.to_string()),
        };
        if is_busy(&status) {
            return tool_error(format!(
                "A run is already going, so this goal was not started. The agent is {}. Call get_status to see what it is doing, or cancel_task to stop it.",
                describe_status(&status)
            ));
        }
        if let Err(error) = client
            .send(&SessionCommand::Start {
                goal: goal.to_owned(),
            })
            .await
        {
            return tool_error(error.to_string());
        }
        follow_run(&mut client, status, wait).await
    }

    #[tool(
        description = "Report what the agent is doing right now: its state (idle, running, paused, awaiting confirmation, done, needs the user, failed or cancelled), the goal of the newest run, its last few actions, and any open question. An open question or confirmation can only be answered by the user in the desktop app; there is no tool to approve it.",
        annotations(read_only_hint = true)
    )]
    async fn get_status(&self) -> CallToolResult {
        let (_, status) = match ServiceClient::connect().await {
            Ok(pair) => pair,
            Err(error) => return tool_error(error.to_string()),
        };
        let mut lines = vec![format!("State: {}.", describe_status(&status))];
        // The socket carries the state only, so the goal and the recent
        // actions come from the newest run directory, which the recorder
        // writes while the run is still going.
        match runs::newest_run_with_trace(&self.recorder_dir) {
            Some((run_dir, events)) => {
                if let Some(goal) = runs::run_goal(&run_dir) {
                    lines.push(format!("Goal: {goal}"));
                }
                let actions = runs::recent_actions(&events, ACTIONS_SHOWN);
                if actions.is_empty() {
                    lines.push("Actions: none recorded yet.".to_string());
                } else {
                    lines.push("Last actions:".to_string());
                    for (t_ms, event) in &actions {
                        lines.push(format!("  {}", timeline::render_one(*t_ms, event)));
                    }
                }
                lines.push(format!("Run directory: {}", run_dir.display()));
            }
            None => lines.push("No run has been recorded yet.".to_string()),
        }
        if let Some(question) = open_question(&status) {
            lines.push(format!("Open question: {question}"));
            lines.push(
                "Only the user can answer it, in the desktop app. There is no tool to approve a confirmation here."
                    .to_string(),
            );
        }
        tool_text(lines.join("\n"))
    }

    #[tool(
        description = "Stop the run that is going now; it ends as cancelled. When the session is idle or the last run already ended, it says so and does nothing."
    )]
    async fn cancel_task(&self) -> CallToolResult {
        let (mut client, status) = match ServiceClient::connect().await {
            Ok(pair) => pair,
            Err(error) => return tool_error(error.to_string()),
        };
        if status.is_terminal() || matches!(status, SessionStatus::Idle) {
            return tool_text(format!(
                "Nothing to cancel: the session is {}.",
                describe_status(&status)
            ));
        }
        if let Err(error) = client.send(&SessionCommand::Cancel).await {
            return tool_error(error.to_string());
        }
        // The service reports the new state; wait briefly for it and say
        // what is known either way.
        match tokio::time::timeout(service::CANCEL_TIMEOUT, client.read_status()).await {
            Ok(Ok(Some(next))) => tool_text(format!(
                "Cancel sent. The session is now {}.",
                describe_status(&next)
            )),
            Ok(Ok(None)) => tool_error(service::ServiceError::Closed.to_string()),
            Ok(Err(error)) => tool_error(error.to_string()),
            Err(_) => tool_text(format!(
                "Cancel sent, but the service reported no new state within {} s. The session was {}.",
                service::CANCEL_TIMEOUT.as_secs(),
                describe_status(&status)
            )),
        }
    }

    #[tool(
        description = "A readable timeline of the newest recorded run: its last max_events events (default 40, the whole trace when shorter), one line per event with the time since the run began, plus the path of the run's HTML report. Use it to see what the agent did and why a run failed. Read-only apart from writing that report file.",
        annotations(read_only_hint = true)
    )]
    async fn inspect_last_trace(
        &self,
        Parameters(args): Parameters<InspectTraceArgs>,
    ) -> CallToolResult {
        // Only reads the run directories, so it works while the service is down.
        let max_events = args.max_events.unwrap_or(DEFAULT_MAX_EVENTS).max(1);
        let Some((run_dir, events)) = runs::newest_run_with_trace(&self.recorder_dir) else {
            return tool_error(format!(
                "No runs recorded yet. {} holds no run directory with a trace.",
                self.recorder_dir.display()
            ));
        };
        let total = events.len();
        let shown = &events[total.saturating_sub(max_events)..];
        let mut lines = vec![format!(
            "Newest run: {} — showing the last {} of {total} events.",
            run_dir.display(),
            shown.len()
        )];
        lines.push(timeline::render(shown));
        // The report is the same file `agent replay` writes; writing it here
        // makes the path in the answer real.
        match flight_recorder::write_html_report(&run_dir) {
            Ok(report) => lines.push(format!("Report: {}", report.display())),
            Err(error) => {
                lines.push(format!("The HTML report could not be written: {error}."));
            }
        }
        tool_text(lines.join("\n"))
    }

    #[tool(
        description = "List the recorded runs, newest first: the run directory name, goal, outcome, duration and step count of each, read from summary.json. Run directories whose summary.json is missing or damaged are skipped and counted. At most limit runs (default 10). Read-only.",
        annotations(read_only_hint = true)
    )]
    async fn list_runs(&self, Parameters(args): Parameters<ListRunsArgs>) -> CallToolResult {
        // Only reads the run directories, so it works while the service is down.
        let limit = args.limit.unwrap_or(DEFAULT_RUN_LIMIT).max(1);
        let mut entries = Vec::new();
        let mut damaged = 0;
        for run_dir in runs::run_dirs(&self.recorder_dir) {
            match runs::read_summary(&run_dir) {
                Some(summary) if entries.len() < limit => {
                    entries.push(render_run(&run_dir, &summary));
                }
                // Past the limit: keep walking so the damaged count stays whole.
                Some(_) => {}
                None => damaged += 1,
            }
        }
        if entries.is_empty() && damaged == 0 {
            return tool_text(format!(
                "No runs recorded yet in {}.",
                self.recorder_dir.display()
            ));
        }
        let mut text = format!("{listed} run(s), newest first.", listed = entries.len());
        if damaged > 0 {
            text.push_str(&format!(" Skipped {damaged} damaged run(s)."));
        }
        for entry in entries {
            text.push_str("\n\n");
            text.push_str(&entry);
        }
        tool_text(text)
    }
}

#[tool_handler(
    name = "agent-mcp",
    instructions = "agent-mcp is a window onto a running `agent serve` for another agent. Start work with run_task, watch it with get_status and inspect_last_trace, list past runs with list_runs, and stop a run with cancel_task. A confirmation or question is answered by the user in the desktop app; no tool approves it."
)]
impl ServerHandler for AgentMcp {}

/// Follows the run the caller already started until it ends or the wait runs
/// out, then reports the final or the current status.
async fn follow_run(
    client: &mut ServiceClient,
    greeting: SessionStatus,
    wait: u64,
) -> CallToolResult {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(wait);
    let mut status = greeting;
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return tool_text(format!(
                "The run is still going after {wait} s. Current state: {}.",
                describe_status(&status)
            ));
        }
        match tokio::time::timeout(remaining, client.read_status()).await {
            Ok(Ok(Some(next))) => {
                status = next;
                // A confirmation pauses the run until the user answers in the
                // app; waiting it out here would stall for nothing.
                if let SessionStatus::AwaitingConfirmation { question } = &status {
                    return tool_text(format!(
                        "The run paused for a confirmation: {question}. Only the user can answer it, in the desktop app; call get_status to follow the run's progress."
                    ));
                }
                if status.is_terminal() {
                    return tool_text(format!("The run ended: {}.", describe_status(&status)));
                }
            }
            Ok(Ok(None)) => return tool_error(service::ServiceError::Closed.to_string()),
            Ok(Err(error)) => return tool_error(error.to_string()),
            // The deadline passed between the check and the read; the loop
            // reports it at the top.
            Err(_) => {}
        }
    }
}

/// True while a run owns the session and a new goal must wait.
fn is_busy(status: &SessionStatus) -> bool {
    matches!(
        status,
        SessionStatus::Running | SessionStatus::Paused | SessionStatus::AwaitingConfirmation { .. }
    )
}

/// The question a waiting status carries, when it has one.
fn open_question(status: &SessionStatus) -> Option<&str> {
    match status {
        SessionStatus::AwaitingConfirmation { question }
        | SessionStatus::NeedsUser { question } => Some(question),
        _ => None,
    }
}

/// One short sentence for a status, used in every tool answer.
fn describe_status(status: &SessionStatus) -> String {
    match status {
        SessionStatus::Idle => "idle".to_string(),
        SessionStatus::Running => "running".to_string(),
        SessionStatus::Paused => "paused".to_string(),
        SessionStatus::AwaitingConfirmation { question } => {
            format!("awaiting confirmation: {question}")
        }
        SessionStatus::Done { message } => format!("done: {message}"),
        SessionStatus::NeedsUser { question } => format!("needs the user: {question}"),
        SessionStatus::Failed { reason } => format!("failed: {reason}"),
        SessionStatus::Cancelled => "cancelled".to_string(),
    }
}

/// One run as a short block: name, goal, outcome, duration and steps.
fn render_run(run_dir: &Path, summary: &RunSummary) -> String {
    let name = run_dir
        .file_name()
        .map(|name| name.to_string_lossy())
        .unwrap_or_default();
    let passed = match summary.passed {
        Some(true) => " (passed)",
        Some(false) => " (failed)",
        None => "",
    };
    format!(
        "{name}\n  goal: {}\n  outcome: {}{passed}\n  {:.1} s, {} steps",
        summary.goal,
        summary.outcome,
        summary.duration_ms as f64 / 1000.0,
        summary.ticks
    )
}

fn tool_text(text: impl Into<String>) -> CallToolResult {
    CallToolResult::success(vec![ContentBlock::text(text)])
}

fn tool_error(text: impl Into<String>) -> CallToolResult {
    CallToolResult::error(vec![ContentBlock::text(text)])
}
