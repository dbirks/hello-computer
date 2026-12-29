//! Deterministic safeguards for risky targets.

use agent_types::{Action, Key, KeyCombo, Modifier};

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

const ALWAYS_EXEMPT_DESCRIPTORS: &[&str] =
    &["field", "fields", "box", "boxes", "search", "searches"];

/// The phrases that name the browser's developer tools or source view. A
/// click or press whose target contains one of them, whole words and the
/// case of the words not mattering, needs the confirmation gate whatever
/// the target is called and whichever descriptors it ends with; the
/// descriptor exemptions never apply to these.
const DEVTOOLS_PHRASES: &[&str] = &[
    "developer tools",
    "devtools",
    "dev tools",
    "view source",
    "view page source",
    "inspect element",
];

/// The one question the engine asks before opening the browser's developer
/// tools. Shared wording for every case the developer-tools guard covers,
/// whatever the target is called.
pub const DEVTOOLS_CONFIRM_QUESTION: &str =
    "Use the browser's developer tools? They can read and change everything on the page.";

/// Whether the action opens the browser's developer tools: a press of F12,
/// ctrl+shift+i or ctrl+shift+j, or a click or press whose target names the
/// tools with one of [`DEVTOOLS_PHRASES`]. The modifier sets must match
/// exactly: alt+shift+anything, ctrl+c and ctrl+i stay free.
#[must_use]
pub fn is_devtools(action: &Action, target: &str) -> bool {
    match action {
        Action::Press { combo } => is_devtools_combo(combo) || target_names_devtools(target),
        Action::Click { .. } => target_names_devtools(target),
        _ => false,
    }
}

/// The key combinations that open the developer tools and nothing else,
/// matched exactly. Ctrl+shift+c copies in a terminal, ctrl+u and
/// ctrl+shift+k delete a line in many programs, so those stay free.
fn is_devtools_combo(combo: &KeyCombo) -> bool {
    let has = |modifier: Modifier| combo.modifiers.contains(&modifier);
    match combo.key {
        // F12 alone; alt+shift+anything and every other combination stay
        // free, so the modifier set has to match exactly.
        Key::Function(12) => combo.modifiers.is_empty(),
        Key::Char(c)
            if has(Modifier::Ctrl) && has(Modifier::Shift) && combo.modifiers.len() == 2 =>
        {
            matches!(c, 'i' | 'j')
        }
        _ => false,
    }
}

/// Whether the target names the developer tools with one of
/// [`DEVTOOLS_PHRASES`], whole words and case-insensitive.
fn target_names_devtools(target: &str) -> bool {
    let words = words(target);
    DEVTOOLS_PHRASES.iter().any(|phrase| {
        let phrase_words = words_of(phrase);
        contains_phrase(&words, &phrase_words)
    })
}

/// Returns whether a click, Enter press or submitting fill needs a
/// confirmation gate.
///
/// A descriptor exempts only a trailing noun such as "Order history link".
/// Words such as "delete" and "send" still gate "Delete folder button" and
/// "Send link". A fill only needs the gate when it submits: submitting can
/// send or buy something, exactly like pressing Enter.
///
/// The developer-tools guard of [`is_devtools`] stands on its own: it gates
/// a click or press whatever the target wording rules below say, and the
/// descriptor exemptions never apply to it.
#[must_use]
pub fn is_risky(target: &str, action: &Action) -> bool {
    if is_devtools(action, target) {
        return true;
    }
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
        if !GATED_FIRST_WORDS.contains(&first.as_str()) {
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
    fn signing_up_and_posting_are_gated() {
        assert!(is_risky("Subscribe button", &click()));
        assert!(is_risky("Unsubscribe", &click()));
        assert!(is_risky("Publish", &click()));
        assert!(is_risky("Post comment button", &click()));
        assert!(is_risky("Subscribe link", &click()));
        assert!(is_risky("Unsubscribe link", &click()));
        assert!(is_risky("Publish link", &click()));
        assert!(is_risky("Post a comment button", &click()));
        assert!(is_risky("Post your comment", &click()));
        // Reading a post is not posting.
        assert!(!is_risky("First blog post", &click()));
        assert!(!is_risky("Read the post", &click()));
        assert!(!is_risky("Subscribe email field", &click()));
        // A field is never gated by its name.
        assert!(!is_risky("Subscribe email field", &fill(true)));
        assert!(!is_risky("Comment text box", &click()));
        assert!(!is_risky("Newsletter link", &click()));
        assert!(!is_risky("Subscriptions tab", &click()));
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
        // The developer-tools phrases gate clicks and presses only: a fill
        // is not a click or a press, so it stays free.
        assert!(!is_risky("Developer Tools", &fill(true)));
    }

    #[test]
    fn the_developer_tools_combos_are_gated_whatever_the_target() {
        for combo in ["f12", "ctrl+shift+i", "ctrl+shift+j"] {
            let press = Action::Press {
                combo: combo.parse().unwrap(),
            };
            assert!(is_risky("browser window", &press), "{combo}");
            // The target wording does not matter: even a risky word or an
            // empty target still gates.
            assert!(is_risky("Send button", &press), "{combo}");
            assert!(is_risky("", &press), "{combo}");
        }
    }

    #[test]
    fn the_developer_tools_phrases_are_gated_whatever_the_target_says() {
        for target in [
            "Developer Tools",
            "devtools panel",
            "Dev Tools tab",
            "View Source",
            "View Page Source",
            "Inspect Element",
            // The descriptor exemptions do not apply: the trailing "link"
            // would exempt a normal risky word, never these.
            "developer tools link",
        ] {
            assert!(is_risky(target, &click()), "{target}");
        }
        // A press on the same target is gated too.
        let press = Action::Press {
            combo: "enter".parse().unwrap(),
        };
        assert!(is_risky("Developer Tools", &press));
    }

    #[test]
    fn ordinary_keys_and_unrelated_words_stay_free() {
        for combo in [
            // Copy and italic stay free: the modifier sets must match
            // exactly.
            "ctrl+c",
            "ctrl+i",
            // Copying in a terminal, deleting a line in an editor.
            "ctrl+shift+c",
            "ctrl+shift+k",
            "ctrl+u",
            // alt+shift+anything stays free.
            "alt+shift+i",
            "alt+shift+c",
            "shift+f12",
            "ctrl+alt+delete",
            "f11",
        ] {
            let press = Action::Press {
                combo: combo.parse().unwrap(),
            };
            assert!(!is_risky("browser window", &press), "{combo}");
        }
        // "Console" in a game shop is not a developer-tools phrase.
        assert!(!is_risky("Console table", &click()));
        // Only clicks and presses gate on the phrases; a hover does not.
        assert!(!is_risky(
            "Inspect element",
            &Action::Hover {
                at: NormPoint::new(0.5, 0.5)
            }
        ));
    }
}
