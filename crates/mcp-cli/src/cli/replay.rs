//! `agent replay <run_dir>`: a readable timeline of a finished run.

use std::{fs, path::Path};

use agent_types::{TraceEvent, VoiceIntent};
use anyhow::{Result, anyhow};
use flight_recorder::write_html_report;

/// Prints the timeline, writes `report.html` beside the trace and prints its path.
pub fn replay(run_dir: &Path) -> Result<()> {
    if !run_dir.is_dir() {
        anyhow::bail!(
            "{} is not a directory. Point replay at a run directory such as runs/20260101-120000_example, which `agent run` prints when it finishes.",
            run_dir.display()
        );
    }
    let trace_path = run_dir.join("trace.jsonl");
    let text = fs::read_to_string(&trace_path).map_err(|error| {
        anyhow!(
            "could not read {}: {error}. A run directory holds trace.jsonl, summary.json and frames/; pass the directory `agent run` printed.",
            trace_path.display()
        )
    })?;

    let mut events = 0u32;
    for (number, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let (t_ms, event) = parse_trace_line(line).ok_or_else(|| {
            anyhow!(
                "{} line {} is not valid trace JSON. The run directory looks damaged; check the file or replay another run.",
                trace_path.display(),
                number + 1
            )
        })?;
        println!("{}", render_event(t_ms, &event));
        events += 1;
    }
    if events == 0 {
        println!("{} holds no events.", trace_path.display());
    }

    let report = write_html_report(run_dir).map_err(|error| {
        anyhow!(
            "the timeline is printed, but the HTML report could not be written: {error}. Check that {} is writable.",
            run_dir.display()
        )
    })?;
    println!("report: {}", report.display());
    Ok(())
}

/// One trace line is an event's JSON plus `t_ms`, milliseconds since the run began.
fn parse_trace_line(line: &str) -> Option<(u64, TraceEvent)> {
    let value: serde_json::Value = serde_json::from_str(line).ok()?;
    let t_ms = value
        .get("t_ms")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0);
    let event = serde_json::from_str(line).ok()?;
    Some((t_ms, event))
}

fn render_event(t_ms: u64, event: &TraceEvent) -> String {
    format!("{:>8.1}s  {}", t_ms as f64 / 1000.0, describe(event))
}

/// One sentence per event. Everything here is human-readable on purpose.
fn describe(event: &TraceEvent) -> String {
    match event {
        TraceEvent::RunStarted { goal, policy } => {
            format!("run started: {goal} (policy {policy})")
        }
        TraceEvent::VoiceEvent { intent } => format!("voice: {}", describe_intent(intent)),
        TraceEvent::UserUpdate { text } => format!("user: {text}"),
        TraceEvent::Notice { text } => format!("notice: {text}"),
        TraceEvent::GoalRestated {
            tick,
            goal,
            latency_ms,
        } => {
            format!(
                "tick {tick}: restated the goal in {latency_ms} ms: {}",
                one_line(goal, 100)
            )
        }
        TraceEvent::PlannerRequest { tick, effort, .. } => {
            format!("tick {tick}: asked the planner (effort {effort})")
        }
        TraceEvent::PlannerResponse {
            tick,
            text,
            latency_ms,
            usage,
            ..
        } => format!(
            "tick {tick}: planner answered in {latency_ms} ms ({} prompt, {} completion, {} cached tokens): {}",
            usage.prompt_tokens,
            usage.completion_tokens,
            usage.cached_tokens,
            one_line(text, 100)
        ),
        TraceEvent::DeciderTick {
            tick,
            answers,
            latency_ms,
            ..
        } => format!(
            "tick {tick}: decider answered {} questions in {latency_ms} ms",
            answers.len()
        ),
        TraceEvent::ActionExec {
            tick,
            action,
            target,
            took_ms,
        } => format!(
            "tick {tick}: {} \"{target}\" ({took_ms} ms)",
            core_engine::policy::action_label(action)
        ),
        TraceEvent::ScreenDiff { tick, changed } => {
            format!("tick {tick}: {:.0}% of the screen changed", changed * 100.0)
        }
        TraceEvent::Escalation { tick, reason } => {
            format!("tick {tick}: escalated: {reason}")
        }
        TraceEvent::Ledger { tick, line } => format!("tick {tick}: ledger: {line}"),
        TraceEvent::Compaction {
            before_tokens,
            after_tokens,
        } => {
            format!("compacted the ledger: {before_tokens} -> {after_tokens} tokens")
        }
        TraceEvent::Confirmation {
            tick,
            question,
            approved,
        } => format!(
            "tick {tick}: confirmation {}: {question}",
            if *approved { "approved" } else { "rejected" }
        ),
        TraceEvent::Takeover { kind } => match kind {
            agent_types::TakeoverEvent::DoubleEscape => {
                "the user pressed Escape twice and took control".to_string()
            }
            agent_types::TakeoverEvent::PointerMoved => {
                "the physical mouse moved and paused the run".to_string()
            }
        },
        TraceEvent::OracleResult { passed, detail } => format!(
            "check {}: {detail}",
            if *passed { "passed" } else { "failed" }
        ),
        TraceEvent::RunFinished { outcome, message } => {
            format!("run finished: {outcome}: {message}")
        }
        TraceEvent::Error { message } => format!("error: {message}"),
    }
}

fn describe_intent(intent: &VoiceIntent) -> String {
    match intent {
        VoiceIntent::Delegate { instruction } => format!("delegate \"{instruction}\""),
        VoiceIntent::Interrupt { correction } => format!("interrupt \"{correction}\""),
        VoiceIntent::Cancel => "cancel".to_string(),
    }
}

/// Collapses whitespace and cuts long text, so one event is one line.
fn one_line(text: &str, limit: usize) -> String {
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() <= limit {
        return collapsed;
    }
    let mut cut: String = collapsed.chars().take(limit).collect();
    cut.push_str("...");
    cut
}
