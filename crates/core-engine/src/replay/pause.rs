//! The pause: what the recipe remembers while the planner takes the
//! turn, and how the planner's step is read afterwards. An earlier
//! version tried to find its way back and lost its place, because it
//! jumped to later steps; this module keeps the rule strict: the recipe
//! only ever goes on at the paused step or the one right after it.

use agent_types::{Action, NormBox, NormPoint};

use crate::policy::LastAction;

use super::recipe::{RecipeAction, RecipeStep};

/// The recipe waits here while the planner takes the turns. `step` is the
/// index of the paused step; the recipe never goes past `step + 1`.
pub(crate) struct Pause {
    /// Index of the step the recipe paused on.
    pub step: usize,
    /// Why the recipe paused, without the `pause: ` prefix.
    pub reason: String,
    /// The box of the last located answer of the paused step, so the
    /// planner's own step can be matched against it.
    pub located: Option<NormBox>,
    /// Planner turns taken inside this pause, the pause turn itself first.
    pub planner_turns: u32,
    /// The planner's last step did not run or was refused: the recipe does
    /// not move on that report.
    pub planner_step_unrun: bool,
}

/// How far the box of the last located answer grows on each side when the
/// planner's step is matched against it.
const BOX_GROWTH: f64 = 0.02;

/// How many of the saved steps after the paused one count as "ahead": the
/// planner that does one of them went ahead, and the recipe must not
/// follow.
const AHEAD_WINDOW: usize = 3;

/// The share of all different words two target names must have in common
/// to be alike.
const ALIKE_SHARE: f64 = 0.4;

/// Words that carry no meaning of their own in a target name.
const STOP_WORDS: [&str; 12] = [
    "the", "a", "button", "link", "in", "of", "on", "field", "icon", "for", "to", "at",
];

/// Whether the planner's action is the same kind as the paused step. The
/// click variants the recipe saves all read as one kind, like the
/// planner's single click.
pub(crate) fn same_kind(action: &Action, step: &RecipeStep) -> bool {
    let kind = match action {
        Action::Click { .. } => "click",
        Action::Hover { .. } => "hover",
        // The planner's typing at the cursor is the recipe's own kind.
        Action::Type { .. } => "type_at_cursor",
        Action::Fill { .. } => "fill",
        Action::Press { .. } => "key",
        Action::Scroll { .. } => "scroll",
        Action::Wait { .. } => "wait",
    };
    let step_kind = step.action.kind.as_str();
    match kind {
        "click" => matches!(
            step_kind,
            "click" | "double_click" | "right_click" | "middle_click"
        ),
        "scroll" => step_kind.starts_with("scroll"),
        "key" => step_kind == "key" || step_kind == "press",
        other => other == step_kind,
    }
}

/// Whether the planner's step was the paused step: the same kind of action
/// and its point lies inside the box of the last located answer grown by
/// 0.02 on each side, or the target names are alike.
pub(crate) fn did_paused_step(
    last: &LastAction,
    step: &RecipeStep,
    located: Option<&NormBox>,
) -> bool {
    if did_without_a_place(&last.action, step) {
        return true;
    }
    if !same_kind(&last.action, step) || !texts_compatible(last, step) {
        return false;
    }
    if let Some(point) = crate::policy::action_point(&last.action)
        && let Some(box_) = located
        && inside_grown(box_, point, BOX_GROWTH)
    {
        return true;
    }
    alike(last, step)
}

/// Keys, scrolling and typing at the cursor often have no target name to
/// compare. What they do says enough: the same keys, the same direction,
/// the same text. The planner may type that text into a field it clicks
/// itself, which has the same effect.
fn did_without_a_place(action: &Action, step: &RecipeStep) -> bool {
    let Some(done) = RecipeAction::from_action(action) else {
        return false;
    };
    match step.action.kind.as_str() {
        "key" => done.kind == "key" && done.keys == step.action.keys,
        "scroll_down" | "scroll_up" => done.kind == step.action.kind,
        "type_at_cursor" => {
            matches!(done.kind.as_str(), "type_at_cursor" | "fill") && done.text == step.action.text
        }
        _ => false,
    }
}

/// Whether the planner's step is the same kind and alike to one of the
/// three saved steps after the paused one: it went ahead; stop the recipe.
pub(crate) fn went_ahead(steps: &[RecipeStep], paused: usize, last: &LastAction) -> bool {
    (1..=AHEAD_WINDOW).any(|offset| {
        steps
            .get(paused + offset)
            .is_some_and(|step| same_kind(&last.action, step) && alike(last, step))
    })
}

/// Whether the planner's step and a saved step are alike: the target names
/// share enough words, and when a fill is on either side the typed text is
/// equal too. A fill with another text is not the saved step.
pub(crate) fn alike(last: &LastAction, step: &RecipeStep) -> bool {
    texts_compatible(last, step) && names_alike(&last.target, &step.target)
}

/// The typed text of a fill must be equal for the steps to be alike. When
/// one side types and the other does not, they cannot be alike either.
fn texts_compatible(last: &LastAction, step: &RecipeStep) -> bool {
    let planner_text = match &last.action {
        Action::Fill { text, .. } | Action::Type { text } => Some(text.as_str()),
        _ => None,
    };
    let step_text = match step.action.kind.as_str() {
        "fill" | "type" | "type_at_cursor" => Some(step.action.text.as_str()),
        _ => None,
    };
    match (planner_text, step_text) {
        (Some(a), Some(b)) => a == b,
        (None, None) => true,
        _ => false,
    }
}

/// Whether two target names are alike: the lower-case words of letters and
/// digits, without the stop words, share at least 0.4 of all their
/// different words.
fn names_alike(a: &str, b: &str) -> bool {
    let left = words(a);
    let right = words(b);
    if left.is_empty() || right.is_empty() {
        return false;
    }
    let shared = left.iter().filter(|word| right.contains(word)).count();
    let mut all = left.clone();
    all.extend(right.iter().filter(|word| !left.contains(word)).cloned());
    shared as f64 / all.len() as f64 >= ALIKE_SHARE
}

/// The lower-case words of letters and digits of a text, without the stop
/// words and without duplicates.
fn words(text: &str) -> Vec<String> {
    let mut result: Vec<String> = text
        .to_lowercase()
        .split(|character: char| !character.is_alphanumeric())
        .filter(|word| !word.is_empty() && !STOP_WORDS.contains(word))
        .map(str::to_owned)
        .collect();
    result.sort();
    result.dedup();
    result
}

/// Whether the point lies inside the box grown by the growth on each side.
fn inside_grown(box_: &NormBox, point: NormPoint, growth: f64) -> bool {
    point.x >= box_.x1 - growth
        && point.x <= box_.x2 + growth
        && point.y >= box_.y1 - growth
        && point.y <= box_.y2 + growth
}

#[cfg(test)]
mod tests;
