use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, Instant};

use agent_types::config::{Config, PlannerConfig};
use agent_types::{
    Answer, ChatModel, ChatPart, ChatRequest, ChatResponse, Decider, DecisionRequest, ModelError,
    Question, QuestionKind,
};
use model_clients::chat_decider::ChatDecider;
use serde_json::{Map, Value, json};

use super::data::Target;
use super::image::ImageSource;
use super::model::{BatchOutput, question_name, redact, usage_from_json};

const IMAGE_PREFIX: &str = "grounding-image:";

/// Both model servers are shared, so 429s are expected. Retry with backoff;
/// the sleep is not counted in the request latency.
const RETRY_LIMIT: u32 = 6;
const RETRY_BASE_DELAY: Duration = Duration::from_secs(1);
const RETRY_MAX_DELAY: Duration = Duration::from_secs(32);
/// A server-sent Retry-After larger than this is treated as the backoff cap.
const RETRY_AFTER_CAP: Duration = Duration::from_secs(120);

/// Why one HTTP attempt ended.
#[derive(Debug)]
enum Attempt {
    /// HTTP 429; the optional value is the server's Retry-After hint.
    RateLimited {
        after: Option<Duration>,
        error: ModelError,
    },
    /// Any other failure; retrying this attempt will not help.
    Failed(ModelError),
}

#[derive(Debug)]
pub(crate) struct ChatGrounder {
    decider: ChatDecider,
    config: PlannerConfig,
}

impl ChatGrounder {
    pub fn new(config: &Config, model: &str) -> anyhow::Result<Self> {
        let mut planner = config.planner.clone();
        planner.model = model.to_owned();
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(planner.timeout_secs))
            .build()
            .map_err(|error| anyhow::anyhow!("could not build chat client: {error}"))?;
        let adapter = ChatAdapter {
            config: planner.clone(),
            client,
        };
        Ok(Self {
            decider: ChatDecider::new(Arc::new(adapter)),
            config: planner,
        })
    }

    pub async fn locate(
        &self,
        source: &ImageSource,
        targets: &[Target],
    ) -> Result<BatchOutput, String> {
        let questions = targets
            .iter()
            .enumerate()
            .map(|(index, target)| Question {
                name: question_name(index),
                instructions: target.label.clone(),
                kind: QuestionKind::Locate,
            })
            .collect();
        let request = DecisionRequest {
            // ChatAdapter replaces this placeholder with the captured PNG data URL.
            image: Default::default(),
            state: format!("{IMAGE_PREFIX}{}", source.png_data_url()),
            questions,
        };
        let response = self.decider.decide(request).await.map_err(|error| {
            redact(
                error.to_string(),
                self.config.api_key.expose(),
                &self.config.base_url,
            )
        })?;
        let mut points = Vec::with_capacity(targets.len());
        let mut confidence = Vec::with_capacity(targets.len());
        for index in 0..targets.len() {
            let name = question_name(index);
            match response.answers.get(&name) {
                Some(Answer::Locate {
                    point,
                    confidence: value,
                    ..
                }) => {
                    points.push(*point);
                    confidence.push(*value);
                }
                _ => return Err(format!("question {name}: missing Locate answer")),
            }
        }
        Ok(BatchOutput {
            points,
            confidence,
            latency: response.latency,
            usage: response.usage,
        })
    }
}

#[derive(Debug)]
struct ChatAdapter {
    config: PlannerConfig,
    client: reqwest::Client,
}

impl ChatModel for ChatAdapter {
    fn name(&self) -> &str {
        &self.config.model
    }

    fn complete<'life0, 'async_trait>(
        &'life0 self,
        request: ChatRequest,
    ) -> Pin<Box<dyn Future<Output = Result<ChatResponse, ModelError>> + Send + 'async_trait>>
    where
        'life0: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async move { self.complete_inner(request).await })
    }
}

impl ChatAdapter {
    async fn complete_inner(&self, request: ChatRequest) -> Result<ChatResponse, ModelError> {
        let ChatRequest {
            turns,
            schema,
            effort,
            max_tokens,
        } = request;
        let has_schema = schema.is_some();
        let image_url = find_image_url(&turns)
            .ok_or_else(|| ModelError::Unsupported("grounding image data URL is missing".into()))?;
        let messages = make_messages(turns, &image_url);
        let mut body = Map::new();
        body.insert("model".into(), json!(self.config.model));
        body.insert("messages".into(), Value::Array(messages));
        body.insert("max_tokens".into(), json!(max_tokens));
        body.insert("temperature".into(), json!(self.config.temperature));
        body.insert("top_p".into(), json!(self.config.top_p));
        if let Some(min_p) = self.config.min_p {
            body.insert("min_p".into(), json!(min_p));
        }
        body.insert("reasoning_effort".into(), json!(effort));
        body.insert("stream".into(), json!(false));
        if let Some((name, schema)) = schema {
            body.insert(
                "response_format".into(),
                json!({
                    "type": "json_schema",
                    "json_schema": {"name": name, "strict": true, "schema": schema},
                }),
            );
        }
        self.send(body, has_schema).await
    }

    async fn send(
        &self,
        body: Map<String, Value>,
        has_schema: bool,
    ) -> Result<ChatResponse, ModelError> {
        let mut attempt = 0;
        loop {
            match self.send_once(&body, has_schema).await {
                Ok(response) => return Ok(response),
                Err(Attempt::Failed(error)) => return Err(error),
                Err(Attempt::RateLimited { after, error }) => {
                    if attempt >= RETRY_LIMIT {
                        return Err(error);
                    }
                    let delay = after.unwrap_or_else(|| retry_delay(attempt));
                    tracing::warn!(
                        attempt = attempt + 1,
                        delay_ms = delay.as_millis() as u64,
                        "grounding request was rate limited; retrying"
                    );
                    tokio::time::sleep(delay).await;
                    attempt += 1;
                }
            }
        }
    }

    async fn send_once(
        &self,
        body: &Map<String, Value>,
        has_schema: bool,
    ) -> Result<ChatResponse, Attempt> {
        let endpoint = format!(
            "{}/chat/completions",
            self.config.base_url.trim_end_matches('/')
        );
        // Timing is per attempt, so retry backoff never counts as latency.
        let started = Instant::now();
        let mut request = self.client.post(endpoint).json(body);
        if !self.config.api_key.is_empty() {
            request = request.bearer_auth(self.config.api_key.expose());
        }
        let response = request.send().await.map_err(|error| {
            Attempt::Failed(ModelError::Transport(
                self.error_text(error.without_url().to_string()),
            ))
        })?;
        let retry_after = response
            .headers()
            .get("retry-after")
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.trim().parse::<f64>().ok())
            .filter(|seconds| seconds.is_finite() && *seconds >= 0.0)
            .map(|seconds| Duration::from_secs_f64(seconds).min(RETRY_AFTER_CAP));
        let status = response.status();
        let bytes = response.bytes().await.map_err(|error| {
            Attempt::Failed(ModelError::Transport(
                self.error_text(error.without_url().to_string()),
            ))
        })?;
        if !status.is_success() {
            let body = String::from_utf8_lossy(&bytes);
            let error = ModelError::Status {
                status: status.as_u16(),
                body: self.error_text(body.chars().take(300).collect()),
            };
            if status.as_u16() == 429 {
                return Err(Attempt::RateLimited {
                    after: retry_after,
                    error,
                });
            }
            return Err(Attempt::Failed(error));
        }
        let value: Value = serde_json::from_slice(&bytes).map_err(|error| {
            Attempt::Failed(ModelError::BadResponse(format!(
                "invalid JSON response: {error}"
            )))
        })?;
        let text = value
            .pointer("/choices/0/message/content")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                Attempt::Failed(ModelError::BadResponse(
                    "response has no message content".into(),
                ))
            })?
            .to_owned();
        let parsed = if has_schema {
            Some(serde_json::from_str(&text).map_err(|error| {
                Attempt::Failed(ModelError::BadResponse(format!(
                    "invalid decision JSON: {error}"
                )))
            })?)
        } else {
            None
        };
        Ok(ChatResponse {
            text,
            json: parsed,
            usage: usage_from_json(&value),
            latency: started.elapsed(),
        })
    }

    fn error_text(&self, text: String) -> String {
        redact(text, self.config.api_key.expose(), &self.config.base_url)
    }
}

/// Exponential backoff for attempt `attempt` (0-based): 1s, 2s, 4s, 8s, 16s, 32s.
fn retry_delay(attempt: u32) -> Duration {
    let factor = 1u32 << attempt.min(16);
    RETRY_BASE_DELAY.saturating_mul(factor).min(RETRY_MAX_DELAY)
}

fn find_image_url(turns: &[agent_types::ChatTurn]) -> Option<String> {
    turns.iter().find_map(|turn| {
        turn.parts.iter().find_map(|part| match part {
            ChatPart::Text(text) => text.strip_prefix(IMAGE_PREFIX).map(str::to_owned),
            ChatPart::Image(_) => None,
        })
    })
}

fn make_messages(turns: Vec<agent_types::ChatTurn>, image_url: &str) -> Vec<Value> {
    turns
        .into_iter()
        .map(|turn| {
            let mut content = Vec::new();
            for part in turn.parts {
                match part {
                    ChatPart::Text(text) if text.starts_with(IMAGE_PREFIX) => {}
                    ChatPart::Text(text) => content.push(json!({"type": "text", "text": text})),
                    ChatPart::Image(_) => content.push(json!({
                        "type": "image_url",
                        "image_url": {"url": image_url},
                    })),
                }
            }
            json!({"role": turn.role, "content": content})
        })
        .collect()
}
