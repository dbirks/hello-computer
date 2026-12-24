// Test assertions intentionally unwrap scripted key combos.
#![allow(clippy::unwrap_used)]

use agent_types::{Action, MouseButton, NormPoint};
use core_engine::recipient::{RecipientGuard, SendCheck, not_sent_line};

/// The recipient text the tests type: never a person's name, only the
/// agent's own words read off a field.
const NAME: &str = "the team";

fn typed_action(text: &str, submit: bool) -> Action {
    Action::Fill {
        at: NormPoint::new(0.5, 0.5),
        text: text.into(),
        replace: false,
        submit,
    }
}

fn press_action(combo: &str) -> Action {
    Action::Press {
        combo: combo.parse().unwrap(),
    }
}

fn click_action() -> Action {
    Action::Click {
        at: NormPoint::new(0.5, 0.5),
        button: MouseButton::Left,
        count: 1,
    }
}

#[test]
fn the_recipient_words_mark_a_field_and_nothing_else() {
    for target in [
        "To field",
        "recipient field",
        "CC field",
        "Bcc field",
        "To:",
    ] {
        let mut guard = RecipientGuard::default();
        guard.observe(&typed_action(NAME, false), target);
        assert_eq!(guard.open(), Some(NAME), "{target}");
    }
    for target in [
        "Add to list button",
        "Photo: gallery",
        "Subject field",
        "Message body",
    ] {
        let mut guard = RecipientGuard::default();
        guard.observe(&typed_action(NAME, false), target);
        assert_eq!(guard.open(), None, "{target}");
    }
}

#[test]
fn enter_tab_submit_suggestions_and_addresses_close_the_recipient() {
    let mut guard = RecipientGuard::default();
    guard.observe(&typed_action(NAME, false), "To field");
    guard.observe(&press_action("enter"), "To field");
    assert_eq!(guard.open(), None);
    guard.observe(&typed_action(NAME, false), "To field");
    guard.observe(&press_action("tab"), "To field");
    assert_eq!(guard.open(), None);
    guard.observe(&typed_action(NAME, false), "To field");
    guard.observe(&typed_action(NAME, true), "To field");
    assert_eq!(guard.open(), None);
    guard.observe(&typed_action(NAME, false), "To field");
    guard.observe(&click_action(), "Contact suggestion");
    assert_eq!(guard.open(), None);
    guard.observe(&typed_action("design team", false), "To field");
    guard.observe(&click_action(), "Design team design-team@work.example");
    assert_eq!(guard.open(), None);
    guard.observe(&typed_action(NAME, false), "To field");
    guard.observe(&typed_action("someone@work.example", false), "To field");
    assert_eq!(guard.open(), None);
}

#[test]
fn the_budget_is_two_refusals_then_the_user_and_it_is_per_text() {
    let mut guard = RecipientGuard::default();
    guard.observe(&typed_action(NAME, false), "To field");
    // "Sender" is not the word "send", and a plain Enter is not ctrl+Enter.
    assert_eq!(
        guard.send_check(&click_action(), "Sender button"),
        SendCheck::Run
    );
    assert_eq!(
        guard.send_check(&press_action("enter"), "To field"),
        SendCheck::Run
    );
    let refused = SendCheck::Refuse {
        recipient: NAME.into(),
    };
    assert_eq!(guard.send_check(&click_action(), "Send button"), refused);
    // Retyping the same text keeps the spent refusal.
    guard.observe(&typed_action(NAME, false), "To field");
    assert_eq!(guard.send_check(&click_action(), "Send button"), refused);
    assert_eq!(
        guard.send_check(&click_action(), "Send button"),
        SendCheck::AskUser {
            recipient: NAME.into()
        }
    );
    // ctrl+Enter is a send, and a different text starts a fresh budget.
    let mut guard = RecipientGuard::default();
    guard.observe(&typed_action(NAME, false), "To field");
    assert_eq!(
        guard.send_check(&press_action("ctrl+enter"), "Send"),
        refused
    );
    guard.observe(&typed_action("design team", false), "To field");
    assert_eq!(
        guard.send_check(&click_action(), "Send button"),
        SendCheck::Refuse {
            recipient: "design team".into()
        }
    );
}

#[test]
fn the_refusal_line_reads_exactly_right() {
    assert_eq!(
        not_sent_line(NAME),
        "Not sent yet: the recipient \"the team\" is only a name. \
         Pick the suggestion or type the full address, then send."
    );
}
