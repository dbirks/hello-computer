//! A decider that uses the general chat model with a strict JSON schema.

use std::{collections::BTreeMap, fmt, sync::Arc};

use async_trait::async_trait;
use serde_json::{Map, Value, json};

use agent_types::{
    Answer, ChatModel, ChatPart, ChatRequest, ChatResponse, ChatRole, ChatTurn, Decider,
    DecisionRequest, DecisionResponse, Effort, ModelError, NormPoint, Question, QuestionKind,
    config::{Config, DeciderKind},
};

use crate::valen::ValenDecider;

const SYSTEM_PROMPT: &str = "You look at one screenshot and answer every question about it. Coordinates run from 0 to 1000 on both axes, with 0,0 at the top left. Point at the centre of the element.";
const SCHEMA_NAME: &str = "decision";

pub struct ChatDecider {
    model: Arc<dyn ChatModel>,
}

impl fmt::Debug for ChatDecider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ChatDecider")
            .field("model", &self.model.name())
            .finish_non_exhaustive()
    }
}

impl ChatDecider {
    #[must_use]
    pub fn new(model: Arc<dyn ChatModel>) -> Self {
        Self { model }
    }
}

/// Builds the decider the config asks for, so `agent run`, `agent serve` and
/// `bench run` make the same choice from one place.
///
/// # Errors
/// - `off`: a [`ModelError::BadResponse`] naming the setting to fix, because
///   the split policy always needs a decider. Callers turn it into one clear
///   sentence before anything touches the desktop.
/// - `valen`: whatever [`ValenDecider::new`] reports about the decider
///   settings.
pub fn decider_from_config(
    config: &Config,
    planner: Arc<dyn ChatModel>,
) -> Result<Arc<dyn Decider>, ModelError> {
    match config.decider.kind {
        DeciderKind::Chat => Ok(Arc::new(ChatDecider::new(Arc::clone(&planner)))),
        DeciderKind::Valen => Ok(Arc::new(ValenDecider::new(&config.decider)?)),
        DeciderKind::Off => Err(ModelError::BadResponse(
            "the split policy needs a decider; set [decider] kind to \"chat\" or \"valen\" (or set DECIDER_KIND)".into(),
        )),
    }
}

#[async_trait]
impl Decider for ChatDecider {
    fn name(&self) -> &str {
        self.model.name()
    }

    async fn decide(&self, request: DecisionRequest) -> Result<DecisionResponse, ModelError> {
        let DecisionRequest {
            image,
            state,
            questions,
        } = request;
        let schema = build_schema(&questions);
        let question_text = question_text(&questions);
        let chat_request = ChatRequest {
            turns: vec![
                ChatTurn {
                    role: ChatRole::System,
                    parts: vec![ChatPart::Text(SYSTEM_PROMPT.to_owned())],
                },
                ChatTurn {
                    role: ChatRole::User,
                    parts: vec![
                        ChatPart::Text(question_text),
                        ChatPart::Text(state),
                        ChatPart::Image(image),
                    ],
                },
            ],
            schema: Some((SCHEMA_NAME.to_owned(), schema)),
            effort: Effort::Low,
            max_tokens: 2000,
        };
        let ChatResponse {
            text,
            json,
            usage,
            latency,
        } = self.model.complete(chat_request).await?;
        let value = match json {
            Some(value) => value,
            None => serde_json::from_str(&text).map_err(|error| {
                ModelError::BadResponse(format!("invalid decision JSON: {error}"))
            })?,
        };
        let answers = value.as_object().ok_or_else(|| {
            let name = questions
                .first()
                .map(|question| question.name.as_str())
                .unwrap_or("unknown");
            ModelError::BadResponse(format!(
                "question {name}: decision response is not an object"
            ))
        })?;
        let mut parsed = BTreeMap::new();
        for question in &questions {
            let answer = answers.get(&question.name).ok_or_else(|| {
                ModelError::BadResponse(format!("question {}: missing answer", question.name))
            })?;
            parsed.insert(question.name.clone(), parse_answer(question, answer)?);
        }
        Ok(DecisionResponse {
            answers: parsed,
            usage,
            latency,
        })
    }
}

fn question_text(questions: &[Question]) -> String {
    let mut text = String::from("Answer every question below by its name.\n");
    for question in questions {
        text.push_str(&format!("{}: {}\n", question.name, question.instructions));
        match &question.kind {
            QuestionKind::YesNo {
                when_true,
                when_false,
            } => {
                if let Some(description) = when_true {
                    text.push_str(&format!("  when true: {description}\n"));
                }
                if let Some(description) = when_false {
                    text.push_str(&format!("  when false: {description}\n"));
                }
            }
            QuestionKind::Choice { options } => {
                text.push_str("  options: ");
                for (index, (key, description)) in options.iter().enumerate() {
                    if index > 0 {
                        text.push_str(", ");
                    }
                    text.push_str(&format!("{key} = {description}"));
                }
                text.push('\n');
            }
            QuestionKind::Score { levels } => {
                text.push_str(&format!("  levels: {}\n", levels.join(", ")));
            }
            QuestionKind::Locate => {}
        }
    }
    text
}

fn build_schema(questions: &[Question]) -> Value {
    let mut properties = Map::new();
    let mut required = Vec::new();
    for question in questions {
        let answer_schema = match &question.kind {
            QuestionKind::YesNo { .. } => answer_schema(
                json!({
                    "yes": {"type": "boolean"},
                    "confidence": confidence_schema(),
                }),
                &["yes", "confidence"],
            ),
            QuestionKind::Choice { options } => {
                let choices: Vec<Value> = options
                    .iter()
                    .map(|(key, _)| Value::String(key.clone()))
                    .collect();
                answer_schema(
                    json!({
                        "choice": {"type": "string", "enum": choices},
                        "confidence": confidence_schema(),
                    }),
                    &["choice", "confidence"],
                )
            }
            QuestionKind::Score { levels } => {
                let maximum = if levels.is_empty() {
                    -1
                } else {
                    levels.len().saturating_sub(1) as i64
                };
                answer_schema(
                    json!({
                        "level": {"type": "integer", "minimum": 0, "maximum": maximum},
                        "confidence": confidence_schema(),
                    }),
                    &["level", "confidence"],
                )
            }
            QuestionKind::Locate => answer_schema(
                json!({
                    "x": {"type": "integer", "minimum": 0, "maximum": 1000},
                    "y": {"type": "integer", "minimum": 0, "maximum": 1000},
                    "confidence": confidence_schema(),
                }),
                &["x", "y", "confidence"],
            ),
        };
        properties.insert(question.name.clone(), answer_schema);
        required.push(Value::String(question.name.clone()));
    }
    json!({
        "type": "object",
        "properties": Value::Object(properties),
        "required": required,
        "additionalProperties": false,
    })
}

fn confidence_schema() -> Value {
    json!({"type": "integer", "minimum": 0, "maximum": 100})
}

fn answer_schema(properties: Value, required: &[&str]) -> Value {
    json!({
        "type": "object",
        "properties": properties,
        "required": required,
        "additionalProperties": false,
    })
}

fn parse_answer(question: &Question, answer: &Value) -> Result<Answer, ModelError> {
    if !answer.is_object() {
        return Err(bad(question, "answer is not an object"));
    }
    match &question.kind {
        QuestionKind::YesNo { .. } => {
            let yes = answer
                .get("yes")
                .and_then(Value::as_bool)
                .ok_or_else(|| bad(question, "missing or invalid yes"))?;
            let confidence = confidence_field(answer, question)?;
            Ok(Answer::YesNo {
                probability: if yes { confidence } else { 1.0 - confidence },
            })
        }
        QuestionKind::Choice { options } => {
            let choice = answer
                .get("choice")
                .and_then(Value::as_str)
                .ok_or_else(|| bad(question, "missing or invalid choice"))?;
            if !options.iter().any(|(key, _)| key == choice) {
                return Err(bad(question, format!("choice {choice:?} is not an option")));
            }
            let confidence = confidence_field(answer, question)?;
            let mut probabilities = BTreeMap::new();
            probabilities.insert(choice.to_owned(), confidence);
            Ok(Answer::Choice {
                choice: choice.to_owned(),
                confidence,
                probabilities,
            })
        }
        QuestionKind::Score { levels } => {
            let level = integer_field(answer, "level", question)?;
            let in_range = usize::try_from(level).is_ok_and(|index| index < levels.len());
            if !in_range {
                return Err(bad(question, "level is out of range"));
            }
            Ok(Answer::Score {
                score: level as f64,
                confidence: confidence_field(answer, question)?,
            })
        }
        QuestionKind::Locate => {
            let x = integer_field(answer, "x", question)?;
            let y = integer_field(answer, "y", question)?;
            if !(0..=1000).contains(&x) || !(0..=1000).contains(&y) {
                return Err(bad(question, "coordinates are out of range"));
            }
            Ok(Answer::Locate {
                point: NormPoint::from_thousandths(x as f64, y as f64),
                bbox: None,
                confidence: confidence_field(answer, question)?,
            })
        }
    }
}

fn integer_field(answer: &Value, field: &str, question: &Question) -> Result<i64, ModelError> {
    answer
        .get(field)
        .and_then(Value::as_i64)
        .ok_or_else(|| bad(question, format!("missing or invalid {field}")))
}

fn confidence_field(answer: &Value, question: &Question) -> Result<f64, ModelError> {
    let confidence = integer_field(answer, "confidence", question)?;
    if !(0..=100).contains(&confidence) {
        return Err(bad(question, "confidence is out of range"));
    }
    Ok(confidence as f64 / 100.0)
}

fn bad(question: &Question, detail: impl Into<String>) -> ModelError {
    ModelError::BadResponse(format!("question {}: {}", question.name, detail.into()))
}
