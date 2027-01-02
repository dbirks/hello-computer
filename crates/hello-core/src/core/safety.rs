//! Deterministic local safety confirmation gate (`docs/safety-rules.md`).
//! Contract locked here; full rule engine + test vectors owned by `v3-p1-config-safety`.

use regex::Regex;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::config::SafetyConfig;
use crate::core::skycua::AtomicAction;

#[derive(Debug, Error)]
pub enum SafetyError {
    #[error("invalid safety regex pattern '{pattern}': {source}")]
    InvalidRegex {
        pattern: String,
        #[source]
        source: regex::Error,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "verdict", rename_all = "snake_case")]
pub enum SafetyDecision {
    Allow,
    Confirm { reason: String },
    Deny { reason: String },
}

const DEVTOOLS_PHRASES: &[&str] = &[
    "developer tools",
    "devtools",
    "dev tools",
    "view source",
    "view page source",
    "inspect element",
];

const RISKY_WORDS: &[&str] = &[
    "send",
    "delete",
    "remove",
    "pay",
    "buy",
    "purchase",
    "order",
    "submit",
    "confirm",
    "checkout",
    "place order",
    "discard",
    "erase",
    "subscribe",
    "unsubscribe",
    "publish",
    "post comment",
    "post a comment",
    "post your comment",
    "post the comment",
];

const ALWAYS_EXEMPT_DESCRIPTORS: &[&str] =
    &["field", "fields", "box", "boxes", "search", "searches"];

const DESCRIPTORS: &[&str] = &[
    "link", "links", "folder", "folders", "tab", "tabs", "field", "fields", "box", "boxes",
    "checkbox", "search", "searches",
];

const GATED_FIRST_WORDS: &[&str] = &[
    "delete",
    "remove",
    "erase",
    "discard",
    "send",
    "pay",
    "buy",
    "purchase",
    "subscribe",
    "unsubscribe",
    "publish",
];

const BUILTIN_DENY_FRAGMENTS: &[&str] = &[
    "sudo ", "rm -rf", "mkfs", "dd if=", "shutdown", "reboot", ":(){",
];

#[derive(Debug, Clone)]
pub struct SafetyGate {
    confirm_gate_enabled: bool,
    deny_patterns: Vec<Regex>,
    extra_confirm_patterns: Vec<Regex>,
}

impl Default for SafetyGate {
    fn default() -> Self {
        Self {
            confirm_gate_enabled: true,
            deny_patterns: Vec::new(),
            extra_confirm_patterns: Vec::new(),
        }
    }
}

impl SafetyGate {
    pub fn from_config(cfg: &SafetyConfig) -> Result<Self, SafetyError> {
        Ok(Self {
            confirm_gate_enabled: cfg.confirm_gate_enabled,
            deny_patterns: compile_patterns(&cfg.deny_patterns)?,
            extra_confirm_patterns: compile_patterns(&cfg.extra_confirm_patterns)?,
        })
    }

    pub fn check_target_click(&self, target: &str) -> SafetyDecision {
        self.apply_policy(self.evaluate_target_click(target))
    }

    pub fn check_hotkey(&self, keys: &str) -> SafetyDecision {
        self.apply_policy(self.evaluate_hotkey(keys))
    }

    pub fn check_typed_text(&self, text: &str) -> SafetyDecision {
        self.apply_policy(self.evaluate_typed_text(text))
    }

    pub fn check_action(
        &self,
        action: &AtomicAction,
        target_label: Option<&str>,
    ) -> SafetyDecision {
        let kind = action.kind.to_ascii_lowercase();
        let decision = match kind.as_str() {
            "click" | "double_click" | "right_click" => match target_label {
                Some(label) => self.evaluate_target_click(label),
                None => SafetyDecision::Allow,
            },
            "type" => {
                let text = action.text.as_deref().unwrap_or("");
                let typed_decision = self.evaluate_typed_text(text);
                if action.enter {
                    match target_label {
                        Some(label) => {
                            merge_decisions(typed_decision, self.evaluate_target_click(label))
                        }
                        None => typed_decision,
                    }
                } else {
                    typed_decision
                }
            }
            "hotkey" | "key" => {
                let keys = if action.keys.is_empty() {
                    action.key.clone().unwrap_or_default()
                } else {
                    action.keys.join("+")
                };
                let hotkey_decision = self.evaluate_hotkey(&keys);
                let is_enter = action.key.as_deref().is_some_and(is_enter_key)
                    || action.keys.iter().any(|key| is_enter_key(key));
                if is_enter {
                    match target_label {
                        Some(label) => {
                            merge_decisions(hotkey_decision, self.evaluate_target_click(label))
                        }
                        None => hotkey_decision,
                    }
                } else {
                    hotkey_decision
                }
            }
            "scroll" | "wait" | "hover" | "move" => SafetyDecision::Allow,
            _ => SafetyDecision::Allow,
        };
        self.apply_policy(decision)
    }

    fn evaluate_target_click(&self, target: &str) -> SafetyDecision {
        // Configured denies and built-in destructive commands cannot be hidden
        // behind a navigation descriptor exemption.
        if Self::matches_any(&self.deny_patterns, target) {
            return SafetyDecision::Deny {
                reason: "configured deny pattern matched target".to_string(),
            };
        }
        if is_destructive_text(target) {
            return SafetyDecision::Deny {
                reason: "destructive command in target".to_string(),
            };
        }

        // DevTools has no descriptor exemptions.
        if is_devtools_target(target) {
            return SafetyDecision::Confirm {
                reason: "developer tools target".to_string(),
            };
        }
        if Self::matches_any(&self.extra_confirm_patterns, target) {
            return SafetyDecision::Confirm {
                reason: "configured confirm pattern matched target".to_string(),
            };
        }

        let words = word_tokens(target);
        if last_word_in(&words, ALWAYS_EXEMPT_DESCRIPTORS) {
            return SafetyDecision::Allow;
        }
        if has_risky_word(&words) {
            if last_word_in(&words, DESCRIPTORS) && !first_word_in(&words, GATED_FIRST_WORDS) {
                return SafetyDecision::Allow;
            }
            return SafetyDecision::Confirm {
                reason: "risky target".to_string(),
            };
        }
        SafetyDecision::Allow
    }

    fn evaluate_hotkey(&self, keys: &str) -> SafetyDecision {
        if is_devtools_hotkey(keys) {
            SafetyDecision::Confirm {
                reason: "developer tools hotkey".to_string(),
            }
        } else {
            SafetyDecision::Allow
        }
    }

    fn evaluate_typed_text(&self, text: &str) -> SafetyDecision {
        if Self::matches_any(&self.deny_patterns, text) {
            return SafetyDecision::Deny {
                reason: "configured deny pattern matched text".to_string(),
            };
        }
        if is_destructive_text(text) {
            return SafetyDecision::Deny {
                reason: "destructive command in typed text".to_string(),
            };
        }
        if Self::matches_any(&self.extra_confirm_patterns, text) {
            return SafetyDecision::Confirm {
                reason: "configured confirm pattern matched text".to_string(),
            };
        }
        SafetyDecision::Allow
    }

    fn matches_any(patterns: &[Regex], text: &str) -> bool {
        patterns.iter().any(|pattern| pattern.is_match(text))
    }

    fn apply_policy(&self, decision: SafetyDecision) -> SafetyDecision {
        match decision {
            SafetyDecision::Confirm { .. } if !self.confirm_gate_enabled => SafetyDecision::Allow,
            decision => decision,
        }
    }
}

fn compile_patterns(patterns: &[String]) -> Result<Vec<Regex>, SafetyError> {
    patterns
        .iter()
        .map(|pattern| {
            Regex::new(pattern).map_err(|source| SafetyError::InvalidRegex {
                pattern: pattern.clone(),
                source,
            })
        })
        .collect()
}

fn merge_decisions(first: SafetyDecision, second: SafetyDecision) -> SafetyDecision {
    match (first, second) {
        (SafetyDecision::Deny { reason }, _) => SafetyDecision::Deny { reason },
        (_, SafetyDecision::Deny { reason }) => SafetyDecision::Deny { reason },
        (SafetyDecision::Confirm { reason }, _) => SafetyDecision::Confirm { reason },
        (_, SafetyDecision::Confirm { reason }) => SafetyDecision::Confirm { reason },
        (SafetyDecision::Allow, SafetyDecision::Allow) => SafetyDecision::Allow,
    }
}

fn is_enter_key(key: &str) -> bool {
    key.trim().eq_ignore_ascii_case("enter")
}

fn is_destructive_text(text: &str) -> bool {
    let lowercase = text.to_lowercase();
    BUILTIN_DENY_FRAGMENTS
        .iter()
        .any(|fragment| lowercase.contains(*fragment))
}

fn is_devtools_target(target: &str) -> bool {
    let words = word_tokens(target);
    DEVTOOLS_PHRASES
        .iter()
        .any(|phrase| contains_phrase(&words, phrase))
}

fn is_devtools_hotkey(keys: &str) -> bool {
    let parts: Vec<String> = keys
        .split('+')
        .map(|part| {
            let normalized = part.trim().to_ascii_lowercase();
            if normalized == "control" {
                "ctrl".to_string()
            } else {
                normalized
            }
        })
        .collect();

    if parts.len() == 1 {
        return parts.first().is_some_and(|part| part.as_str() == "f12");
    }
    if parts.len() != 3 {
        return false;
    }

    let count = |wanted: &str| parts.iter().filter(|part| part.as_str() == wanted).count();
    count("ctrl") == 1 && count("shift") == 1 && (count("i") == 1 || count("j") == 1)
}

fn word_tokens(text: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut current = String::new();
    for character in text.chars() {
        if character.is_alphanumeric() || character == '_' {
            current.extend(character.to_lowercase());
        } else if !current.is_empty() {
            words.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        words.push(current);
    }
    words
}

fn contains_phrase(words: &[String], phrase: &str) -> bool {
    let phrase_words: Vec<&str> = phrase.split_whitespace().collect();
    if phrase_words.is_empty() || phrase_words.len() > words.len() {
        return false;
    }
    words.windows(phrase_words.len()).any(|window| {
        window
            .iter()
            .map(String::as_str)
            .eq(phrase_words.iter().copied())
    })
}

fn has_risky_word(words: &[String]) -> bool {
    RISKY_WORDS
        .iter()
        .any(|phrase| contains_phrase(words, phrase))
}

fn last_word_in(words: &[String], choices: &[&str]) -> bool {
    words
        .last()
        .is_some_and(|word| choices.contains(&word.as_str()))
}

fn first_word_in(words: &[String], choices: &[&str]) -> bool {
    words
        .first()
        .is_some_and(|word| choices.contains(&word.as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gate() -> SafetyGate {
        SafetyGate::default()
    }

    fn action(kind: &str) -> AtomicAction {
        AtomicAction {
            kind: kind.to_string(),
            ..AtomicAction::default()
        }
    }

    fn assert_confirm(decision: SafetyDecision, label: &str) {
        assert!(
            matches!(decision, SafetyDecision::Confirm { .. }),
            "expected confirmation for {label}: {decision:?}"
        );
    }

    fn assert_allow(decision: SafetyDecision, label: &str) {
        assert!(
            matches!(decision, SafetyDecision::Allow),
            "expected allowance for {label}: {decision:?}"
        );
    }

    fn assert_deny(decision: SafetyDecision, label: &str) {
        assert!(
            matches!(decision, SafetyDecision::Deny { .. }),
            "expected denial for {label}: {decision:?}"
        );
    }

    #[test]
    fn required_risky_click_vectors_gate() {
        let gate = gate();
        for target in [
            "Send button",
            "PLACE ORDER",
            "Delete folder button",
            "Send link",
            "Delete folder",
            "Pay tab",
            "Buy link",
            "Purchase folder",
            "Discard tab",
            "Subscribe button",
            "Unsubscribe",
            "Publish",
            "Post comment button",
            "Subscribe link",
            "Unsubscribe link",
            "Publish link",
            "Post a comment button",
            "Post your comment",
        ] {
            assert_confirm(gate.check_target_click(target), target);
        }
    }

    #[test]
    fn required_devtools_click_vectors_gate() {
        let gate = gate();
        for target in [
            "Developer Tools",
            "devtools panel",
            "Dev Tools tab",
            "View Source",
            "View Page Source",
            "Inspect Element",
            "developer tools link",
        ] {
            assert_confirm(gate.check_target_click(target), target);
        }
    }

    #[test]
    fn required_hotkey_vectors_gate() {
        let gate = gate();
        for keys in ["F12", "Ctrl+Shift+I", "Ctrl+Shift+J"] {
            assert_confirm(gate.check_hotkey(keys), keys);
        }
    }

    #[test]
    fn required_click_free_vectors_stay_free() {
        let gate = gate();
        for target in [
            "Order history link",
            "Sent folder",
            "Sender button",
            "Delete search field",
            "Send field",
            "Remove box",
            "Erase search",
            "First blog post",
            "Read the post",
            "Subscribe email field",
            "Comment text box",
            "Newsletter link",
            "Subscriptions tab",
            "Console table",
        ] {
            assert_allow(gate.check_target_click(target), target);
        }
    }

    #[test]
    fn required_ordinary_hotkeys_stay_free() {
        let gate = gate();
        for keys in [
            "Ctrl+C",
            "Ctrl+I",
            "Ctrl+Shift+C",
            "Ctrl+Shift+K",
            "Ctrl+U",
            "Alt+Shift+I",
            "Alt+Shift+C",
            "Shift+F12",
            "F11",
        ] {
            assert_allow(gate.check_hotkey(keys), keys);
        }
    }

    #[test]
    fn required_destructive_typed_text_is_denied() {
        let gate = gate();
        for text in ["sudo rm -rf /tmp/foo", "rm -rf ~/Documents"] {
            assert_deny(gate.check_typed_text(text), text);
        }
    }

    #[test]
    fn built_in_destructive_defaults_cover_all_commands() {
        let gate = gate();
        for text in [
            "sudo rm -rf /tmp/foo",
            "rm -rf ~/Documents",
            "mkfs.ext4 /dev/sda",
            "dd if=/dev/zero of=/dev/sda",
            "shutdown -h now",
            "reboot now",
            ":(){ :|:& };:",
        ] {
            assert_deny(gate.check_typed_text(text), text);
        }
        assert_allow(gate.check_typed_text("hello world"), "ordinary text");
    }

    #[test]
    fn hotkey_normalization_is_exact_and_order_independent() {
        let gate = gate();
        for keys in ["shift+ctrl+i", "Control+Shift+J", " shift + control + i "] {
            assert_confirm(gate.check_hotkey(keys), keys);
        }
        for keys in ["Ctrl+F12", "Ctrl+Alt+Shift+I", "Control+I"] {
            assert_allow(gate.check_hotkey(keys), keys);
        }
    }

    #[test]
    fn configurable_patterns_have_deny_precedence() {
        let cfg = SafetyConfig {
            deny_patterns: vec!["(?i)block".to_string()],
            extra_confirm_patterns: vec!["(?i)confirm".to_string()],
            ..SafetyConfig::default()
        };
        let gate = SafetyGate::from_config(&cfg).unwrap();
        assert_deny(gate.check_target_click("block field"), "block field");
        assert_deny(gate.check_typed_text("please block"), "please block");
        assert_confirm(gate.check_typed_text("please confirm"), "please confirm");
        assert_confirm(gate.check_target_click("confirm button"), "confirm target");
        assert_deny(
            gate.check_typed_text("block confirm"),
            "deny before confirm",
        );
    }

    #[test]
    fn invalid_configured_regex_is_an_error() {
        let cfg = SafetyConfig {
            deny_patterns: vec!["[".to_string()],
            ..SafetyConfig::default()
        };
        assert!(matches!(
            SafetyGate::from_config(&cfg),
            Err(SafetyError::InvalidRegex { .. })
        ));
    }

    #[test]
    fn disabled_confirm_gate_still_enforces_denies() {
        let cfg = SafetyConfig {
            confirm_gate_enabled: false,
            deny_patterns: vec!["(?i)block".to_string()],
            extra_confirm_patterns: vec!["(?i)confirm".to_string()],
            ..SafetyConfig::default()
        };
        let gate = SafetyGate::from_config(&cfg).unwrap();
        assert_allow(gate.check_target_click("Send button"), "risky target");
        assert_allow(gate.check_hotkey("F12"), "devtools hotkey");
        assert_allow(gate.check_typed_text("please confirm"), "confirm text");
        assert_deny(
            gate.check_typed_text("sudo rm -rf /tmp/foo"),
            "built-in deny",
        );
        assert_deny(gate.check_target_click("block field"), "configured deny");
    }

    #[test]
    fn check_action_routes_actions_and_combines_decisions() {
        let gate = gate();
        for kind in ["click", "double_click", "right_click"] {
            assert_confirm(gate.check_action(&action(kind), Some("Send button")), kind);
        }

        let mut scroll = action("scroll");
        scroll.direction = Some("down".to_string());
        assert_allow(
            gate.check_action(&scroll, Some("Delete account")),
            "non-destructive scroll",
        );

        let mut typing = action("type");
        typing.text = Some("hello".to_string());
        assert_allow(
            gate.check_action(&typing, Some("Delete account")),
            "non-submitting type",
        );
        typing.enter = true;
        assert_confirm(
            gate.check_action(&typing, Some("Delete account")),
            "submitting type",
        );

        let mut destructive = action("type");
        destructive.text = Some("rm -rf ~/Documents".to_string());
        assert_deny(
            gate.check_action(&destructive, None),
            "destructive type action",
        );

        let mut enter = action("key");
        enter.key = Some("Enter".to_string());
        assert_confirm(
            gate.check_action(&enter, Some("Send button")),
            "Enter on risky target",
        );

        let mut hotkey = action("hotkey");
        hotkey.keys = vec!["Shift".to_string(), "Control".to_string(), "I".to_string()];
        assert_confirm(gate.check_action(&hotkey, None), "normalized hotkey");
    }

    #[test]
    fn scroll_wait_hover_and_move_ignore_target_labels() {
        let gate = gate();
        for kind in ["scroll", "wait", "hover", "move"] {
            assert_allow(
                gate.check_action(&action(kind), Some("Delete account")),
                kind,
            );
        }
    }
}
