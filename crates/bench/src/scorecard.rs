//! Scorecard shape, totals maths, shard merging, and the printable table.

use std::collections::BTreeSet;

use agent_types::{Effort, config::Config, config::DeciderKind, config::EnginePolicy};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

/// One completed (or infrastructure-failed) scenario run.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunResult {
    pub scenario_id: String,
    pub repeat: u32,
    pub passed: bool,
    /// Environment failure (transport, timeout, rate limit, HTTP status, desktop
    /// I/O): retried once, never counted as an agent failure.
    pub infra_error: bool,
    /// True when this unit was retried after an infrastructure failure.
    #[serde(default)]
    pub retried: bool,
    /// The first attempt's failure reason, kept when a retry happened.
    #[serde(default)]
    pub retry_reason: Option<String>,
    pub status: String,
    pub failed_checks: Vec<String>,
    pub duration_ms: u64,
    pub ticks: u32,
    pub planner_calls: u32,
    pub escalations: u32,
    /// Escalations with reason "decider_error": the decision model was
    /// unreachable, so the run is infrastructure, not a result.
    #[serde(default)]
    pub decider_errors: u32,
    pub repeated_mistakes: u32,
    /// Interrupts the simulated user never got to send before the run ended.
    #[serde(default)]
    pub interrupt_not_delivered: u32,
    pub prompt_tokens: u64,
    pub cached_tokens: u64,
    pub completion_tokens: u64,
    pub run_dir: Option<String>,
    pub planner_latencies_ms: Vec<u64>,
    pub decider_latencies_ms: Vec<u64>,
    pub max_ledger_tokens: u32,
}

impl RunResult {
    /// A placeholder used when a run never produced a recorder summary.
    #[must_use]
    pub fn infra(scenario_id: &str, repeat: u32, status: &str, detail: &str) -> Self {
        Self {
            scenario_id: scenario_id.into(),
            repeat,
            passed: false,
            infra_error: true,
            retried: false,
            retry_reason: None,
            status: status.into(),
            failed_checks: vec![detail.into()],
            duration_ms: 0,
            ticks: 0,
            planner_calls: 0,
            escalations: 0,
            decider_errors: 0,
            repeated_mistakes: 0,
            interrupt_not_delivered: 0,
            prompt_tokens: 0,
            cached_tokens: 0,
            completion_tokens: 0,
            run_dir: None,
            planner_latencies_ms: Vec::new(),
            decider_latencies_ms: Vec::new(),
            max_ledger_tokens: 0,
        }
    }
}

/// The numbers a totals computation needs, without any scenario identity.
/// Hidden (holdout) cards store these so shards can still be merged.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HiddenUnit {
    pub passed: bool,
    pub infra_error: bool,
    #[serde(default)]
    pub retried: bool,
    pub duration_ms: u64,
    pub planner_calls: u32,
    pub escalations: u32,
    #[serde(default)]
    pub decider_errors: u32,
    pub repeated_mistakes: u32,
    #[serde(default)]
    pub interrupt_not_delivered: u32,
    pub prompt_tokens: u64,
    pub cached_tokens: u64,
    pub max_ledger_tokens: u32,
    pub planner_latencies_ms: Vec<u64>,
    pub decider_latencies_ms: Vec<u64>,
}

impl From<&RunResult> for HiddenUnit {
    fn from(result: &RunResult) -> Self {
        Self {
            passed: result.passed,
            infra_error: result.infra_error,
            retried: result.retried,
            duration_ms: result.duration_ms,
            planner_calls: result.planner_calls,
            escalations: result.escalations,
            decider_errors: result.decider_errors,
            repeated_mistakes: result.repeated_mistakes,
            interrupt_not_delivered: result.interrupt_not_delivered,
            prompt_tokens: result.prompt_tokens,
            cached_tokens: result.cached_tokens,
            max_ledger_tokens: result.max_ledger_tokens,
            planner_latencies_ms: result.planner_latencies_ms.clone(),
            decider_latencies_ms: result.decider_latencies_ms.clone(),
        }
    }
}

/// The numbers a totals computation needs, shared by detailed and hidden units.
#[derive(Debug)]
struct UnitFacts {
    passed: bool,
    infra_error: bool,
    retried: bool,
    duration_ms: u64,
    planner_calls: u32,
    escalations: u32,
    decider_errors: u32,
    repeated_mistakes: u32,
    interrupt_not_delivered: u32,
    prompt_tokens: u64,
    cached_tokens: u64,
    max_ledger_tokens: u32,
    planner_latencies_ms: Vec<u64>,
    decider_latencies_ms: Vec<u64>,
}

impl UnitFacts {
    fn from_result(result: &RunResult) -> Self {
        Self {
            passed: result.passed,
            infra_error: result.infra_error,
            retried: result.retried,
            duration_ms: result.duration_ms,
            planner_calls: result.planner_calls,
            escalations: result.escalations,
            decider_errors: result.decider_errors,
            repeated_mistakes: result.repeated_mistakes,
            interrupt_not_delivered: result.interrupt_not_delivered,
            prompt_tokens: result.prompt_tokens,
            cached_tokens: result.cached_tokens,
            max_ledger_tokens: result.max_ledger_tokens,
            planner_latencies_ms: result.planner_latencies_ms.clone(),
            decider_latencies_ms: result.decider_latencies_ms.clone(),
        }
    }

    fn from_unit(unit: &HiddenUnit) -> Self {
        Self {
            passed: unit.passed,
            infra_error: unit.infra_error,
            retried: unit.retried,
            duration_ms: unit.duration_ms,
            planner_calls: unit.planner_calls,
            escalations: unit.escalations,
            decider_errors: unit.decider_errors,
            repeated_mistakes: unit.repeated_mistakes,
            interrupt_not_delivered: unit.interrupt_not_delivered,
            prompt_tokens: unit.prompt_tokens,
            cached_tokens: unit.cached_tokens,
            max_ledger_tokens: unit.max_ledger_tokens,
            planner_latencies_ms: unit.planner_latencies_ms.clone(),
            decider_latencies_ms: unit.decider_latencies_ms.clone(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Totals {
    pub pass_rate: f64,
    pub runs: u32,
    pub infra_errors: u32,
    /// Escalations with reason "decider_error" across all units. These runs
    /// count as infrastructure; the total says how many decision-model
    /// failures they carried.
    #[serde(default)]
    pub decider_errors: u32,
    pub retries: u32,
    pub mean_duration_ms: f64,
    pub p50_planner_ms: u64,
    pub p95_planner_ms: u64,
    pub p50_decider_ms: u64,
    pub decider_to_planner_ratio: f64,
    pub escalations_per_task: f64,
    pub repeated_mistakes: u32,
    pub interrupts_not_delivered: u32,
    pub prefix_cache_hit_pct: f64,
    pub system_prompt_tokens: u32,
    pub max_ledger_tokens: u32,
}

/// The engine and planner settings that change what a run does. Recorded
/// with every card so two cards can be told apart later. Deliberately
/// leaves out base URLs and keys, which never belong in a scorecard.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EngineSettings {
    pub max_ticks: u32,
    pub no_progress_limit: u32,
    pub settle_ms: u64,
    pub ledger_compact_threshold: u32,
    pub planner_effort: Effort,
    pub planner_temperature: f64,
}

impl EngineSettings {
    /// Takes only the settings that affect results; nothing else.
    #[must_use]
    pub fn from_config(config: &Config) -> Self {
        Self {
            max_ticks: config.engine.max_ticks,
            no_progress_limit: config.engine.no_progress_limit,
            settle_ms: config.engine.settle_ms,
            ledger_compact_threshold: config.engine.ledger_compact_threshold,
            planner_effort: config.planner.effort,
            planner_temperature: config.planner.temperature,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scorecard {
    pub label: String,
    pub started_at: String,
    pub git_sha: String,
    pub policy: String,
    pub planner_model: String,
    /// Which decider the split policy used; absent on direct runs and on
    /// cards written before this field existed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decider_kind: Option<String>,
    /// The decider's model; the planner's model when the decider is "chat".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decider_model: Option<String>,
    /// Settings that affect results, so two cards can be told apart. Old
    /// cards without it load as None.
    #[serde(default)]
    pub engine: Option<EngineSettings>,
    #[serde(default)]
    pub hide_details: bool,
    #[serde(default)]
    pub results: Vec<RunResult>,
    /// Identity-free units, stored instead of `results` when details are hidden.
    #[serde(default)]
    pub hidden_units: Vec<HiddenUnit>,
    pub totals: Totals,
    /// Stands up for `infra_errors` being counted separately from agent failures.
    #[serde(default)]
    pub notes: Vec<String>,
}

impl Scorecard {
    #[must_use]
    pub fn new(
        label: &str,
        started_at: &str,
        git_sha: &str,
        policy: &str,
        planner_model: &str,
    ) -> Self {
        Self {
            label: label.into(),
            started_at: started_at.into(),
            git_sha: git_sha.into(),
            policy: policy.into(),
            planner_model: planner_model.into(),
            decider_kind: None,
            decider_model: None,
            engine: None,
            hide_details: false,
            results: Vec::new(),
            hidden_units: Vec::new(),
            totals: Totals::default(),
            notes: vec![
                "infra_error runs are infrastructure failures (transport, timeout, \
                 rate limit, HTTP status, desktop I/O, or decider_error escalations \
                 from a decision model that was down); they are retried once and \
                 excluded from pass_rate, never counted as agent failures"
                    .into(),
            ],
        }
    }

    /// A card for one run: the policy, the decider and the engine settings
    /// come from the config, so the card always says what actually ran.
    ///
    /// # Errors
    /// Fails when the policy needs a decider that the config does not give.
    pub fn from_config(
        label: &str,
        started_at: &str,
        git_sha: &str,
        policy: EnginePolicy,
        config: &Config,
    ) -> Result<Self> {
        let mut card = Self::new(
            label,
            started_at,
            git_sha,
            policy.as_str(),
            &config.planner.model,
        );
        card.engine = Some(EngineSettings::from_config(config));
        if matches!(policy, EnginePolicy::Split | EnginePolicy::Replay) {
            let (kind, model) = match config.decider.kind {
                DeciderKind::Chat => ("chat", config.planner.model.as_str()),
                DeciderKind::Valen => ("valen", config.decider.model.as_str()),
                DeciderKind::Off => bail!(
                    "policy \"{}\" needs a decider: set [decider] kind to \"chat\" \
                     or \"valen\" (or set DECIDER_KIND)",
                    policy.as_str()
                ),
            };
            card.decider_kind = Some(kind.to_owned());
            card.decider_model = Some(model.to_owned());
        }
        Ok(card)
    }
}

/// Nearest-rank percentile: rank = ceil(p * N / 100), one-based.
#[must_use]
pub fn percentile(sorted: &[u64], percent: u64) -> u64 {
    if sorted.is_empty() {
        return 0;
    }
    let rank = (u128::from(percent) * sorted.len() as u128).div_ceil(100);
    let index = usize::try_from(rank.saturating_sub(1))
        .unwrap_or(usize::MAX)
        .min(sorted.len() - 1);
    sorted[index]
}

/// Current UTC time as `YYYY-MM-DDTHH:MM:SSZ`, without pulling in a date crate.
#[must_use]
pub fn utc_timestamp() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or_default();
    let days = secs.div_euclid(86_400);
    let rest = secs.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rest / 3600,
        (rest % 3600) / 60,
        rest % 60
    )
}

/// Days since 1970-01-01 to a civil date (Howard Hinnant's algorithm).
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let day_of_era = z - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted = (5 * day_of_year + 2) / 153;
    let day = (day_of_year - (153 * shifted + 2) / 5 + 1) as u32;
    let month = if shifted < 10 {
        shifted + 3
    } else {
        shifted - 9
    } as u32;
    let year = if month <= 2 { year + 1 } else { year };
    (year, month, day)
}

/// Computes every total from unit facts. Infra units are counted separately.
fn totals_from(facts: &[UnitFacts], system_prompt_tokens: u32) -> Totals {
    let scored: Vec<&UnitFacts> = facts.iter().filter(|f| !f.infra_error).collect();
    let runs = scored.len();
    let passed = scored.iter().filter(|f| f.passed).count();
    let mut durations: Vec<u64> = scored
        .iter()
        .filter(|f| f.passed)
        .map(|f| f.duration_ms)
        .collect();
    durations.sort_unstable();
    let mean_duration_ms = if durations.is_empty() {
        0.0
    } else {
        durations.iter().sum::<u64>() as f64 / durations.len() as f64
    };

    let mut planner: Vec<u64> = facts
        .iter()
        .flat_map(|f| f.planner_latencies_ms.iter().copied())
        .collect();
    planner.sort_unstable();
    let mut decider: Vec<u64> = facts
        .iter()
        .flat_map(|f| f.decider_latencies_ms.iter().copied())
        .collect();
    decider.sort_unstable();

    let planner_calls: u64 = facts.iter().map(|f| u64::from(f.planner_calls)).sum();
    // DirectPolicy has no separate decider; the ratio counts decider ticks
    // against planner calls so a split policy reads as > 0.
    let decider_ratio = if planner_calls == 0 {
        0.0
    } else {
        decider.len() as f64 / planner_calls as f64
    };

    let escalations: u32 = facts.iter().map(|f| f.escalations).sum();
    let decider_errors: u32 = facts.iter().map(|f| f.decider_errors).sum();
    let repeated: u32 = facts.iter().map(|f| f.repeated_mistakes).sum();
    let undelivered: u32 = facts.iter().map(|f| f.interrupt_not_delivered).sum();
    let retries: u32 = facts.iter().filter(|f| f.retried).count() as u32;
    let prompt: u64 = facts.iter().map(|f| f.prompt_tokens).sum();
    let cached: u64 = facts.iter().map(|f| f.cached_tokens).sum();
    let max_ledger = facts.iter().map(|f| f.max_ledger_tokens).max().unwrap_or(0);

    Totals {
        pass_rate: if runs == 0 {
            0.0
        } else {
            passed as f64 / runs as f64
        },
        runs: u32::try_from(runs).unwrap_or(u32::MAX),
        infra_errors: u32::try_from(facts.len() - runs).unwrap_or(u32::MAX),
        decider_errors,
        retries,
        mean_duration_ms,
        p50_planner_ms: percentile(&planner, 50),
        p95_planner_ms: percentile(&planner, 95),
        p50_decider_ms: percentile(&decider, 50),
        decider_to_planner_ratio: decider_ratio,
        escalations_per_task: if runs == 0 {
            0.0
        } else {
            escalations as f64 / runs as f64
        },
        repeated_mistakes: repeated,
        interrupts_not_delivered: undelivered,
        prefix_cache_hit_pct: if prompt == 0 {
            0.0
        } else {
            cached as f64 * 100.0 / prompt as f64
        },
        system_prompt_tokens,
        max_ledger_tokens: max_ledger,
    }
}

/// Computes every total from the finished run results.
#[must_use]
pub fn compute_totals(results: &[RunResult], system_prompt_tokens: u32) -> Totals {
    let facts: Vec<UnitFacts> = results.iter().map(UnitFacts::from_result).collect();
    totals_from(&facts, system_prompt_tokens)
}

/// Computes every total from hidden (identity-free) units, for merge.
#[must_use]
pub fn compute_totals_units(units: &[HiddenUnit], system_prompt_tokens: u32) -> Totals {
    let facts: Vec<UnitFacts> = units.iter().map(UnitFacts::from_unit).collect();
    totals_from(&facts, system_prompt_tokens)
}

/// Joins shard scorecards into one and recomputes the totals from the results.
///
/// All cards must share label, git sha, policy, planner model and decider,
/// and no (scenario, repeat) pair may appear twice.
pub fn merge_cards(cards: &[Scorecard]) -> Result<Scorecard> {
    let first = cards
        .first()
        .context("merge needs at least one scorecard")?;
    for card in &cards[1..] {
        for (field, a, b) in [
            ("label", &first.label, &card.label),
            ("git_sha", &first.git_sha, &card.git_sha),
            ("policy", &first.policy, &card.policy),
            ("planner_model", &first.planner_model, &card.planner_model),
        ] {
            if a != b {
                bail!("{field} differs between scorecards: {a:?} vs {b:?}");
            }
        }
        for (field, a, b) in [
            (
                "decider_kind",
                first.decider_kind.as_deref(),
                card.decider_kind.as_deref(),
            ),
            (
                "decider_model",
                first.decider_model.as_deref(),
                card.decider_model.as_deref(),
            ),
        ] {
            if a != b {
                bail!("{field} differs between scorecards: {a:?} vs {b:?}");
            }
        }
        if card.hide_details != first.hide_details {
            bail!("cannot merge a hidden scorecard with a detailed one");
        }
    }

    let mut merged = Scorecard::new(
        &first.label,
        &first.started_at,
        &first.git_sha,
        &first.policy,
        &first.planner_model,
    );
    merged.hide_details = first.hide_details;
    merged.decider_kind = first.decider_kind.clone();
    merged.decider_model = first.decider_model.clone();
    merged.engine = first.engine.clone();
    merged.notes = first.notes.clone();
    let system_prompt_tokens = first.totals.system_prompt_tokens;

    if first.hide_details {
        // Hidden cards carry no ids, so duplicate pairs cannot be detected.
        for card in cards {
            merged
                .hidden_units
                .extend(card.hidden_units.iter().cloned());
        }
        merged.totals = compute_totals_units(&merged.hidden_units, system_prompt_tokens);
    } else {
        let mut seen = BTreeSet::new();
        for card in cards {
            for result in &card.results {
                let key = (result.scenario_id.clone(), result.repeat);
                if !seen.insert(key.clone()) {
                    bail!(
                        "duplicate (scenario, repeat) pair: {} repeat {}",
                        key.0,
                        key.1
                    );
                }
                merged.results.push(result.clone());
            }
        }
        merged.totals = compute_totals(&merged.results, system_prompt_tokens);
    }
    merged
        .notes
        .push(format!("merged from {} shard scorecards", cards.len()));
    Ok(merged)
}

/// The readable table printed after every run and stored in the log.
#[must_use]
pub fn render_table(card: &Scorecard) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "bench scorecard\n  label: {}\n  started: {}\n  git: {}\n  policy: {}  planner: {}\n",
        card.label, card.started_at, card.git_sha, card.policy, card.planner_model
    ));
    if let Some(kind) = &card.decider_kind {
        let model = card.decider_model.as_deref().unwrap_or("unknown");
        out.push_str(&format!("  decider: {kind} {model}\n"));
    }
    if let Some(settings) = &card.engine {
        out.push_str(&format!(
            "  engine: max_ticks={} no_progress_limit={} settle_ms={} \
             ledger_compact_threshold={} effort={} temperature={}\n",
            settings.max_ticks,
            settings.no_progress_limit,
            settings.settle_ms,
            settings.ledger_compact_threshold,
            format!("{:?}", settings.planner_effort).to_lowercase(),
            settings.planner_temperature,
        ));
    }
    if !card.results.is_empty() {
        out.push_str(&format!(
            "\n{:<24}{:>4}{:>8}{:>9}{:>7}{:>7}{:>6}{:>9}{:>8}\n",
            "scenario", "rep", "result", "duration", "ticks", "calls", "esc", "mistakes", "undeliv"
        ));
        for result in &card.results {
            let status = if result.infra_error {
                "infra".to_string()
            } else if result.passed {
                "pass".to_string()
            } else {
                "FAIL".to_string()
            };
            out.push_str(&format!(
                "{:<24}{:>4}{:>8}{:>9}{:>7}{:>7}{:>6}{:>9}{:>8}\n",
                result.scenario_id,
                result.repeat,
                status,
                result.duration_ms,
                result.ticks,
                result.planner_calls,
                result.escalations,
                result.repeated_mistakes,
                result.interrupt_not_delivered
            ));
            if let Some(reason) = &result.retry_reason {
                out.push_str(&format!("    - retried; first failure: {reason}\n"));
            }
            if result.decider_errors > 0 {
                out.push_str(&format!(
                    "    - {} decider error escalation(s): decision model unreachable\n",
                    result.decider_errors
                ));
            }
            for check in &result.failed_checks {
                out.push_str(&format!("    - {check}\n"));
            }
        }
    }
    let t = &card.totals;
    let attempts = u64::from(t.runs) + u64::from(t.infra_errors);
    let infra_pct = if attempts == 0 {
        0.0
    } else {
        t.infra_errors as f64 * 100.0 / attempts as f64
    };
    out.push_str(&format!(
        "\ntotals\n  pass_rate: {pass_rate:.3} over {runs} runs \
         ({infra} infra errors = {infra_pct:.1}% of attempts, {retries} retried)\n  \
         decider_errors: {de}\n  \
         mean_duration_ms (passed): {mean:.1}\n  \
         p50_planner_ms: {p50p}  p95_planner_ms: {p95p}  p50_decider_ms: {p50d}\n  \
         decider_to_planner_ratio: {ratio:.3}  escalations_per_task: {esc:.2}\n  \
         repeated_mistakes: {rep}  interrupts_not_delivered: {undel}  \
         prefix_cache_hit_pct: {cache:.1}%\n  \
         system_prompt_tokens: {sys}  max_ledger_tokens: {ledger}\n",
        pass_rate = t.pass_rate,
        runs = t.runs,
        infra = t.infra_errors,
        infra_pct = infra_pct,
        retries = t.retries,
        de = t.decider_errors,
        mean = t.mean_duration_ms,
        p50p = t.p50_planner_ms,
        p95p = t.p95_planner_ms,
        p50d = t.p50_decider_ms,
        ratio = t.decider_to_planner_ratio,
        esc = t.escalations_per_task,
        rep = t.repeated_mistakes,
        undel = t.interrupts_not_delivered,
        cache = t.prefix_cache_hit_pct,
        sys = t.system_prompt_tokens,
        ledger = t.max_ledger_tokens,
    ));
    for note in &card.notes {
        out.push_str(&format!("note: {note}\n"));
    }
    out
}

#[cfg(test)]
mod tests;
