//! Match planner actions to saved steps without repeating completed work.

use std::collections::BTreeSet;

use agent_types::Action;

use crate::policy::{LastAction, last_action_changed};

use super::recipe::{RecipeAction, RecipeStep};

const IGNORED_WORDS: [&str; 7] = ["the", "a", "button", "field", "input", "link", "icon"];

/// Find the first of the next three saved steps carried out by the planner.
pub(crate) fn find_match(
    action: &Action,
    target: &str,
    steps: &[RecipeStep],
    start: usize,
) -> Option<usize> {
    let action = RecipeAction::from_action(action)?;
    let next = || steps.iter().enumerate().skip(start).take(3);
    // Two searches in a row share a field, so the step with the same text wins.
    next()
        .find(|(_, step)| {
            is_text_action(&action)
                && same_kind(&action.kind, &step.action.kind)
                && same_nonempty_text(action_text(&action), action_text(&step.action))
        })
        .or_else(|| next().find(|(_, step)| matches_action(&action, target, step)))
        .map(|(index, _)| index)
}

/// Confirm a pending planner match from the action the engine actually ran.
pub(crate) fn confirmed_last(
    last: &LastAction,
    proposed_action: &Action,
    proposed_target: &str,
    step: &RecipeStep,
) -> bool {
    if !last_action_changed(last) {
        return false;
    }
    let (Some(action), Some(proposed)) = (
        RecipeAction::from_action(&last.action),
        RecipeAction::from_action(proposed_action),
    ) else {
        return false;
    };
    if !same_kind(&action.kind, &proposed.kind) {
        return false;
    }
    let proposed_matches = if is_text_action(&action) {
        targets_match(&last.target, proposed_target)
            || same_nonempty_text(action_text(&action), action_text(&proposed))
    } else {
        last.target == proposed_target && action_text(&action) == action_text(&proposed)
    };
    proposed_matches && matches_action(&action, &last.target, step)
}

fn matches_action(action: &RecipeAction, target: &str, step: &RecipeStep) -> bool {
    if !same_kind(&action.kind, &step.action.kind) {
        return false;
    }
    let planner_text = action_text(action);
    let saved_text = action_text(&step.action);
    if is_text_action(action) {
        if same_nonempty_text(planner_text, saved_text) {
            return true;
        }
        // An empty target says nothing: only the same text can match two
        // steps that both lack a target.
        return !target.trim().is_empty()
            && !step.target.trim().is_empty()
            && targets_match(target, &step.target);
    }
    if !planner_text.is_empty() || !saved_text.is_empty() {
        return planner_text == saved_text;
    }
    if is_scroll(&action.kind) && target.trim().is_empty() && step.target.trim().is_empty() {
        // same_kind has already checked the direction: a scroll without a
        // target matches a saved scroll without a target of the same kind.
        return true;
    }
    if target.trim().is_empty() || step.target.trim().is_empty() {
        // Neither side carries keys or text, so an empty target alone
        // cannot tell the two steps apart.
        return false;
    }
    targets_match(target, &step.target)
}

fn same_kind(left: &str, right: &str) -> bool {
    left == right
        || (matches!(left, "click" | "double_click") && matches!(right, "click" | "double_click"))
        || (matches!(left, "type" | "fill" | "type_at_cursor")
            && matches!(right, "type" | "fill" | "type_at_cursor"))
        || (matches!(left, "key" | "press") && matches!(right, "key" | "press"))
}

fn is_text_action(action: &RecipeAction) -> bool {
    matches!(action.kind.as_str(), "type" | "fill" | "type_at_cursor")
}

fn is_scroll(kind: &str) -> bool {
    matches!(
        kind,
        "scroll_down" | "scroll_up" | "scroll_left" | "scroll_right"
    )
}

fn same_nonempty_text(left: &str, right: &str) -> bool {
    !left.is_empty() && left == right
}

fn action_text(action: &RecipeAction) -> &str {
    if matches!(action.kind.as_str(), "type" | "fill" | "type_at_cursor") {
        &action.text
    } else if matches!(action.kind.as_str(), "key" | "press") {
        &action.keys
    } else {
        ""
    }
}

fn targets_match(left: &str, right: &str) -> bool {
    let left_words = words(left);
    let right_words = words(right);
    if left_words.is_empty() || right_words.is_empty() {
        return left.to_lowercase() == right.to_lowercase();
    }
    let shared = left_words.intersection(&right_words).count();
    // Require half of the larger target's meaningful words, so a short,
    // generic target cannot claim a more specific saved step.
    shared.saturating_mul(2) >= left_words.len().max(right_words.len())
}

fn words(target: &str) -> BTreeSet<String> {
    target
        .to_lowercase()
        .split(|character: char| !character.is_alphanumeric())
        .filter(|word| !word.is_empty() && !IGNORED_WORDS.contains(word))
        .map(str::to_owned)
        .collect()
}

#[cfg(test)]
mod tests {
    // Test fixtures use unwrap to keep matcher assertions readable.
    #![allow(clippy::unwrap_used)]

    use agent_types::{MouseButton, NormPoint};

    use super::*;

    fn click(_target: &str) -> Action {
        Action::Click {
            at: NormPoint::new(0.5, 0.5),
            button: MouseButton::Left,
            count: 1,
        }
    }

    fn fill(text: &str) -> Action {
        Action::Fill {
            at: NormPoint::new(0.5, 0.5),
            text: text.into(),
            replace: false,
            submit: false,
        }
    }

    fn saved_click(target: &str) -> RecipeStep {
        RecipeStep::new(RecipeAction::new("click"), target, false)
    }

    fn saved_key(keys: &str, target: &str) -> RecipeStep {
        RecipeStep::new(
            RecipeAction {
                keys: keys.into(),
                ..RecipeAction::new("key")
            },
            target,
            false,
        )
    }

    fn press(keys: &str) -> Action {
        Action::Press {
            combo: keys.parse().unwrap(),
        }
    }

    fn typed(text: &str) -> Action {
        Action::Type { text: text.into() }
    }

    #[test]
    fn finds_the_first_match_among_the_next_three_steps() {
        let steps = vec![
            saved_click("Add to cart button"),
            saved_click("Checkout button"),
            saved_click("Place order button"),
            saved_click("Add to cart button"),
        ];
        assert_eq!(
            find_match(&click("add, to cart"), "Add to cart", &steps, 0),
            Some(0)
        );
        assert_eq!(
            find_match(&click("Checkout"), "Checkout", &steps, 0),
            Some(1)
        );
        assert_eq!(
            find_match(&click("Place order"), "Place order", &steps, 0),
            Some(2)
        );
        assert_eq!(
            find_match(&click("Unrelated"), "Unrelated", &steps, 0),
            None
        );
        assert_eq!(
            find_match(&click("Add to cart"), "Add to cart", &steps, 1),
            Some(3)
        );
    }

    #[test]
    fn click_and_double_click_are_the_same_kind() {
        let saved = RecipeStep::new(RecipeAction::new("double_click"), "Row", false);
        let action = RecipeAction::from_action(&click("Row")).unwrap();
        assert!(matches_action(&action, "Row", &saved));
    }

    #[test]
    fn of_two_fills_into_one_field_the_same_text_wins() {
        let saved = |text: &str| {
            RecipeStep::new(
                RecipeAction {
                    text: text.into(),
                    ..RecipeAction::new("fill")
                },
                "Search field",
                false,
            )
        };
        let steps = vec![saved("first"), saved("second")];
        assert_eq!(
            find_match(&fill("second"), "Search field", &steps, 0),
            Some(1)
        );
        assert_eq!(
            find_match(&fill("other"), "Search field", &steps, 0),
            Some(0)
        );
    }

    #[test]
    fn type_and_fill_match_by_text_or_target_overlap() {
        let saved = RecipeStep::new(
            RecipeAction {
                text: "hello".into(),
                ..RecipeAction::new("fill")
            },
            "Search field",
            false,
        );
        let same_text = RecipeAction::from_action(&Action::Type {
            text: "hello".into(),
        })
        .unwrap();
        assert!(matches_action(&same_text, "Unrelated", &saved));
        let different_text = RecipeAction::from_action(&Action::Type {
            text: "goodbye".into(),
        })
        .unwrap();
        assert!(matches_action(&different_text, "Search field", &saved));
        assert!(!matches_action(&different_text, "Unrelated", &saved));
    }

    #[test]
    fn confirmation_accepts_fill_target_overlap_with_different_text() {
        let saved = RecipeStep::new(
            RecipeAction {
                text: "saved".into(),
                ..RecipeAction::new("fill")
            },
            "reply message body",
            false,
        );
        let proposed = fill("planner");
        let last = LastAction::new(fill("actual"), "message body", 0.2);
        assert!(confirmed_last(
            &last,
            &proposed,
            "reply message body",
            &saved
        ));
        let unrelated = LastAction::new(fill("actual"), "unrelated", 0.2);
        assert!(!confirmed_last(
            &unrelated,
            &proposed,
            "reply message body",
            &saved
        ));
    }

    #[test]
    fn target_overlap_ignores_punctuation_case_and_generic_words() {
        assert!(targets_match("Add to cart button", "add, TO cart"));
        assert!(!targets_match("Add to cart", "Add now"));
        assert!(!targets_match("Place order", "Delete cart"));
    }

    #[test]
    fn two_empty_targets_match_only_on_the_same_keys() {
        let saved = saved_key("ctrl+s", "");
        let action = RecipeAction::from_action(&press("ctrl+s")).unwrap();
        assert!(matches_action(&action, "", &saved));
        let other = RecipeAction::from_action(&press("ctrl+c")).unwrap();
        assert!(!matches_action(&other, "", &saved));
        // The same keys still match when one side carries a target.
        let with_target = RecipeAction::from_action(&Action::Click {
            at: NormPoint::new(0.5, 0.5),
            button: agent_types::MouseButton::Left,
            count: 1,
        })
        .unwrap();
        assert!(!matches_action(&with_target, "", &saved));
    }

    #[test]
    fn a_scroll_without_a_target_matches_a_saved_scroll_of_the_same_kind() {
        let saved = RecipeStep::new(RecipeAction::new("scroll_down"), "", false);
        let down = RecipeAction::from_action(&Action::Scroll {
            at: NormPoint::new(0.5, 0.5),
            dx: 0,
            dy: 3,
        })
        .unwrap();
        assert!(matches_action(&down, "", &saved));
        let up = RecipeAction::from_action(&Action::Scroll {
            at: NormPoint::new(0.5, 0.5),
            dx: 0,
            dy: -3,
        })
        .unwrap();
        assert!(!matches_action(&up, "", &saved));
    }

    #[test]
    fn two_empty_targets_of_text_steps_need_the_same_text() {
        let saved = RecipeStep::new(
            RecipeAction {
                text: "hello".into(),
                ..RecipeAction::new("type_at_cursor")
            },
            "",
            false,
        );
        let same = RecipeAction::from_action(&typed("hello")).unwrap();
        assert_eq!(same.kind, "type_at_cursor");
        assert!(matches_action(&same, "", &saved));
        let other = RecipeAction::from_action(&typed("goodbye")).unwrap();
        assert!(!matches_action(&other, "", &saved));
    }

    #[test]
    fn an_empty_target_click_never_matches_another_empty_target_click() {
        let saved = saved_click("");
        let action = RecipeAction::from_action(&click("ignored")).unwrap();
        assert!(!matches_action(&action, "", &saved));
    }

    #[test]
    fn find_match_needs_the_same_keys_for_targetless_key_steps() {
        let steps = vec![saved_key("ctrl+s", "")];
        assert_eq!(find_match(&press("ctrl+s"), "", &steps, 0), Some(0));
        assert_eq!(find_match(&press("ctrl+c"), "", &steps, 0), None);
    }

    #[test]
    fn confirmation_requires_the_actual_changed_action() {
        let proposed = click("Add to cart");
        let saved = saved_click("Add to cart button");
        let ran = LastAction::new(proposed.clone(), "Add to cart", 0.2);
        assert!(confirmed_last(&ran, &proposed, "Add to cart", &saved));
        let unchanged = LastAction::new(proposed.clone(), "Add to cart", 0.0);
        assert!(!confirmed_last(
            &unchanged,
            &proposed,
            "Add to cart",
            &saved
        ));
        let other = LastAction::new(click("Other"), "Other", 0.2);
        assert!(!confirmed_last(&other, &proposed, "Add to cart", &saved));
    }
}
