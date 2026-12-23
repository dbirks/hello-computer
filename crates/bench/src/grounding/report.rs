use std::collections::BTreeMap;

use agent_types::Usage;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct ResultRecord {
    pub target_index: usize,
    pub image: String,
    pub app: String,
    pub label: String,
    pub size: String,
    pub hit: Option<bool>,
    pub error: Option<String>,
    pub distance_px: Option<f64>,
    pub point: Option<[f64; 2]>,
    pub confidence: Option<f64>,
    pub latency_ms: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct SizeReport {
    pub hits: usize,
    pub total: usize,
    pub errors: usize,
    pub hit_rate: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Report {
    pub model: String,
    pub backend: String,
    pub seed: u64,
    pub requested: usize,
    pub sample: usize,
    pub hits: usize,
    pub misses: usize,
    pub errors: usize,
    pub hit_rate: f64,
    pub hit_rate_by_size: BTreeMap<String, SizeReport>,
    pub median_miss_distance_px: Option<f64>,
    pub latency_p50_ms: Option<u64>,
    pub latency_p95_ms: Option<u64>,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub cached_tokens: u64,
    #[serde(default)]
    pub results: Vec<ResultRecord>,
}

impl Report {
    pub fn new(
        model: &str,
        backend: &str,
        seed: u64,
        requested: usize,
        results: Vec<ResultRecord>,
        usage: Usage,
    ) -> Self {
        let sample = results.len();
        let hits = results
            .iter()
            .filter(|result| result.hit == Some(true))
            .count();
        let misses = results
            .iter()
            .filter(|result| result.hit == Some(false))
            .count();
        let errors = results
            .iter()
            .filter(|result| result.error.is_some())
            .count();
        let mut sizes: BTreeMap<String, SizeReport> = BTreeMap::new();
        for result in &results {
            let size = sizes.entry(result.size.clone()).or_default();
            size.total += 1;
            size.errors += usize::from(result.error.is_some());
            size.hits += usize::from(result.hit == Some(true));
        }
        for size in sizes.values_mut() {
            size.hit_rate = if size.total == 0 {
                0.0
            } else {
                size.hits as f64 / size.total as f64
            };
        }
        let mut distances: Vec<f64> = results
            .iter()
            .filter(|result| result.hit == Some(false))
            .filter_map(|result| result.distance_px)
            .collect();
        distances.sort_by(f64::total_cmp);
        let median_miss_distance_px = median(&distances);
        let mut latencies: Vec<u64> = results
            .iter()
            .filter(|result| result.error.is_none())
            .map(|result| result.latency_ms)
            .collect();
        latencies.sort_unstable();
        Self {
            model: model.to_owned(),
            backend: backend.to_owned(),
            seed,
            requested,
            sample,
            hits,
            misses,
            errors,
            hit_rate: if sample == 0 {
                0.0
            } else {
                hits as f64 / sample as f64
            },
            hit_rate_by_size: sizes,
            median_miss_distance_px,
            latency_p50_ms: percentile(&latencies, 50),
            latency_p95_ms: percentile(&latencies, 95),
            prompt_tokens: u64::from(usage.prompt_tokens),
            completion_tokens: u64::from(usage.completion_tokens),
            cached_tokens: u64::from(usage.cached_tokens),
            results,
        }
    }
}

fn median(values: &[f64]) -> Option<f64> {
    match values.len() {
        0 => None,
        length if length % 2 == 1 => values.get(length / 2).copied(),
        length => {
            let right = values.get(length / 2).copied()?;
            let left = values.get(length / 2 - 1).copied()?;
            Some((left + right) / 2.0)
        }
    }
}

fn percentile(values: &[u64], percent: usize) -> Option<u64> {
    if values.is_empty() {
        return None;
    }
    let index = (values.len() - 1).saturating_mul(percent) / 100;
    values.get(index).copied()
}

pub fn markdown(reports: &[Report]) -> String {
    let mut output = String::from("| Metric |");
    for report in reports {
        output.push_str(&format!(" {} |", report.model));
    }
    output.push_str("\n|---|");
    for _ in reports {
        output.push_str("---:|");
    }
    output.push('\n');
    row(&mut output, "Hit rate", reports, |report| {
        percent(report.hit_rate)
    });
    for size in ["small", "medium", "large"] {
        row(
            &mut output,
            &format!("{size} hit rate"),
            reports,
            |report| {
                report
                    .hit_rate_by_size
                    .get(size)
                    .map(|value| percent(value.hit_rate))
                    .unwrap_or_else(|| "—".into())
            },
        );
    }
    row(
        &mut output,
        "Median miss distance (px)",
        reports,
        |report| {
            report
                .median_miss_distance_px
                .map(|value| format!("{value:.1}"))
                .unwrap_or_else(|| "—".into())
        },
    );
    row(&mut output, "Latency p50 (ms)", reports, |report| {
        report
            .latency_p50_ms
            .map(|value| value.to_string())
            .unwrap_or_else(|| "—".into())
    });
    row(&mut output, "Latency p95 (ms)", reports, |report| {
        report
            .latency_p95_ms
            .map(|value| value.to_string())
            .unwrap_or_else(|| "—".into())
    });
    row(&mut output, "Errors", reports, |report| {
        report.errors.to_string()
    });
    row(&mut output, "Prompt tokens", reports, |report| {
        report.prompt_tokens.to_string()
    });
    row(&mut output, "Completion tokens", reports, |report| {
        report.completion_tokens.to_string()
    });
    output
}

fn row(output: &mut String, name: &str, reports: &[Report], value: impl Fn(&Report) -> String) {
    output.push_str(&format!("| {name} |"));
    for report in reports {
        output.push_str(&format!(" {} |", value(report)));
    }
    output.push('\n');
}

fn percent(value: f64) -> String {
    format!("{:.1}%", value * 100.0)
}
