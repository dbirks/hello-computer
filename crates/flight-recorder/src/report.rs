use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

use agent_types::{Action, RunSummary, TraceEvent};
use serde_json::Value;

use crate::{RecorderError, html::render_report};

#[derive(Default)]
pub(crate) struct TickRow {
    pub action: Option<String>,
    pub target: Option<String>,
    pub model_text: Option<String>,
    pub latency_ms: Option<u64>,
    pub action_latency_ms: Option<u64>,
    pub escalations: Vec<String>,
    pub mistakes: Vec<String>,
}

/// Writes a self-contained HTML report beside the run's trace and images.
pub fn write_html_report(run_dir: &Path) -> Result<PathBuf, RecorderError> {
    let trace = fs::read_to_string(run_dir.join("trace.jsonl"))?;
    let summary_path = run_dir.join("summary.json");
    let has_summary = summary_path.exists();
    let mut summary = if has_summary {
        serde_json::from_slice(&fs::read(summary_path)?)?
    } else {
        RunSummary::default()
    };
    let mut rows = BTreeMap::<u32, TickRow>::new();
    let mut last_time = 0;
    for line in trace.lines().filter(|line| !line.trim().is_empty()) {
        let (t_ms, event) = parse_trace_line(line)?;
        last_time = last_time.max(t_ms);
        if !has_summary {
            apply_fallback_summary(&mut summary, &event);
        }
        if let Some(tick) = event_tick(&event) {
            rows.entry(tick).or_default();
        }
        update_row(&mut rows, &event);
    }
    if !has_summary {
        summary.duration_ms = last_time;
        summary.ticks = u32::try_from(rows.len()).unwrap_or(u32::MAX);
    }
    let html = render_report(run_dir, &summary, &rows);
    let report_path = run_dir.join("report.html");
    fs::write(&report_path, html)?;
    Ok(report_path)
}

fn parse_trace_line(line: &str) -> Result<(u64, TraceEvent), RecorderError> {
    let mut value: Value = serde_json::from_str(line)?;
    let t_ms = value.get("t_ms").and_then(Value::as_u64).unwrap_or(0);
    if let Some(object) = value.as_object_mut() {
        object.remove("t_ms");
    }
    Ok((t_ms, serde_json::from_value(value)?))
}

fn apply_fallback_summary(summary: &mut RunSummary, event: &TraceEvent) {
    match event {
        TraceEvent::RunStarted { goal, .. } => summary.goal = goal.clone(),
        TraceEvent::RunFinished { outcome, .. } => summary.outcome = outcome.clone(),
        TraceEvent::OracleResult { passed, .. } => summary.passed = Some(*passed),
        _ => {}
    }
}

fn event_tick(event: &TraceEvent) -> Option<u32> {
    match event {
        TraceEvent::PlannerRequest { tick, .. }
        | TraceEvent::PlannerResponse { tick, .. }
        | TraceEvent::DeciderTick { tick, .. }
        | TraceEvent::ActionExec { tick, .. }
        | TraceEvent::ScreenDiff { tick, .. }
        | TraceEvent::Escalation { tick, .. }
        | TraceEvent::Ledger { tick, .. }
        | TraceEvent::Confirmation { tick, .. } => Some(*tick),
        _ => None,
    }
}

fn update_row(rows: &mut BTreeMap<u32, TickRow>, event: &TraceEvent) {
    let Some(tick) = event_tick(event) else {
        return;
    };
    let row = rows.entry(tick).or_default();
    match event {
        TraceEvent::PlannerResponse {
            text, latency_ms, ..
        } => {
            row.model_text = Some(text.clone());
            row.latency_ms = Some(*latency_ms);
        }
        TraceEvent::DeciderTick { latency_ms, .. } => {
            if row.latency_ms.is_none() {
                row.latency_ms = Some(*latency_ms);
            }
        }
        TraceEvent::ActionExec {
            action,
            target,
            took_ms,
            ..
        } => {
            row.action = Some(action_text(action));
            row.target = Some(target.clone());
            row.action_latency_ms = Some(*took_ms);
            if row.latency_ms.is_none() {
                row.latency_ms = Some(*took_ms);
            }
        }
        TraceEvent::Escalation { reason, .. } => row.escalations.push(reason.clone()),
        TraceEvent::Ledger { line, .. } if line.starts_with("MISTAKE") => {
            row.mistakes.push(line.clone());
        }
        _ => {}
    }
}

fn action_text(action: &Action) -> String {
    match action {
        Action::Click { at, button, count } => {
            format!("click at ({}, {}) with {button:?} x{count}", at.x, at.y)
        }
        Action::Hover { at } => format!("hover at ({}, {})", at.x, at.y),
        Action::Type { text } => format!("type {text:?}"),
        Action::Fill {
            at,
            text,
            replace,
            submit,
        } => format!(
            "fill at ({}, {}) with {text:?} (replace={replace}, submit={submit})",
            at.x, at.y
        ),
        Action::Press { combo } => format!("press {combo}"),
        Action::Scroll { at, dx, dy } => {
            format!("scroll at ({}, {}) by ({dx}, {dy})", at.x, at.y)
        }
        Action::Wait { ms } => format!("wait {ms} ms"),
    }
}
