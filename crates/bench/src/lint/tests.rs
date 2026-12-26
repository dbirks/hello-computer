// Test fixtures use unwrap to keep the assertions readable.
#![allow(clippy::unwrap_used)]

use agent_types::config::{Config, EngineConfig};
use core_engine::direct::SYSTEM_PROMPT;

use super::*;

fn config_with_threshold(threshold: u32) -> Config {
    Config {
        engine: EngineConfig {
            ledger_compact_threshold: threshold,
            ..EngineConfig::default()
        },
        ..Config::default()
    }
}

#[test]
fn the_shipped_direct_prompt_passes() {
    let reasons = lint(&config_with_threshold(1500), &[("direct", SYSTEM_PROMPT)]);
    assert!(reasons.is_empty(), "{reasons:?}");
}

#[test]
fn long_prompts_fail_the_token_ceiling() {
    let long = "word ".repeat(4000);
    let reasons = lint(&config_with_threshold(1500), &[("direct", &long)]);
    assert!(reasons.iter().any(|r| r.contains("tokens")));
}

#[test]
fn threshold_above_the_limit_fails() {
    let reasons = lint(&config_with_threshold(1501), &[("direct", "short prompt")]);
    assert!(
        reasons
            .iter()
            .any(|r| r.contains("ledger_compact_threshold"))
    );
    assert!(lint(&config_with_threshold(1500), &[("direct", "short prompt")]).is_empty());
}

#[test]
fn brand_names_and_scenario_words_fail() {
    let reasons = lint(
        &config_with_threshold(1500),
        &[("direct", "Play in the Tempo app")],
    );
    assert!(reasons.iter().any(|r| r.contains("tempo")));
    let reasons = lint(
        &config_with_threshold(1500),
        &[("direct", "Use code FERN10 on the Daily Ledger site")],
    );
    assert!(
        reasons
            .iter()
            .any(|r| r.contains("fern10".to_lowercase().as_str()))
    );
    let reasons = lint(
        &config_with_threshold(1500),
        &[("direct", "this scenario is held out")],
    );
    assert!(reasons.iter().any(|r| r.contains("scenario")));
}

#[test]
fn css_selectors_fail_but_prose_periods_do_not() {
    let reasons = lint(
        &config_with_threshold(1500),
        &[("direct", "Click .compose-button now")],
    );
    assert!(reasons.iter().any(|r| r.contains("CSS selector")));
    let reasons = lint(
        &config_with_threshold(1500),
        &[(
            "direct",
            "Click the button. Then check #id or [data-label=x].",
        )],
    );
    assert!(!reasons.is_empty());
    assert!(
        lint(
            &config_with_threshold(1500),
            &[("direct", "Done. Try again.")]
        )
        .is_empty()
    );
}

#[test]
fn selector_finder_returns_the_token() {
    assert_eq!(find_css_selector("press .send now"), Some(".send".into()));
    assert_eq!(find_css_selector("no selectors here"), None);
}

/// `bench run` refuses to start on a lint finding, so catch it here first.
#[test]
fn the_built_in_prompts_are_clean() {
    assert_eq!(lint_built_in(&Config::default()), Vec::<String>::new());
}
