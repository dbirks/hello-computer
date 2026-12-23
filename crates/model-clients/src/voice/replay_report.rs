//! Table and JSON rendering for replay outcomes. Nothing here talks to a
//! server, and nothing prints a URL or a credential.

use agent_types::VoiceIntent;
use serde_json::{Value, json};

use super::{
    record::{ToolCallOutcome, ToolCallRecord},
    replay::{ClipOutcome, ReplaySettings, TimedRecord},
};

/// The clip kinds the totals always show, in this order.
const CATEGORIES: [&str; 4] = ["request", "interrupt", "cancel", "negation_trap"];

/// The result table, one row per clip run, ready to print.
pub fn render_table(outcomes: &[ClipOutcome], repeats: u32) -> String {
    let mut rows: Vec<[String; 7]> = vec![[
        "clip".to_owned(),
        "spoken".to_owned(),
        "expected".to_owned(),
        "model sent".to_owned(),
        "delivered".to_owned(),
        "delay".to_owned(),
        "result".to_owned(),
    ]];
    for outcome in outcomes {
        let clip = if repeats > 1 {
            format!("{} #{}", outcome.file, outcome.repeat)
        } else {
            outcome.file.clone()
        };
        let delay = outcome
            .delay_ms
            .map_or_else(|| "—".to_owned(), |delay| format!("{delay} ms"));
        let verdict = if outcome.pass {
            "PASS".to_owned()
        } else {
            format!("FAIL: {}", outcome.note)
        };
        rows.push([
            clip,
            cell(&outcome.text),
            outcome.expected.clone(),
            cell(&model_sent(&outcome.decisions)),
            cell(&delivered_column(outcome)),
            delay,
            cell(&verdict),
        ]);
    }
    let widths: Vec<usize> = (0..7)
        .map(|column| {
            rows.iter()
                .map(|row| row[column].chars().count())
                .max()
                .unwrap_or_default()
        })
        .collect();
    let mut table = String::new();
    for row in &rows {
        for (column, text) in row.iter().enumerate() {
            table.push_str(text);
            let padding = widths[column].saturating_sub(text.chars().count());
            table.extend(std::iter::repeat_n(' ', padding));
            if column < 6 {
                table.push_str("  ");
            }
        }
        table.push('\n');
    }
    table.trim_end().to_owned()
}

/// Passed and total per category, in `CATEGORIES` order plus any extra kind
/// a manifest brings.
pub fn totals(outcomes: &[ClipOutcome]) -> Vec<(String, usize, usize)> {
    let mut categories: Vec<&str> = CATEGORIES.to_vec();
    for outcome in outcomes {
        if !categories.contains(&outcome.category.as_str()) {
            categories.push(&outcome.category);
        }
    }
    categories
        .into_iter()
        .map(|category| {
            let matching: Vec<&ClipOutcome> = outcomes
                .iter()
                .filter(|outcome| outcome.category == category)
                .collect();
            let total = matching.len();
            let passed = matching.iter().filter(|outcome| outcome.pass).count();
            (category.to_owned(), passed, total)
        })
        .collect()
}

/// The full machine-readable report: every decision, setup exchange, delay
/// and verdict.
pub fn json_report(
    settings: &ReplaySettings,
    outcomes: &[ClipOutcome],
    totals: &[(String, usize, usize)],
) -> Value {
    let clips: Vec<Value> = outcomes
        .iter()
        .map(|outcome| {
            json!({
                "file": outcome.file,
                "text": outcome.text,
                "category": outcome.category,
                "expected": outcome.expected,
                "repeat": outcome.repeat,
                "setup_text": outcome.setup_text,
                "setup_decisions": outcome
                    .setup_decisions
                    .iter()
                    .map(decision_json)
                    .collect::<Vec<_>>(),
                "model_sent": outcome
                    .decisions
                    .iter()
                    .map(|(_, record)| decision_json(record))
                    .collect::<Vec<_>>(),
                "delay_ms": outcome.delay_ms,
                "pass": outcome.pass,
                "note": outcome.note,
            })
        })
        .collect();
    let totals_json: Vec<Value> = totals
        .iter()
        .map(|(category, passed, total)| {
            json!({"category": category, "passed": passed, "total": total})
        })
        .collect();
    let epoch = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|since| since.as_secs())
        .unwrap_or_default();
    json!({
        "repeats": settings.repeats,
        "realtime": settings.realtime,
        "receipt_mode": settings.receipt_mode.as_str(),
        "session_gap_ms": settings.session_gap.as_millis(),
        "clip_dir": settings.clips_dir.display().to_string(),
        "epoch_seconds": epoch,
        "clips": clips,
        "totals": totals_json,
    })
}

fn decision_json(record: &ToolCallRecord) -> Value {
    let (outcome, status, reason) = match &record.outcome {
        ToolCallOutcome::Delivered(_) => ("delivered", Value::Null, Value::Null),
        ToolCallOutcome::Dropped { status, reason } => ("dropped", json!(status), json!(reason)),
    };
    json!({
        "name": record.name,
        "kind": record.kind,
        "text": record.text,
        "outcome": outcome,
        "receipt_status": status,
        "receipt_reason": reason,
    })
}

/// What the model sent, per decision, in arrival order.
fn model_sent(decisions: &[TimedRecord]) -> String {
    if decisions.is_empty() {
        return "—".to_owned();
    }
    decisions
        .iter()
        .map(|(_, record)| {
            let kind = record.kind.as_deref().unwrap_or("-");
            let text = record.text.as_deref().unwrap_or("");
            format!("{}({kind}, \"{text}\")", record.name)
        })
        .collect::<Vec<_>>()
        .join("  +  ")
}

/// What the client delivered after its safety rules; dropped calls show the
/// rule that removed them.
fn delivered_column(outcome: &ClipOutcome) -> String {
    if outcome.decisions.is_empty() {
        return "—".to_owned();
    }
    outcome
        .decisions
        .iter()
        .map(|(_, record)| match &record.outcome {
            ToolCallOutcome::Delivered(VoiceIntent::Delegate { instruction }) => {
                format!("delegate \"{instruction}\"")
            }
            ToolCallOutcome::Delivered(VoiceIntent::Interrupt { correction }) => {
                format!("interrupt \"{correction}\"")
            }
            ToolCallOutcome::Delivered(VoiceIntent::Cancel) => "cancel".to_owned(),
            ToolCallOutcome::Dropped { reason, .. } => format!("dropped ({reason})"),
        })
        .collect::<Vec<_>>()
        .join("; ")
}

/// Keeps long cells readable without hiding the comparison: 72 characters,
/// then an ellipsis.
fn cell(text: &str) -> String {
    if text.chars().count() <= 72 {
        return text.to_owned();
    }
    let truncated: String = text.chars().take(69).collect();
    format!("{truncated}...")
}
