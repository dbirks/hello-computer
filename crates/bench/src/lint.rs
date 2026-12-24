//! The spec's hard limits, checked before every run (handoff.md 7.4).

use agent_types::config::Config;
use core_engine::{delegate, direct, loops, replay, split};

/// Hard ceiling on the system prompt, in estimated tokens (characters / 4).
pub const MAX_SYSTEM_PROMPT_TOKENS: usize = 900;
/// The ledger may never be compacted past this many tokens.
pub const MAX_LEDGER_COMPACT_THRESHOLD: u32 = 1500;

/// Mock-app and brand names that must never leak into a system prompt.
const FORBIDDEN_NAMES: &[&str] = &["tempo", "daily ledger", "fern & field", "fern10", "leaf20"];

/// Words that belong to the benchmark, not to the agent's instructions.
const FORBIDDEN_SCENARIO_WORDS: &[&str] = &["scenario", "holdout", "hill-climb", "scorecard"];

/// Returns one reason per violated limit; empty means the prompts pass.
#[must_use]
pub fn lint(config: &Config, prompts: &[(&str, &str)]) -> Vec<String> {
    let mut reasons = Vec::new();
    if config.engine.ledger_compact_threshold > MAX_LEDGER_COMPACT_THRESHOLD {
        reasons.push(format!(
            "ledger_compact_threshold is {} but must be at most {MAX_LEDGER_COMPACT_THRESHOLD}",
            config.engine.ledger_compact_threshold
        ));
    }
    for (name, prompt) in prompts {
        let tokens = prompt.chars().count() / 4;
        if tokens >= MAX_SYSTEM_PROMPT_TOKENS {
            reasons.push(format!(
                "{name} system prompt is about {tokens} tokens (limit: under \
                 {MAX_SYSTEM_PROMPT_TOKENS})"
            ));
        }
        let lower = prompt.to_lowercase();
        for forbidden in FORBIDDEN_NAMES {
            if lower.contains(forbidden) {
                reasons.push(format!(
                    "{name} system prompt mentions mock brand {forbidden:?}"
                ));
            }
        }
        for word in FORBIDDEN_SCENARIO_WORDS {
            if lower.contains(word) {
                reasons.push(format!(
                    "{name} system prompt mentions benchmark word {word:?}"
                ));
            }
        }
        if let Some(selector) = find_css_selector(prompt) {
            reasons.push(format!(
                "{name} system prompt contains a CSS selector: {selector:?}"
            ));
        }
    }
    reasons
}

/// Finds a CSS-selector-looking token: `.name`, `#name`, `[attr...]` or `::name`.
fn find_css_selector(prompt: &str) -> Option<String> {
    let mut chars = prompt.char_indices().peekable();
    while let Some((index, ch)) = chars.next() {
        let looks_like_selector = match ch {
            '.' | '#' => chars
                .peek()
                .is_some_and(|(_, next)| next.is_ascii_alphabetic()),
            '[' => true,
            ':' => {
                // Only "::" pseudo-elements count; a single colon is prose.
                chars.peek().is_some_and(|(_, next)| *next == ':')
            }
            _ => continue,
        };
        if looks_like_selector {
            let end = prompt[index..]
                .find(|c: char| c.is_whitespace())
                .map_or(prompt.len(), |offset| index + offset);
            return Some(prompt[index..end.min(prompt.len())].to_owned());
        }
    }
    None
}

/// Lints every system prompt the binary can build, plus the compiled-in policy.
#[must_use]
pub fn lint_built_in(config: &Config) -> Vec<String> {
    // The type-at-cursor variant is built from the base instructions, so it is
    // checked here too: the option-on prompt must pass the same limits.
    let type_at_cursor = direct::type_at_cursor_system_prompt();
    let prompts = [
        ("direct", direct::SYSTEM_PROMPT),
        ("direct type-at-cursor", type_at_cursor.as_str()),
        ("ahead", core_engine::ahead::SYSTEM_PROMPT),
        ("growing", direct::SYSTEM_PROMPT),
        ("growing type-at-cursor", type_at_cursor.as_str()),
        ("delegate", delegate::SYSTEM_PROMPT),
        ("loops", loops::LOOPS_SYSTEM_PROMPT),
        ("replay", replay::REPLAY_SYSTEM_PROMPT),
        ("split", split::SYSTEM_PROMPT),
    ];
    lint(config, &prompts)
}

#[cfg(test)]
mod tests;
