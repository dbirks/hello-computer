//! Matches a planner rescue action to an open contract option.

use agent_types::Action;

use crate::policy::Step;

use super::state::{Choice, ContractState};

pub(crate) fn matching_option(state: &ContractState, step: &Step) -> Option<Choice> {
    let Step::Act { action, target, .. } = step else {
        return None;
    };
    let subgoal = state.current_subgoal()?;
    let planner_text = action_text(action);
    state
        .remaining()
        .into_iter()
        .find(|index| {
            let option = &subgoal.actions[*index];
            same_kind(&option.action, action)
                && (same_text(option.text(), &planner_text)
                    || target_overlap(&option.target, target))
        })
        .map(Choice::Action)
}

fn same_kind(left: &Action, right: &Action) -> bool {
    match (left, right) {
        (
            Action::Click {
                button: left_button,
                count: left_count,
                ..
            },
            Action::Click {
                button: right_button,
                count: right_count,
                ..
            },
        ) => {
            left_button == right_button
                && (*left_count == 1 || *left_count == 2)
                && (*right_count == 1 || *right_count == 2)
        }
        (Action::Fill { .. }, Action::Fill { .. })
        | (Action::Fill { .. }, Action::Type { .. })
        | (Action::Type { .. }, Action::Fill { .. })
        | (Action::Type { .. }, Action::Type { .. })
        | (Action::Press { .. }, Action::Press { .. })
        | (Action::Hover { .. }, Action::Hover { .. }) => true,
        (
            Action::Scroll {
                dx: left_dx,
                dy: left_dy,
                ..
            },
            Action::Scroll {
                dx: right_dx,
                dy: right_dy,
                ..
            },
        ) => left_dx.signum() == right_dx.signum() && left_dy.signum() == right_dy.signum(),
        _ => false,
    }
}

fn action_text(action: &Action) -> String {
    match action {
        Action::Fill { text, .. } | Action::Type { text } => text.clone(),
        Action::Press { combo } => combo.to_string(),
        _ => String::new(),
    }
}

fn same_text(option: &str, planner: &str) -> bool {
    !option.is_empty() && option == planner
}

/// At least half of the option's target words must occur in the planner's
/// target. This avoids treating a single generic word as a full match.
fn target_overlap(option: &str, planner: &str) -> bool {
    let option_words = words(option);
    if option_words.is_empty() {
        return false;
    }
    let planner_words = words(planner);
    let shared = option_words
        .iter()
        .filter(|word| planner_words.contains(*word))
        .count();
    shared.saturating_mul(2) >= option_words.len()
}

fn words(text: &str) -> Vec<String> {
    text.split(|character: char| !character.is_alphanumeric() && character != '_')
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect()
}
