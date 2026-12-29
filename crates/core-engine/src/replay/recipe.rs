//! Coordinate-free actions saved from a passing run.

#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;
use std::{collections::BTreeMap, collections::BTreeSet, fs, io::Write, path::Path, path::PathBuf};

use agent_types::{Action, Key, Modifier, MouseButton, NormPoint, TraceEvent};
use serde::{Deserialize, Serialize};

use super::picture::{self, StepPicture};
use crate::{direct, policy::LAST_ACTION_CHANGED_FRACTION, policy::Step};

mod action;
pub use action::RecipeAction;

#[derive(Debug, thiserror::Error)]
pub enum RecipeError {
    #[error("could not read {path}: {source}")]
    Read {
        path: String,
        source: std::io::Error,
    },
    #[error("could not parse trace line {line}: {source}")]
    Parse {
        line: usize,
        source: serde_json::Error,
    },
    #[error("the run did not pass")]
    NotPassed,
    #[error("the run did not end with status done, so there is nothing to replay")]
    RunNotFinished,
    #[error(
        "the run itself used a recipe, so its steps do not say which ones the big model called risky; keep using that recipe"
    )]
    MadeWithRecipe,
    #[error("the trace has no run goal")]
    MissingGoal,
    #[error("the run left no steps worth saving, so there is nothing to replay")]
    NoUsableSteps,
    #[error("invalid recipe step: {0}")]
    InvalidStep(String),
}

/// A saved sequence. Coordinates are deliberately absent: the decider finds
/// every target on the live screen before an action is allowed to run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Recipe {
    pub goal: String,
    pub steps: Vec<RecipeStep>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecipeStep {
    pub action: RecipeAction,
    pub target: String,
    pub risky: bool,
    /// The step changed nothing in the saved run, by the engine's own
    /// threshold, and the engine did not call it a small change. When such
    /// a step changes nothing again in the replay, that is expected: the
    /// recipe goes on with the next step. A step without the mark that
    /// changes nothing ends the recipe. Not written when false, so a
    /// recipe file saved before the mark existed still loads.
    #[serde(default, skip_serializing_if = "is_false")]
    pub quiet: bool,
    /// The patch of the screen around the action's point, cut from the raw
    /// frame of the tick the action ran on. The replay looks for it on the
    /// live screen before it asks the small model. Not written when
    /// absent, so a recipe file saved before pictures existed still loads.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picture: Option<StepPicture>,
}

/// The serde helper that keeps `quiet` out of the file while it is false.
fn is_false(value: &bool) -> bool {
    !*value
}

impl RecipeStep {
    #[must_use]
    pub fn new(action: RecipeAction, target: impl Into<String>, risky: bool) -> Self {
        Self {
            action,
            target: target.into(),
            risky,
            quiet: false,
            picture: None,
        }
    }

    /// Marks a step that changed nothing in the saved run, so the replay
    /// treats the step changing nothing again as expected.
    #[must_use]
    pub fn with_quiet(mut self, quiet: bool) -> Self {
        self.quiet = quiet;
        self
    }

    /// Attaches the saved picture of the screen around the action's point.
    #[must_use]
    pub fn with_picture(mut self, picture: Option<StepPicture>) -> Self {
        self.picture = picture;
        self
    }

    pub(crate) fn step(&self, point: Option<NormPoint>) -> Result<Step, String> {
        Ok(Step::Act {
            action: self.action.to_action(point)?,
            target: self.target.clone(),
            note: None,
            risk: self.risky,
            why_risky: String::new(),
        })
    }

    pub(crate) fn deterministic_risky(&self) -> bool {
        let Ok(action) = self.action.to_action(Some(NormPoint::new(0.5, 0.5))) else {
            return false;
        };
        // The planner's own gate still applies: a click, an Enter press or
        // a submitting fill on a risky target.
        if crate::safety::is_risky(&self.target, &action) {
            return true;
        }
        match &action {
            // A recipe step is stricter than a planner step: a fill whose
            // target would be risky as a click cannot run, even without a
            // submit; a submit outside a search field can send or buy;
            // and a line break in the text lands in the wrong place
            // unless the target is a text area.
            Action::Fill { text, submit, .. } => {
                if crate::safety::is_risky(
                    &self.target,
                    &Action::Click {
                        at: NormPoint::new(0.5, 0.5),
                        button: MouseButton::Left,
                        count: 1,
                    },
                ) || (*submit && !holds_word(&self.target, "search"))
                {
                    return true;
                }
                holds_break(text) && !holds_safe_word(&self.target)
            }
            Action::Press { combo } if combo.key == Key::Enter => {
                // Enter with a modifier always goes to the planner; a
                // plain Enter only when the target is not a search field.
                !combo.modifiers.is_empty() || !holds_word(&self.target, "search")
            }
            Action::Type { text } => holds_break(text) && !holds_safe_word(&self.target),
            _ => false,
        }
    }

    fn validate(&self) -> Result<(), String> {
        // A step without a target is fine: a key press or a scroll has no
        // target to find on the screen. The action itself is still checked.
        self.action.validate()
    }
}

/// Targets a line break may go into: whole words, any case.
const MULTI_LINE_SAFE_WORDS: &[&str] = &[
    "body", "message", "note", "notes", "comment", "document", "editor",
];

fn holds_word(target: &str, word: &str) -> bool {
    target_words(target).iter().any(|held| held == word)
}

fn holds_safe_word(target: &str) -> bool {
    MULTI_LINE_SAFE_WORDS
        .iter()
        .any(|word| holds_word(target, word))
}

fn holds_break(text: &str) -> bool {
    text.contains('\n') || text.contains('\r')
}

/// Lower-case whole words of the target, split the same way as
/// `safety.rs` splits them.
fn target_words(target: &str) -> Vec<String> {
    target
        .to_lowercase()
        .split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .filter(|word| !word.is_empty())
        .map(str::to_owned)
        .collect()
}

impl Recipe {
    /// Builds a recipe only from a trace whose oracle result passed and
    /// whose run ended with status done. A trace without a `run_finished`
    /// event keeps the old rule: the oracle result decides. Waits and
    /// actions with no measurable screen change are not useful replay
    /// steps, except clicks: a click is saved even when it changed
    /// nothing, with the quiet mark.
    pub fn from_trace(path: impl AsRef<Path>) -> Result<Self, RecipeError> {
        let facts = TraceFacts::read(path.as_ref())?;
        // A run that ended in any other state than done left a recipe that
        // repeats the attempt that led to the end state, so it is refused
        // even when the oracle says passed.
        if facts
            .finished
            .as_deref()
            .is_some_and(|outcome| outcome != "done")
        {
            return Err(RecipeError::RunNotFinished);
        }
        if facts.passed != Some(true) {
            return Err(RecipeError::NotPassed);
        }
        facts.into_recipe()
    }

    /// Builds a recipe from a trace of a run that finished with status done,
    /// even when no oracle checked the result. Refuses a trace whose oracle
    /// result did not pass, and a run that ended in any other state than
    /// done (failed, cancelled, needs user, or no end recorded at all),
    /// even when the oracle says passed.
    pub fn from_finished_trace(path: impl AsRef<Path>) -> Result<Self, RecipeError> {
        let facts = TraceFacts::read(path.as_ref())?;
        // Steps the recipe ran have no planner answer in the trace, so a
        // recipe made from them would lose the "risky" marks.
        if facts.policy.as_deref() == Some("replay") {
            return Err(RecipeError::MadeWithRecipe);
        }
        // Checked before the oracle: a recipe from a run that did not end
        // with done repeats the attempt that led to the end state, whatever
        // the oracle says about the result.
        if facts
            .finished
            .as_deref()
            .is_some_and(|outcome| outcome != "done")
        {
            return Err(RecipeError::RunNotFinished);
        }
        match facts.passed {
            Some(true) => {}
            Some(false) => return Err(RecipeError::NotPassed),
            None if facts.finished.as_deref() == Some("done") => {}
            None => return Err(RecipeError::RunNotFinished),
        }
        facts.into_recipe()
    }

    pub fn validate(&self) -> Result<(), String> {
        for step in &self.steps {
            step.validate()?;
        }
        Ok(())
    }

    /// Whether this recipe is for `goal`. Goals count as the same after
    /// trimming and collapsing white space. A recipe for another goal is
    /// never used: the planner does every step.
    #[must_use]
    pub fn is_for(&self, goal: &str) -> bool {
        let collapse = |goal: &str| goal.split_whitespace().collect::<Vec<_>>().join(" ");
        collapse(&self.goal) == collapse(goal)
    }
}

/// Writes `bytes` to `path`, refusing a file that already exists and, on
/// Unix, keeping the new file readable only by its owner. A recipe keeps
/// every typed text of a run, so every writer of a recipe uses this one
/// helper; a caller that may overwrite removes the old file first.
pub fn write_new(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    // A recipe keeps every typed text; only the owner may read it.
    #[cfg(unix)]
    options.mode(0o600);
    let mut file = options.open(path)?;
    file.write_all(bytes)?;
    Ok(())
}

/// What one pass over a trace collects. [`Recipe::from_trace`] and
/// [`Recipe::from_finished_trace`] read the same lines and differ only in
/// which end of the run they accept.
struct TraceFacts {
    goal: Option<String>,
    policy: Option<String>,
    passed: Option<bool>,
    /// The `outcome` of the `run_finished` event, when the trace has one.
    finished: Option<String>,
    answers: Vec<PlannerAnswer>,
    risky_by_tick: BTreeMap<u32, bool>,
    actions: Vec<(u32, Action, String)>,
    diffs: BTreeMap<u32, f64>,
    /// The ticks whose ledger line says a fill or typing stopped part way.
    /// Those actions did not finish and are not saved.
    interrupted_ticks: BTreeSet<u32>,
    /// The ticks whose ledger line says "Small change.": too little to count
    /// as progress, but a like heart or a checkbox changes no more than that.
    small_change_ticks: BTreeSet<u32>,
    /// The trace file the facts were read from: the raw frames of the run
    /// sit next to it, in `frames/`.
    source: PathBuf,
}

impl TraceFacts {
    fn read(path: &Path) -> Result<Self, RecipeError> {
        let text = fs::read_to_string(path).map_err(|source| RecipeError::Read {
            path: path.display().to_string(),
            source,
        })?;
        let mut facts = Self {
            goal: None,
            policy: None,
            passed: None,
            finished: None,
            answers: Vec::new(),
            risky_by_tick: BTreeMap::new(),
            actions: Vec::new(),
            diffs: BTreeMap::new(),
            interrupted_ticks: BTreeSet::new(),
            small_change_ticks: BTreeSet::new(),
            source: path.to_path_buf(),
        };
        // Steps after the first user correction served the corrected goal,
        // not the one the recipe is saved under, so they are not collected.
        let mut saw_user_update = false;
        for (index, line) in text.lines().enumerate() {
            let event: TraceEvent =
                serde_json::from_str(line).map_err(|source| RecipeError::Parse {
                    line: index + 1,
                    source,
                })?;
            match event {
                TraceEvent::RunStarted {
                    goal: value,
                    policy,
                } => {
                    facts.goal = Some(value);
                    facts.policy = Some(policy);
                }
                TraceEvent::OracleResult { passed: value, .. } => facts.passed = Some(value),
                TraceEvent::RunFinished { outcome, .. } => facts.finished = Some(outcome),
                TraceEvent::PlannerResponse { tick, text, .. } => {
                    if let Ok(value) = direct::response_json(&text) {
                        if let Some(risky) = value.get("risky").and_then(|value| value.as_bool()) {
                            facts.risky_by_tick.insert(tick, risky);
                        }
                        collect_answers(tick, &value, &mut facts.answers);
                    }
                }
                TraceEvent::UserUpdate { .. } => saw_user_update = true,
                TraceEvent::ActionExec {
                    tick,
                    action,
                    target,
                    ..
                } => {
                    if !saw_user_update {
                        facts.actions.push((tick, action, target));
                    }
                }
                TraceEvent::ScreenDiff { tick, changed } => {
                    facts.diffs.insert(tick, changed);
                }
                TraceEvent::Ledger { tick, line } => {
                    if line.starts_with("Fill interrupted")
                        || line.starts_with("Typing interrupted")
                    {
                        facts.interrupted_ticks.insert(tick);
                    }
                    if line.starts_with("Did: ") && line.contains("\". Small change.") {
                        facts.small_change_ticks.insert(tick);
                    }
                }
                _ => {}
            }
        }
        Ok(facts)
    }

    fn into_recipe(self) -> Result<Recipe, RecipeError> {
        let TraceFacts {
            goal,
            answers,
            risky_by_tick,
            actions,
            diffs,
            interrupted_ticks,
            small_change_ticks,
            source,
            ..
        } = self;
        let goal = goal.ok_or(RecipeError::MissingGoal)?;
        let mut steps: Vec<RecipeStep> = Vec::new();
        // Whether each saved step is a plain Home or End press the screen
        // did not change. The second pass below decides whether it stays.
        let mut bare_navigation: Vec<bool> = Vec::new();
        for (tick, action, target) in actions {
            // An interrupted fill or typing stopped part way and never
            // finished, so it is not a usable step.
            if interrupted_ticks.contains(&tick) {
                continue;
            }
            // A key combination with ctrl, shift or alt shows nothing on
            // screen (copying, selecting) but is still a useful step. A
            // plain Home or End press is kept for the second pass below:
            // it is useful only when text is typed or another key is
            // pressed right after it, which the collected steps cannot say
            // yet. Every other action that changed nothing is dropped.
            // The threshold is the engine's own, so saving a run cannot
            // disagree with the engine about whether it changed anything.
            let changed_nothing = diffs
                .get(&tick)
                .is_some_and(|changed| *changed < LAST_ACTION_CHANGED_FRACTION);
            // A click is saved even when it changed nothing: the replay
            // needs every click, and the quiet mark below tells it that
            // changing nothing again is expected. A click the engine
            // called a small change did something small and keeps no mark.
            let small_change = small_change_ticks.contains(&tick);
            let is_click = matches!(action, Action::Click { .. });
            let navigation = changed_nothing && is_bare_home_or_end(&action);
            if changed_nothing && !is_click && !keeps_without_change(&action) && !navigation {
                continue;
            }
            let Some(recipe_action) = RecipeAction::from_action(&action) else {
                continue;
            };
            let risky = risky_for(&answers, &risky_by_tick, tick, &target, &recipe_action);
            let quiet = changed_nothing && !small_change;
            let picture = picture_for(&source, tick, &action);
            steps.push(
                RecipeStep::new(recipe_action, target, risky)
                    .with_quiet(quiet)
                    .with_picture(picture),
            );
            bare_navigation.push(navigation);
        }
        // Second pass over the collected steps, from the end: a plain Home
        // or End press is kept only when the next step that is really saved
        // types at the cursor or presses a key. Walking from the end, the kept steps
        // are exactly the ones after the current one, so a step dropped
        // here never counts as the next one.
        let mut kept: Vec<RecipeStep> = Vec::new();
        for (index, step) in steps.into_iter().enumerate().rev() {
            if bare_navigation[index] {
                // `kept` runs backwards here, so its last entry is the step
                // right after this one. A fill clicks into its own field,
                // so the place of the cursor before it does not matter.
                let cursor_matters = kept.last().is_some_and(|next| {
                    matches!(next.action.kind.as_str(), "type_at_cursor" | "key")
                });
                if !cursor_matters {
                    continue;
                }
            }
            kept.push(step);
        }
        kept.reverse();
        if kept.is_empty() {
            return Err(RecipeError::NoUsableSteps);
        }
        let recipe = Recipe { goal, steps: kept };
        recipe.validate().map_err(RecipeError::InvalidStep)?;
        Ok(recipe)
    }
}

/// The picture saved for one action, or None: an action without a point,
/// no frame on disk, a frame too small for the patch, or a nearly blank
/// patch. Saving a picture must never refuse a recipe.
fn picture_for(trace: &Path, tick: u32, action: &Action) -> Option<StepPicture> {
    let click = match action {
        Action::Click { at, .. } | Action::Hover { at } | Action::Fill { at, .. } => *at,
        _ => return None,
    };
    // The raw frame of the tick is the screen the action was decided on,
    // next to the trace: <run dir>/frames/tick_NNN_raw.png.
    let frame = trace
        .parent()?
        .join("frames")
        .join(format!("tick_{tick:03}_raw.png"));
    let image = image::open(&frame).ok()?.to_rgb8();
    picture::cut(&image, click)
}

/// Whether a key press is worth saving even when the screen did not change:
/// a combination with ctrl, shift or alt. Copying and selecting show nothing
/// on screen. Plain Home and End are not kept here; the second pass in
/// [`TraceFacts::into_recipe`] keeps them only when text is typed or another
/// key is pressed right after them.
fn keeps_without_change(action: &Action) -> bool {
    let Action::Press { combo } = action else {
        return false;
    };
    combo
        .modifiers
        .iter()
        .any(|modifier| matches!(modifier, Modifier::Ctrl | Modifier::Shift | Modifier::Alt))
}

/// Whether the action is a press of Home or End without ctrl, shift or alt.
/// Such a press shows nothing on screen and matters only when text is typed
/// or another key is pressed right after it.
fn is_bare_home_or_end(action: &Action) -> bool {
    let Action::Press { combo } = action else {
        return false;
    };
    let plain = !combo
        .modifiers
        .iter()
        .any(|modifier| matches!(modifier, Modifier::Ctrl | Modifier::Shift | Modifier::Alt));
    plain && matches!(combo.key, Key::Home | Key::End)
}

#[derive(Debug)]
struct PlannerAnswer {
    tick: u32,
    kind: String,
    target: String,
    risky: bool,
}

fn collect_answers(tick: u32, value: &serde_json::Value, answers: &mut Vec<PlannerAnswer>) {
    if let Some(answer) = planner_answer(tick, value) {
        answers.push(answer);
    }
    if let Some(follow_ups) = value.get("then").and_then(|value| value.as_array()) {
        for follow_up in follow_ups {
            if let Some(answer) = planner_answer(tick, follow_up) {
                answers.push(answer);
            }
        }
    }
}

fn planner_answer(tick: u32, value: &serde_json::Value) -> Option<PlannerAnswer> {
    Some(PlannerAnswer {
        tick,
        kind: value.get("action")?.as_str()?.to_owned(),
        target: value.get("target")?.as_str()?.to_owned(),
        risky: value
            .get("risky")
            .and_then(|value| value.as_bool())
            .unwrap_or(false),
    })
}

fn risky_for(
    answers: &[PlannerAnswer],
    risky_by_tick: &BTreeMap<u32, bool>,
    tick: u32,
    target: &str,
    action: &RecipeAction,
) -> bool {
    let matches = |answer: &&PlannerAnswer| {
        answer.target == target
            && answer.tick <= tick
            && (answer.kind == action.kind
                || (matches!(answer.kind.as_str(), "type" | "fill" | "type_at_cursor")
                    && matches!(action.kind.as_str(), "type" | "fill" | "type_at_cursor")))
    };
    if let Some(answer) = answers
        .iter()
        .filter(matches)
        .max_by_key(|answer| answer.tick)
    {
        return answer.risky;
    }
    risky_by_tick.get(&tick).copied().unwrap_or(false)
}

#[cfg(test)]
mod tests {
    // Test fixtures use unwrap to keep validation assertions readable.
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn step(action: RecipeAction, target: &str) -> RecipeStep {
        RecipeStep::new(action, target, false)
    }

    #[test]
    fn a_fill_on_a_risky_target_goes_to_the_planner_even_without_submit() {
        // The old rule only asked is_risky, which lets a fill without
        // submit through. A fill on a target that would be risky as a
        // click must go to the planner.
        let filled = step(
            RecipeAction {
                text: "buy".into(),
                ..RecipeAction::new("fill")
            },
            "Place order button",
        );
        assert!(filled.deterministic_risky());
    }

    #[test]
    fn text_with_a_line_break_goes_to_the_planner_outside_a_safe_target() {
        let typed = step(
            RecipeAction {
                text: "ls -la\n".into(),
                ..RecipeAction::new("fill")
            },
            "Terminal window",
        );
        assert!(typed.deterministic_risky());
    }

    #[test]
    fn enter_with_a_modifier_always_goes_to_the_planner() {
        let combo = step(
            RecipeAction {
                keys: "ctrl+enter".into(),
                ..RecipeAction::new("key")
            },
            "message body",
        );
        assert!(combo.deterministic_risky());
    }

    #[test]
    fn plain_enter_and_submit_go_to_the_planner_unless_the_target_is_a_search() {
        // A search field keeps running from the recipe.
        let search = step(
            RecipeAction {
                keys: "enter".into(),
                ..RecipeAction::new("key")
            },
            "Search songs field",
        );
        assert!(!search.deterministic_risky());
        // A plain Enter anywhere else does not.
        let enter = step(
            RecipeAction {
                keys: "enter".into(),
                ..RecipeAction::new("key")
            },
            "Reply body",
        );
        assert!(enter.deterministic_risky());
        // A submit fill outside a search field does not.
        let submit = step(
            RecipeAction {
                text: "SAVE20".into(),
                submit: true,
                ..RecipeAction::new("fill")
            },
            "Promo code field",
        );
        assert!(submit.deterministic_risky());
    }

    #[test]
    fn a_two_line_text_still_runs_into_a_body_target() {
        let typed = step(
            RecipeAction {
                text: "hello\nworld".into(),
                ..RecipeAction::new("fill")
            },
            "Reply body",
        );
        assert!(!typed.deterministic_risky());
    }

    #[test]
    fn goals_match_when_only_white_space_differs() {
        let recipe = Recipe {
            goal: " send  the\treport ".into(),
            steps: vec![],
        };
        assert!(recipe.is_for("send the report"));
        assert!(recipe.is_for(" send the report "));
        assert!(!recipe.is_for("send the reports"));
    }

    #[test]
    fn a_step_without_a_target_is_valid_when_its_action_is() {
        // A key press and a scroll can be saved without a target; the old
        // "target cannot be empty" refusal is gone.
        let key = RecipeStep::new(
            RecipeAction {
                keys: "ctrl+s".into(),
                ..RecipeAction::new("key")
            },
            "",
            false,
        );
        assert!(key.validate().is_ok());
        let scroll = RecipeStep::new(RecipeAction::new("scroll_down"), "  ", false);
        assert!(scroll.validate().is_ok());
        // Everything else stays refused: a click without its keys is still
        // an invalid action.
        let broken = RecipeStep::new(RecipeAction::new("key"), "Some field", false);
        assert!(broken.validate().is_err());
        let unknown = RecipeStep::new(RecipeAction::new("fly"), "x", false);
        assert!(unknown.validate().is_err());
    }
}
