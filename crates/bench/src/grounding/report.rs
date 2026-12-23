use std::collections::BTreeMap;
use std::time::{SystemTime, UNIX_EPOCH};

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
    /// The model answered (0, 0), which means it gave up rather than located
    /// the target. Such answers are neither hits nor distance-scored misses.
    #[serde(default)]
    pub no_answer: bool,
    pub latency_ms: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct SizeReport {
    pub hits: usize,
    pub total: usize,
    pub errors: usize,
    pub hit_rate: f64,
    pub hit_rate_ci_low: f64,
    pub hit_rate_ci_high: f64,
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
    pub no_answers: usize,
    pub hit_rate: f64,
    pub hit_rate_ci_low: f64,
    pub hit_rate_ci_high: f64,
    pub hit_rate_by_size: BTreeMap<String, SizeReport>,
    pub median_miss_distance_px: Option<f64>,
    pub latency_p50_ms: Option<u64>,
    pub latency_p95_ms: Option<u64>,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub cached_tokens: u64,
    /// (prompt + completion) tokens divided by scored targets.
    pub tokens_per_target: f64,
    /// UTC date the run finished, `YYYY-MM-DD`.
    #[serde(default)]
    pub date: String,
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
            .filter(|result| result.hit == Some(false) && !result.no_answer)
            .count();
        let errors = results
            .iter()
            .filter(|result| result.error.is_some())
            .count();
        let no_answers = results.iter().filter(|result| result.no_answer).count();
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
            let (low, high) = wilson_interval(size.hits, size.total);
            size.hit_rate_ci_low = low;
            size.hit_rate_ci_high = high;
        }
        let mut distances: Vec<f64> = results
            .iter()
            .filter(|result| result.hit == Some(false) && !result.no_answer)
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
        let prompt_tokens = u64::from(usage.prompt_tokens);
        let completion_tokens = u64::from(usage.completion_tokens);
        let (ci_low, ci_high) = wilson_interval(hits, sample);
        Self {
            model: model.to_owned(),
            backend: backend.to_owned(),
            seed,
            requested,
            sample,
            hits,
            misses,
            errors,
            no_answers,
            hit_rate: if sample == 0 {
                0.0
            } else {
                hits as f64 / sample as f64
            },
            hit_rate_ci_low: ci_low,
            hit_rate_ci_high: ci_high,
            hit_rate_by_size: sizes,
            median_miss_distance_px,
            latency_p50_ms: percentile(&latencies, 50),
            latency_p95_ms: percentile(&latencies, 95),
            prompt_tokens,
            completion_tokens,
            cached_tokens: u64::from(usage.cached_tokens),
            tokens_per_target: if sample == 0 {
                0.0
            } else {
                (prompt_tokens + completion_tokens) as f64 / sample as f64
            },
            date: utc_today(),
            results,
        }
    }
}

/// 95% Wilson score interval for `hits` successes out of `total` trials.
///
/// The interval widens for small samples, so a difference between two models
/// is only meaningful when the intervals do not overlap much.
fn wilson_interval(hits: usize, total: usize) -> (f64, f64) {
    if total == 0 {
        return (0.0, 0.0);
    }
    // Two-sided 95% normal quantile.
    const Z: f64 = 1.959_963_985;
    let total = total as f64;
    let rate = hits as f64 / total;
    let z_squared = Z * Z;
    let denominator = 1.0 + z_squared / total;
    let centre = rate + z_squared / (2.0 * total);
    let spread = Z * ((rate * (1.0 - rate) / total) + z_squared / (4.0 * total * total)).sqrt();
    let low = ((centre - spread) / denominator).clamp(0.0, 1.0);
    let high = ((centre + spread) / denominator).clamp(0.0, 1.0);
    (low, high)
}

/// Today's UTC date as `YYYY-MM-DD`.
///
/// `bench` has no date dependency, so the day count since the Unix epoch is
/// converted with Howard Hinnant's `civil_from_days` algorithm.
fn utc_today() -> String {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|value| value.as_secs() as i64)
        .unwrap_or(0);
    let (year, month, day) = civil_from_days(seconds.div_euclid(86_400));
    format!("{year:04}-{month:02}-{day:02}")
}

/// Converts days since 1970-01-01 into a (year, month, day) tuple.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    // Shift so that 1 March starts a year; leap days then end the year.
    let shifted = days + 719_468;
    let era = if shifted >= 0 {
        shifted
    } else {
        shifted - 146_096
    } / 146_097;
    let day_of_era = (shifted - era * 146_097) as u64;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era as i64 + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = (day_of_year - (153 * month_index + 2) / 5 + 1) as u32;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    } as u32;
    // A March-based year means January and February belong to the next year.
    (year + i64::from(month <= 2), month, day)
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
    row(&mut output, "Scored targets", reports, |report| {
        report.sample.to_string()
    });
    row(&mut output, "Hit rate", reports, |report| {
        percent(report.hit_rate)
    });
    row(&mut output, "Hit rate 95% CI (Wilson)", reports, |report| {
        if report.sample == 0 {
            "\u{2014}".into()
        } else {
            format!(
                "[{:.1}%, {:.1}%]",
                report.hit_rate_ci_low * 100.0,
                report.hit_rate_ci_high * 100.0
            )
        }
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
    row(&mut output, "Misses", reports, |report| {
        report.misses.to_string()
    });
    row(&mut output, "No answers", reports, |report| {
        report.no_answers.to_string()
    });
    row(&mut output, "Tokens per target", reports, |report| {
        format!("{:.0}", report.tokens_per_target)
    });
    row(&mut output, "Run date", reports, |report| {
        if report.date.is_empty() {
            "\u{2014}".into()
        } else {
            report.date.clone()
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn record(
        hit: Option<bool>,
        no_answer: bool,
        error: Option<&str>,
        latency_ms: u64,
    ) -> ResultRecord {
        ResultRecord {
            target_index: 0,
            image: "screen.png".into(),
            app: "mail".into(),
            label: "Inbox".into(),
            size: "medium".into(),
            hit,
            error: error.map(str::to_owned),
            distance_px: None,
            point: None,
            confidence: None,
            no_answer,
            latency_ms,
        }
    }

    #[test]
    fn wilson_matches_known_intervals() {
        let (low, high) = wilson_interval(50, 100);
        assert!((low - 0.4038).abs() < 0.001, "low was {low}");
        assert!((high - 0.5962).abs() < 0.001, "high was {high}");
        let (low, high) = wilson_interval(0, 10);
        assert_eq!(low, 0.0);
        assert!(high > 0.2 && high < 0.35, "high was {high}");
        assert_eq!(wilson_interval(0, 0), (0.0, 0.0));
        let (low, high) = wilson_interval(1, 2);
        assert!(low < 0.5 && high > 0.5);
    }

    #[test]
    fn civil_dates_are_correct() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(1), (1970, 1, 2));
        // 1970-01-01 plus 30 years, including the leap days up to 2000.
        assert_eq!(civil_from_days(10_957), (2000, 1, 1));
        assert_eq!(civil_from_days(19_723), (2024, 1, 1));
        // A leap day: 2024-02-29 is 59 days into 2024.
        assert_eq!(civil_from_days(19_723 + 59), (2024, 2, 29));
    }

    #[test]
    fn utc_today_has_the_right_shape() {
        let today = utc_today();
        let parts: Vec<&str> = today.split('-').collect();
        assert_eq!(parts.len(), 3);
        assert_eq!(parts[0].len(), 4);
        assert_eq!(parts[1].len(), 2);
        assert_eq!(parts[2].len(), 2);
    }

    #[test]
    fn counts_separate_no_answers_from_misses() {
        let results = vec![
            record(Some(true), false, None, 10),
            record(Some(false), false, None, 10),
            record(None, true, None, 10),
            record(None, false, Some("boom"), 0),
        ];
        let usage = Usage {
            prompt_tokens: 300,
            completion_tokens: 100,
            cached_tokens: 0,
        };
        let report = Report::new("test", "chat", 1, 4, results, usage);
        assert_eq!(report.sample, 4);
        assert_eq!(report.hits, 1);
        assert_eq!(report.misses, 1);
        assert_eq!(report.no_answers, 1);
        assert_eq!(report.errors, 1);
        assert_eq!(report.hit_rate, 0.25);
        assert!(report.hit_rate_ci_low < report.hit_rate);
        assert!(report.hit_rate_ci_high > report.hit_rate);
        // 400 tokens over 4 targets.
        assert_eq!(report.tokens_per_target, 100.0);
        assert!(!report.date.is_empty());
    }
}
