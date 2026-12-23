//! Client for Valen's batched SystemOne decision endpoint.
//!
//! The deployed server is vLLM with the Valen plugin (commit
//! 35f673ac0ea571953fdc3bbc75348cf24392f958, `serving/vllm`). Its request
//! model forbids unknown fields, so the hosted API's `assets` form is
//! rejected with HTTP 400 "Extra inputs are not permitted"; images go in the
//! top-level `images` list or as `image_url` parts of a `state.messages`
//! object. Answers are keyed by question ID and carry `type` plus the fields
//! [`parse_answer`] expects: noul probabilities, choice/score probabilities,
//! and for Locate a normalized `bbox` and `point` (fractions of the original
//! image, server-side rounded to four decimals) with a `confidence` that is
//! the attention mass of image tokens centred inside the box (0..=1, often
//! well below 1 for small targets).
//!
//! Deployment limits, measured against the live server on 2026-12-23:
//! the context is 8192 tokens with two sequences; images over 1,638,400
//! pixels are resized down to at most 1600 image tokens (patch size 16,
//! merge size 2), so the image alone cannot exhaust the context. A 1280x800
//! screenshot with the five split-decision questions costs 1479 prompt
//! tokens; the largest screenshot that needs no resizing is 1,638,400
//! pixels (for example 1600x1024). The hard per-image limits are 32
//! megapixels and 24 MiB encoded, checked before sending.

use std::{collections::BTreeMap, fmt, time::Duration};

use async_trait::async_trait;
use serde::ser::{Serialize, SerializeMap, SerializeStruct, Serializer};
use serde_json::{Value, json};

use agent_types::{
    Answer, Decider, DecisionRequest, DecisionResponse, ModelError, Question, QuestionKind, Usage,
    config::DeciderConfig,
    geometry::{NormBox, NormPoint},
};

use crate::encode::jpeg_data_url;

/// Server-side image limits of the deployed Valen (plugin `read_image`).
/// Encoded means the whole `data:` URL string, as the server measures it.
const MAX_IMAGE_PIXELS: u64 = 32_000_000;
const MAX_ENCODED_URL_CHARS: usize = 24 * 1024 * 1024;

/// The two image representations the deployed SystemOne server accepts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ImageStyle {
    /// One entry in the top-level `images` list; `state` stays plain text
    /// and the image is compiled ahead of it. The official Valen smoke test
    /// sends this form, so it is the default.
    #[default]
    Images,
    /// A data URL in a user message's `image_url` content part of a
    /// `state.messages` object.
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
            image_style: ImageStyle::default(),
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
    images: Option<Value>,
    questions: &'a [Question],
}

impl Serialize for WireRequest<'_> {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let fields = if self.images.is_some() { 4 } else { 3 };
        let mut request = serializer.serialize_struct("WireRequest", fields)?;
        request.serialize_field("model", self.model)?;
        request.serialize_field("state", &self.state)?;
        if let Some(images) = &self.images {
            request.serialize_field("images", images)?;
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
        ensure_pixel_count(request.image.width(), request.image.height())?;
        let data_url = jpeg_data_url(request.image.as_ref(), 90)?;
        ensure_encoded_size(data_url.len())?;
        let (state, images) = match self.image_style {
            ImageStyle::Images => (
                Value::String(request.state.clone()),
                Some(json!([{"url": data_url}])),
            ),
            ImageStyle::Messages => (
                json!({
                    "messages": [{
                        "role": "user",
                        "content": [
                            {"type": "text", "text": request.state},
                            {"type": "image_url", "image_url": {"url": data_url}},
                        ],
                    }]
                }),
                None,
            ),
        };
        let wire = WireRequest {
            model: &self.model,
            state,
            images,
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

fn ensure_pixel_count(width: u32, height: u32) -> Result<(), ModelError> {
    let pixels = u64::from(width) * u64::from(height);
    if pixels > MAX_IMAGE_PIXELS {
        return Err(ModelError::Unsupported(format!(
            "screenshot is {width}x{height} ({pixels} pixels); the Valen server rejects images over 32 megapixels; downscale the screenshot"
        )));
    }
    Ok(())
}

fn ensure_encoded_size(encoded_url_chars: usize) -> Result<(), ModelError> {
    if encoded_url_chars > MAX_ENCODED_URL_CHARS {
        return Err(ModelError::Unsupported(format!(
            "encoded screenshot is {:.1} MiB; the Valen server rejects images over 24 MiB; downscale the screenshot or lower the JPEG quality",
            encoded_url_chars as f64 / (1024.0 * 1024.0),
        )));
    }
    Ok(())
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
    // The server answers Locate with a normalized bbox and the box centre as
    // `point`, both fractions of the original image; `confidence` is the
    // attention mass of image tokens centred inside the box, so it is a
    // genuine 0..=1 value but runs low for small or faint targets.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pixel_limit_matches_the_server() {
        assert!(ensure_pixel_count(1600, 1024).is_ok()); // 1,638,400 px, the resize ceiling
        assert!(ensure_pixel_count(5664, 5664).is_err()); // 32,080,896 px > 32 MP
        let error = ensure_pixel_count(8000, 5000).unwrap_err();
        assert!(matches!(error, ModelError::Unsupported(_)));
        assert!(error.to_string().contains("megapixels"));
    }

    #[test]
    fn encoded_limit_matches_the_server() {
        assert!(ensure_encoded_size(24 * 1024 * 1024).is_ok());
        assert!(ensure_encoded_size(24 * 1024 * 1024 + 1).is_err());
        let error = ensure_encoded_size(27 * 1024 * 1024).unwrap_err();
        assert!(matches!(error, ModelError::Unsupported(_)));
        assert!(error.to_string().contains("24 MiB"));
    }

    #[test]
    fn default_style_is_the_one_the_smoke_test_uses() {
        assert_eq!(ImageStyle::default(), ImageStyle::Images);
    }
}
