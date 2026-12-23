//! Server-sent-events streaming for the planner client.
//!
//! `stream_complete` reads the `/chat/completions` SSE stream a chunk at a
//! time, pushes the answer text so far into a `watch` channel as it grows,
//! and returns the same `ChatResponse` a non-streaming `complete` would. A
//! chunk may end anywhere, including inside a UTF-8 character, so bytes are
//! buffered and only complete newline-terminated lines are parsed; `\n` never
//! occurs inside a multi-byte UTF-8 character, so splitting on it is safe.

use std::time::{Duration, Instant};

use agent_types::{ChatRequest, ChatResponse, ModelError};
use reqwest::Method;
use serde::Deserialize;
use serde_json::Value;
use tokio::sync::watch;

use super::{ChatClient, MAX_ATTEMPTS, UsageResponse, retry_after, retry_delay, retryable_status};

/// How long a stream may go without a chunk before it counts as stalled.
pub(crate) const DEFAULT_STALL_TIMEOUT: Duration = Duration::from_secs(60);

/// Why one streaming attempt ended, and whether a fresh attempt may follow.
///
/// A retry is only allowed while nothing has been sent to `partial`: once the
/// caller has seen text it may already have acted on it, and a second answer
/// would run the same action twice.
enum Failure {
    /// Do not retry: a status or an answer the server will not fix by trying
    /// again.
    Fatal(ModelError),
    /// Worth another attempt, with an optional server-requested delay.
    Retryable(ModelError, Option<Duration>),
}

#[derive(Debug, Deserialize)]
struct StreamChunk {
    #[serde(default)]
    choices: Vec<StreamChoice>,
    /// The final chunk carries the token usage; `include_usage` asks for it.
    #[serde(default)]
    usage: Option<UsageResponse>,
    /// Some servers report a mid-stream failure here instead of closing.
    #[serde(default)]
    error: Option<Value>,
}

#[derive(Debug, Deserialize)]
struct StreamChoice {
    #[serde(default)]
    delta: Option<StreamDelta>,
    #[serde(default)]
    finish_reason: Option<String>,
}

#[derive(Debug, Deserialize)]
struct StreamDelta {
    #[serde(default)]
    content: Option<String>,
    // Any other delta field, such as a reasoning trace, is ignored on
    // purpose: only `content` is the answer.
}

/// What the stream has produced so far.
#[derive(Default)]
struct Accumulator {
    text: String,
    finish_reason: Option<String>,
    usage: Option<UsageResponse>,
    /// True once the protocol terminator `[DONE]` arrived.
    saw_done: bool,
}

/// Runs one streaming planner call, retrying only while nothing has been
/// sent to `partial`.
pub(crate) async fn stream_complete(
    client: &ChatClient,
    request: ChatRequest,
    partial: watch::Sender<String>,
) -> Result<ChatResponse, ModelError> {
    let has_schema = request.schema.is_some();
    let body = client.make_body(&request, true).await?;
    let mut sent_any = false;
    for attempt in 0..MAX_ATTEMPTS {
        match stream_attempt(client, &body, has_schema, &partial, &mut sent_any).await {
            Ok(response) => return Ok(response),
            Err(Failure::Fatal(error)) => return Err(error),
            Err(Failure::Retryable(error, retry_after)) => {
                // A retry is only safe while the caller has seen no text and
                // attempts remain.
                if sent_any || attempt + 1 >= MAX_ATTEMPTS {
                    return Err(error);
                }
                tokio::time::sleep(retry_delay(attempt, retry_after)).await;
            }
        }
    }
    Err(ModelError::Transport("stream attempt loop ended".into()))
}

/// One full attempt: the HTTP request, then reading the stream to the end.
async fn stream_attempt(
    client: &ChatClient,
    body: &Value,
    has_schema: bool,
    partial: &watch::Sender<String>,
    sent_any: &mut bool,
) -> Result<ChatResponse, Failure> {
    let started = Instant::now();
    let mut response = send_stream_request(client, body).await?;
    let mut acc = Accumulator::default();
    read_stream(client, &mut response, &mut acc, partial, sent_any).await?;
    if !acc.saw_done && acc.finish_reason.is_none() {
        // The connection ended without the protocol terminator and without
        // a finish reason: the answer is truncated. Returning the text
        // collected so far would pass a partial answer off as complete,
        // and a retry is no safer once any text was sent.
        return Err(Failure::Fatal(ModelError::Transport(
            "the answer ended early".into(),
        )));
    }
    let text = std::mem::take(&mut acc.text);
    let json = if has_schema {
        Some(
            client
                .parse_json(&text, acc.finish_reason.as_deref())
                .map_err(Failure::Fatal)?,
        )
    } else {
        None
    };
    Ok(ChatResponse {
        text,
        json,
        usage: acc.usage.map(UsageResponse::into_usage).unwrap_or_default(),
        latency: started.elapsed(),
    })
}

/// Sends the streaming request and hands back the response to read, or the
/// failure. Unlike the non-streaming `send`, a successful response is returned
/// un-read so its body can be streamed chunk by chunk.
async fn send_stream_request(
    client: &ChatClient,
    body: &Value,
) -> Result<reqwest::Response, Failure> {
    let mut request = client
        .client
        .request(Method::POST, client.endpoint("/chat/completions"));
    if !client.api_key.is_empty() {
        request = request.bearer_auth(client.api_key.expose());
    }
    request = request.json(body);
    let response = match request.send().await {
        Ok(response) => response,
        Err(error) => return Err(Failure::Retryable(client.transport_error(error), None)),
    };
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    let retry_after = retry_after(response.headers());
    let error_body = match response.bytes().await {
        Ok(bytes) => bytes,
        Err(error) => {
            return Err(Failure::Retryable(
                client.transport_error(error),
                retry_after,
            ));
        }
    };
    let error = ModelError::Status {
        status: status.as_u16(),
        body: client.snippet(&String::from_utf8_lossy(&error_body), 300),
    };
    if retryable_status(status) {
        Err(Failure::Retryable(error, retry_after))
    } else {
        Err(Failure::Fatal(error))
    }
}

/// Reads the SSE stream to the end, pushing the answer text so far into
/// `partial` as it grows.
async fn read_stream(
    client: &ChatClient,
    response: &mut reqwest::Response,
    acc: &mut Accumulator,
    partial: &watch::Sender<String>,
    sent_any: &mut bool,
) -> Result<(), Failure> {
    let mut buffer: Vec<u8> = Vec::new();
    loop {
        let chunk = match tokio::time::timeout(client.stall_timeout, response.chunk()).await {
            Ok(Ok(Some(bytes))) => bytes,
            Ok(Ok(None)) => break,
            Ok(Err(error)) => return Err(Failure::Retryable(client.transport_error(error), None)),
            Err(_) => {
                return Err(Failure::Retryable(
                    ModelError::Transport("the answer stopped arriving".into()),
                    None,
                ));
            }
        };
        buffer.extend_from_slice(&chunk);
        let mut done = false;
        while let Some(pos) = buffer.iter().position(|&byte| byte == b'\n') {
            let is_done = process_sse_line(client, &buffer[..pos], acc, partial, sent_any)?;
            buffer.drain(..=pos);
            if is_done {
                done = true;
                break;
            }
        }
        if done {
            break;
        }
    }
    Ok(())
}

/// Handles one newline-terminated SSE line. Returns true when the stream is
/// done (`[DONE]`).
fn process_sse_line(
    client: &ChatClient,
    line: &[u8],
    acc: &mut Accumulator,
    partial: &watch::Sender<String>,
    sent_any: &mut bool,
) -> Result<bool, Failure> {
    // SSE separates a field from its value with a colon; only `data:` lines
    // carry the answer. Anything else is a blank separator or a comment.
    let line = line.strip_suffix(b"\r").unwrap_or(line);
    let Some(payload) = line.strip_prefix(b"data:") else {
        return Ok(false);
    };
    let payload = payload.strip_prefix(b" ").unwrap_or(payload);
    let payload = std::str::from_utf8(payload)
        .map_err(|_| Failure::Fatal(ModelError::BadResponse("stream line was not UTF-8".into())))?;
    let payload = payload.trim();
    if payload == "[DONE]" {
        acc.saw_done = true;
        return Ok(true);
    }
    let chunk: StreamChunk = serde_json::from_str(payload).map_err(|_| {
        Failure::Fatal(ModelError::BadResponse(
            "stream chunk was not valid JSON".into(),
        ))
    })?;
    if let Some(error) = chunk.error {
        let message = error
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let detail = if message.is_empty() {
            "the stream reported an error"
        } else {
            message
        };
        return Err(Failure::Fatal(ModelError::BadResponse(
            client.redact(detail),
        )));
    }
    for choice in chunk.choices {
        // Only `content` grows the answer; a reasoning delta is ignored.
        if let Some(delta) = choice.delta
            && let Some(content) = delta.content
            && !content.is_empty()
        {
            acc.text.push_str(&content);
            *sent_any = true;
            // Push the answer so far. A dropped receiver is not an error; the
            // answer is still returned whole.
            let _ = partial.send(acc.text.clone());
        }
        if let Some(reason) = choice.finish_reason {
            acc.finish_reason = Some(reason);
        }
    }
    if let Some(usage) = chunk.usage {
        acc.usage = Some(usage);
    }
    Ok(false)
}
