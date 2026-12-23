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

const DESTRUCTIVE_FIRST_WORDS: &[&str] = &[
    "delete", "remove", "erase", "discard", "send", "pay", "buy", "purchase",
];

const ALWAYS_EXEMPT_DESCRIPTORS: &[&str] =
    &["field", "fields", "box", "boxes", "search", "searches"];

/// Returns whether a click, Enter press or submitting fill needs a
/// confirmation gate.
///
/// A descriptor exempts only a trailing noun such as "Order history link".
/// Destructive verbs still gate "Delete folder button" and "Send link". A
/// fill only needs the gate when it submits: submitting can send or buy
/// something, exactly like pressing Enter.
#[must_use]
pub fn is_risky(target: &str, action: &Action) -> bool {
    let is_click_or_enter = match action {
        Action::Click { count, .. } => *count > 0,
        Action::Press { combo } => matches!(combo.key, Key::Enter),
        Action::Fill { submit, .. } => *submit,
        Action::Hover { .. }
        | Action::Type { .. }
        | Action::Scroll { .. }
        | Action::Wait { .. } => false,
    };
    is_click_or_enter && risky_target(target)
}

fn risky_target(target: &str) -> bool {
    let words = words(target);
    let has_risky_word = RISKY_WORDS.iter().any(|phrase| {
        let phrase_words = words_of(phrase);
        contains_phrase(&words, &phrase_words)
    });
    if !has_risky_word {
        return false;
    }

    let (Some(first), Some(last)) = (words.first(), words.last()) else {
        return false;
    };
    if DESCRIPTORS.contains(&last.as_str()) {
        if ALWAYS_EXEMPT_DESCRIPTORS.contains(&last.as_str()) {
            return false;
        }
        if !DESTRUCTIVE_FIRST_WORDS.contains(&first.as_str()) {
            return false;
        }
    }
    true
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
        assert!(is_risky("Delete folder button", &click()));
        assert!(is_risky("Send link", &click()));
        assert!(is_risky("Delete folder", &click()));
        assert!(is_risky("Pay tab", &click()));
        assert!(is_risky("Buy link", &click()));
        assert!(is_risky("Purchase folder", &click()));
        assert!(is_risky("Discard tab", &click()));
        assert!(!is_risky("Send field", &click()));
        assert!(!is_risky("Remove box", &click()));
        assert!(!is_risky("Erase search", &click()));
        assert!(!is_risky("Order history link", &click()));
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

    fn fill(submit: bool) -> Action {
        Action::Fill {
            at: NormPoint::new(0.5, 0.5),
            text: "hello".into(),
            replace: true,
            submit,
        }
    }

    #[test]
    fn a_submitting_fill_is_gated_by_the_same_words_as_a_click() {
        // The words that make a click risky also gate a fill that submits.
        assert!(is_risky("Send button", &fill(true)));
        assert!(is_risky("PLACE ORDER", &fill(true)));
        assert!(is_risky("Delete folder button", &fill(true)));
        // The old rules still hold: descriptor exemptions and safe targets.
        assert!(!is_risky("Order history link", &fill(true)));
        assert!(!is_risky("Search field", &fill(true)));
        assert!(!is_risky("Send field", &fill(true)));
        // A fill that does not submit only types text: never gated.
        assert!(!is_risky("Send button", &fill(false)));
        assert!(!is_risky("Submit form", &fill(false)));
    }
}
