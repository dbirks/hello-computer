//! Flat, strict-mode-friendly planner schema and required-field checks.

use agent_types::ModelError;
use serde_json::{Map, Value, json};

pub(crate) fn planner_schema() -> Value {
    let waypoint = json!({
        "type": "object",
        "properties": {
            "intent": {"type": ["string", "null"]},
            "target_hint": {"type": ["string", "null"]},
            "expected_outcome": {"type": ["string", "null"]},
            "text": {"type": ["string", "null"]},
            "key": {"type": ["string", "null"]},
            "max_ticks": {"type": ["integer", "null"], "minimum": 1},
            "risky": {"type": ["boolean", "null"]}
        },
        "required": [
            "intent",
            "target_hint",
            "expected_outcome",
            "text",
            "key",
            "max_ticks",
            "risky"
        ],
        "additionalProperties": false
    });
    json!({
        "type": "object",
        "properties": {
            "kind": {
                "type": ["string", "null"],
                "enum": ["plan", "done", "ask_user", null]
            },
            "message": {"type": ["string", "null"]},
            "waypoints": {
                "type": ["array", "null"],
                "maxItems": 6,
                "items": waypoint
            }
        },
        "required": ["kind", "message", "waypoints"],
        "additionalProperties": false
    })
}

/// Strict servers need every key present, even when its value is null. Check
/// that shape here as well as validating the semantic values in `plan.rs`.
pub(crate) fn validate_shape(value: &Value) -> Result<(), ModelError> {
    let object = value
        .as_object()
        .ok_or_else(|| ModelError::BadResponse("planner response is not an object".into()))?;
    require_fields(object, &["kind", "message", "waypoints"])?;
    if let Some(waypoints) = object.get("waypoints").and_then(Value::as_array) {
        for waypoint in waypoints {
            let object = waypoint
                .as_object()
                .ok_or_else(|| ModelError::BadResponse("waypoint is not an object".into()))?;
            require_fields(
                object,
                &[
                    "intent",
                    "target_hint",
                    "expected_outcome",
                    "text",
                    "key",
                    "max_ticks",
                    "risky",
                ],
            )?;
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
