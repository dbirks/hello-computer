//! Client for Valen's batched SystemOne decision endpoint.

use std::{collections::BTreeMap, fmt, time::Duration};

use async_trait::async_trait;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use image::{RgbImage, codecs::jpeg::JpegEncoder};
use serde::ser::{Serialize, SerializeMap, SerializeStruct, Serializer};
use serde_json::{Value, json};

use agent_types::{
    Answer, Decider, DecisionRequest, DecisionResponse, ModelError, Question, QuestionKind, Usage,
    config::DeciderConfig,
    geometry::{NormBox, NormPoint},
};

/// The two image representations accepted by SystemOne deployments.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ImageStyle {
    /// Reference a JPEG asset named `screen` from the state text.
    #[default]
    Assets,
    /// Put a data URL in a user message's content parts.
    Messages,
}

pub struct ValenDecider {
    client: reqwest::Client,
    endpoint: String,
    base_url: String,
    model: String,
    api_key: agent_types::config::Secret,
    image_style: ImageStyle,
}

impl fmt::Debug for ValenDecider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // In particular, do not derive Debug for the URL or credential.
        f.debug_struct("ValenDecider")
            .field("model", &self.model)
            .field("image_style", &self.image_style)
            .finish_non_exhaustive()
    }
}

impl ValenDecider {
    /// Creates a client using the configured `/v1` base URL.
    ///
    /// # Errors
    /// Returns an error if the HTTP client cannot be constructed.
    pub fn new(config: &DeciderConfig) -> Result<Self, ModelError> {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(config.timeout_secs))
            .build()
            .map_err(|error| transport_error(error, &config.api_key, &[&config.base_url]))?;
        let base_url = config.base_url.trim_end_matches('/').to_owned();
        let endpoint = format!("{base_url}/systemone");
        Ok(Self {
            client,
            endpoint,
            base_url: config.base_url.clone(),
            model: config.model.clone(),
            api_key: config.api_key.clone(),
            image_style: ImageStyle::Assets,
        })
    }

    /// Selects the image representation used for subsequent requests.
    #[must_use]
    pub fn with_image_style(mut self, image_style: ImageStyle) -> Self {
        self.image_style = image_style;
        self
    }
}

// Ordered serialization is intentional: JSON object members are sorted by
// serde_json unless its preserve_order feature is enabled. Choice order is part
// of the model's prompt, so write these small objects directly in input order.
struct OrderedObject(Vec<(String, Value)>);

impl Serialize for OrderedObject {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let mut map = serializer.serialize_map(Some(self.0.len()))?;
        for (key, value) in &self.0 {
            map.serialize_entry(key, value)?;
        }
        map.end()
    }
}

struct WireQuestion<'a>(&'a Question);

impl Serialize for WireQuestion<'_> {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let question = self.0;
        let question_type = match question.kind {
            QuestionKind::YesNo { .. } => "noul",
            QuestionKind::Choice { .. } => "choice",
            QuestionKind::Score { .. } => "score",
            QuestionKind::Locate => "bbox",
        };
        let mut map = serializer.serialize_map(None)?;
        map.serialize_entry("type", question_type)?;
        map.serialize_entry("instructions", &question.instructions)?;
        match &question.kind {
            QuestionKind::YesNo {
                when_true,
                when_false,
            } => {
                let mut criteria = Vec::new();
                if let Some(description) = when_true {
                    criteria.push(("true".to_owned(), Value::String(description.clone())));
                }
                if let Some(description) = when_false {
                    criteria.push(("false".to_owned(), Value::String(description.clone())));
                }
                if !criteria.is_empty() {
                    map.serialize_entry("criteria", &OrderedObject(criteria))?;
                }
            }
            QuestionKind::Choice { options } => {
                let criteria = options
                    .iter()
                    .map(|(key, description)| (key.clone(), Value::String(description.clone())))
                    .collect();
                map.serialize_entry("criteria", &OrderedObject(criteria))?;
            }
            QuestionKind::Score { levels } => {
                map.serialize_entry("criteria", levels)?;
            }
            QuestionKind::Locate => {
                map.serialize_entry("image", &0)?;
            }
        }
        map.end()
    }
}

struct WireQuestions<'a>(&'a [Question]);

impl Serialize for WireQuestions<'_> {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let mut map = serializer.serialize_map(Some(self.0.len()))?;
        for question in self.0 {
            map.serialize_entry(&question.name, &WireQuestion(question))?;
        }
        map.end()
    }
}

struct WireRequest<'a> {
    model: &'a str,
    state: Value,
    assets: Option<Value>,
    questions: &'a [Question],
}

impl Serialize for WireRequest<'_> {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let fields = if self.assets.is_some() { 4 } else { 3 };
        let mut request = serializer.serialize_struct("WireRequest", fields)?;
        request.serialize_field("model", self.model)?;
        request.serialize_field("state", &self.state)?;
        if let Some(assets) = &self.assets {
            request.serialize_field("assets", assets)?;
        }
        request.serialize_field("questions", &WireQuestions(self.questions))?;
        request.end()
    }
}

#[async_trait]
impl Decider for ValenDecider {
    fn name(&self) -> &str {
        "valen"
    }

    async fn decide(&self, request: DecisionRequest) -> Result<DecisionResponse, ModelError> {
        let started = std::time::Instant::now();
        let encoded = encode_jpeg(request.image.as_ref())?;
        let (state, assets) = match self.image_style {
            ImageStyle::Assets => (
                Value::String(format!("{}\nscreen", request.state)),
                Some(json!({
                    "screen": {
                        "type": "image",
                        "format": "jpeg",
                        "data_base64": encoded,
                    }
                })),
            ),
            ImageStyle::Messages => {
                let data_url = format!("data:image/jpeg;base64,{encoded}");
                (
                    json!({
                        "messages": [{
                            "role": "user",
                            "content": [
                                {"type": "text", "text": request.state},
                                {
                                    "type": "image_url",
                                    "image_url": {"url": data_url},
                                }
                            ],
                        }]
                    }),
                    None,
                )
            }
        };
        let wire = WireRequest {
            model: &self.model,
            state,
            assets,
            questions: &request.questions,
        };
        let body = serde_json::to_vec(&wire).map_err(|error| {
            ModelError::Transport(format!("could not serialize decision request: {error}"))
        })?;
        let mut builder = self
            .client
            .post(&self.endpoint)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(body);
        if !self.api_key.is_empty() {
            builder = builder.bearer_auth(self.api_key.expose());
        }
        let response = builder.send().await.map_err(|error| {
            transport_error(
                error,
                &self.api_key,
                &[self.base_url.as_str(), self.endpoint.as_str()],
            )
        })?;
        let status = response.status();
        let body = response.text().await.map_err(|error| {
            transport_error(
                error,
                &self.api_key,
                &[self.base_url.as_str(), self.endpoint.as_str()],
            )
        })?;
        if !status.is_success() {
            return Err(ModelError::Status {
                status: status.as_u16(),
                body: redact(
                    body,
                    &self.api_key,
                    &[self.base_url.as_str(), self.endpoint.as_str()],
                ),
            });
        }
        let value: Value = serde_json::from_str(&body)
            .map_err(|error| ModelError::BadResponse(format!("invalid JSON response: {error}")))?;
        let answers = value
            .get("answers")
            .and_then(Value::as_object)
            .ok_or_else(|| {
                let name = request
                    .questions
                    .first()
                    .map(|question| question.name.as_str())
                    .unwrap_or("unknown");
                ModelError::BadResponse(format!("question {name}: missing answers object"))
            })?;
        let mut parsed = BTreeMap::new();
        for question in &request.questions {
            let answer = answers.get(&question.name).ok_or_else(|| {
                ModelError::BadResponse(format!("question {}: missing answer", question.name))
            })?;
            parsed.insert(question.name.clone(), parse_answer(question, answer)?);
        }
        Ok(DecisionResponse {
            answers: parsed,
            usage: parse_usage(value.get("usage")),
            latency: started.elapsed(),
        })
    }
}

fn encode_jpeg(image: &RgbImage) -> Result<String, ModelError> {
    let mut bytes = Vec::new();
    JpegEncoder::new_with_quality(&mut bytes, 90)
        .encode_image(image)
        .map_err(|error| ModelError::Transport(format!("could not encode JPEG: {error}")))?;
    Ok(STANDARD.encode(bytes))
}

fn transport_error(
    error: reqwest::Error,
    key: &agent_types::config::Secret,
    urls: &[&str],
) -> ModelError {
    let error = error.without_url();
    ModelError::Transport(redact(error.to_string(), key, urls))
}

fn redact(mut text: String, key: &agent_types::config::Secret, urls: &[&str]) -> String {
    // Redact URLs first: a credential can itself occur in the configured URL.
    for url in urls {
        if !url.is_empty() {
            text = text.replace(url, "[redacted]");
            let trimmed = url.trim_end_matches('/');
            if !trimmed.is_empty() && trimmed != *url {
                text = text.replace(trimmed, "[redacted]");
            }
        }
    }
    if !key.is_empty() {
        text = text.replace(key.expose(), "[redacted]");
    }
    text
}

fn parse_answer(question: &Question, answer: &Value) -> Result<Answer, ModelError> {
    let expected = match question.kind {
        QuestionKind::YesNo { .. } => "noul",
        QuestionKind::Choice { .. } => "choice",
        QuestionKind::Score { .. } => "score",
        QuestionKind::Locate => "bbox",
    };
    if answer.get("type").and_then(Value::as_str) != Some(expected) {
        return Err(bad(question, format!("expected answer type {expected}")));
    }
    match &question.kind {
        QuestionKind::YesNo { .. } => Ok(Answer::YesNo {
            probability: probability_field(answer, "noul", question)?,
        }),
        QuestionKind::Choice { options } => parse_choice(question, answer, options),
        QuestionKind::Score { levels } => parse_score(question, answer, levels),
        QuestionKind::Locate => parse_locate(question, answer),
    }
}

fn parse_choice(
    question: &Question,
    answer: &Value,
    options: &[(String, String)],
) -> Result<Answer, ModelError> {
    let choice = answer
        .get("choice")
        .and_then(Value::as_str)
        .ok_or_else(|| bad(question, "missing or invalid choice"))?;
    if !options.iter().any(|(key, _)| key == choice) {
        return Err(bad(question, format!("choice {choice:?} is not an option")));
    }
    let values = answer
        .get("probabilities")
        .and_then(Value::as_object)
        .ok_or_else(|| bad(question, "missing or invalid probabilities"))?;
    let mut probabilities = BTreeMap::new();
    for (key, value) in values {
        let probability = value
            .as_f64()
            .filter(|number| number.is_finite())
            .ok_or_else(|| bad(question, format!("invalid probability for {key}")))?;
        if !(0.0..=1.0).contains(&probability) {
            return Err(bad(
                question,
                format!("probability for {key} is out of range"),
            ));
        }
        probabilities.insert(key.clone(), probability);
    }
    if !probabilities.contains_key(choice) {
        return Err(bad(question, "chosen option has no probability"));
    }
    let confidence = match answer.get("confidence") {
        Some(_) => probability_field(answer, "confidence", question)?,
        None => probabilities[choice],
    };
    Ok(Answer::Choice {
        choice: choice.to_owned(),
        confidence,
        probabilities,
    })
}

fn parse_score(
    question: &Question,
    answer: &Value,
    levels: &[String],
) -> Result<Answer, ModelError> {
    let score = number_field(answer, "score", question)?;
    let maximum = levels.len().saturating_sub(1) as f64;
    if levels.is_empty() || !(0.0..=maximum).contains(&score) {
        return Err(bad(question, "score is out of range"));
    }
    Ok(Answer::Score {
        score,
        confidence: probability_field(answer, "confidence", question)?,
    })
}

fn parse_locate(question: &Question, answer: &Value) -> Result<Answer, ModelError> {
    let box_values = coordinates(answer, "bbox", 4, question)?;
    let point_values = coordinates(answer, "point", 2, question)?;
    check_coordinate_scale(&box_values, question)?;
    check_coordinate_scale(&point_values, question)?;
    Ok(Answer::Locate {
        point: NormPoint::new(point_values[0], point_values[1]),
        bbox: Some(NormBox::new(
            box_values[0],
            box_values[1],
            box_values[2],
            box_values[3],
        )),
        confidence: probability_field(answer, "confidence", question)?,
    })
}

fn coordinates(
    answer: &Value,
    field: &str,
    length: usize,
    question: &Question,
) -> Result<Vec<f64>, ModelError> {
    let values = answer
        .get(field)
        .and_then(Value::as_array)
        .ok_or_else(|| bad(question, format!("missing or invalid {field}")))?;
    if values.len() != length {
        return Err(bad(question, format!("{field} has the wrong length")));
    }
    values
        .iter()
        .map(|value| {
            value
                .as_f64()
                .filter(|number| number.is_finite())
                .ok_or_else(|| bad(question, format!("invalid coordinate in {field}")))
        })
        .collect()
}

fn check_coordinate_scale(values: &[f64], question: &Question) -> Result<(), ModelError> {
    if values.iter().any(|value| *value > 1.5) {
        return Err(bad(
            question,
            "coordinates use the wrong scale; expected normalized 0-1 values",
        ));
    }
    if values.iter().any(|value| *value < 0.0) {
        return Err(bad(question, "coordinate is out of range"));
    }
    // NormPoint and NormBox deliberately clamp small floating-point overshoots.
    Ok(())
}

fn number_field(answer: &Value, field: &str, question: &Question) -> Result<f64, ModelError> {
    answer
        .get(field)
        .and_then(Value::as_f64)
        .filter(|number| number.is_finite())
        .ok_or_else(|| bad(question, format!("missing or invalid {field}")))
}

fn probability_field(answer: &Value, field: &str, question: &Question) -> Result<f64, ModelError> {
    let value = number_field(answer, field, question)?;
    if (0.0..=1.0).contains(&value) {
        Ok(value)
    } else {
        Err(bad(question, format!("{field} is out of range")))
    }
}

fn bad(question: &Question, detail: impl Into<String>) -> ModelError {
    ModelError::BadResponse(format!("question {}: {}", question.name, detail.into()))
}

fn parse_usage(value: Option<&Value>) -> Usage {
    let input = token_count(value, "input_tokens", "prompt_tokens");
    let output = token_count(value, "output_tokens", "completion_tokens");
    let cached = value
        .and_then(|usage| usage.get("cached_tokens"))
        .and_then(Value::as_u64)
        .or_else(|| {
            value
                .and_then(|usage| usage.get("prompt_tokens_details"))
                .and_then(|details| details.get("cached_tokens"))
                .and_then(Value::as_u64)
        })
        .and_then(to_u32)
        .unwrap_or(0);
    Usage {
        prompt_tokens: input,
        completion_tokens: output,
        cached_tokens: cached,
    }
}

fn token_count(value: Option<&Value>, primary: &str, alternate: &str) -> u32 {
    value
        .and_then(|usage| usage.get(primary))
        .and_then(Value::as_u64)
        .or_else(|| {
            value
                .and_then(|usage| usage.get(alternate))
                .and_then(Value::as_u64)
        })
        .and_then(to_u32)
        .unwrap_or(0)
}

fn to_u32(value: u64) -> Option<u32> {
    u32::try_from(value).ok()
}
