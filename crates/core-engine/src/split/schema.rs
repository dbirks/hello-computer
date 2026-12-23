//! The planner schema: the DirectPolicy schema plus the `then` list.

use agent_types::ModelError;
use serde_json::{Map, Value, json};

use super::plan::MAX_FOLLOW_UPS;
use crate::direct;

/// Fields the direct answer carries that a follow-up does not: the
/// coordinates and the progress note belong to the planner's own action,
/// and so does the risk sentence, because a risky follow-up is dropped
/// before it ever runs and never reaches a confirmation.
const FOLLOW_UP_EXCLUDED: [&str; 5] = ["seen", "progress", "x", "y", "why_risky"];

/// Fields the direct answer carries that an alternative does not: only
/// the action and its target survive, because an alternative never types,
/// never carries a risk sentence and never writes a progress note.
const ALTERNATIVE_EXCLUDED: [&str; 10] = [
    "seen",
    "x",
    "y",
    "text",
    "replace",
    "submit",
    "amount",
    "why_risky",
    "risky",
    "progress",
];

/// The action kinds a follow-up may never carry: `wait` has nothing to
/// cover or locate, and `done` and `ask_user` may only come from a planner
/// call that saw the current screen. The parser drops them as well, for
/// prose answers that still carry one.
const BANNED_FOLLOW_UP_ACTIONS: [&str; 3] = ["wait", "done", "ask_user"];

/// The target cap the prompt states: short, because a target names one
/// visible control and the gate locates it on the screen.
const TARGET_DESCRIPTION: &str = "The visible control to act on, at most 8 words.";

/// The `expect` cap stated in the prompt: one pointable thing, written
/// before the action it gates.
const EXPECT_DESCRIPTION: &str = "The screen this step starts from: one thing you could point at, such as a heading, a button or an open menu; at most 8 words; never what this step itself will produce.";

/// The action kinds an alternative may carry. An alternative only points at
/// a visible target: it never types, never waits and never ends the run.
/// The parser shares this list, so the schema and the parser cannot drift.
pub(crate) const ALTERNATIVE_ACTIONS: [&str; 6] = [
    "click",
    "double_click",
    "right_click",
    "hover",
    "scroll_down",
    "scroll_up",
];

/// Every key a top-level answer must carry. `amount`, `replace`, `submit`
/// and `why_risky` stay out on purpose: the parser fills a default in when
/// they are missing, so prose answers may omit them.
const TOP_LEVEL_FIELDS: [&str; 10] = [
    "seen",
    "progress",
    "action",
    "target",
    "x",
    "y",
    "text",
    "risky",
    "then",
    "otherwise",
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
    // `otherwise` and `then` are written after every direct field, so the
    // top-level answer keeps its order — `seen` first — and the planner's
    // two additions only extend it, `then` last of all.
    properties.insert("otherwise".into(), otherwise_schema());
    properties.insert("then".into(), then_schema());
    // The follow-up rules cap `expect` and `target` at eight words; the
    // top-level target carries the same cap, written from the same screen.
    if let Some(target) = properties.get_mut("target") {
        target["description"] = json!(TARGET_DESCRIPTION);
    }
    let Some(required) = schema
        .as_object_mut()
        .and_then(|object| object.get_mut("required"))
        .and_then(Value::as_array_mut)
    else {
        return schema;
    };
    required.push(json!("otherwise"));
    required.push(json!("then"));
    schema
}

fn then_schema() -> Value {
    json!({
        "type": "array",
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
                .is_some_and(|name| BANNED_FOLLOW_UP_ACTIONS.contains(&name))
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
                "description": EXPECT_DESCRIPTION
            }),
        );
        // The item's own target carries the same eight-word cap as the
        // top-level one.
        if let Some(target) = properties.get_mut("target") {
            target["description"] = json!(TARGET_DESCRIPTION);
        }
    }
    if let Some(required) = object.get_mut("required").and_then(Value::as_array_mut) {
        required.insert(0, json!("expect"));
    }
    item
}

fn otherwise_schema() -> Value {
    json!({
        "type": "array",
        "maxItems": super::plan::MAX_ALTERNATIVES,
        "items": otherwise_item_schema(),
    })
}

/// The alternative item schema: one safe point action at one visible target,
/// plus the `when` sentence that describes what would be visible if the
/// follow-up cannot run as planned.
fn otherwise_item_schema() -> Value {
    let mut item = direct::next_action_schema();
    let Some(object) = item.as_object_mut() else {
        // next_action_schema always returns an object; keep it unchanged
        // rather than panicking if that stops being true.
        return item;
    };
    // Only the action and the target survive: an alternative carries no
    // text, no risk, no progress note and no coordinates of its own.
    for field in ALTERNATIVE_EXCLUDED {
        if let Some(properties) = object.get_mut("properties").and_then(Value::as_object_mut) {
            // shift_remove, not remove, for the same reason as in the
            // follow-up item: a plain remove would swap the last entry
            // into the freed spot and scramble the written order.
            properties.shift_remove(field);
        }
    }
    if let Some(properties) = object.get_mut("properties").and_then(Value::as_object_mut) {
        if let Some(actions) = properties
            .get_mut("action")
            .and_then(|action| action.get_mut("enum"))
            .and_then(Value::as_array_mut)
        {
            actions.retain(|name| {
                name.as_str()
                    .is_some_and(|name| ALTERNATIVE_ACTIONS.contains(&name))
            });
        }
        // `when` is written at the front, like `expect` in the follow-up
        // item: what would be visible is written before what to do about
        // it, and a plain insert would append it after `target`.
        properties.shift_insert(
            0,
            "when".into(),
            json!({
                "type": "string",
                "description": "What would be visible if a follow-up cannot run as planned, such as a popup covering the page."
            }),
        );
    }
    if let Some(required) = object.get_mut("required").and_then(Value::as_array_mut) {
        required.clear();
        required.extend([json!("when"), json!("action"), json!("target")]);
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
        let required = required_fields_of(&schema);
        let required: Vec<&str> = required.iter().map(String::as_str).collect();
        for item in items {
            let object = item
                .as_object()
                .ok_or_else(|| ModelError::BadResponse("follow-up is not an object".into()))?;
            require_fields(object, &required)?;
        }
    }
    if let Some(items) = object.get("otherwise").and_then(Value::as_array) {
        let schema = otherwise_item_schema();
        let required = required_fields_of(&schema);
        let required: Vec<&str> = required.iter().map(String::as_str).collect();
        for item in items {
            let object = item
                .as_object()
                .ok_or_else(|| ModelError::BadResponse("alternative is not an object".into()))?;
            require_fields(object, &required)?;
        }
    }
    Ok(())
}

fn required_fields_of(schema: &Value) -> Vec<String> {
    schema
        .get("required")
        .and_then(Value::as_array)
        .map(|required| {
            required
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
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
