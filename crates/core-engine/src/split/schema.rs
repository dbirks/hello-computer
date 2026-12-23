//! The planner schema: the DirectPolicy schema plus the `then` list.

use agent_types::ModelError;
use serde_json::{Map, Value, json};

use crate::direct;

/// Every key a follow-up item must carry, even when its value is null.
const THEN_FIELDS: [&str; 6] = ["action", "target", "text", "amount", "expect", "risky"];

/// The DirectPolicy answer plus `then`. Strict servers need every key
/// present, so the follow-up fields are nullable rather than optional.
#[must_use]
pub(crate) fn planner_schema() -> Value {
    let mut schema = direct::next_action_schema();
    let Some(properties) = schema
        .as_object_mut()
        .and_then(|object| object.get_mut("properties"))
        .and_then(Value::as_object_mut)
    else {
        // next_action_schema always nests a properties object; keep the
        // schema unchanged rather than panicking if that stops being true.
        return schema;
    };
    properties.insert("then".into(), then_schema());
    let Some(required) = schema
        .as_object_mut()
        .and_then(|object| object.get_mut("required"))
        .and_then(Value::as_array_mut)
    else {
        return schema;
    };
    required.push(json!("then"));
    schema
}

fn then_schema() -> Value {
    json!({
        "type": ["array", "null"],
        "maxItems": 4,
        "items": {
            "type": "object",
            "properties": {
                "action": {
                    "type": "string",
                    "enum": [
                        "click",
                        "double_click",
                        "right_click",
                        "hover",
                        "type",
                        "key",
                        "scroll_down",
                        "scroll_up",
                        "wait"
                    ]
                },
                "target": { "type": "string" },
                "text": { "type": "string" },
                "amount": { "type": "integer" },
                "expect": { "type": "string" },
                "risky": { "type": "boolean" }
            },
            "required": ["action", "target", "text", "amount", "expect", "risky"],
            "additionalProperties": false
        }
    })
}

/// Check the shape strict mode promises: every top-level key and every
/// follow-up key present. Semantic values are validated in `plan.rs`.
pub(crate) fn validate_shape(value: &Value) -> Result<(), ModelError> {
    let object = value
        .as_object()
        .ok_or_else(|| ModelError::BadResponse("planner response is not an object".into()))?;
    require_fields(
        object,
        &[
            "seen", "progress", "action", "target", "x", "y", "text", "risky", "then",
        ],
    )?;
    if let Some(items) = object.get("then").and_then(Value::as_array) {
        for item in items {
            let object = item
                .as_object()
                .ok_or_else(|| ModelError::BadResponse("follow-up is not an object".into()))?;
            require_fields(object, &THEN_FIELDS)?;
        }
    }
    Ok(())
}

fn require_fields(object: &Map<String, Value>, fields: &[&str]) -> Result<(), ModelError> {
    for field in fields {
        if !object.contains_key(*field) {
            return Err(ModelError::BadResponse(format!(
                "planner response is missing field {field}"
            )));
        }
    }
    Ok(())
}
