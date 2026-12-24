//! The DirectPolicy answer schema with the two loop actions added.

use agent_types::ModelError;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::direct;

use super::{
    LoopsConfig,
    state::{Direction, Field, LoopState},
};

#[derive(Debug, Deserialize)]
struct LoopAnswer {
    action: String,
    #[serde(default)]
    target: String,
    #[serde(default)]
    risky: bool,
    #[serde(default)]
    fields: Vec<Field>,
    #[serde(default)]
    direction: Option<Direction>,
    #[serde(default)]
    then_click: bool,
}

pub(crate) fn is_loop(value: &Value) -> bool {
    matches!(
        value.get("action").and_then(Value::as_str),
        Some("fill_form" | "scroll_to")
    )
}

#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct LoopOffer {
    pub fill_form: bool,
    pub scroll_to: bool,
}

pub(crate) fn planner_schema(config: &LoopsConfig, offer: LoopOffer) -> Value {
    let mut schema = direct::next_action_schema();
    let Some(properties) = schema
        .as_object_mut()
        .and_then(|object| object.get_mut("properties"))
        .and_then(Value::as_object_mut)
    else {
        return schema;
    };
    if let Some(actions) = properties
        .get_mut("action")
        .and_then(|action| action.get_mut("enum"))
        .and_then(Value::as_array_mut)
    {
        if offer.fill_form {
            actions.push(json!("fill_form"));
        }
        if offer.scroll_to {
            actions.push(json!("scroll_to"));
        }
    }
    if offer.fill_form {
        properties.insert(
            "fields".into(),
            json!({
                "type": "array",
                "minItems": config.min_fields,
                "maxItems": config.max_fields,
                "items": {
                    "type": "object",
                    "properties": {
                        "field": { "type": "string" },
                        "text": { "type": "string" }
                    },
                    "required": ["field", "text"],
                    "additionalProperties": false
                },
                "description": "For fill_form: two to eight text fields and their known text."
            }),
        );
    }
    if offer.scroll_to {
        properties.insert(
            "direction".into(),
            json!({
                "type": "string",
                "enum": ["down", "up"],
                "description": "For scroll_to: the direction to scroll while looking for target."
            }),
        );
        properties.insert(
            "then_click".into(),
            json!({
                "type": "boolean",
                "description": "For scroll_to: click the target when it becomes visible."
            }),
        );
    }
    schema
}

pub(crate) fn parse_loop(value: &Value, config: &LoopsConfig) -> Result<LoopState, ModelError> {
    let answer: LoopAnswer = serde_json::from_value(value.clone())
        .map_err(|error| ModelError::BadResponse(error.to_string()))?;
    match answer.action.as_str() {
        "fill_form" => {
            if !(config.min_fields..=config.max_fields).contains(&answer.fields.len()) {
                return Err(ModelError::BadResponse(format!(
                    "fill_form needs {} to {} fields",
                    config.min_fields, config.max_fields
                )));
            }
            if answer
                .fields
                .iter()
                .any(|field| field.field.trim().is_empty())
            {
                return Err(ModelError::BadResponse(
                    "fill_form field names cannot be empty".into(),
                ));
            }
            Ok(LoopState::fill(answer.fields, answer.risky))
        }
        "scroll_to" => {
            if answer.target.trim().is_empty() {
                return Err(ModelError::BadResponse("scroll_to needs a target".into()));
            }
            let direction = answer
                .direction
                .ok_or_else(|| ModelError::BadResponse("scroll_to needs a direction".into()))?;
            Ok(LoopState::scroll(
                answer.target,
                direction,
                answer.then_click,
                answer.risky,
            ))
        }
        _ => Err(ModelError::BadResponse("unknown loop action".into())),
    }
}

/// DirectPolicy's parser rejects unknown keys. Loop-only keys are irrelevant
/// to an ordinary action, so remove them before calling that parser.
pub(crate) fn without_loop_fields(value: &Value) -> Value {
    let mut value = value.clone();
    if let Some(object) = value.as_object_mut() {
        object.shift_remove("fields");
        object.shift_remove("direction");
        object.shift_remove("then_click");
    }
    value
}
