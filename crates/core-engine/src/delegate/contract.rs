//! The planner's coordinate-free delegation contract.

use agent_types::{Action, ChatResponse, ModelError, NormPoint};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    direct,
    policy::{Step, action_label, action_point},
};

use super::DelegateConfig;

/// The planner sees the goal and one screenshot, then writes only likely
/// actions. Valen chooses among these actions; it never invents new ones.
pub const SYSTEM_PROMPT: &str = r#"You plan a short delegation for a Linux desktop agent. Return an ordered list of 1 to 5 subgoals. Each subgoal has an objective, one done_when that is a single thing visible on the screen, and 1 to 6 likely actions in order. Objective, done_when and target are at most 10 words. Actions use click, double_click, right_click, hover, type, key, scroll_down, scroll_up or wait, with target, exact text, replace, submit, amount and risky fields; never include coordinates. type fills a field, replace clears old text first, and submit presses Enter. List actions likely on screens that may appear, but never invent an action that is not supported by the goal or screen. Text must be copied exactly from the goal or screen. The fast decision model cannot invent actions: it can only choose from this contract, close a popup, or report that none can be done now. Mark actions that send, delete, pay for or submit something hard to undo as risky."#;

#[derive(Debug, Clone)]
pub(crate) struct Contract {
    pub subgoals: Vec<Subgoal>,
}

#[derive(Debug, Clone)]
pub(crate) struct Subgoal {
    pub objective: String,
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
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawContract {
    subgoals: Vec<RawSubgoal>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSubgoal {
    objective: String,
    done_when: String,
    actions: Vec<RawAction>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawAction {
    action: String,
    target: String,
    text: String,
    replace: bool,
    submit: bool,
    amount: Value,
    risky: bool,
}

/// Parses and validates one planner answer. Unknown fields, including
/// coordinates, are rejected rather than silently executed.
pub(crate) fn parse_response(
    response: &ChatResponse,
    config: &DelegateConfig,
) -> Result<Contract, ModelError> {
    let value = response
        .json
        .clone()
        .or_else(|| direct::response_json(&response.text).ok())
        .ok_or_else(|| ModelError::BadResponse("contract response did not contain JSON".into()))?;
    let raw: RawContract = serde_json::from_value(value)
        .map_err(|error| ModelError::BadResponse(error.to_string()))?;
    if raw.subgoals.is_empty() || raw.subgoals.len() > config.max_subgoals {
        return Err(ModelError::BadResponse(format!(
            "contract must contain 1 to {} subgoals",
            config.max_subgoals
        )));
    }
    let mut subgoals = Vec::with_capacity(raw.subgoals.len());
    for raw in raw.subgoals {
        check_words(&raw.objective, "objective", config.max_words)?;
        check_words(&raw.done_when, "done_when", config.max_words)?;
        if raw.objective.trim().is_empty() || raw.done_when.trim().is_empty() {
            return Err(ModelError::BadResponse(
                "objective and done_when cannot be empty".into(),
            ));
        }
        if raw.actions.is_empty() || raw.actions.len() > config.max_options {
            return Err(ModelError::BadResponse(format!(
                "each subgoal must contain 1 to {} actions",
                config.max_options
            )));
        }
        let actions = raw
            .actions
            .into_iter()
            .map(|action| parse_action(action, config.max_words))
            .collect::<Result<Vec<_>, _>>()?;
        subgoals.push(Subgoal {
            objective: raw.objective,
            done_when: raw.done_when,
            actions,
        });
    }
    Ok(Contract { subgoals })
}

fn check_words(text: &str, field: &str, maximum: usize) -> Result<(), ModelError> {
    if text.split_whitespace().count() > maximum {
        return Err(ModelError::BadResponse(format!(
            "{field} exceeds {maximum} words"
        )));
    }
    Ok(())
}

fn parse_action(raw: RawAction, max_words: usize) -> Result<ContractAction, ModelError> {
    check_words(&raw.target, "target", max_words)?;
    if matches!(raw.action.as_str(), "done" | "ask_user") {
        return Err(ModelError::BadResponse(
            "contract actions cannot finish or ask the user".into(),
        ));
    }
    let answer = json!({
        "seen": "",
        "progress": "",
        "action": raw.action,
        "target": raw.target,
        "x": 0,
        "y": 0,
        "text": raw.text,
        "replace": raw.replace,
        "submit": raw.submit,
        "amount": raw.amount,
        "why_risky": "",
        "risky": raw.risky
    });
    // DirectPolicy owns action semantics and validation. The placeholder
    // coordinates are replaced with Valen's location only when executed.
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

/// Builds the strict answer schema from DirectPolicy's action schema, then
/// removes planner-only fields and adds the subgoal envelope.
pub(crate) fn schema(config: &DelegateConfig) -> Value {
    let mut action = direct::next_action_schema();
    if let Some(object) = action.as_object_mut() {
        if let Some(properties) = object.get_mut("properties").and_then(Value::as_object_mut) {
            for field in ["seen", "progress", "x", "y", "why_risky"] {
                properties.shift_remove(field);
            }
            if let Some(target) = properties.get_mut("target") {
                target["description"] = json!(format!(
                    "Visible target, at most {} words; no coordinates.",
                    config.max_words
                ));
            }
            if let Some(actions) = properties
                .get_mut("action")
                .and_then(|action| action.get_mut("enum"))
                .and_then(Value::as_array_mut)
            {
                actions.retain(|name| {
                    !name
                        .as_str()
                        .is_some_and(|name| matches!(name, "done" | "ask_user"))
                });
            }
        }
        if let Some(required) = object.get_mut("required").and_then(Value::as_array_mut) {
            required.retain(|name| {
                !name.as_str().is_some_and(|name| {
                    matches!(name, "seen" | "progress" | "x" | "y" | "why_risky")
                })
            });
        }
    }
    json!({
        "type": "object",
        "properties": {
            "subgoals": {
                "type": "array",
                "minItems": 1,
                "maxItems": config.max_subgoals,
                "items": {
                    "type": "object",
                    "properties": {
                        "objective": {"type": "string", "description": format!("At most {} words.", config.max_words)},
                        "done_when": {"type": "string", "description": format!("One pointable visible condition, at most {} words.", config.max_words)},
                        "actions": {
                            "type": "array",
                            "minItems": 1,
                            "maxItems": config.max_options,
                            "items": action
                        }
                    },
                    "required": ["objective", "done_when", "actions"],
                    "additionalProperties": false
                }
            }
        },
        "required": ["subgoals"],
        "additionalProperties": false
    })
}
