// Test fixtures use unwrap to keep the assertions readable.
#![allow(clippy::unwrap_used)]

use agent_types::config::{Config, DeciderKind, EnginePolicy, Secret};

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
fn old_cards_without_the_new_fields_still_load() {
    // A card written before decider_kind, decider_model and engine existed.
    let json = r#"{
        "label": "baseline",
        "started_at": "2026-12-23T08:42:35Z",
        "git_sha": "abc123",
        "policy": "direct",
        "planner_model": "mistral-5-nano-95b-a7b",
        "hide_details": false,
        "results": [],
        "hidden_units": [],
        "totals": {
            "pass_rate": 0.0,
            "runs": 0,
            "infra_errors": 0,
            "retries": 0,
            "mean_duration_ms": 0.0,
            "p50_planner_ms": 0,
            "p95_planner_ms": 0,
            "p50_decider_ms": 0,
            "decider_to_planner_ratio": 0.0,
            "escalations_per_task": 0.0,
            "repeated_mistakes": 0,
            "interrupts_not_delivered": 0,
            "prefix_cache_hit_pct": 0.0,
            "system_prompt_tokens": 0,
            "max_ledger_tokens": 0
        },
        "notes": []
    }"#;
    let card: Scorecard = serde_json::from_str(json).unwrap();
    assert_eq!(card.policy, "direct");
    assert_eq!(card.decider_kind, None);
    assert_eq!(card.decider_model, None);
    assert_eq!(card.engine, None);
}

#[test]
fn from_config_records_the_policy_and_the_decider() {
    let mut config = Config::default();
    let direct = Scorecard::from_config("lab", "t", "sha", EnginePolicy::Direct, &config).unwrap();
    assert_eq!(direct.policy, "direct");
    assert_eq!(direct.decider_kind, None);
    assert_eq!(direct.engine, Some(EngineSettings::from_config(&config)));

    // Split with the chat decider: the planner model also answers decisions.
    config.decider.kind = DeciderKind::Chat;
    let card = Scorecard::from_config("lab", "t", "sha", EnginePolicy::Split, &config).unwrap();
    assert_eq!(card.policy, "split");
    assert_eq!(card.decider_kind.as_deref(), Some("chat"));
    assert_eq!(
        card.decider_model.as_deref(),
        Some(config.planner.model.as_str())
    );

    // Split with Valen: the decider section names its own model.
    config.decider.kind = DeciderKind::Valen;
    let card = Scorecard::from_config("lab", "t", "sha", EnginePolicy::Split, &config).unwrap();
    assert_eq!(card.decider_kind.as_deref(), Some("valen"));
    assert_eq!(
        card.decider_model.as_deref(),
        Some(config.decider.model.as_str())
    );

    // The card round-trips through JSON with the new fields.
    let json = serde_json::to_string(&card).unwrap();
    let back: Scorecard = serde_json::from_str(&json).unwrap();
    assert_eq!(back.decider_kind, card.decider_kind);
    assert_eq!(back.engine, card.engine);
}

#[test]
fn split_without_a_decider_is_one_clear_error() {
    // The default config has kind = Off, so a split run must be refused up
    // front instead of failing per task.
    let config = Config::default();
    let error = Scorecard::from_config("lab", "t", "sha", EnginePolicy::Split, &config)
        .unwrap_err()
        .to_string();
    assert!(error.contains("decider"), "{error}");
}

#[test]
fn a_card_never_records_urls_or_keys() {
    let mut config = Config::default();
    config.planner.api_key = Secret::from("planner-key-do-not-record".to_owned());
    config.planner.base_url = "http://planner.private-host.invalid/v1".into();
    config.decider.kind = DeciderKind::Valen;
    config.decider.api_key = Secret::from("decider-key-do-not-record".to_owned());
    config.decider.base_url = "http://decider.private-host.invalid/v1".into();
    config.voice.api_key = Secret::from("voice-key-do-not-record".to_owned());
    config.voice.ws_url = "ws://voice.private-host.invalid/v1".into();

    let card = Scorecard::from_config("lab", "t", "sha", EnginePolicy::Split, &config).unwrap();
    let json = serde_json::to_string(&card).unwrap();
    let table = render_table(&card);
    for needle in [
        "planner-key-do-not-record",
        "decider-key-do-not-record",
        "voice-key-do-not-record",
        "private-host.invalid",
    ] {
        assert!(!json.contains(needle), "the card JSON leaked {needle}");
        assert!(!table.contains(needle), "the card table leaked {needle}");
    }
}

#[test]
fn merge_refuses_to_mix_policies_and_deciders() {
    let config = Config::default();
    let direct = Scorecard::from_config("lab", "t", "sha", EnginePolicy::Direct, &config).unwrap();
    let mut valen_config = Config::default();
    valen_config.decider.kind = DeciderKind::Valen;
    let valen =
        Scorecard::from_config("lab", "t", "sha", EnginePolicy::Split, &valen_config).unwrap();
    let mut chat_config = Config::default();
    chat_config.decider.kind = DeciderKind::Chat;
    let chat =
        Scorecard::from_config("lab", "t", "sha", EnginePolicy::Split, &chat_config).unwrap();

    // A direct card cannot merge with a split one.
    assert!(merge_cards(&[direct.clone(), valen.clone()]).is_err());
    // Neither can two split cards that used different deciders.
    assert!(merge_cards(&[valen, chat]).is_err());
    // Same identity: fine.
    assert!(merge_cards(&[direct.clone(), direct]).is_ok());
}

#[test]
fn utc_timestamp_formats_and_leap_day_is_right() {
    assert_eq!(civil_from_days(0), (1970, 1, 1));
    assert_eq!(civil_from_days(19_782), (2024, 2, 29));
    let stamp = utc_timestamp();
    assert_eq!(stamp.len(), 20);
    assert!(stamp.ends_with('Z'));
}
