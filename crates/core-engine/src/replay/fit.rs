//! The one text-only planner call that adapts a saved recipe to a new goal.

use std::sync::Arc;

use agent_types::{
    ChatModel, ChatRequest, ChatResponse, ChatRole, ChatTurn, ModelError, Recorder, TraceEvent,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{direct, policy::StepContext};

use super::recipe::{Recipe, RecipeStep};

const FIT_PROMPT: &str = "You adapt a saved sequence of desktop actions to a new goal. \
Return only JSON with usable and steps. If the old sequence cannot be used safely, \
set usable to false and steps to an empty list. Otherwise return the same steps, \
changing only targets and typed text or keys needed for the new goal, and drop steps \
that are no longer needed. Never invent details, coordinates, actions, recipients, \
amounts, passwords or other facts. Every step must name a visible target and carry \
its action kind, text, replace, submit, amount, keys and risky fields; never add x or y.";

#[derive(Debug, Deserialize)]
struct FitEnvelope {
    usable: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct FitAnswer {
    usable: bool,
    #[serde(default)]
    steps: Vec<RecipeStep>,
}

pub(crate) async fn fit(
    planner: &Arc<dyn ChatModel>,
    recipe: &Recipe,
    ctx: &StepContext<'_>,
    recorder: &dyn Recorder,
) -> Result<Option<Recipe>, ModelError> {
    let numbered = recipe
        .steps
        .iter()
        .enumerate()
        .map(|(index, step)| {
            serde_json::to_string(step)
                .map(|json| format!("{}. {json}", index + 1))
                .map_err(|error| ModelError::BadResponse(error.to_string()))
        })
        .collect::<Result<Vec<_>, _>>()?
        .join("\n");
    let user = format!(
        "Old goal: {}\nNew goal: {}\nNumbered old steps:\n{}",
        recipe.goal, ctx.goal, numbered
    );
    let prompt = format!("{FIT_PROMPT}\n\n{user}");
    recorder.record(&TraceEvent::PlannerRequest {
        tick: ctx.tick,
        effort: direct::effort_name(ctx.effort).into(),
        prompt: prompt.clone(),
    });
    let request = ChatRequest {
        turns: vec![
            ChatTurn::text(ChatRole::System, FIT_PROMPT),
            ChatTurn::text(ChatRole::User, user),
        ],
        schema: Some(("recipe_fit".into(), fit_schema())),
        effort: ctx.effort,
        max_tokens: 3000,
    };
    let response = planner.complete(request).await?;
    record_response(recorder, ctx.tick, &response);
    let value = response
        .json
        .clone()
        .or_else(|| direct::response_json(&response.text).ok())
        .ok_or_else(|| ModelError::BadResponse("fit response did not contain JSON".into()))?;
    let envelope: FitEnvelope = serde_json::from_value(value.clone())
        .map_err(|error| ModelError::BadResponse(error.to_string()))?;
    if !envelope.usable {
        return Ok(None);
    }
    let answer: FitAnswer = serde_json::from_value(value)
        .map_err(|error| ModelError::BadResponse(error.to_string()))?;
    if !answer.usable {
        return Ok(None);
    }
    let fitted = Recipe {
        goal: ctx.goal.to_owned(),
        steps: answer.steps,
    };
    fitted
        .validate()
        .map_err(|error| ModelError::BadResponse(format!("invalid fitted recipe: {error}")))?;
    if fitted
        .steps
        .iter()
        .any(|step| !matches_saved_step(recipe, step))
    {
        return Err(ModelError::BadResponse(
            "fit changed an action instead of only its target or text".into(),
        ));
    }
    Ok(Some(fitted))
}

fn matches_saved_step(recipe: &Recipe, candidate: &RecipeStep) -> bool {
    recipe.steps.iter().any(|saved| {
        let same_kind = saved.action.kind == candidate.action.kind
            || (matches!(saved.action.kind.as_str(), "type" | "fill")
                && matches!(candidate.action.kind.as_str(), "type" | "fill"));
        same_kind
            && saved.action.replace == candidate.action.replace
            && saved.action.submit == candidate.action.submit
            && saved.action.amount == candidate.action.amount
            && saved.risky == candidate.risky
    })
}

fn record_response(recorder: &dyn Recorder, tick: u32, response: &ChatResponse) {
    recorder.record(&TraceEvent::PlannerResponse {
        tick,
        text: response.text.clone(),
        latency_ms: direct::duration_millis(response.latency),
        usage: response.usage,
        action_ready_ms: None,
    });
}

fn fit_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "usable": { "type": "boolean" },
            "steps": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "action": {
                            "type": "object",
                            "properties": {
                                "kind": { "type": "string" },
                                "text": { "type": "string" },
                                "replace": { "type": "boolean" },
                                "submit": { "type": "boolean" },
                                "amount": { "type": "integer" },
                                "keys": { "type": "string" }
                            },
                            "required": ["kind", "text", "replace", "submit", "amount", "keys"],
                            "additionalProperties": false
                        },
                        "target": { "type": "string" },
                        "risky": { "type": "boolean" }
                    },
                    "required": ["action", "target", "risky"],
                    "additionalProperties": false
                }
            }
        },
        "required": ["usable", "steps"],
        "additionalProperties": false
    })
}
