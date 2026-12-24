//! Strict schema for the compact delegation answer.

use serde_json::{Value, json};

use super::DelegateConfig;

pub(crate) fn schema(config: &DelegateConfig) -> Value {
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
                        "done_when": {"type": "string", "description": format!("One pointable visible condition, at most {} words.", config.max_words)},
                        "do": {
                            "type": "array",
                            "minItems": 1,
                            "maxItems": config.max_options,
                            "items": {"type": "string", "description": "Compact action: verb target; fill uses = text, >enter and >replace suffixes; leading ! marks risky."}
                        }
                    },
                    "required": ["done_when", "do"],
                    "additionalProperties": false
                }
            }
        },
        "required": ["subgoals"],
        "additionalProperties": false
    })
}
