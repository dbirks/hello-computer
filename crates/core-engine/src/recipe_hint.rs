//! A recorded recipe as a hint for the growing policy's planner.
//!
//! The `replay` policy runs recorded steps itself. Here the planner stays
//! in charge of every step: it only gets to read what worked in an earlier
//! run of the same or a similar task. The hint is one paragraph in the
//! first user message of the conversation, built from the [`Recipe`] the
//! host found; no later message repeats it, so the prompt prefix stays the
//! same from turn to turn and the model server can reuse it.
//!
//! The paragraph names the earlier goal, lists the steps one per line,
//! without coordinates, and tells the planner to trust the screenshot over
//! the recipe. The bench reads the escalation reason through
//! [`is_recipe_hint_reason`] to keep it out of the escalation score, the
//! same way as the aim records: the hint is not an escalation to the
//! planner, because the planner decides every step anyway.
//!
//! The tests live in `crates/core-engine/tests/recipe_hint.rs`.

use crate::replay::recipe::{Recipe, RecipeAction, RecipeStep};

/// The most step lines the hint paragraph carries. Steps beyond this are
/// cut, and a last line says that more steps followed.
const MAX_STEPS: usize = 25;
/// The most characters any single text in the paragraph keeps: the earlier
/// goal, a target, typed text, a key combination. Longer texts are cut;
/// line breaks become spaces first.
const MAX_TEXT: usize = 80;
/// Every reason the hint records starts with this prefix; the bench reads
/// it through [`is_recipe_hint_reason`] to keep it out of the escalation
/// score.
const REASON_PREFIX: &str = "recipe_hint";
/// The last line of a paragraph whose recipe held more steps than
/// [`MAX_STEPS`].
const MORE_LINE: &str = "(more steps followed)";

/// True for the reasons the recipe hint records. They say the first
/// message carried a recorded recipe; they are not an escalation to the
/// planner, so the bench keeps them out of the escalation score with this.
#[must_use]
pub fn is_recipe_hint_reason(reason: &str) -> bool {
    reason.starts_with(REASON_PREFIX)
}

/// The escalation reason of the hint on the first turn: `recipe_hint (N
/// steps)`, with the number of step lines the paragraph carries.
#[must_use]
pub fn escalation_reason(steps: usize) -> String {
    format!("{REASON_PREFIX} ({steps} steps)")
}

/// The hint of one recorded recipe: the paragraph for the first user
/// message and the step count the escalation reason names.
#[derive(Debug, Clone)]
pub struct RecipeHint {
    paragraph: String,
    steps: usize,
}

impl RecipeHint {
    /// Builds the hint from a recorded recipe. Waits, kinds the planner
    /// does not know, and steps without a target that are not key presses
    /// or scrolls are left out; at most [`MAX_STEPS`] steps are kept, with
    /// a last line when more were cut.
    #[must_use]
    pub fn new(recipe: &Recipe) -> Self {
        let (mut lines, more) = step_lines(recipe);
        let steps = lines.len();
        if more {
            lines.push(MORE_LINE.to_owned());
        }
        let mut paragraph = intro(&recipe.goal);
        for line in &lines {
            paragraph.push('\n');
            paragraph.push_str(line);
        }
        Self { paragraph, steps }
    }

    /// The paragraph for the first user message.
    #[must_use]
    pub fn paragraph(&self) -> &str {
        &self.paragraph
    }

    /// The number of step lines the paragraph carries.
    #[must_use]
    pub fn steps(&self) -> usize {
        self.steps
    }
}

/// The paragraph's first line, word for word, with the earlier goal cut
/// like every other text of the paragraph.
fn intro(goal: &str) -> String {
    format!(
        "An earlier run finished a similar task with these steps. Its goal \
         was: \"{}\". Names, texts and places may differ now. Use the steps \
         as a guide only, trust the screenshot, skip what does not fit, and \
         never copy an address, name or amount from it that the present \
         goal does not give.",
        clean(goal)
    )
}

/// The numbered step lines and whether more steps were cut. The lines are
/// numbered in the order they are pushed, so a step the formatter cannot
/// write never leaves a gap in the numbering.
fn step_lines(recipe: &Recipe) -> (Vec<String>, bool) {
    let kept: Vec<&RecipeStep> = recipe.steps.iter().filter(|step| usable(step)).collect();
    let more = kept.len() > MAX_STEPS;
    let mut lines = Vec::new();
    for step in kept.iter().take(MAX_STEPS) {
        if let Some(line) = step_line(step) {
            lines.push(format!("{}. {line}", lines.len() + 1));
        }
    }
    (lines, more)
}

/// Whether a recipe step belongs in the hint: a kind the planner knows —
/// which leaves out `wait` — a key press with a combination, and, unless
/// it is a key press or a scroll, a step with a target to name.
fn usable(step: &RecipeStep) -> bool {
    let action = &step.action;
    if !known_kind(&action.kind) {
        return false;
    }
    // A key press without a combination is not a step the planner can read.
    if matches!(action.kind.as_str(), "key" | "press") && action.keys.trim().is_empty() {
        return false;
    }
    if step.target.trim().is_empty() {
        return matches!(
            action.kind.as_str(),
            "key" | "press" | "scroll_down" | "scroll_up" | "scroll_left" | "scroll_right"
        );
    }
    true
}

/// Whether the planner knows the kind well enough to read it as a guide.
/// `wait` and anything else outside this list is not a step the hint can
/// show; the recipe files of the evals hold only these kinds.
fn known_kind(kind: &str) -> bool {
    matches!(
        kind,
        "click"
            | "double_click"
            | "right_click"
            | "middle_click"
            | "hover"
            | "type"
            | "fill"
            | "key"
            | "press"
            | "scroll_down"
            | "scroll_up"
            | "scroll_left"
            | "scroll_right"
    )
}

/// One step line without its number: the action, its target and its typed
/// text, every text cut at [`MAX_TEXT`]. `None` for a kind the planner
/// does not know, which `usable` should have kept out already.
fn step_line(step: &RecipeStep) -> Option<String> {
    let action = &step.action;
    let target = clean(&step.target);
    let line = match action.kind.as_str() {
        "click" => format!("click \"{target}\""),
        "double_click" => format!("double-click \"{target}\""),
        "right_click" => format!("right-click \"{target}\""),
        "middle_click" => format!("middle-click \"{target}\""),
        "hover" => format!("hover over \"{target}\""),
        "type" | "fill" => fill_line(action, &target),
        "key" | "press" => format!("press {}", clean(&action.keys)),
        "scroll_down" => "scroll down".to_owned(),
        "scroll_up" => "scroll up".to_owned(),
        "scroll_left" => "scroll left".to_owned(),
        "scroll_right" => "scroll right".to_owned(),
        _ => return None,
    };
    Some(line)
}

/// The line of a type or fill step: what goes into which field, plus the
/// submit suffix. A replace-fill clears the field first, and the line says
/// that instead of claiming a plain fill; a replace with no text is a
/// clear, which reads as `clear`.
fn fill_line(action: &RecipeAction, target: &str) -> String {
    let text = clean(&action.text);
    let mut line = if !action.replace {
        format!("type \"{text}\" in \"{target}\"")
    } else if text.is_empty() {
        format!("clear \"{target}\"")
    } else {
        format!("replace the text in \"{target}\" with \"{text}\"")
    };
    if action.submit {
        line.push_str(" and press Enter");
    }
    line
}

/// One text for the paragraph: line breaks become spaces, surrounding
/// whitespace is trimmed, and the result is cut at [`MAX_TEXT`]
/// characters. The cut counts characters, so multi-byte texts stay whole.
fn clean(text: &str) -> String {
    let flattened = text.replace(['\r', '\n'], " ");
    flattened.trim().chars().take(MAX_TEXT).collect()
}
