//! Deterministic safeguards for destructive-looking targets.

use agent_types::{Action, Key};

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
];

const DESCRIPTORS: &[&str] = &[
    "link", "links", "folder", "folders", "tab", "tabs", "field", "fields", "box", "boxes",
    "checkbox", "search", "searches",
];

/// Returns whether a click or Enter press needs a confirmation gate.
///
/// The descriptor exception is intentional: "Order history link" is not an
/// order placement action, and "Delete search field" is not deleting a message.
#[must_use]
pub fn is_risky(target: &str, action: &Action) -> bool {
    let is_click_or_enter = match action {
        Action::Click { count, .. } => *count > 0,
        Action::Press { combo } => matches!(combo.key, Key::Enter),
        Action::Hover { .. }
        | Action::Type { .. }
        | Action::Scroll { .. }
        | Action::Wait { .. } => false,
    };
    is_click_or_enter && risky_target(target)
}

fn risky_target(target: &str) -> bool {
    let words = words(target);
    if words
        .iter()
        .any(|word| DESCRIPTORS.contains(&word.as_str()))
    {
        return false;
    }
    RISKY_WORDS.iter().any(|phrase| {
        let phrase_words = words_of(phrase);
        contains_phrase(&words, &phrase_words)
    })
}

fn words(text: &str) -> Vec<String> {
    words_of(&text.to_lowercase())
}

fn words_of(text: &str) -> Vec<String> {
    text.split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .filter(|word| !word.is_empty())
        .map(str::to_owned)
        .collect()
}

fn contains_phrase(haystack: &[String], needle: &[String]) -> bool {
    !needle.is_empty()
        && haystack
            .windows(needle.len())
            .any(|window| window == needle)
}

#[cfg(test)]
mod tests {
    use agent_types::{KeyCombo, MouseButton, NormPoint};

    use super::*;

    fn click() -> Action {
        Action::Click {
            at: NormPoint::new(0.5, 0.5),
            button: MouseButton::Left,
            count: 1,
        }
    }

    #[test]
    fn risky_words_are_whole_words_and_case_insensitive() {
        assert!(is_risky("Send button", &click()));
        assert!(is_risky("PLACE ORDER", &click()));
        assert!(!is_risky("Order history link", &click()));
        assert!(!is_risky("Sent folder", &click()));
        assert!(!is_risky("Sender button", &click()));
        assert!(!is_risky("Delete search field", &click()));
    }

    #[test]
    fn only_clicks_and_enter_are_gated() {
        let enter: KeyCombo = "enter".parse().unwrap();
        let press = Action::Press { combo: enter };
        assert!(is_risky("Submit form", &press));
        assert!(!is_risky(
            "Submit form",
            &Action::Type {
                text: "submit".into()
            }
        ));
        assert!(!is_risky(
            "Submit form",
            &Action::Hover {
                at: NormPoint::new(0.5, 0.5)
            }
        ));
    }
}
