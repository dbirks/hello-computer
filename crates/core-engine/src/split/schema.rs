//! The planner schema: the DirectPolicy schema plus the `then` list.

use agent_types::ModelError;
use serde_json::{Map, Value, json};

use super::plan::MAX_FOLLOW_UPS;
use crate::direct;

/// Fields the direct answer carries that a follow-up does not: the
/// coordinates and the progress note belong to the planner's own action,
/// and so does the risk sentence, because a risky follow-up is dropped
/// before it ever runs and never reaches a confirmation. The left list is
/// the planner's answer about the whole goal, never a follow-up's.
const FOLLOW_UP_EXCLUDED: [&str; 6] = ["seen", "progress", "x", "y", "why_risky", "left"];

/// The action kinds that end the run. Only a planner call that saw the
/// current screen may end the run, so a follow-up never carries them.
const PLANNER_ONLY_ACTIONS: [&str; 2] = ["done", "ask_user"];

/// Every key a top-level answer must carry. `left`, `amount`, `replace`,
/// `submit` and `why_risky` stay out on purpose: the parser fills a default
/// in when they are missing, so prose answers and older servers may omit
/// them.
const TOP_LEVEL_FIELDS: [&str; 9] = [
    "seen", "progress", "action", "target", "x", "y", "text", "risky", "then",
];

/// The DirectPolicy answer plus `then`. Strict servers need every key
/// present, so the follow-up fields are required rather than optional.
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
    // `then` is written last, after every other field, so the top-level
    // answer keeps its order — `seen` first, `progress` last — and `then`
    // only extends it.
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
        "maxItems": MAX_FOLLOW_UPS,
        "items": then_item_schema(),
    })
}

/// The follow-up item schema: the direct answer's action fields, minus the
/// planner's own coordinates and progress note, plus `expect`. `expect`
/// leads the item, before the action it gates: what must be visible is
/// written before what to do about it. Built from the direct schema, so a
/// new action kind or field needs one change there, not two.
fn then_item_schema() -> Value {
    let mut item = direct::next_action_schema();
    let Some(object) = item.as_object_mut() else {
        // next_action_schema always returns an object; keep it unchanged
        // rather than panicking if that stops being true.
        return item;
    };
    for field in FOLLOW_UP_EXCLUDED {
        if let Some(properties) = object.get_mut("properties").and_then(Value::as_object_mut) {
            // shift_remove, not remove: with preserve_order a plain remove
            // swaps the last entry into the freed spot and scrambles the
            // written order, which is exactly what this schema must keep.
            properties.shift_remove(field);
        }
        if let Some(required) = object.get_mut("required").and_then(Value::as_array_mut) {
            required.retain(|name| name.as_str() != Some(field));
        }
    }
    if let Some(actions) = object
        .get_mut("properties")
        .and_then(|properties| properties.get_mut("action"))
        .and_then(|action| action.get_mut("enum"))
        .and_then(Value::as_array_mut)
    {
        actions.retain(|name| {
            !name
                .as_str()
                .is_some_and(|name| PLANNER_ONLY_ACTIONS.contains(&name))
        });
    }
    if let Some(properties) = object.get_mut("properties").and_then(Value::as_object_mut) {
        // shift_insert writes `expect` at the front of the key order, so
        // the server makes the model fill it before the action; a plain
        // insert would append it after `risky`.
        properties.shift_insert(
            0,
            "expect".into(),
            json!({
                "type": "string",
                "description": "What must be visible on the screen before this follow-up runs."
            }),
        );
    }
    if let Some(required) = object.get_mut("required").and_then(Value::as_array_mut) {
        required.insert(0, json!("expect"));
    }
    item
}

/// Check the shape strict mode promises: every top-level key and every
/// follow-up key present. Semantic values are validated in `plan.rs`.
pub(crate) fn validate_shape(value: &Value) -> Result<(), ModelError> {
    let object = value
        .as_object()
        .ok_or_else(|| ModelError::BadResponse("planner response is not an object".into()))?;
    require_fields(object, &TOP_LEVEL_FIELDS)?;
    if let Some(items) = object.get("then").and_then(Value::as_array) {
        // Derived from the item schema, so a new direct field is checked
        // here too.
        let schema = then_item_schema();
        let required: Vec<String> = schema
            .get("required")
            .and_then(Value::as_array)
            .map(|required| {
                required
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        let required: Vec<&str> = required.iter().map(String::as_str).collect();
        for item in items {
            let object = item
                .as_object()
                .ok_or_else(|| ModelError::BadResponse("follow-up is not an object".into()))?;
            require_fields(object, &required)?;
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
