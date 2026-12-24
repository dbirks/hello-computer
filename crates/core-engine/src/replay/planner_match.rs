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
    steps
        .iter()
        .enumerate()
        .skip(start)
        .take(3)
        .find(|(_, step)| matches_action(&action, target, step))
        .map(|(index, _)| index)
}

/// Confirm a pending planner match from the action the engine actually ran.
pub(crate) fn confirmed_last(
    last: &LastAction,
    proposed_action: &Action,
    proposed_target: &str,
    step: &RecipeStep,
) -> bool {
    if !last_action_changed(last) || last.target != proposed_target {
        return false;
    }
    let (Some(action), Some(proposed)) = (
        RecipeAction::from_action(&last.action),
        RecipeAction::from_action(proposed_action),
    ) else {
        return false;
    };
    if !same_kind(&action.kind, &proposed.kind) || action_text(&action) != action_text(&proposed) {
        return false;
    }
    matches_action(&action, &last.target, step)
}

fn matches_action(action: &RecipeAction, target: &str, step: &RecipeStep) -> bool {
    if !same_kind(&action.kind, &step.action.kind) {
        return false;
    }
    let planner_text = action_text(action);
    let saved_text = action_text(&step.action);
    if !planner_text.is_empty() || !saved_text.is_empty() {
        return planner_text == saved_text;
    }
    targets_match(target, &step.target)
}

fn same_kind(left: &str, right: &str) -> bool {
    left == right
        || (matches!(left, "click" | "double_click") && matches!(right, "click" | "double_click"))
        || (matches!(left, "type" | "fill") && matches!(right, "type" | "fill"))
        || (matches!(left, "key" | "press") && matches!(right, "key" | "press"))
}

fn action_text(action: &RecipeAction) -> &str {
    if matches!(action.kind.as_str(), "type" | "fill") {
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

    fn saved_click(target: &str) -> RecipeStep {
        RecipeStep::new(RecipeAction::new("click"), target, false)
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
    fn type_and_fill_match_but_different_text_does_not() {
        let saved = RecipeStep::new(
            RecipeAction {
                text: "hello".into(),
                ..RecipeAction::new("fill")
            },
            "Search field",
            false,
        );
        let action = RecipeAction::from_action(&Action::Type {
            text: "hello".into(),
        })
        .unwrap();
        assert!(matches_action(&action, "Search field", &saved));
        let different = RecipeAction::from_action(&Action::Type {
            text: "goodbye".into(),
        })
        .unwrap();
        assert!(!matches_action(&different, "Search field", &saved));
    }

    #[test]
    fn target_overlap_ignores_punctuation_case_and_generic_words() {
        assert!(targets_match("Add to cart button", "add, TO cart"));
        assert!(!targets_match("Add to cart", "Add now"));
        assert!(!targets_match("Place order", "Delete cart"));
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
