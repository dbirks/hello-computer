//! The ahead prompt, schema and answer reading: the direct instructions
//! plus the two part texts, the schema with `then` and `proof` written
//! after every existing field, and the parse that feeds the first action
//! to DirectPolicy's own parser.

use agent_types::{ChatResponse, ModelError};
use serde_json::{Value, json};

use crate::{direct, policy::Step};

use super::queue;

/// Part A instructions, appended to the direct instructions when `then` is
/// asked for. Together with [`END_TEXT`] they stay under 120 words.
pub(super) const STEPS_TEXT: &str = "\n\nIn `then` list 0 to 3 further steps after your action, only for targets visible in this screenshot that stay in the same place after the step before and are needed whatever that step shows. Never a send, pay, delete or submit step. Each step has action (click, type or hover), target, x, y, text, replace and submit. Empty list when in doubt; code re-checks every step on the screen before it runs.";

/// Part B instructions, appended when `proof` is asked for.
pub(super) const END_TEXT: &str = "\n\nIn `proof`, when the last step completes the whole goal, write in at most 12 words what will be visible when it worked; otherwise empty.";

/// The full ahead prompt: the direct instructions plus both parts. The
/// policy builds the variant it needs from the same two pieces, so no host
/// ever sees a different wording; a test pins the pieces to this text.
pub const SYSTEM_PROMPT: &str = concat!(
    crate::planner_instructions!(),
    "\n\nIn `then` list 0 to 3 further steps after your action, only for targets visible in this screenshot that stay in the same place after the step before and are needed whatever that step shows. Never a send, pay, delete or submit step. Each step has action (click, type or hover), target, x, y, text, replace and submit. Empty list when in doubt; code re-checks every step on the screen before it runs.",
    "\n\nIn `proof`, when the last step completes the whole goal, write in at most 12 words what will be visible when it worked; otherwise empty."
);

/// The prompt for one switch combination: the direct instructions plus the
/// parts that are on.
pub(super) fn build_prompt(steps: bool, end: bool) -> String {
    let mut prompt = crate::planner_instructions!().to_owned();
    if steps {
        prompt.push_str(STEPS_TEXT);
    }
    if end {
        prompt.push_str(END_TEXT);
    }
    prompt
}

/// The direct answer schema plus `then` and `proof`, written after every
/// existing field so the first action is known as early as before.
pub(super) fn build_schema(steps: bool, end: bool) -> Value {
    let mut schema = direct::next_action_schema();
    // The additions go inside `properties`, at the very end: the first
    // action is known as early as before.
    let Some(properties) = schema
        .as_object_mut()
        .and_then(|object| object.get_mut("properties"))
        .and_then(Value::as_object_mut)
    else {
        // next_action_schema always nests a properties object; keep the
        // schema unchanged rather than guessing if that stops being true.
        return schema;
    };
    if steps {
        properties.insert("then".into(), queue::then_schema());
    }
    if end {
        properties.insert(
            "proof".into(),
            json!({
                "type": "string",
                "description": "When the last step completes the whole goal: what will be visible when it worked, in at most 12 words. Otherwise empty."
            }),
        );
    }
    if let Some(required) = schema.get_mut("required").and_then(Value::as_array_mut) {
        if steps {
            required.push(json!("then"));
        }
        if end {
            required.push(json!("proof"));
        }
    }
    schema
}

/// What one planner answer carries: the first action, the queued steps for
/// the same screen, and the announced end.
#[derive(Debug)]
pub(super) struct Answer {
    pub(super) step: Step,
    pub(super) queue: Vec<queue::QueuedStep>,
    pub(super) proof: Option<String>,
}

/// Parses one answer. `then` and `proof` are read first and then removed,
/// so the first action goes through DirectPolicy's own parser and is
/// validated exactly as the direct policy validates it. A malformed `then`
/// never fails the run: the first action still runs and the queue stays
/// empty.
pub(super) fn parse_answer(
    response: &ChatResponse,
    steps: bool,
    end: bool,
) -> Result<Answer, ModelError> {
    let mut value = match &response.json {
        Some(value) => value.clone(),
        None => direct::response_json(&response.text)?,
    };
    let queue = if steps {
        queue::parse_then(&value)
    } else {
        Vec::new()
    };
    let proof = if end {
        value
            .get("proof")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|proof| !proof.is_empty())
            .map(short_proof)
    } else {
        None
    };
    if let Some(object) = value.as_object_mut() {
        object.remove("then");
        object.remove("proof");
    }
    let step = direct::parse_step_value(&value)?;
    Ok(Answer { step, queue, proof })
}

/// The proof is cut at 12 words, the ceiling the prompt asks for: a longer
/// one is cut, never rejected.
pub(super) fn short_proof(proof: &str) -> String {
    proof
        .split_whitespace()
        .take(super::end::MAX_PROOF_WORDS)
        .collect::<Vec<_>>()
        .join(" ")
}
