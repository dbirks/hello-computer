//! The planner's compact, coordinate-free delegation contract.

use agent_types::{Action, ChatResponse, ModelError, NormPoint, Recorder, TraceEvent};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    direct,
    policy::{Step, action_label, action_point},
};

use super::{
    DelegateConfig,
    parse::{CompactAction, cut_words, parse_action_line},
};

/// The planner writes short strings instead of repeating action fields.
pub const SYSTEM_PROMPT: &str = r#"You plan a short delegation for a Linux desktop agent. Return JSON with a list called subgoals, 1 to 5 of them. Each one has the fields done_when (a string) and do (a list of strings). For the first contract, include only what can be foreseen from this screen; fewer subgoals are better than guessed ones. Each subgoal has one pointable done_when and 1 to 6 likely actions in order. done_when must be visible immediately after the last action of its subgoal; never open another page just to check it. Describe the kind of thing that will appear in done_when; never guess numbers or exact wording that is not on the screen yet. If the goal names a choice such as a colour, size, option or delivery, give each named choice its own click action before any action that depends on it, because another choice may be preselected. Targets should name the place when two things have the same name, such as "Search in the left sidebar". done_when and targets are at most 10 words. Write one string per action: verb and target. For fill, use " = " before the exact text, " >enter" to submit, and " >replace" to clear the field first. A leading ! marks a risky action. Verbs are click, double_click, right_click, hover, fill, key, scroll_down and scroll_up; for key, write the combination after the verb. Scroll options may be used up to three times in one subgoal. Never include coordinates. Text must be copied exactly from the goal or screen, including line breaks, > and !. The fast decision model cannot invent actions: it can only choose from this contract, close a popup, or report that none can be done now."#;

#[derive(Debug, Clone)]
pub(crate) struct Contract {
    pub subgoals: Vec<Subgoal>,
}

#[derive(Debug, Clone)]
pub(crate) struct Subgoal {
    pub done_when: String,
    pub actions: Vec<ContractAction>,
}

#[derive(Debug, Clone)]
pub(crate) struct ContractAction {
    pub action: Action,
    pub target: String,
    pub risky: bool,
    answer: Value,
}

impl ContractAction {
    /// Rebuilds the direct action at the point supplied by Valen. The
    /// contract itself never carries coordinates.
    pub(crate) fn step(&self, point: Option<NormPoint>) -> Result<Step, ModelError> {
        let mut answer = self.answer.clone();
        if action_point(&self.action).is_some() {
            let point = point.ok_or_else(|| {
                ModelError::BadResponse("delegated action needs a located point".into())
            })?;
            let object = answer.as_object_mut().ok_or_else(|| {
                ModelError::BadResponse("delegated action is not an object".into())
            })?;
            object.insert("x".into(), json!((point.x * 1000.0).round() as i64));
            object.insert("y".into(), json!((point.y * 1000.0).round() as i64));
        }
        let step = direct::parse_step_value(&answer)?;
        if !matches!(&step, Step::Act { .. }) {
            return Err(ModelError::BadResponse(
                "delegated action is not executable".into(),
            ));
        }
        Ok(step)
    }

    pub(crate) fn description(&self) -> String {
        let mut description = if self.target.trim().is_empty() {
            action_label(&self.action)
        } else {
            format!("{} \"{}\"", action_label(&self.action), self.target)
        };
        if let Some(text) = self
            .answer
            .get("text")
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
        {
            description.push_str(&format!(" text \"{text}\""));
        }
        description
    }

    pub(crate) fn text(&self) -> &str {
        self.answer
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or("")
    }

    pub(crate) fn is_scroll(&self) -> bool {
        matches!(self.action, Action::Scroll { .. })
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawContract {
    subgoals: Vec<RawSubgoal>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSubgoal {
    done_when: String,
    #[serde(rename = "do")]
    actions: Vec<Value>,
}

/// Parses a compact contract. Bad lines are skipped and recorded; a contract
/// with at least one readable action remains usable.
pub(crate) fn parse_response(
    response: &ChatResponse,
    config: &DelegateConfig,
    recorder: &dyn Recorder,
    tick: u32,
) -> Result<Contract, ModelError> {
    let value = response
        .json
        .clone()
        .or_else(|| direct::response_json(&response.text).ok())
        .ok_or_else(|| ModelError::BadResponse("contract response did not contain JSON".into()))?;
    let raw: RawContract = serde_json::from_value(value)
        .map_err(|error| ModelError::BadResponse(error.to_string()))?;
    if raw.subgoals.is_empty() {
        return Err(ModelError::BadResponse("contract has no subgoals".into()));
    }
    if raw.subgoals.len() > config.max_subgoals {
        escalation(recorder, tick, "contract_truncated");
    }
    let mut subgoals = Vec::new();
    for raw in raw.subgoals {
        let done_when = cut_words(&raw.done_when, config.max_words);
        if done_when.is_empty() {
            escalation(recorder, tick, "contract_subgoal_skipped");
            continue;
        }
        if raw.actions.len() > config.max_options {
            escalation(recorder, tick, "contract_truncated");
        }
        let mut actions = Vec::new();
        for value in raw.actions {
            let action = value.as_str().and_then(|line| {
                parse_action_line(line, config.max_words)
                    .and_then(|compact| action_from_compact(compact).ok())
            });
            if let Some(action) = action {
                actions.push(action);
            } else {
                escalation(recorder, tick, "contract_line_skipped");
            }
        }
        if actions.len() > config.max_options {
            actions.truncate(config.max_options);
        }
        if actions.is_empty() {
            escalation(recorder, tick, "contract_subgoal_skipped");
            continue;
        }
        subgoals.push(Subgoal { done_when, actions });
    }
    if subgoals.len() > config.max_subgoals {
        subgoals.truncate(config.max_subgoals);
    }
    let readable_lines = subgoals
        .iter()
        .map(|subgoal| subgoal.actions.len())
        .sum::<usize>();
    if readable_lines == 0 {
        return Err(ModelError::BadResponse(
            "contract has no readable action line".into(),
        ));
    }
    Ok(Contract { subgoals })
}

fn action_from_compact(compact: CompactAction) -> Result<ContractAction, ModelError> {
    let CompactAction {
        verb,
        target,
        text,
        replace,
        submit,
        risky,
    } = compact;
    let action = match verb.as_str() {
        "click" => "click",
        "double_click" => "double_click",
        "right_click" => "right_click",
        "hover" => "hover",
        "fill" => "type",
        "key" => "key",
        "scroll_down" => "scroll_down",
        "scroll_up" => "scroll_up",
        _ => return Err(ModelError::BadResponse("unknown compact verb".into())),
    };
    // DirectPolicy owns action semantics and validation. Placeholder
    // coordinates are replaced with Valen's location only when executed.
    let answer = json!({
        "seen": "",
        "progress": "",
        "action": action,
        "target": target,
        "x": 0,
        "y": 0,
        "text": text,
        "replace": replace,
        "submit": submit,
        "amount": null,
        "why_risky": "",
        "risky": risky
    });
    let step = direct::parse_step_value(&answer)?;
    let Step::Act {
        action,
        target,
        risk,
        ..
    } = step
    else {
        return Err(ModelError::BadResponse(
            "contract action is not executable".into(),
        ));
    };
    if action_point(&action).is_some() && target.trim().is_empty() {
        return Err(ModelError::BadResponse(
            "point action target cannot be empty".into(),
        ));
    }
    Ok(ContractAction {
        action,
        target,
        risky: risk,
        answer,
    })
}

fn escalation(recorder: &dyn Recorder, tick: u32, reason: &str) {
    recorder.record(&TraceEvent::Escalation {
        tick,
        reason: reason.into(),
    });
}
