//! Tests of how the planner's step is compared with the paused one.

// Test fixtures use unwrap to keep the assertions readable.
#![allow(clippy::unwrap_used)]

use agent_types::{Key, KeyCombo, Modifier, MouseButton, NormBox, NormPoint};

use super::super::recipe::RecipeAction;
use super::*;

fn click_step(target: &str) -> RecipeStep {
    RecipeStep::new(RecipeAction::new("click"), target, false)
}

fn fill_step(target: &str, text: &str) -> RecipeStep {
    RecipeStep::new(
        RecipeAction {
            text: text.into(),
            ..RecipeAction::new("fill")
        },
        target,
        false,
    )
}

fn click_action(x: f64, y: f64) -> Action {
    Action::Click {
        at: NormPoint::new(x, y),
        button: MouseButton::Left,
        count: 1,
    }
}

fn last(action: Action, target: &str) -> LastAction {
    LastAction::new(action, target, 0.2)
}

#[test]
fn a_point_inside_the_grown_box_is_the_paused_step() {
    let step = click_step("Toggle button");
    let box_ = NormBox::new(0.40, 0.30, 0.50, 0.40);
    // Inside the box, and inside it grown by 0.02 on each side.
    assert!(did_paused_step(
        &last(click_action(0.45, 0.35), "Elsewhere"),
        &step,
        Some(&box_)
    ));
    assert!(did_paused_step(
        &last(click_action(0.515, 0.415), "Elsewhere"),
        &step,
        Some(&box_)
    ));
    // Just outside the grown box, and the name is not alike either.
    assert!(!did_paused_step(
        &last(click_action(0.60, 0.35), "Elsewhere"),
        &step,
        Some(&box_)
    ));
}

#[test]
fn alike_names_need_enough_shared_words() {
    let step = click_step("Send button");
    // "button" is a stop word: only "send" counts, and it is shared.
    assert!(did_paused_step(
        &last(click_action(0.1, 0.1), "Send link"),
        &step,
        None
    ));
    // Nothing shared: not alike.
    assert!(!did_paused_step(
        &last(click_action(0.1, 0.1), "Open menu"),
        &step,
        None
    ));
    // A different kind is never the paused step, however alike the
    // name is.
    assert!(!did_paused_step(
        &last(
            Action::Hover {
                at: NormPoint::new(0.1, 0.1)
            },
            "Send button"
        ),
        &step,
        None
    ));
}

#[test]
fn a_fill_with_another_text_is_not_alike() {
    let step = fill_step("Search field", "hat");
    let filled = Action::Fill {
        at: NormPoint::new(0.1, 0.1),
        text: "coat".into(),
        replace: false,
        submit: false,
    };
    // The same field, but another text: not the saved step.
    assert!(!alike(&last(filled.clone(), "Search field"), &step));
    // The same text: alike, the stop words leave one word on each
    // side and it is shared.
    let same = Action::Fill {
        at: NormPoint::new(0.1, 0.1),
        text: "hat".into(),
        replace: false,
        submit: false,
    };
    assert!(alike(&last(same, "Search field"), &step));
}

#[test]
fn the_ahead_window_is_three_steps() {
    let steps = vec![
        click_step("One"),
        click_step("Two"),
        click_step("Three"),
        click_step("Four"),
        click_step("Five"),
    ];
    let planner = last(click_action(0.1, 0.1), "Four");
    // Paused on "One": "Four" is two steps ahead, inside the window.
    assert_eq!(did_later_step(&steps, 0, &planner), Some(3));
    // "Five" is outside; an alike hover is not the later click.
    let planner = last(click_action(0.1, 0.1), "Five");
    assert_eq!(did_later_step(&steps, 0, &planner), None);
    let hover = last(
        Action::Hover {
            at: NormPoint::new(0.1, 0.1),
        },
        "Three",
    );
    assert_eq!(did_later_step(&steps, 0, &hover), None);
}

#[test]
fn a_step_without_a_place_is_known_by_what_it_does() {
    let step = |kind: &str, keys: &str, text: &str| {
        let action = RecipeAction {
            keys: keys.into(),
            text: text.into(),
            ..RecipeAction::new(kind)
        };
        RecipeStep::new(action, "", false)
    };
    let press = Action::Press {
        combo: KeyCombo {
            modifiers: vec![Modifier::Ctrl],
            key: Key::Char('s'),
        },
    };
    // No names on either side: the keys decide.
    assert!(did_paused_step(
        &last(press.clone(), ""),
        &step("key", "ctrl+s", ""),
        None
    ));
    assert!(!did_paused_step(
        &last(press, ""),
        &step("key", "ctrl+a", ""),
        None
    ));
    // Typing at the cursor is done when the planner typed the same text
    // into the field it clicked itself.
    let fill = |text: &str| Action::Fill {
        at: NormPoint::new(0.4, 0.4),
        text: text.into(),
        replace: false,
        submit: false,
    };
    let typing = step("type_at_cursor", "", "reader@example.com");
    assert!(did_paused_step(
        &last(fill("reader@example.com"), "Email field"),
        &typing,
        None
    ));
    assert!(!did_paused_step(
        &last(fill("another"), "Email field"),
        &typing,
        None
    ));
}

#[test]
fn a_field_the_planner_filled_in_its_own_words_is_not_filled_again() {
    let step = fill_step("Message body", "I will pay by January 4.");
    let own = "Payment follows by January 4.";
    let fill = Action::Fill {
        at: NormPoint::new(0.4, 0.4),
        text: own.into(),
        replace: false,
        submit: false,
    };
    assert!(did_paused_step(
        &last(fill, "Reply message body"),
        &step,
        None
    ));
    let typed = Action::Type { text: own.into() };
    assert!(did_paused_step(&last(typed, "Message body"), &step, None));
}

#[test]
fn a_longer_name_for_the_same_control_is_the_paused_step() {
    let step = click_step("Checkout");
    let at = click_action(0.1, 0.1);
    assert!(did_paused_step(
        &last(at.clone(), "Checkout button in the cart drawer"),
        &step,
        None
    ));
    assert!(!did_paused_step(
        &last(at, "Close cart drawer"),
        &step,
        None
    ));
}

#[test]
fn another_row_of_the_same_list_is_not_the_saved_step() {
    let at = click_action(0.1, 0.1);
    let menu = |name: &str| click_step(&format!("{name} row three-dot menu"));
    let planner = last(at.clone(), "Dry Season row three-dot menu");
    assert!(!did_paused_step(&planner, &menu("Night Bus"), None));
    assert!(did_paused_step(&planner, &menu("Dry Season"), None));
    let steps = [click_step("Search"), menu("Night Bus"), menu("Dry Season")];
    assert_eq!(did_later_step(&steps, 0, &planner), Some(2));
    // Only one side names a thing: still the same control.
    let send = last(at, "Send reply to Jordan Blake");
    assert!(did_paused_step(&send, &click_step("Send reply"), None));
}
