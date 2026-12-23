// Test fixtures use unwrap to keep the assertions readable.
#![allow(clippy::unwrap_used)]

use super::*;

fn result(id: &str, passed: bool, duration_ms: u64) -> RunResult {
    RunResult {
        scenario_id: id.into(),
        repeat: 1,
        passed,
        infra_error: false,
        retried: false,
        retry_reason: None,
        status: if passed { "done" } else { "failed" }.into(),
        failed_checks: Vec::new(),
        duration_ms,
        ticks: 3,
        planner_calls: 3,
        escalations: 1,
        repeated_mistakes: 0,
        interrupt_not_delivered: 0,
        prompt_tokens: 100,
        cached_tokens: 50,
        completion_tokens: 20,
        run_dir: None,
        planner_latencies_ms: vec![100, 200],
        decider_latencies_ms: Vec::new(),
        max_ledger_tokens: 400,
    }
}

#[test]
fn percentiles_use_nearest_rank() {
    let values = [10, 20, 30, 40];
    assert_eq!(percentile(&values, 50), 20);
    assert_eq!(percentile(&values, 95), 40);
    assert_eq!(percentile(&[], 95), 0);
}

#[test]
fn totals_exclude_infra_errors_from_the_pass_rate() {
    let results = vec![
        result("a", true, 1000),
        result("a", false, 2000),
        RunResult::infra(
            "b",
            1,
            "failed",
            "model failed after one retry: transport error",
        ),
    ];
    let totals = compute_totals(&results, 200);
    assert_eq!(totals.runs, 2);
    assert_eq!(totals.infra_errors, 1);
    assert!((totals.pass_rate - 0.5).abs() < 1e-9);
    assert!((totals.mean_duration_ms - 1000.0).abs() < 1e-9);
    assert_eq!(totals.p50_planner_ms, 100);
    assert_eq!(totals.p95_planner_ms, 200);
    assert!((totals.prefix_cache_hit_pct - 50.0).abs() < 1e-9);
    assert_eq!(totals.system_prompt_tokens, 200);
    assert_eq!(totals.max_ledger_tokens, 400);
}

#[test]
fn totals_count_retries_and_undelivered_interrupts() {
    let mut retried = result("a", true, 1000);
    retried.retried = true;
    retried.retry_reason = Some("transport error".into());
    let mut undelivered = result("b", false, 1000);
    undelivered.interrupt_not_delivered = 2;
    let totals = compute_totals(&[retried, undelivered], 0);
    assert_eq!(totals.retries, 1);
    assert_eq!(totals.interrupts_not_delivered, 2);
}

#[test]
fn empty_results_give_zero_totals() {
    let totals = compute_totals(&[], 0);
    assert_eq!(totals.runs, 0);
    assert_eq!(totals.pass_rate, 0.0);
    assert_eq!(totals.p50_planner_ms, 0);
}

#[test]
fn hidden_units_recompute_the_same_totals_as_results() {
    let results = vec![
        result("a", true, 1000),
        RunResult::infra("b", 1, "timeout", "slow"),
    ];
    let units: Vec<HiddenUnit> = results.iter().map(HiddenUnit::from).collect();
    let from_results = compute_totals(&results, 120);
    let from_units = compute_totals_units(&units, 120);
    assert_eq!(from_results.runs, from_units.runs);
    assert_eq!(from_results.infra_errors, from_units.infra_errors);
    assert!((from_results.pass_rate - from_units.pass_rate).abs() < 1e-9);
    assert_eq!(from_results.p50_planner_ms, from_units.p50_planner_ms);
}

#[test]
fn hidden_units_carry_no_scenario_identity() {
    let unit = HiddenUnit::from(&result("secret-task", true, 100));
    let json = serde_json::to_string(&unit).unwrap();
    assert!(!json.contains("secret-task"));
}

#[test]
fn merge_recomputes_totals_and_checks_identity() {
    let mut base = Scorecard::new("lab", "2026-01-01T00:00:00Z", "abc", "direct", "model-x");
    base.results.push(result("a", true, 1000));
    base.totals = compute_totals(&base.results, 120);
    let mut other = Scorecard::new("lab", "2026-01-01T00:00:00Z", "abc", "direct", "model-x");
    let mut second = result("b", false, 2000);
    second.repeat = 2;
    other.results.push(second);
    other.totals = compute_totals(&other.results, 120);

    let merged = merge_cards(&[base.clone(), other.clone()]).unwrap();
    assert_eq!(merged.results.len(), 2);
    assert_eq!(merged.totals.runs, 2);
    assert!((merged.totals.pass_rate - 0.5).abs() < 1e-9);
    assert!(merged.notes.iter().any(|n| n.contains("merged from 2")));

    // A different model is refused.
    let mut wrong_model = other.clone();
    wrong_model.planner_model = "other-model".into();
    assert!(merge_cards(&[base.clone(), wrong_model]).is_err());
    // A duplicate (scenario, repeat) pair is refused.
    let mut dup = other.clone();
    dup.results[0].scenario_id = "a".into();
    dup.results[0].repeat = 1;
    assert!(merge_cards(&[base.clone(), dup]).is_err());
}

#[test]
fn merge_joins_hidden_units_without_ids() {
    let mut first = Scorecard::new("lab", "2026-01-01T00:00:00Z", "abc", "direct", "model-x");
    first.hide_details = true;
    first
        .hidden_units
        .push(HiddenUnit::from(&result("a", true, 1000)));
    let mut second = Scorecard::new("lab", "2026-01-01T00:00:00Z", "abc", "direct", "model-x");
    second.hide_details = true;
    second
        .hidden_units
        .push(HiddenUnit::from(&result("b", false, 1000)));

    let merged = merge_cards(&[first, second]).unwrap();
    assert!(merged.hide_details);
    assert_eq!(merged.hidden_units.len(), 2);
    assert_eq!(merged.results.len(), 0);
    assert_eq!(merged.totals.runs, 2);

    // Hidden and detailed cards cannot mix.
    let mut detailed = Scorecard::new("lab", "2026-01-01T00:00:00Z", "abc", "direct", "model-x");
    detailed.results.push(result("c", true, 1));
    assert!(merge_cards(&[merged.clone(), detailed]).is_err());
}

#[test]
fn table_and_json_round_trip() {
    let mut card = Scorecard::new("lab", "2026-01-01T00:00:00Z", "abc", "direct", "model-x");
    card.results.push(result("task-one", true, 500));
    card.totals = compute_totals(&card.results, 120);
    let text = render_table(&card);
    assert!(text.contains("task-one"));
    assert!(text.contains("infra errors"));
    assert!(text.contains("retried"));
    let json = serde_json::to_string(&card).unwrap();
    let back: Scorecard = serde_json::from_str(&json).unwrap();
    assert_eq!(back.totals.runs, 1);
    // A hidden card keeps only the identity-free units.
    card.hide_details = true;
    card.hidden_units = card.results.iter().map(HiddenUnit::from).collect();
    card.results.clear();
    let hidden_json = serde_json::to_string(&card).unwrap();
    assert!(!hidden_json.contains("task-one"));
}

#[test]
fn utc_timestamp_formats_and_leap_day_is_right() {
    assert_eq!(civil_from_days(0), (1970, 1, 1));
    assert_eq!(civil_from_days(19_782), (2024, 2, 29));
    let stamp = utc_timestamp();
    assert_eq!(stamp.len(), 20);
    assert!(stamp.ends_with('Z'));
}
