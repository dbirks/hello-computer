// Test assertions intentionally unwrap scripted key combos.
#![allow(clippy::unwrap_used)]

use agent_types::{Action, MouseButton, NormPoint};
use core_engine::recipient::{
    RecipientGuard, SendCheck, not_sent_line, not_sent_line_stayed_open, refusal_line,
};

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
        stayed_open: false,
    };
    assert_eq!(guard.send_check(&click_action(), "Send button"), refused);
    // Retyping the same text keeps the spent refusal.
    guard.observe(&typed_action(NAME, false), "To field");
    assert_eq!(guard.send_check(&click_action(), "Send button"), refused);
    assert_eq!(
        guard.send_check(&click_action(), "Send button"),
        SendCheck::AskUser {
            recipient: NAME.into(),
            stayed_open: false,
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
            recipient: "design team".into(),
            stayed_open: false,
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
    // The line for a name an Enter left open: no suggestion to pick.
    assert_eq!(
        not_sent_line_stayed_open(NAME),
        "Not sent yet: the recipient \"the team\" is only a name without an address. \
         Remove it and pick a contact or type the full address. \
         If no address is known, ask the user."
    );
    // The selector picks the plain line, and the stayed-open one.
    assert_eq!(refusal_line(NAME, false), not_sent_line(NAME));
    assert_eq!(refusal_line(NAME, true), not_sent_line_stayed_open(NAME));
}

#[test]
fn a_press_the_look_kept_stays_open_and_carries_the_stayed_open_mark() {
    let mut guard = RecipientGuard::default();
    guard.observe(&typed_action(NAME, false), "To field");
    // The engine asked just before this press and saw no list: the name
    // stays open, and the refusal that follows carries the mark.
    guard.keep_open_on_press(true);
    guard.observe(&press_action("enter"), "To field");
    assert_eq!(guard.open(), Some(NAME));
    assert_eq!(
        guard.send_check(&click_action(), "Send button"),
        SendCheck::Refuse {
            recipient: NAME.into(),
            stayed_open: true,
        }
    );
    // Without the mark the same press resolves the name as today.
    let mut guard = RecipientGuard::default();
    guard.observe(&typed_action(NAME, false), "To field");
    guard.observe(&press_action("enter"), "To field");
    assert_eq!(guard.open(), None);
}

#[test]
fn the_chip_remove_button_closes_the_name() {
    for target in [
        "Remove the team",
        "Delete the team chip",
        "Clear team recipient",
    ] {
        let mut guard = RecipientGuard::default();
        guard.observe(&typed_action(NAME, false), "To field");
        guard.observe(&click_action(), target);
        assert_eq!(guard.open(), None, "{target}");
    }
    // A remove word without the open name leaves the name open, also when
    // the target is somebody else's chip.
    for target in [
        "Remove subject button",
        "Clear",
        "Delete message",
        "Remove Jordan Blake recipient",
    ] {
        let mut guard = RecipientGuard::default();
        guard.observe(&typed_action(NAME, false), "To field");
        guard.observe(&click_action(), target);
        assert_eq!(guard.open(), Some(NAME), "{target}");
    }
}

#[test]
fn the_asked_name_stays_open_until_the_send_runs() {
    let mut guard = RecipientGuard::default();
    guard.observe(&typed_action(NAME, false), "To field");
    // Two refusals, then the user is asked.
    assert!(matches!(
        guard.send_check(&click_action(), "Send button"),
        SendCheck::Refuse { .. }
    ));
    assert!(matches!(
        guard.send_check(&click_action(), "Send button"),
        SendCheck::Refuse { .. }
    ));
    // The ask keeps the name open: it is not dropped while the user decides.
    assert_eq!(
        guard.send_check(&click_action(), "Send button"),
        SendCheck::AskUser {
            recipient: NAME.into(),
            stayed_open: false,
        }
    );
    assert_eq!(guard.open(), Some(NAME));
    // A refusal never runs, so the name stays open with its spent
    // refusals: the next send asks the user again, and again, and never
    // runs by itself.
    assert_eq!(
        guard.send_check(&click_action(), "Send button"),
        SendCheck::AskUser {
            recipient: NAME.into(),
            stayed_open: false,
        }
    );
    assert_eq!(
        guard.send_check(&click_action(), "Send button"),
        SendCheck::AskUser {
            recipient: NAME.into(),
            stayed_open: false,
        }
    );
    assert_eq!(guard.open(), Some(NAME));
}

#[test]
fn the_approved_send_closes_the_asked_name() {
    let mut guard = RecipientGuard::default();
    guard.observe(&typed_action(NAME, false), "To field");
    assert!(matches!(
        guard.send_check(&click_action(), "Send button"),
        SendCheck::Refuse { .. }
    ));
    assert!(matches!(
        guard.send_check(&click_action(), "Send button"),
        SendCheck::Refuse { .. }
    ));
    assert!(matches!(
        guard.send_check(&click_action(), "Send button"),
        SendCheck::AskUser { .. }
    ));
    // The user said yes and the send ran: the engine observed it, and
    // the approval resolves the name.
    guard.observe(&click_action(), "Send button");
    assert_eq!(guard.open(), None);
    // The next send runs without the check.
    assert_eq!(
        guard.send_check(&click_action(), "Send button"),
        SendCheck::Run
    );
}

#[test]
fn a_look_for_a_press_that_never_ran_does_not_decide_the_next_one() {
    let mut guard = RecipientGuard::default();
    guard.observe(&typed_action(NAME, false), "To field");
    // No list, but the press did not run: the guard never observed it.
    guard.keep_open_on_press(true);
    // The next look sees a list, so this press resolves the name.
    guard.keep_open_on_press(false);
    guard.observe(&press_action("enter"), "To field");
    assert_eq!(guard.open(), None);
}
