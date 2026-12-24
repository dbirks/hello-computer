//! The one text-only planner call that adapts a saved recipe to a new goal.

use std::sync::Arc;

use agent_types::{
    ChatModel, ChatRequest, ChatResponse, ChatRole, ChatTurn, ModelError, Recorder, TraceEvent,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{direct, policy::StepContext};

use super::recipe::{Recipe, RecipeAction, RecipeStep};

const MAX_INSERTED_CLICKS: usize = 4;
const FIT_PROMPT: &str = "You adapt a saved sequence of desktop actions to a new goal. \
Return only JSON with usable and steps. Each step has from, target and optional text. \
from is the 1-based old step number; 0 inserts a plain, non-risky click. Omit text \
when it is unchanged. List kept steps in order; unlisted old steps are dropped. \
Inherit kind, replace, submit, amount, keys and risky from the old step. If the new \
goal names a choice (such as colour, size, option or delivery) that no old step makes, \
it was preselected in the old run. Insert a plain click for that choice immediately \
before the step that needs it, at most four inserted clicks in total. A search \
text names only the item itself, never a choice. Never invent coordinates or other details. If the old sequence cannot be used \
safely, set usable to false and steps to an empty list.";

#[derive(Debug, Deserialize)]
struct FitEnvelope {
    usable: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct FitStep {
    from: usize,
    target: String,
    #[serde(default)]
    text: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct FitAnswer {
    usable: bool,
    #[serde(default)]
    steps: Vec<FitStep>,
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
    build_recipe(recipe, ctx.goal, answer.steps).map(Some)
}

fn build_recipe(old: &Recipe, new_goal: &str, answers: Vec<FitStep>) -> Result<Recipe, ModelError> {
    let mut steps = Vec::new();
    let mut inserted = 0;
    for answer in answers {
        if answer.from == 0 {
            inserted += 1;
            if inserted > MAX_INSERTED_CLICKS {
                return Err(ModelError::BadResponse(
                    "fit inserted more than four clicks".into(),
                ));
            }
            if answer.text.as_deref().is_some_and(|text| !text.is_empty()) {
                return Err(ModelError::BadResponse(
                    "an inserted step must be a plain click".into(),
                ));
            }
            steps.push(RecipeStep::new(
                RecipeAction::new("click"),
                answer.target,
                false,
            ));
            continue;
        }
        let saved = old
            .steps
            .get(answer.from - 1)
            .ok_or_else(|| ModelError::BadResponse("fit referenced a missing old step".into()))?;
        let mut action = saved.action.clone();
        if let Some(text) = answer.text {
            action.text = text;
        }
        steps.push(RecipeStep::new(action, answer.target, saved.risky));
    }
    let fitted = Recipe {
        goal: new_goal.to_owned(),
        steps,
    };
    fitted
        .validate()
        .map_err(|error| ModelError::BadResponse(format!("invalid fitted recipe: {error}")))?;
    Ok(fitted)
}

fn record_response(recorder: &dyn Recorder, tick: u32, response: &ChatResponse) {
    recorder.record(&TraceEvent::PlannerResponse {
        tick,
        text: response.text.clone(),
        latency_ms: direct::duration_millis(response.latency),
        usage: response.usage,
        action_ready_ms: None,
        waited_ms: None,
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
                        "from": { "type": "integer", "minimum": 0 },
                        "target": { "type": "string" },
                        "text": { "type": "string" }
                    },
                    "required": ["from", "target"],
                    "additionalProperties": false
                }
            }
        },
        "required": ["usable", "steps"],
        "additionalProperties": false
    })
}

#[cfg(test)]
mod tests {
    // Test fixtures use unwrap to keep builder assertions readable.
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn fill_step() -> RecipeStep {
        RecipeStep::new(
            RecipeAction {
                text: "old".into(),
                replace: true,
                amount: 7,
                keys: "ctrl+a".into(),
                ..RecipeAction::new("fill")
            },
            "Old field",
            true,
        )
    }

    fn fit_step(from: usize, target: &str, text: Option<&str>) -> FitStep {
        FitStep {
            from,
            target: target.into(),
            text: text.map(str::to_owned),
        }
    }

    #[test]
    fn compact_answer_inherits_fields_and_drops_unlisted_steps() {
        let old = Recipe {
            goal: "old".into(),
            steps: vec![
                fill_step(),
                RecipeStep::new(RecipeAction::new("click"), "Dropped", false),
            ],
        };
        let fitted =
            build_recipe(&old, "new", vec![fit_step(1, "New field", Some("new"))]).unwrap();
        assert_eq!(fitted.steps.len(), 1);
        let step = &fitted.steps[0];
        assert_eq!(step.target, "New field");
        assert_eq!(step.action.kind, "fill");
        assert_eq!(step.action.text, "new");
        assert!(step.action.replace);
        assert_eq!(step.action.amount, 7);
        assert_eq!(step.action.keys, "ctrl+a");
        assert!(step.risky);
    }

    #[test]
    fn omitted_text_keeps_the_old_text() {
        let old = Recipe {
            goal: "old".into(),
            steps: vec![fill_step()],
        };
        let fitted = build_recipe(&old, "new", vec![fit_step(1, "New field", None)]).unwrap();
        assert_eq!(fitted.steps[0].action.text, "old");
    }

    #[test]
    fn inserted_steps_are_plain_clicks_and_capped() {
        let old = Recipe {
            goal: "old".into(),
            steps: Vec::new(),
        };
        let fitted = build_recipe(&old, "new", vec![fit_step(0, "Choice", None)]).unwrap();
        assert_eq!(fitted.steps[0].action.kind, "click");
        assert!(fitted.steps[0].action.text.is_empty());
        assert!(!fitted.steps[0].risky);
        let too_many = (0..5)
            .map(|index| fit_step(0, &format!("Choice {index}"), None))
            .collect();
        assert!(build_recipe(&old, "new", too_many).is_err());
        assert!(build_recipe(&old, "new", vec![fit_step(0, "Choice", Some("typed"))]).is_err());
    }

    #[test]
    fn prompt_and_schema_allow_choice_insertions_without_coordinates() {
        assert!(FIT_PROMPT.contains("preselected"));
        assert!(FIT_PROMPT.contains("plain click"));
        assert!(FIT_PROMPT.contains("search text"));
        let schema = fit_schema();
        let item = &schema["properties"]["steps"]["items"];
        assert_eq!(item["required"], json!(["from", "target"]));
        assert!(item["properties"].get("action").is_none());
        assert!(item["properties"].get("x").is_none());
        assert!(item["properties"].get("y").is_none());
    }
}
