//! OpenAI-compatible chat client used by the planner.

use std::{
    fmt,
    sync::Arc,
    time::{Duration, Instant},
};

use agent_types::{
    ChatModel, ChatPart, ChatRequest, ChatResponse, ChatTurn, ModelError, Usage,
    config::{PlannerConfig, Secret},
};
use async_trait::async_trait;
use futures_util::future::join_all;
use image::RgbImage;
use reqwest::{Method, StatusCode, header::HeaderMap};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use tokio::task::spawn_blocking;

use crate::encode::scaled_jpeg_data_url;
use image_memory::ImageMemory;

mod image_memory;
mod stream;

const MAX_ATTEMPTS: usize = 3;
const MAX_RETRY_AFTER: Duration = Duration::from_secs(10);

/// A client for an OpenAI-compatible planner endpoint.
#[derive(Clone)]
pub struct ChatClient {
    client: reqwest::Client,
    base_url: String,
    model: String,
    api_key: Secret,
    temperature: f64,
    top_p: f64,
    min_p: Option<f64>,
    /// How long a streaming answer may go without a chunk before the stream
    /// counts as stalled. See `stream`.
    stall_timeout: Duration,
    /// The encoded pictures this client remembers, so a growing conversation
    /// does not encode the same picture again. Clones share one list.
    image_memory: Arc<ImageMemory>,
    /// How large pictures are sent, as a share of their width and height.
    image_scale: f64,
}

impl fmt::Debug for ChatClient {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ChatClient")
            .field("model", &self.model)
            .field("api_key", &self.api_key)
            .finish_non_exhaustive()
    }
}

#[derive(Debug)]
struct HttpResponse {
    body: Vec<u8>,
    latency: Duration,
}

#[derive(Debug, Deserialize)]
struct CompletionResponse {
    choices: Vec<Choice>,
    #[serde(default)]
    usage: UsageResponse,
}

#[derive(Debug, Deserialize)]
struct Choice {
    message: Message,
    #[serde(default)]
    finish_reason: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Message {
    content: String,
}

#[derive(Debug, Default, Deserialize)]
struct UsageResponse {
    #[serde(default)]
    prompt_tokens: u32,
    #[serde(default)]
    completion_tokens: u32,
    #[serde(default)]
    prompt_tokens_details: Option<PromptTokensDetails>,
}

#[derive(Debug, Deserialize)]
struct PromptTokensDetails {
    #[serde(default)]
    cached_tokens: Option<u32>,
}

impl UsageResponse {
    fn into_usage(self) -> Usage {
        Usage {
            prompt_tokens: self.prompt_tokens,
            completion_tokens: self.completion_tokens,
            cached_tokens: self
                .prompt_tokens_details
                .and_then(|details| details.cached_tokens)
                .unwrap_or_default(),
        }
    }
}

#[derive(Debug, Deserialize)]
struct ModelsResponse {
    data: Vec<ModelInfo>,
}

#[derive(Debug, Deserialize)]
struct ModelInfo {
    id: String,
}

impl ChatClient {
    /// Build a client from the planner configuration.
    ///
    /// # Errors
    /// Returns an error if the HTTP client cannot be constructed or the
    /// picture scale lies outside 0.25 to 1.0.
    pub fn new(config: &PlannerConfig) -> Result<Self, ModelError> {
        if !(0.25..=1.0).contains(&config.image_scale) {
            return Err(ModelError::Unsupported(format!(
                "[planner] image_scale is {}; expected 0.25 to 1.0",
                config.image_scale
            )));
        }
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(config.timeout_secs))
            .build()
            .map_err(|error| {
                ModelError::Transport(redact(
                    &error.without_url().to_string(),
                    config.api_key.expose(),
                    &config.base_url,
                ))
            })?;
        Ok(Self {
            client,
            base_url: config.base_url.clone(),
            model: config.model.clone(),
            api_key: config.api_key.clone(),
            temperature: config.temperature,
            top_p: config.top_p,
            min_p: config.min_p,
            stall_timeout: stream::DEFAULT_STALL_TIMEOUT,
            image_memory: Arc::new(ImageMemory::default()),
            image_scale: config.image_scale,
        })
    }

    /// Override how long a streaming answer may go without a chunk before it
    /// counts as stalled. The tests use a short value to exercise the stall
    /// path without waiting a minute.
    #[must_use]
    pub fn with_stall_timeout(mut self, timeout: Duration) -> Self {
        self.stall_timeout = timeout;
        self
    }

    /// List model IDs advertised by the planner server.
    ///
    /// # Errors
    /// Returns transport, HTTP, or response-shape errors.
    pub async fn list_models(&self) -> Result<Vec<String>, ModelError> {
        let response = self.send(Method::GET, "/models", None).await?;
        let body = String::from_utf8_lossy(&response.body);
        let models: ModelsResponse = serde_json::from_str(&body)
            .map_err(|_| ModelError::BadResponse(self.snippet(&body, 200)))?;
        Ok(models.data.into_iter().map(|model| model.id).collect())
    }

    fn endpoint(&self, path: &str) -> String {
        format!(
            "{}/{}",
            self.base_url.trim_end_matches('/'),
            path.trim_start_matches('/')
        )
    }

    fn transport_error(&self, error: reqwest::Error) -> ModelError {
        ModelError::Transport(self.redact(&error.without_url().to_string()))
    }

    fn redact(&self, text: &str) -> String {
        redact(text, self.api_key.expose(), &self.base_url)
    }

    fn snippet(&self, text: &str, limit: usize) -> String {
        self.redact(text).trim().chars().take(limit).collect()
    }

    async fn send(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<HttpResponse, ModelError> {
        for attempt in 0..MAX_ATTEMPTS {
            let started = Instant::now();
            let mut request = self.client.request(method.clone(), self.endpoint(path));
            if !self.api_key.is_empty() {
                request = request.bearer_auth(self.api_key.expose());
            }
            if let Some(body) = body {
                request = request.json(body);
            }

            let response = match request.send().await {
                Ok(response) => response,
                Err(error) => {
                    let error = self.transport_error(error);
                    if attempt + 1 < MAX_ATTEMPTS {
                        tokio::time::sleep(retry_delay(attempt, None)).await;
                        continue;
                    }
                    return Err(error);
                }
            };
            let status = response.status();
            let retry_after = retry_after(response.headers());
            let response_body = match response.bytes().await {
                Ok(body) => body,
                Err(error) => {
                    let retryable =
                        !status.is_client_error() || status == StatusCode::TOO_MANY_REQUESTS;
                    if attempt + 1 < MAX_ATTEMPTS && retryable {
                        tokio::time::sleep(retry_delay(attempt, retry_after)).await;
                        continue;
                    }
                    return Err(self.transport_error(error));
                }
            };

            if !status.is_success() {
                let error = ModelError::Status {
                    status: status.as_u16(),
                    body: self.snippet(&String::from_utf8_lossy(&response_body), 300),
                };
                if attempt + 1 < MAX_ATTEMPTS && retryable_status(status) {
                    tokio::time::sleep(retry_delay(attempt, retry_after)).await;
                    continue;
                }
                return Err(error);
            }
            return Ok(HttpResponse {
                body: response_body.to_vec(),
                latency: started.elapsed(),
            });
        }
        Err(ModelError::Transport("request attempt loop ended".into()))
    }

    async fn make_body(&self, request: &ChatRequest, stream: bool) -> Result<Value, ModelError> {
        let messages = self.make_messages(&request.turns).await?;
        let mut body = Map::new();
        body.insert("model".into(), json!(self.model.as_str()));
        body.insert("messages".into(), Value::Array(messages));
        body.insert("max_tokens".into(), json!(request.max_tokens));
        body.insert("temperature".into(), json!(self.temperature));
        body.insert("top_p".into(), json!(self.top_p));
        if let Some(min_p) = self.min_p {
            body.insert("min_p".into(), json!(min_p));
        }
        body.insert("reasoning_effort".into(), json!(request.effort));
        body.insert("stream".into(), json!(stream));
        if stream {
            // Ask the server to report token usage in the final stream chunk.
            body.insert("stream_options".into(), json!({"include_usage": true}));
        }
        if let Some((name, schema)) = &request.schema {
            body.insert(
                "response_format".into(),
                json!({
                    "type": "json_schema",
                    "json_schema": {
                        "name": name,
                        "strict": true,
                        "schema": schema,
                    }
                }),
            );
        }
        Ok(Value::Object(body))
    }

    async fn make_messages(&self, turns: &[ChatTurn]) -> Result<Vec<Value>, ModelError> {
        let mut messages = Vec::with_capacity(turns.len());
        for turn in turns {
            let content = match turn.parts.as_slice() {
                [ChatPart::Text(text)] => Value::String(text.clone()),
                parts => Value::Array(self.make_content(parts).await?),
            };
            messages.push(json!({"role": turn.role, "content": content}));
        }
        Ok(messages)
    }

    async fn make_content(&self, parts: &[ChatPart]) -> Result<Vec<Value>, ModelError> {
        // Text and remembered pictures are ready at once. Pictures that are
        // not in the memory yet are encoded together, so one request does
        // not pay for every new picture one after the other. Each encoded
        // URL goes back into the slot its picture kept, so the parts stay
        // in their order.
        let mut content: Vec<Value> = Vec::with_capacity(parts.len());
        let mut pending: Vec<(Arc<RgbImage>, usize)> = Vec::new();
        for part in parts {
            match part {
                ChatPart::Text(text) => {
                    content.push(json!({"type": "text", "text": text}));
                }
                ChatPart::Image(image) => {
                    let image = Arc::clone(image);
                    // A picture this client encoded before keeps its data
                    // URL for as long as the picture itself is alive.
                    if let Some(url) = self.image_memory.get(&image) {
                        content.push(image_url(&url));
                    } else {
                        pending.push((image, content.len()));
                        // A placeholder keeps the slot until the URL arrives.
                        content.push(Value::Null);
                    }
                }
            }
        }
        if pending.is_empty() {
            return Ok(content);
        }
        // The memory lock is never held across the await below: two calls
        // that encode the same picture at the same time are allowed and the
        // result is the same.
        #[cfg(test)]
        for _ in &pending {
            self.image_memory.note_encode();
        }
        let scale = self.image_scale;
        let encoded = join_all(pending.iter().map(|(image, _)| {
            let image = Arc::clone(image);
            spawn_blocking(move || scaled_jpeg_data_url(image.as_ref(), scale, 90))
        }))
        .await;
        for ((image, slot), result) in pending.into_iter().zip(encoded) {
            let data_url = match result {
                Ok(Ok(url)) => url,
                Ok(Err(error)) => return Err(error),
                Err(error) => {
                    return Err(ModelError::Unsupported(format!(
                        "image encoding task failed: {error}"
                    )));
                }
            };
            let url: Arc<str> = data_url.into();
            self.image_memory.put(&image, Arc::clone(&url));
            content[slot] = image_url(&url);
        }
        Ok(content)
    }

    fn parse_response(
        &self,
        response: HttpResponse,
        has_schema: bool,
    ) -> Result<ChatResponse, ModelError> {
        let body = String::from_utf8_lossy(&response.body);
        let CompletionResponse { choices, usage } = serde_json::from_str(&body)
            .map_err(|_| ModelError::BadResponse(self.snippet(&body, 200)))?;
        let choice = choices
            .first()
            .ok_or_else(|| ModelError::BadResponse(self.snippet(&body, 200)))?;
        let text = choice.message.content.clone();
        let finish_reason = choice.finish_reason.clone();
        let json = if has_schema {
            Some(self.parse_json(&text, finish_reason.as_deref())?)
        } else {
            None
        };
        Ok(ChatResponse {
            text,
            json,
            usage: usage.into_usage(),
            latency: response.latency,
        })
    }

    fn parse_json(&self, content: &str, finish_reason: Option<&str>) -> Result<Value, ModelError> {
        if let Ok(value) = serde_json::from_str(content) {
            return Ok(value);
        }
        if let Some(value) = extract_json(content) {
            return Ok(value);
        }
        let snippet = self.snippet(content, 200);
        if finish_reason == Some("length") {
            Err(ModelError::BadResponse(format!(
                "answer was cut off: {snippet}"
            )))
        } else {
            Err(ModelError::BadResponse(snippet))
        }
    }
}

#[async_trait]
impl ChatModel for ChatClient {
    fn name(&self) -> &str {
        &self.model
    }

    async fn complete(&self, request: ChatRequest) -> Result<ChatResponse, ModelError> {
        let has_schema = request.schema.is_some();
        let body = self.make_body(&request, false).await?;
        let response = self
            .send(Method::POST, "/chat/completions", Some(&body))
            .await?;
        self.parse_response(response, has_schema)
    }

    async fn complete_streaming(
        &self,
        request: ChatRequest,
        partial: tokio::sync::watch::Sender<String>,
    ) -> Result<ChatResponse, ModelError> {
        stream::stream_complete(self, request, partial).await
    }
}

/// One picture as an `image_url` content part.
fn image_url(data_url: &str) -> Value {
    json!({
        "type": "image_url",
        "image_url": {"url": data_url},
    })
}

fn redact(text: &str, api_key: &str, base_url: &str) -> String {
    let mut result = text.to_string();
    if !base_url.is_empty() {
        result = result.replace(base_url, "[redacted]");
        let trimmed = base_url.trim_end_matches('/');
        if !trimmed.is_empty() && trimmed != base_url {
            result = result.replace(trimmed, "[redacted]");
        }
    }
    if !api_key.is_empty() {
        result = result.replace(api_key, "[redacted]");
    }
    result
}

fn retryable_status(status: StatusCode) -> bool {
    matches!(
        status,
        StatusCode::TOO_MANY_REQUESTS
            | StatusCode::BAD_GATEWAY
            | StatusCode::SERVICE_UNAVAILABLE
            | StatusCode::GATEWAY_TIMEOUT
    )
}

fn retry_after(headers: &HeaderMap) -> Option<Duration> {
    let value = headers.get(reqwest::header::RETRY_AFTER)?.to_str().ok()?;
    let seconds = value.trim().parse::<u64>().ok()?;
    Some(Duration::from_secs(seconds).min(MAX_RETRY_AFTER))
}

fn retry_delay(attempt: usize, retry_after: Option<Duration>) -> Duration {
    retry_after.unwrap_or_else(|| {
        if attempt == 0 {
            Duration::from_millis(500)
        } else {
            Duration::from_secs(2)
        }
    })
}

/// Find a JSON object in prose, ignoring braces and escapes inside strings.
fn extract_json(text: &str) -> Option<Value> {
    let mut search_start = 0;
    while let Some(relative) = text.get(search_start..)?.find('{') {
        let start = search_start + relative;
        let Some(end) = balanced_object_end(text, start) else {
            search_start = start + 1;
            continue;
        };
        if let Ok(value) = serde_json::from_str(&text[start..end]) {
            return Some(value);
        }
        search_start = end;
    }
    None
}

fn balanced_object_end(text: &str, start: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    for (offset, byte) in bytes.get(start..)?.iter().copied().enumerate() {
        if in_string {
            if escaped {
                escaped = false;
            } else {
                match byte {
                    b'\\' => escaped = true,
                    b'"' => in_string = false,
                    _ => {}
                }
            }
            continue;
        }
        match byte {
            b'"' => in_string = true,
            b'{' => depth += 1,
            b'}' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(start + offset + 1);
                }
            }
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use agent_types::{ChatRole, Effort};
    use image::{Rgb, RgbImage};

    use super::*;
    use crate::encode::jpeg_data_url;

    fn picture(color: Rgb<u8>) -> Arc<RgbImage> {
        Arc::new(RgbImage::from_pixel(2, 2, color))
    }

    fn client() -> ChatClient {
        let config = PlannerConfig {
            base_url: "http://127.0.0.1:1/v1".into(),
            model: "test-model".into(),
            api_key: Secret::from("test-only-secret".to_string()),
            ..PlannerConfig::default()
        };
        ChatClient::new(&config).unwrap()
    }

    fn picture_request(parts: Vec<ChatPart>) -> ChatRequest {
        ChatRequest {
            turns: vec![ChatTurn {
                role: ChatRole::User,
                parts,
            }],
            schema: None,
            effort: Effort::Low,
            max_tokens: 10,
        }
    }

    #[tokio::test]
    async fn the_same_picture_is_encoded_only_once() {
        let client = client();
        let image = picture(Rgb([9, 8, 7]));
        let request = picture_request(vec![
            ChatPart::Text("look".into()),
            ChatPart::Image(Arc::clone(&image)),
        ]);
        client.make_body(&request, false).await.unwrap();
        assert_eq!(client.image_memory.encode_count(), 1);
        // The second call sends the same picture again; it must come from
        // the memory, not from a new encoding.
        client.make_body(&request, false).await.unwrap();
        assert_eq!(client.image_memory.encode_count(), 1);
    }

    #[tokio::test]
    async fn an_equal_picture_in_another_arc_is_encoded_by_itself() {
        let client = client();
        // Same pixels, two different allocations: the memory must not match
        // the second picture onto the first entry.
        let first = picture_request(vec![ChatPart::Image(picture(Rgb([9, 8, 7])))]);
        let second = picture_request(vec![ChatPart::Image(picture(Rgb([9, 8, 7])))]);
        client.make_body(&first, false).await.unwrap();
        client.make_body(&second, false).await.unwrap();
        assert_eq!(client.image_memory.encode_count(), 2);
    }

    #[tokio::test]
    async fn the_entry_disappears_when_the_picture_is_dropped() {
        let client = client();
        let image = picture(Rgb([9, 8, 7]));
        client
            .make_body(
                &picture_request(vec![ChatPart::Image(Arc::clone(&image))]),
                false,
            )
            .await
            .unwrap();
        assert_eq!(client.image_memory.live_count(), 1);
        drop(image);
        // The dead entry is thrown out on the next use of the list, and the
        // next equal picture is encoded by itself again.
        assert_eq!(client.image_memory.live_count(), 0);
        client
            .make_body(
                &picture_request(vec![ChatPart::Image(picture(Rgb([9, 8, 7])))]),
                false,
            )
            .await
            .unwrap();
        assert_eq!(client.image_memory.encode_count(), 2);
    }

    #[tokio::test]
    async fn pictures_are_sent_at_the_chosen_scale() {
        let config = PlannerConfig {
            image_scale: 0.5,
            ..PlannerConfig::default()
        };
        let client = ChatClient::new(&config).unwrap();
        let image = Arc::new(RgbImage::from_pixel(40, 20, Rgb([9, 8, 7])));
        let request = picture_request(vec![ChatPart::Image(Arc::clone(&image))]);
        let body = client.make_body(&request, false).await.unwrap();
        // A plain picture stays plain when it shrinks, so the bytes are
        // those of the same colour at half the width and height.
        let half = RgbImage::from_pixel(20, 10, Rgb([9, 8, 7]));
        assert_eq!(
            body["messages"][0]["content"][0]["image_url"]["url"],
            jpeg_data_url(&half, 90).unwrap()
        );
    }

    #[test]
    fn a_scale_out_of_range_is_refused() {
        for image_scale in [0.0, 0.2, 1.5, f64::NAN] {
            let config = PlannerConfig {
                image_scale,
                ..PlannerConfig::default()
            };
            assert!(ChatClient::new(&config).is_err(), "{image_scale}");
        }
    }

    #[tokio::test]
    async fn the_order_of_pictures_and_texts_stays() {
        let client = client();
        let first = picture(Rgb([9, 8, 7]));
        let second = picture(Rgb([1, 2, 3]));
        let request = picture_request(vec![
            ChatPart::Text("a".into()),
            ChatPart::Image(Arc::clone(&first)),
            ChatPart::Text("b".into()),
            ChatPart::Image(Arc::clone(&second)),
        ]);
        let body = client.make_body(&request, false).await.unwrap();
        let content = body["messages"][0]["content"].as_array().unwrap();
        assert_eq!(content.len(), 4);
        assert_eq!(content[0]["text"], "a");
        assert_eq!(content[2]["text"], "b");
        // The two pictures sit in their own slots, in their own order.
        assert_eq!(
            content[1]["image_url"]["url"],
            jpeg_data_url(first.as_ref(), 90).unwrap()
        );
        assert_eq!(
            content[3]["image_url"]["url"],
            jpeg_data_url(second.as_ref(), 90).unwrap()
        );
        assert_eq!(client.image_memory.encode_count(), 2);
    }

    #[tokio::test]
    async fn streaming_calls_use_the_memory_too() {
        let client = client();
        let image = picture(Rgb([9, 8, 7]));
        let request = picture_request(vec![ChatPart::Image(Arc::clone(&image))]);
        client.make_body(&request, true).await.unwrap();
        client.make_body(&request, true).await.unwrap();
        assert_eq!(client.image_memory.encode_count(), 1);
    }

    #[tokio::test]
    async fn clones_share_the_memory() {
        let client = client();
        let clone = client.clone();
        let image = picture(Rgb([9, 8, 7]));
        client
            .make_body(
                &picture_request(vec![ChatPart::Image(Arc::clone(&image))]),
                false,
            )
            .await
            .unwrap();
        clone
            .make_body(
                &picture_request(vec![ChatPart::Image(Arc::clone(&image))]),
                false,
            )
            .await
            .unwrap();
        assert_eq!(clone.image_memory.encode_count(), 1);
    }
}
