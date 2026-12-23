//! Side-by-side comparison of two scorecards with a paired bootstrap.

use std::collections::BTreeMap;

use crate::scorecard::{Scorecard, Totals};

const BOOTSTRAP_SAMPLES: usize = 10_000;
/// Fixed seed so the same pair of scorecards always gets the same interval.
const BOOTSTRAP_SEED: u64 = 0x8EE1_E7C0_DA7A;
/// Past this share of attempts being infrastructure errors, pass rates are
/// meaningless and no verdict is given.
const MAX_INFRA_PCT: f64 = 10.0;
/// Past this share, the comparison warns that pass rates are noisy, even
/// though a verdict may still be given.
const WARN_INFRA_PCT: f64 = 5.0;

/// Share of all attempts (scored plus infra) that failed for infrastructure.
fn infra_pct(totals: &Totals) -> f64 {
    let attempts = u64::from(totals.runs) + u64::from(totals.infra_errors);
    if attempts == 0 {
        0.0
    } else {
        totals.infra_errors as f64 * 100.0 / attempts as f64
    }
}

/// Small deterministic generator (SplitMix64). No dependency, reproducible runs.
pub struct Rng(u64);

impl Rng {
    #[must_use]
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    pub fn below(&mut self, n: usize) -> usize {
        if n == 0 {
            0
        } else {
            (self.next_u64() % n as u64) as usize
        }
    }
}

/// Per-scenario pass rate: passed scored runs divided by scored runs.
fn scenario_rates(card: &Scorecard) -> BTreeMap<&str, (u32, u32)> {
    let mut rates: BTreeMap<&str, (u32, u32)> = BTreeMap::new();
    for result in &card.results {
        if result.infra_error {
            continue;
        }
        let entry = rates.entry(result.scenario_id.as_str()).or_default();
        entry.1 = entry.1.saturating_add(1);
        if result.passed {
            entry.0 = entry.0.saturating_add(1);
        }
    }
    rates
}

fn rate(pair: &(u32, u32)) -> f64 {
    if pair.1 == 0 {
        0.0
    } else {
        pair.0 as f64 / pair.1 as f64
    }
}

/// Paired bootstrap over scenarios: resample scenario ids with replacement and
/// measure the candidate-minus-base pass-rate difference.
#[must_use]
pub fn bootstrap_interval(base: &Scorecard, candidate: &Scorecard) -> (f64, f64) {
    let base_rates = scenario_rates(base);
    let candidate_rates = scenario_rates(candidate);
    let ids: Vec<&str> = base_rates
        .keys()
        .copied()
        .filter(|id| candidate_rates.contains_key(*id))
        .collect();
    if ids.is_empty() {
        return (0.0, 0.0);
    }
    let mut rng = Rng::new(BOOTSTRAP_SEED);
    let mut diffs = Vec::with_capacity(BOOTSTRAP_SAMPLES);
    for _ in 0..BOOTSTRAP_SAMPLES {
        let mut base_sum = 0.0;
        let mut candidate_sum = 0.0;
        for _ in 0..ids.len() {
            let index = rng.below(ids.len());
            let id = ids[index];
            base_sum += rate(&base_rates[id]);
            candidate_sum += rate(&candidate_rates[id]);
        }
        diffs.push((candidate_sum - base_sum) / ids.len() as f64);
    }
    diffs.sort_by(f64::total_cmp);
    let low = diffs[(BOOTSTRAP_SAMPLES as f64 * 0.05) as usize];
    let high = diffs[(BOOTSTRAP_SAMPLES as f64 * 0.95 - 1.0).max(0.0) as usize];
    (low, high)
}

pub fn verdict(interval: &(f64, f64)) -> &'static str {
    if interval.0 > 0.0 {
        "better"
    } else if interval.1 < 0.0 {
        "worse"
    } else {
        "no clear difference"
    }
}

/// One side's run identity: the policy and the models behind it.
fn identity(card: &Scorecard) -> String {
    let mut line = format!("policy={} planner={}", card.policy, card.planner_model);
    if let Some(kind) = &card.decider_kind {
        let model = card.decider_model.as_deref().unwrap_or("unknown");
        line.push_str(&format!(" decider={kind}/{model}"));
    }
    line
}

/// The full comparison output, ending with the one-line verdict.
#[must_use]
pub fn render(base: &Scorecard, candidate: &Scorecard) -> String {
    let mut out = String::new();
    out.push_str(&format!("compare {} vs {}\n", base.label, candidate.label));
    out.push_str(&format!("  base:      {}\n", identity(base)));
    out.push_str(&format!("  candidate: {}\n", identity(candidate)));
    let (bt, ct) = (&base.totals, &candidate.totals);
    out.push_str(&format!("{:<28}{:>14}{:>14}\n", "", "base", "candidate"));
    for (name, b, c) in [
        (
            "pass_rate",
            format!("{:.3}", bt.pass_rate),
            format!("{:.3}", ct.pass_rate),
        ),
        ("runs", bt.runs.to_string(), ct.runs.to_string()),
        (
            "infra_errors",
            bt.infra_errors.to_string(),
            ct.infra_errors.to_string(),
        ),
        (
            "mean_duration_ms",
            format!("{:.1}", bt.mean_duration_ms),
            format!("{:.1}", ct.mean_duration_ms),
        ),
        (
            "p50_planner_ms",
            bt.p50_planner_ms.to_string(),
            ct.p50_planner_ms.to_string(),
        ),
        (
            "p95_planner_ms",
            bt.p95_planner_ms.to_string(),
            ct.p95_planner_ms.to_string(),
        ),
        (
            "p50_decider_ms",
            bt.p50_decider_ms.to_string(),
            ct.p50_decider_ms.to_string(),
        ),
        (
            "decider_to_planner_ratio",
            format!("{:.3}", bt.decider_to_planner_ratio),
            format!("{:.3}", ct.decider_to_planner_ratio),
        ),
        (
            "escalations_per_task",
            format!("{:.2}", bt.escalations_per_task),
            format!("{:.2}", ct.escalations_per_task),
        ),
        (
            "repeated_mistakes",
            bt.repeated_mistakes.to_string(),
            ct.repeated_mistakes.to_string(),
        ),
        (
            "prefix_cache_hit_pct",
            format!("{:.1}", bt.prefix_cache_hit_pct),
            format!("{:.1}", ct.prefix_cache_hit_pct),
        ),
        (
            "system_prompt_tokens",
            bt.system_prompt_tokens.to_string(),
            ct.system_prompt_tokens.to_string(),
        ),
        (
            "max_ledger_tokens",
            bt.max_ledger_tokens.to_string(),
            ct.max_ledger_tokens.to_string(),
        ),
    ] {
        out.push_str(&format!("{name:<28}{b:>14}{c:>14}\n"));
    }

    let base_rates = scenario_rates(base);
    let candidate_rates = scenario_rates(candidate);
    let mut ids: Vec<&str> = base_rates
        .keys()
        .copied()
        .chain(candidate_rates.keys().copied())
        .collect();
    ids.sort_unstable();
    ids.dedup();
    out.push_str(&format!(
        "\n{:<28}{:>16}{:>16}{:>10}\n",
        "scenario", "base passes", "candidate passes", "delta"
    ));
    let mut better = Vec::new();
    let mut worse = Vec::new();
    for id in ids {
        let b = base_rates.get(id).copied().unwrap_or((0, 0));
        let c = candidate_rates.get(id).copied().unwrap_or((0, 0));
        let delta = rate(&c) - rate(&b);
        out.push_str(&format!(
            "{id:<28}{:>7}/{:<8}{:>7}/{:<8}{:>+10.3}\n",
            b.0, b.1, c.0, c.1, delta
        ));
        if delta > 0.0 {
            better.push(id);
        } else if delta < 0.0 {
            worse.push(id);
        }
    }
    out.push_str(&format!(
        "\nbetter: {}\nworse: {}\n",
        if better.is_empty() {
            "(none)".into()
        } else {
            better.join(", ")
        },
        if worse.is_empty() {
            "(none)".into()
        } else {
            worse.join(", ")
        },
    ));

    let interval = bootstrap_interval(base, candidate);
    out.push_str(&format!(
        "paired bootstrap 90% interval for pass-rate difference: [{:+.3}, {:+.3}]\n",
        interval.0, interval.1
    ));
    let base_infra = infra_pct(&base.totals);
    let candidate_infra = infra_pct(&candidate.totals);
    if base_infra > WARN_INFRA_PCT || candidate_infra > WARN_INFRA_PCT {
        out.push_str(&format!(
            "warning: infrastructure errors above {:.0}% (base {base_infra:.1}%, \
             candidate {candidate_infra:.1}%); pass rates are unreliable\n",
            WARN_INFRA_PCT
        ));
    }
    if base_infra > MAX_INFRA_PCT || candidate_infra > MAX_INFRA_PCT {
        out.push_str(&format!(
            "VERDICT: refused (infra errors: base {base_infra:.1}%, \
             candidate {candidate_infra:.1}%, limit {MAX_INFRA_PCT:.0}%)\n"
        ));
    } else {
        out.push_str(&format!("VERDICT: {}\n", verdict(&interval)));
    }
    out
}

#[cfg(test)]
mod tests;
