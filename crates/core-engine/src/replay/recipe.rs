//! Coordinate-free actions saved from a passing run.

use std::{collections::BTreeMap, fs, path::Path};

use agent_types::{NormPoint, TraceEvent};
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
        if self.target.trim().is_empty() {
            return Err("target cannot be empty".into());
        }
        self.action.validate()
    }
}

impl Recipe {
    /// Builds a recipe only from a trace whose oracle result passed. Waits and
    /// actions with no measurable screen change are not useful replay steps.
    pub fn from_trace(path: impl AsRef<Path>) -> Result<Self, RecipeError> {
        let path = path.as_ref();
        let text = fs::read_to_string(path).map_err(|source| RecipeError::Read {
            path: path.display().to_string(),
            source,
        })?;
        let mut goal = None;
        let mut passed = None;
        let mut answers = Vec::new();
        let mut risky_by_tick = BTreeMap::new();
        let mut actions = Vec::new();
        let mut diffs = BTreeMap::new();
        for (index, line) in text.lines().enumerate() {
            let event: TraceEvent =
                serde_json::from_str(line).map_err(|source| RecipeError::Parse {
                    line: index + 1,
                    source,
                })?;
            match event {
                TraceEvent::RunStarted { goal: value, .. } => goal = Some(value),
                TraceEvent::OracleResult { passed: value, .. } => passed = Some(value),
                TraceEvent::PlannerResponse { tick, text, .. } => {
                    if let Ok(value) = direct::response_json(&text) {
                        if let Some(risky) = value.get("risky").and_then(|value| value.as_bool()) {
                            risky_by_tick.insert(tick, risky);
                        }
                        collect_answers(tick, &value, &mut answers);
                    }
                }
                TraceEvent::ActionExec {
                    tick,
                    action,
                    target,
                    ..
                } => actions.push((tick, action, target)),
                TraceEvent::ScreenDiff { tick, changed } => {
                    diffs.insert(tick, changed);
                }
                _ => {}
            }
        }
        if passed != Some(true) {
            return Err(RecipeError::NotPassed);
        }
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
        let recipe = Self { goal, steps };
        recipe.validate().map_err(RecipeError::InvalidStep)?;
        Ok(recipe)
    }

    pub fn validate(&self) -> Result<(), String> {
        for step in &self.steps {
            step.validate()?;
        }
        Ok(())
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
                || (matches!(answer.kind.as_str(), "type" | "fill")
                    && matches!(action.kind.as_str(), "type" | "fill")))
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
