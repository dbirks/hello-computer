//! Planner schema and the state captured when a plan is created.

use agent_types::{ChatResponse, Effort, KeyCombo, ModelError};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{ledger::Ledger, policy::StepContext};

/// Stable instructions shared by initial planning, replanning and confirmation.
pub const SYSTEM_PROMPT: &str = r#"You plan a Linux desktop task from the goal, ledger and current screenshot. Return 1-6 ordered waypoints, or done, or ask_user. Each waypoint describes an intent, a target hint, an expected visible outcome, optional planner-supplied text or key, a max_ticks budget, and whether it is risky (sends, deletes, pays for or submits something hard to undo). Do not emit pixel coordinates or choose the next action. Use done only when the screenshot proves the goal is met; use ask_user only when the user must supply information or a decision. Keep the plan short and adaptable to what the screen actually shows."#;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Waypoint {
    pub intent: String,
    pub target_hint: String,
    pub expected_outcome: String,
    #[serde(default, alias = "preset_text")]
    pub text: Option<String>,
    #[serde(default, alias = "key_combo")]
    pub key: Option<String>,
    pub max_ticks: u32,
    pub risky: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct PlanState {
    pub waypoints: Vec<Waypoint>,
    pub active: usize,
    pub ticks: u32,
    pub updates: Vec<String>,
    pub effort: Effort,
    pub confirm: bool,
}

impl PlanState {
    pub(crate) fn new(waypoints: Vec<Waypoint>, ctx: &StepContext<'_>) -> Self {
        Self {
            waypoints,
            active: 0,
            ticks: 0,
            updates: user_updates(ctx.ledger),
            effort: ctx.effort,
            confirm: false,
        }
    }
}

#[derive(Debug)]
pub(crate) enum PlannerOutcome {
    Plan(Vec<Waypoint>),
    Done(String),
    AskUser(String),
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PlannerAnswer {
    kind: PlannerKind,
    #[serde(default, alias = "user_message", alias = "text")]
    message: Option<String>,
    #[serde(default)]
    question: Option<String>,
    #[serde(default)]
    waypoints: Vec<Waypoint>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
enum PlannerKind {
    Plan,
    Done,
    AskUser,
    Reply,
}

pub(crate) fn planner_schema() -> Value {
    let waypoint = json!({
        "type": "object",
        "properties": {
            "intent": {"type": "string"},
            "target_hint": {"type": "string"},
            "expected_outcome": {"type": "string"},
            "text": {"type": ["string", "null"]},
            "key": {"type": ["string", "null"]},
            "max_ticks": {"type": "integer", "minimum": 1},
            "risky": {"type": "boolean"}
        },
        "required": ["intent", "target_hint", "expected_outcome", "max_ticks", "risky"],
        "additionalProperties": false
    });
    json!({
        "type": "object",
        "properties": {
            "kind": {"type": "string", "enum": ["plan", "done", "ask_user", "reply"]},
            "message": {"type": "string"},
            "user_message": {"type": "string"},
            "question": {"type": "string"},
            "waypoints": {"type": "array", "minItems": 1, "maxItems": 6, "items": waypoint}
        },
        "required": ["kind"],
        "additionalProperties": false,
        "allOf": [
            {
                "if": {"properties": {"kind": {"const": "plan"}}},
                "then": {"required": ["waypoints"]}
            },
            {
                "if": {"properties": {"kind": {"const": "done"}}},
                "then": {"anyOf": [{"required": ["message"]}, {"required": ["user_message"]}]}
            },
            {
                "if": {"properties": {"kind": {"const": "ask_user"}}},
                "then": {"anyOf": [{"required": ["question"]}, {"required": ["message"]}, {"required": ["user_message"]}]}
            },
            {
                "if": {"properties": {"kind": {"const": "reply"}}},
                "then": {"anyOf": [{"required": ["message"]}, {"required": ["user_message"]}]}
            }
        ]
    })
}

pub(crate) fn parse_response(response: &ChatResponse) -> Result<PlannerOutcome, ModelError> {
    let value = match &response.json {
        Some(value) => value.clone(),
        None => response_json(&response.text)?,
    };
    let answer: PlannerAnswer = serde_json::from_value(value)
        .map_err(|error| ModelError::BadResponse(error.to_string()))?;
    match answer.kind {
        PlannerKind::Plan => validate_waypoints(answer.waypoints).map(PlannerOutcome::Plan),
        PlannerKind::Done => message(answer.message, answer.question).map(PlannerOutcome::Done),
        PlannerKind::AskUser | PlannerKind::Reply => {
            message(answer.question, answer.message).map(PlannerOutcome::AskUser)
        }
    }
}

fn message(primary: Option<String>, fallback: Option<String>) -> Result<String, ModelError> {
    primary
        .or(fallback)
        .filter(|text| !text.trim().is_empty())
        .ok_or_else(|| ModelError::BadResponse("planner response is missing a message".into()))
}

fn validate_waypoints(waypoints: Vec<Waypoint>) -> Result<Vec<Waypoint>, ModelError> {
    if waypoints.is_empty() || waypoints.len() > 6 {
        return Err(ModelError::BadResponse(
            "planner must return between 1 and 6 waypoints".into(),
        ));
    }
    for waypoint in &waypoints {
        if waypoint.max_ticks == 0 {
            return Err(ModelError::BadResponse(
                "waypoint max_ticks must be at least 1".into(),
            ));
        }
        if waypoint
            .text
            .as_ref()
            .is_some_and(|text| text.trim().is_empty())
        {
            return Err(ModelError::BadResponse(
                "waypoint text cannot be empty".into(),
            ));
        }
        if let Some(key) = &waypoint.key
            && key.parse::<KeyCombo>().is_err()
        {
            return Err(ModelError::BadResponse("invalid waypoint key combo".into()));
        }
    }
    Ok(waypoints)
}

pub(crate) fn user_updates(ledger: &Ledger) -> Vec<String> {
    ledger
        .lines()
        .iter()
        .filter(|line| line.starts_with("UserUpdate:"))
        .cloned()
        .collect()
}

fn response_json(text: &str) -> Result<Value, ModelError> {
    if let Ok(value) = serde_json::from_str(text) {
        return Ok(value);
    }
    let start = text
        .find('{')
        .ok_or_else(|| ModelError::BadResponse("planner response did not contain JSON".into()))?;
    let end = text
        .rfind('}')
        .ok_or_else(|| ModelError::BadResponse("planner response did not contain JSON".into()))?;
    if end < start {
        return Err(ModelError::BadResponse(
            "planner response contained malformed JSON".into(),
        ));
    }
    serde_json::from_str(&text[start..=end])
        .map_err(|error| ModelError::BadResponse(error.to_string()))
}
