//! `agent --probe`: check that every configured model answers.

use std::time::Duration;

use agent_types::Config;
use anyhow::Result;
use model_clients::probe::{self, ProbeResult};

/// Runs every check, prints an aligned table and returns the exit code:
/// 0 when all checks passed, 1 when any failed.
pub async fn probe(config: &Config) -> Result<u8> {
    let results = probe::probe(config).await;
    println!("{}", render_table(&results));
    let failed = results.iter().filter(|result| !result.ok).count();
    if failed > 0 {
        anyhow::bail!(
            "{failed} of {} checks failed. Fix the settings they point at (see config.example.toml and the environment variables named there), then run `agent --probe` again.",
            results.len()
        );
    }
    Ok(0)
}

/// One line per check, in columns that line up.
fn render_table(results: &[ProbeResult]) -> String {
    let check_width = results
        .iter()
        .map(|result| result.name.chars().count())
        .max()
        .unwrap_or(0)
        .max("check".len());
    let latency_width = results
        .iter()
        .map(|result| format_latency(result.latency).len())
        .max()
        .unwrap_or(0)
        .max("latency".len());

    let mut lines = vec![format!(
        "{:<check_width$}  {:<status_width$}  {:>latency_width$}  detail",
        "check",
        "status",
        "latency",
        check_width = check_width,
        status_width = "ok/FAIL".len(),
    )];
    for result in results {
        lines.push(format!(
            "{:<check_width$}  {:<status_width$}  {:>latency_width$}  {}",
            result.name,
            if result.ok { "ok" } else { "FAIL" },
            format_latency(result.latency),
            one_line(&result.detail),
            check_width = check_width,
            status_width = "ok/FAIL".len(),
        ));
    }
    lines.join("\n")
}

fn format_latency(latency: Duration) -> String {
    let millis = latency.as_millis();
    if millis < 1_000 {
        format!("{millis} ms")
    } else {
        format!("{:.1} s", latency.as_secs_f64())
    }
}

/// Detail strings can be long and come from servers; keep them on one line.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}
