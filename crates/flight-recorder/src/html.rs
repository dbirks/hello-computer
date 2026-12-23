use std::{collections::BTreeMap, path::Path};

use agent_types::RunSummary;

use crate::report::TickRow;

pub(crate) fn render_report(
    run_dir: &Path,
    summary: &RunSummary,
    rows: &BTreeMap<u32, TickRow>,
) -> String {
    let cache_hit_rate = if summary.prompt_tokens == 0 {
        0.0
    } else {
        summary.cached_tokens as f64 * 100.0 / summary.prompt_tokens as f64
    };
    let passed = match summary.passed {
        Some(true) => "PASS",
        Some(false) => "FAIL",
        None => "NOT CHECKED",
    };
    let mut html = String::from(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
         <title>Flight recorder report</title><style>",
    );
    html.push_str(CSS);
    html.push_str("</style></head><body><header><h1>Flight recorder report</h1><dl>");
    html.push_str(&format!(
        "<dt>Goal</dt><dd>{}</dd><dt>Outcome</dt><dd>{}</dd><dt>Pass/fail</dt><dd>{}</dd>",
        escape_html(&summary.goal),
        escape_html(&summary.outcome),
        passed
    ));
    html.push_str(&format!(
        "<dt>Time</dt><dd>{} ms</dd><dt>Ticks</dt><dd>{}</dd>\
         <dt>Cache hit rate</dt><dd>{cache_hit_rate:.1}%</dd></dl></header>",
        summary.duration_ms, summary.ticks
    ));
    html.push_str(
        "<main><table><thead><tr><th>Tick</th><th>Screenshot</th><th>Action</th>\
         <th>Target</th><th>Model text</th><th>Latency</th><th>Escalations / mistakes</th>\
         </tr></thead><tbody>",
    );
    for (tick, row) in rows {
        render_row(&mut html, run_dir, *tick, row);
    }
    html.push_str("</tbody></table></main></body></html>");
    html
}

fn render_row(html: &mut String, run_dir: &Path, tick: u32, row: &TickRow) {
    let stem = format!("tick_{tick:03}");
    let annotated = run_dir.join("frames").join(format!("{stem}_annotated.png"));
    let raw = run_dir.join("frames").join(format!("{stem}_raw.png"));
    let image = if annotated.exists() {
        annotated
    } else if raw.exists() {
        raw
    } else {
        annotated
    };
    let relative = image.strip_prefix(run_dir).unwrap_or(&image);
    let source = escape_html(&relative.to_string_lossy().replace('\\', "/"));
    let action = row.action.as_deref().map(escape_html).unwrap_or_default();
    let target = row.target.as_deref().map(escape_html).unwrap_or_default();
    let model = row
        .model_text
        .as_deref()
        .map(escape_html)
        .unwrap_or_default();
    let mut latency = row
        .latency_ms
        .map(|milliseconds| format!("{milliseconds} ms"))
        .unwrap_or_default();
    if let Some(action_latency) = row.action_latency_ms
        && row.latency_ms != Some(action_latency)
    {
        if !latency.is_empty() {
            latency.push_str("; ");
        }
        latency.push_str(&format!("action {action_latency} ms"));
    }
    html.push_str(&format!(
        "<tr><td>{tick}</td><td><img loading=\"lazy\" src=\"{source}\" alt=\"Tick {tick} screenshot\"></td>\
         <td>{action}</td><td>{target}</td><td class=\"model\">{model}</td><td>{latency}</td><td>"
    ));
    for reason in &row.escalations {
        html.push_str(&format!(
            "<div class=\"escalation\">Escalation: {}</div>",
            escape_html(reason)
        ));
    }
    for mistake in &row.mistakes {
        html.push_str(&format!(
            "<div class=\"mistake\">{}</div>",
            escape_html(mistake)
        ));
    }
    html.push_str("</td></tr>");
}

fn escape_html(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&#39;"),
            other => escaped.push(other),
        }
    }
    escaped
}

const CSS: &str = "
:root{color-scheme:light dark;--bg:#fff;--fg:#17202a;--muted:#5b6570;--line:#d8dee5;--panel:#f5f7f9;--bad:#9c2f2f;--warn:#8a5500}
@media (prefers-color-scheme:dark){:root{--bg:#111418;--fg:#edf1f5;--muted:#b0bac5;--line:#35404b;--panel:#1b2128;--bad:#ff9b9b;--warn:#ffd080}}
*{box-sizing:border-box}body{margin:0;background:var(--bg);color:var(--fg);font:14px/1.45 system-ui,sans-serif}header,main{max-width:1500px;margin:auto;padding:20px}h1{margin-top:0}dl{display:grid;grid-template-columns:max-content 1fr;gap:5px 16px}dt{color:var(--muted);font-weight:600}dd{margin:0;overflow-wrap:anywhere}table{border-collapse:collapse;width:100%;background:var(--panel)}th,td{border:1px solid var(--line);padding:8px;text-align:left;vertical-align:top}th{background:var(--panel)}td.model{white-space:pre-wrap;min-width:220px;max-width:520px}img{display:block;max-width:360px;height:auto;border:1px solid var(--line)}.escalation,.mistake{padding:3px 5px;margin:2px 0;border-radius:3px;overflow-wrap:anywhere}.escalation{color:var(--bad);background:color-mix(in srgb,var(--bad) 12%,transparent)}.mistake{color:var(--warn);background:color-mix(in srgb,var(--warn) 14%,transparent)}
";
