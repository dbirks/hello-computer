// Test fixtures use unwrap to keep the assertions readable.
#![allow(clippy::unwrap_used)]

use super::*;
use crate::scorecard::{EngineSettings, RunResult, Totals};

fn card(label: &str, passes: &[(&str, bool)]) -> Scorecard {
    let mut results = Vec::new();
    for (id, passed) in passes {
        results.push(RunResult {
            scenario_id: (*id).into(),
            repeat: 1,
            passed: *passed,
            infra_error: false,
            retried: false,
            retry_reason: None,
            status: "done".into(),
            failed_checks: Vec::new(),
            duration_ms: 100,
            ticks: 1,
            planner_calls: 1,
            escalations: 0,
            decider_errors: 0,
            repeated_mistakes: 0,
            interrupt_not_delivered: 0,
            prompt_tokens: 10,
            cached_tokens: 0,
            completion_tokens: 1,
            run_dir: None,
            planner_latencies_ms: vec![10],
            decider_latencies_ms: Vec::new(),
            max_ledger_tokens: 0,
        });
    }
    let totals = Totals {
        runs: results.len() as u32,
        ..Totals::default()
    };
    Scorecard {
        label: label.into(),
        started_at: String::new(),
        git_sha: String::new(),
        policy: "direct".into(),
        planner_model: "model".into(),
        decider_kind: None,
        decider_model: None,
        engine: Some(EngineSettings::default()),
        hide_details: false,
        results,
        hidden_units: Vec::new(),
        totals,
        notes: Vec::new(),
    }
}

#[test]
fn seeded_generator_is_reproducible() {
    let mut a = Rng::new(7);
    let mut b = Rng::new(7);
    for _ in 0..10 {
        assert_eq!(a.next_u64(), b.next_u64());
    }
    assert_eq!(Rng::new(1).below(0), 0);
}

#[test]
fn better_candidate_gets_better_verdict() {
    let base = card("base", &[("a", false), ("b", false), ("c", false)]);
    let cand = card("cand", &[("a", true), ("b", true), ("c", true)]);
    let (low, high) = bootstrap_interval(&base, &cand);
    assert!(low > 0.0 && high > 0.0, "interval {low}..{high}");
    assert_eq!(verdict(&(low, high)), "better");
    let out = render(&base, &cand);
    assert!(out.contains("VERDICT: better"));
    assert!(out.contains("better: a, b, c"));
}

#[test]
fn worse_candidate_gets_worse_verdict() {
    let base = card("base", &[("a", true), ("b", true)]);
    let cand = card("cand", &[("a", false), ("b", false)]);
    let interval = bootstrap_interval(&base, &cand);
    assert_eq!(verdict(&interval), "worse");
}

#[test]
fn identical_cards_have_no_clear_difference() {
    let base = card("base", &[("a", true), ("b", false)]);
    let cand = card("cand", &[("a", true), ("b", false)]);
    let interval = bootstrap_interval(&base, &cand);
    assert_eq!(verdict(&interval), "no clear difference");
    let out = render(&base, &cand);
    assert!(out.ends_with("VERDICT: no clear difference\n"));
}

#[test]
fn too_many_infra_errors_refuse_a_verdict() {
    let mut base = card("base", &[("a", true), ("b", true)]);
    base.totals.infra_errors = 2; // 2 of 4 attempts: 50%, over the limit.
    let cand = card("cand", &[("a", true), ("b", true)]);
    let out = render(&base, &cand);
    assert!(out.contains("VERDICT: refused"), "{out}");
    assert!(!out.contains("VERDICT: better"));

    base.totals.infra_errors = 0;
    assert!(!render(&base, &cand).contains("refused"));
}

#[test]
fn more_than_five_percent_infra_errors_warn() {
    let cand = card("cand", &[("a", true)]);
    let mut base = card("base", &[("a", true)]);

    // 1 of 20 attempts is exactly 5%: not more than, so no warning.
    base.totals.runs = 19;
    base.totals.infra_errors = 1;
    assert!(!render(&base, &cand).contains("warning"));

    // 1 of 19 attempts is 5.3%: over the line, but still below the refusal.
    base.totals.runs = 18;
    let out = render(&base, &cand);
    assert!(out.contains("warning"), "{out}");
    assert!(out.contains("5.3%"), "{out}");
    assert!(!out.contains("refused"), "{out}");

    // The candidate side warns too.
    let mut noisy = card("cand", &[("a", true)]);
    noisy.totals.runs = 4;
    noisy.totals.infra_errors = 1; // 20%.
    let out = render(&base, &noisy);
    assert!(out.contains("warning"), "{out}");
}

#[test]
fn compare_prints_each_side_s_policy_and_models() {
    let mut base = card("base", &[("a", true)]);
    base.policy = "split".into();
    base.decider_kind = Some("valen".into());
    base.decider_model = Some("decider-model".into());
    let cand = card("cand", &[("a", true)]);
    let out = render(&base, &cand);
    assert!(
        out.contains("policy=split planner=model decider=valen/decider-model"),
        "{out}"
    );
    assert!(out.contains("policy=direct planner=model"), "{out}");
    // A direct card has no decider line.
    assert!(
        !out.lines()
            .any(|line| line.contains("decider=") && line.contains("policy=direct"))
    );
}

#[test]
fn missing_shared_scenarios_give_an_empty_interval() {
    let base = card("base", &[("a", true)]);
    let cand = card("cand", &[("z", false)]);
    assert_eq!(bootstrap_interval(&base, &cand), (0.0, 0.0));
}
