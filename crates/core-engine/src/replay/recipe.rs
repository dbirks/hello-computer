//! Coordinate-free actions saved from a passing run.

use std::{collections::BTreeMap, fs, path::Path};

use agent_types::{Action, NormPoint, TraceEvent};
use serde::{Deserialize, Serialize};

use crate::{direct, policy::Step};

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
}

impl RecipeStep {
    #[must_use]
    pub fn new(action: RecipeAction, target: impl Into<String>, risky: bool) -> Self {
        Self {
            action,
            target: target.into(),
            risky,
        }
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
        self.action
            .to_action(Some(NormPoint::new(0.5, 0.5)))
            .is_ok_and(|action| crate::safety::is_risky(&self.target, &action))
    }

    fn validate(&self) -> Result<(), String> {
        // A step without a target is fine: a key press or a scroll has no
        // target to find on the screen. The action itself is still checked.
        self.action.validate()
    }
}

impl Recipe {
    /// Builds a recipe only from a trace whose oracle result passed. Waits and
    /// actions with no measurable screen change are not useful replay steps.
    pub fn from_trace(path: impl AsRef<Path>) -> Result<Self, RecipeError> {
        let facts = TraceFacts::read(path.as_ref())?;
        if facts.passed != Some(true) {
            return Err(RecipeError::NotPassed);
        }
        facts.into_recipe()
    }

    /// Builds a recipe from a trace of a run that finished with status done,
    /// even when no oracle checked the result. Refuses a trace whose oracle
    /// result did not pass, and a run that ended in any other state than
    /// done (failed, cancelled, needs user, or no end recorded at all).
    pub fn from_finished_trace(path: impl AsRef<Path>) -> Result<Self, RecipeError> {
        let facts = TraceFacts::read(path.as_ref())?;
        // Steps the recipe ran have no planner answer in the trace, so a
        // recipe made from them would lose the "risky" marks.
        if facts.policy.as_deref() == Some("replay") {
            return Err(RecipeError::MadeWithRecipe);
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
        };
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
                TraceEvent::ActionExec {
                    tick,
                    action,
                    target,
                    ..
                } => facts.actions.push((tick, action, target)),
                TraceEvent::ScreenDiff { tick, changed } => {
                    facts.diffs.insert(tick, changed);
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
            ..
        } = self;
        let goal = goal.ok_or(RecipeError::MissingGoal)?;
        let steps = actions
            .into_iter()
            .filter_map(|(tick, action, target)| {
                if diffs.get(&tick).is_some_and(|changed| *changed < 0.001) {
                    return None;
                }
                let recipe_action = RecipeAction::from_action(&action)?;
                let risky = risky_for(&answers, &risky_by_tick, tick, &target, &recipe_action);
                Some(RecipeStep::new(recipe_action, target, risky))
            })
            .collect();
        let recipe = Recipe { goal, steps };
        recipe.validate().map_err(RecipeError::InvalidStep)?;
        Ok(recipe)
    }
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
