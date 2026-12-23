//! Reading the run directories the flight recorder writes.
//!
//! `agent-mcp` only reads inside the recorder directory from the config, plus
//! the HTML report `inspect_last_trace` writes. It never changes a trace or
//! a summary.

use std::{
    fs,
    path::{Path, PathBuf},
};

use agent_types::{RunSummary, TraceEvent};

/// A parsed trace line: the event plus `t_ms`, milliseconds since the run
/// began. The recorder writes `t_ms` beside the event's JSON.
pub type TimedEvent = (u64, TraceEvent);

/// Run directories below `root`, newest first. A directory counts as a run
/// only when it holds a `trace.jsonl` or a `summary.json`; the recorder names
/// them `YYYYMMDD-HHMMSS_slug`, so the names sort as times do.
#[must_use]
pub fn run_dirs(root: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(root) else {
        return Vec::new();
    };
    let mut dirs: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .filter(|path| path.join("trace.jsonl").exists() || path.join("summary.json").exists())
        .collect();
    dirs.sort_by(|left, right| right.file_name().cmp(&left.file_name()));
    dirs
}

/// The newest run directory with a readable `trace.jsonl`, with its events.
/// Directories whose trace is missing, unreadable or holds no parsable event
/// are skipped, so a damaged run never hides the one before it.
#[must_use]
pub fn newest_run_with_trace(root: &Path) -> Option<(PathBuf, Vec<TimedEvent>)> {
    run_dirs(root).into_iter().find_map(|path| {
        read_trace(&path).and_then(|events| (!events.is_empty()).then_some((path, events)))
    })
}

/// The summary of a run, or `None` when `summary.json` is missing or damaged.
#[must_use]
pub fn read_summary(run_dir: &Path) -> Option<RunSummary> {
    let text = fs::read_to_string(run_dir.join("summary.json")).ok()?;
    serde_json::from_str(&text).ok()
}

/// The trace of a run. Damaged lines are skipped: one bad line should not
/// hide the rest of the run. `None` when the file is missing or unreadable.
#[must_use]
pub fn read_trace(run_dir: &Path) -> Option<Vec<TimedEvent>> {
    let text = fs::read_to_string(run_dir.join("trace.jsonl")).ok()?;
    let mut events = Vec::new();
    for line in text.lines().filter(|line| !line.trim().is_empty()) {
        if let Some(event) = parse_trace_line(line) {
            events.push(event);
        }
    }
    Some(events)
}

/// The goal of a run: the summary when there is one, else the trace's first
/// `run_started` event.
#[must_use]
pub fn run_goal(run_dir: &Path) -> Option<String> {
    if let Some(summary) = read_summary(run_dir)
        && !summary.goal.is_empty()
    {
        return Some(summary.goal);
    }
    read_trace(run_dir)?
        .into_iter()
        .find_map(|(_, event)| match event {
            TraceEvent::RunStarted { goal, .. } => Some(goal),
            _ => None,
        })
}

/// The newest `count` `action_exec` events of a trace, oldest first. This is
/// the "last few actions" `get_status` reports.
#[must_use]
pub fn recent_actions(events: &[TimedEvent], count: usize) -> Vec<TimedEvent> {
    events
        .iter()
        .rev()
        .filter(|(_, event)| matches!(event, TraceEvent::ActionExec { .. }))
        .take(count)
        .cloned()
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect()
}

/// One trace line is an event's JSON plus `t_ms`.
fn parse_trace_line(line: &str) -> Option<TimedEvent> {
    let mut value: serde_json::Value = serde_json::from_str(line).ok()?;
    let t_ms = value
        .get("t_ms")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0);
    if let Some(object) = value.as_object_mut() {
        object.remove("t_ms");
    }
    let event = serde_json::from_value(value).ok()?;
    Some((t_ms, event))
}
