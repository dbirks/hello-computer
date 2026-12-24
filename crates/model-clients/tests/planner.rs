use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use agent_types::{
    ChatModel, ChatPart, ChatRequest, ChatRole, ChatTurn, Effort,
    config::{PlannerConfig, Secret},
};
use image::{Rgb, RgbImage};
use model_clients::{encode::jpeg_data_url, planner::ChatClient};
use serde_json::{Value, json};
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{body_json, header, method, path},
};

const TEST_KEY: &str = "test-only-secret";

fn config(server: &MockServer) -> PlannerConfig {
    PlannerConfig {
        base_url: format!("{}/v1", server.uri()),
        model: "test-model".into(),
        api_key: Secret::from(TEST_KEY.to_string()),
        timeout_secs: 5,
        ..PlannerConfig::default()
    }
}

fn text_request() -> ChatRequest {
    ChatRequest {
        turns: vec![ChatTurn::text(ChatRole::User, "hello")],
        schema: None,
        effort: Effort::Low,
        max_tokens: 100,
    }
}

fn completion(content: &str) -> Value {
    json!({
        "choices": [{
            "message": {"content": content},
            "finish_reason": "stop",
        }],
        "usage": {
            "prompt_tokens": 10,
            "completion_tokens": 2,
            "prompt_tokens_details": {},
        },
    })
}

async fn mount_content(server: &MockServer, content: &str) {
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(completion(content)))
        .expect(1)
        .mount(server)
        .await;
}

#[tokio::test]
async fn request_shape_omits_min_p_and_defaults_missing_cached_tokens() {
    let server = MockServer::start().await;
    let image = Arc::new(RgbImage::from_pixel(2, 2, Rgb([10, 20, 30])));
    let data_url = jpeg_data_url(image.as_ref(), 90).unwrap();
    let schema = json!({
        "type": "object",
        "properties": {"x": {"type": "integer"}},
        "required": ["x"],
    });
    let request = ChatRequest {
        turns: vec![
            ChatTurn::text(ChatRole::System, "system"),
            ChatTurn {
                role: ChatRole::User,
                parts: vec![
                    ChatPart::Text("look".into()),
                    ChatPart::Image(Arc::clone(&image)),
                ],
            },
        ],
        schema: Some(("point".into(), schema.clone())),
        effort: Effort::High,
        max_tokens: 123,
    };
    let expected = json!({
        "model": "test-model",
        "messages": [
            {"role": "system", "content": "system"},
            {"role": "user", "content": [
                {"type": "text", "text": "look"},
                {"type": "image_url", "image_url": {"url": data_url}},
            ]},
        ],
        "max_tokens": 123,
        "temperature": 1.0,
        "top_p": 1.0,
        "reasoning_effort": "high",
        "stream": false,
        "response_format": {
            "type": "json_schema",
            "json_schema": {"name": "point", "strict": true, "schema": schema},
        },
    });
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(header("authorization", format!("Bearer {TEST_KEY}")))
        .and(body_json(expected))
        .respond_with(ResponseTemplate::new(200).set_body_json(completion(r#"{"x": 1}"#)))
        .expect(1)
        .mount(&server)
        .await;
    let mut config = config(&server);
    config.base_url.push('/');

    let response = ChatClient::new(&config)
        .unwrap()
        .complete(request)
        .await
        .unwrap();

    assert_eq!(response.json, Some(json!({"x": 1})));
    assert_eq!(response.usage.prompt_tokens, 10);
    assert_eq!(response.usage.completion_tokens, 2);
    assert_eq!(response.usage.cached_tokens, 0);
    server.verify().await;
}

#[tokio::test]
async fn fenced_json_is_recovered() {
    let server = MockServer::start().await;
    mount_content(&server, "answer:\n```json\n{\"x\": 750, \"y\": 250}\n```").await;
    let mut request = text_request();
    request.schema = Some(("point".into(), json!({"type": "object"})));

    let response = ChatClient::new(&config(&server))
        .unwrap()
        .complete(request)
        .await
        .unwrap();

    assert_eq!(response.json, Some(json!({"x": 750, "y": 250})));
    server.verify().await;
}

#[tokio::test]
async fn braces_and_escaped_quotes_inside_strings_are_ignored() {
    let server = MockServer::start().await;
    let content = r#"prose ```json
{"note":"a } brace, a { brace, and a \"quoted } brace\"", "x": 1}
```"#;
    mount_content(&server, content).await;
    let mut request = text_request();
    request.schema = Some(("object".into(), json!({"type": "object"})));

    let response = ChatClient::new(&config(&server))
        .unwrap()
        .complete(request)
        .await
        .unwrap();

    let json = response.json.unwrap();
    assert_eq!(json["x"], 1);
    assert_eq!(
        json["note"],
        "a } brace, a { brace, and a \"quoted } brace\""
    );
    server.verify().await;
}

async fn mount_retry_sequence(server: &MockServer, retry_after: Option<&str>) {
    let mut first = ResponseTemplate::new(503);
    if let Some(value) = retry_after {
        first = first.insert_header("Retry-After", value);
    }
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(first)
        .up_to_n_times(1)
        .expect(1)
        .mount(server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(completion("done")))
        .expect(1)
        .mount(server)
        .await;
}

#[tokio::test]
async fn retryable_503_then_200_succeeds() {
    let server = MockServer::start().await;
    mount_retry_sequence(&server, None).await;

    let response = ChatClient::new(&config(&server))
        .unwrap()
        .complete(text_request())
        .await
        .unwrap();

    assert_eq!(response.text, "done");
    server.verify().await;
}

#[tokio::test]
async fn retry_after_is_respected() {
    let server = MockServer::start().await;
    mount_retry_sequence(&server, Some("1")).await;
    let started = Instant::now();

    let response = ChatClient::new(&config(&server))
        .unwrap()
        .complete(text_request())
        .await
        .unwrap();

    assert_eq!(response.text, "done");
    assert!(started.elapsed() >= Duration::from_millis(900));
    server.verify().await;
}

#[tokio::test]
async fn bad_request_400_is_not_retried_and_error_is_redacted() {
    let server = MockServer::start().await;
    let base_url = format!("{}/v1/", server.uri());
    let error_body = format!("bad {TEST_KEY} at {base_url}");
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(400).set_body_string(error_body))
        .expect(1)
        .mount(&server)
        .await;
    let mut config = config(&server);
    config.base_url = base_url.clone();

    let error = ChatClient::new(&config)
        .unwrap()
        .complete(text_request())
        .await
        .unwrap_err();
    let message = error.to_string();

    assert!(!message.contains(TEST_KEY));
    assert!(!message.contains(&server.uri()));
    assert!(!message.contains(&base_url));
    server.verify().await;
}

#[tokio::test]
async fn list_models_returns_ids() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .and(header("authorization", format!("Bearer {TEST_KEY}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": [{"id": "test-model"}, {"id": "other-model"}],
        })))
        .expect(1)
        .mount(&server)
        .await;

    let models = ChatClient::new(&config(&server))
        .unwrap()
        .list_models()
        .await
        .unwrap();

    assert_eq!(models, vec!["test-model", "other-model"]);
    server.verify().await;
}

#[tokio::test]
async fn length_finish_reason_reports_a_cutoff_answer() {
    let server = MockServer::start().await;
    let mut body = completion("{\"x\":");
    body["choices"][0]["finish_reason"] = json!("length");
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(body))
        .expect(1)
        .mount(&server)
        .await;
    let mut request = text_request();
    request.schema = Some(("point".into(), json!({"type": "object"})));

    let error = ChatClient::new(&config(&server))
        .unwrap()
        .complete(request)
        .await
        .unwrap_err();

    assert!(error.to_string().contains("cut off"));
    server.verify().await;
}

// ---- streaming ----

fn sse_chunk(value: &Value) -> String {
    format!("data: {value}\n\n")
}

fn content_delta(text: &str) -> Value {
    json!({"choices": [{"index": 0, "delta": {"content": text}}]})
}

fn reasoning_delta(text: &str) -> Value {
    json!({"choices": [{"index": 0, "delta": {"reasoning": text}}]})
}

fn finish_chunk(reason: &str) -> Value {
    json!({"choices": [{"index": 0, "delta": {}, "finish_reason": reason}]})
}

fn usage_chunk() -> Value {
    json!({"choices": [], "usage": {
        "prompt_tokens": 10,
        "completion_tokens": 4,
        "prompt_tokens_details": {"cached_tokens": 2},
    }})
}

fn sse_body(chunks: &[Value]) -> String {
    let mut body = String::new();
    for chunk in chunks {
        body.push_str(&sse_chunk(chunk));
    }
    body.push_str("data: [DONE]\n\n");
    body
}

fn sse_response(body: String) -> ResponseTemplate {
    ResponseTemplate::new(200)
        .insert_header("content-type", "text/event-stream")
        .set_body_string(body)
}

fn stream_request() -> ChatRequest {
    let mut request = text_request();
    request.schema = Some(("point".into(), json!({"type": "object"})));
    request
}

#[tokio::test]
async fn streaming_matches_the_non_streaming_answer() {
    let server = MockServer::start().await;
    // The answer arrives as two content deltas, then a finish and a usage
    // chunk. The reassembled text must equal what `complete` would return.
    let chunks = [
        content_delta(r#"{"x": 42, "#),
        content_delta(r#""label": "done"}"#),
        finish_chunk("stop"),
        usage_chunk(),
    ];
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(sse_response(sse_body(&chunks)))
        .expect(1)
        .mount(&server)
        .await;

    let (tx, rx) = tokio::sync::watch::channel(String::new());
    let response = ChatClient::new(&config(&server))
        .unwrap()
        .complete_streaming(stream_request(), tx)
        .await
        .unwrap();

    assert_eq!(response.text, r#"{"x": 42, "label": "done"}"#);
    assert_eq!(response.json, Some(json!({"x": 42, "label": "done"})));
    assert_eq!(response.usage.prompt_tokens, 10);
    assert_eq!(response.usage.completion_tokens, 4);
    assert_eq!(response.usage.cached_tokens, 2);
    // The watch carried the whole text by the time the stream finished.
    assert_eq!(rx.borrow().as_str(), r#"{"x": 42, "label": "done"}"#);
    server.verify().await;
}

#[tokio::test]
async fn streaming_ignores_reasoning_deltas() {
    let server = MockServer::start().await;
    let chunks = [
        reasoning_delta("thinking hard "),
        content_delta("answer"),
        finish_chunk("stop"),
    ];
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(sse_response(sse_body(&chunks)))
        .expect(1)
        .mount(&server)
        .await;

    let response = ChatClient::new(&config(&server))
        .unwrap()
        .complete_streaming(text_request(), tokio::sync::watch::channel(String::new()).0)
        .await
        .unwrap();

    assert_eq!(response.text, "answer");
    server.verify().await;
}

#[tokio::test]
async fn streaming_reports_an_error_object() {
    let server = MockServer::start().await;
    let body = format!(
        "{}{}",
        sse_chunk(&content_delta("partial ")),
        sse_chunk(&json!({"error": {"message": "the model overloaded"}})),
    );
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_string(body))
        .expect(1)
        .mount(&server)
        .await;

    let error = ChatClient::new(&config(&server))
        .unwrap()
        .complete_streaming(
            stream_request(),
            tokio::sync::watch::channel(String::new()).0,
        )
        .await
        .unwrap_err();

    assert!(error.to_string().contains("the model overloaded"));
    server.verify().await;
}

#[tokio::test]
async fn streaming_retries_a_503_before_any_content() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(503))
        .up_to_n_times(1)
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(sse_response(sse_body(&[
            content_delta("ok"),
            finish_chunk("stop"),
        ])))
        .expect(1)
        .mount(&server)
        .await;

    let response = ChatClient::new(&config(&server))
        .unwrap()
        .complete_streaming(text_request(), tokio::sync::watch::channel(String::new()).0)
        .await
        .unwrap();

    assert_eq!(response.text, "ok");
    server.verify().await;
}

#[tokio::test]
async fn streaming_does_not_retry_a_400() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(400).set_body_string("bad request"))
        .expect(1)
        .mount(&server)
        .await;

    let error = ChatClient::new(&config(&server))
        .unwrap()
        .complete_streaming(text_request(), tokio::sync::watch::channel(String::new()).0)
        .await
        .unwrap_err();

    assert!(error.to_string().contains("400"));
    // Exactly one request: a 400 is not retried.
    server.verify().await;
}

// A minimal raw HTTP fake. Unlike wiremock it lets a test choose the exact
// bytes each body chunk carries and how long the server waits between them,
// which is the only way to split a write inside a UTF-8 character or to make
// a stream stall.
fn config_from_base_url(base_url: String) -> PlannerConfig {
    PlannerConfig {
        base_url,
        model: "test-model".into(),
        api_key: Secret::from(TEST_KEY.to_string()),
        timeout_secs: 5,
        ..PlannerConfig::default()
    }
}

fn spawn_raw_server(listener: tokio::net::TcpListener, body_chunks: Vec<Vec<u8>>, gap: Duration) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    tokio::spawn(async move {
        let Ok((mut socket, _)) = listener.accept().await else {
            return;
        };
        // Read the request headers so the client is never reset mid-request.
        let mut seen = Vec::new();
        let mut byte = [0u8; 1];
        while seen.len() < 65536 {
            let read = match socket.read(&mut byte).await {
                Ok(read) => read,
                Err(_) => break,
            };
            if read == 0 {
                break;
            }
            seen.push(byte[0]);
            if seen.ends_with(b"\r\n\r\n") {
                break;
            }
        }
        let _ = socket
            .write_all(b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n\r\n")
            .await;
        for chunk in body_chunks {
            let _ = socket.write_all(&chunk).await;
            let _ = socket.flush().await;
            if !gap.is_zero() {
                tokio::time::sleep(gap).await;
            }
        }
        // Dropping the socket closes the connection and ends the body.
    });
}

/// Binds a fresh port and returns its base URL plus the listener to hand to
/// `spawn_raw_server`. It returns a `Result` so the plain helper needs no
/// `unwrap`; the calling tests unwrap it.
async fn raw_server_url() -> tokio::io::Result<(String, tokio::net::TcpListener)> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    Ok((format!("http://{addr}/v1"), listener))
}

#[tokio::test]
async fn streaming_reassembles_a_utf8_character_split_across_chunks() {
    // "é" is two UTF-8 bytes; the server splits the write between them, so
    // the client must buffer an incomplete character and reassemble it.
    let answer = "héllo";
    let chunk = json!({"choices": [{"index": 0, "delta": {"content": answer}}]});
    let bytes = format!("data: {chunk}\n\ndata: [DONE]\n\n").into_bytes();
    let split = bytes
        .windows(2)
        .position(|pair| pair[0] == 0xC3 && pair[1] == 0xA9)
        .unwrap()
        + 1;
    let (base_url, listener) = raw_server_url().await.unwrap();
    spawn_raw_server(
        listener,
        vec![bytes[..split].to_vec(), bytes[split..].to_vec()],
        Duration::from_millis(20),
    );

    let response = ChatClient::new(&config_from_base_url(base_url))
        .unwrap()
        .complete_streaming(text_request(), tokio::sync::watch::channel(String::new()).0)
        .await
        .unwrap();

    assert_eq!(response.text, answer);
}

#[tokio::test]
async fn streaming_rejects_a_stream_that_ends_early() {
    let server = MockServer::start().await;
    // A content delta arrives, then the body ends: no `[DONE]` and no
    // finish chunk. The client must report the truncation instead of
    // returning the partial answer as if it were complete.
    let body = sse_chunk(&content_delta(r#"{"x": 42}"#));
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_string(body))
        .expect(1)
        .mount(&server)
        .await;

    let error = ChatClient::new(&config(&server))
        .unwrap()
        .complete_streaming(
            stream_request(),
            tokio::sync::watch::channel(String::new()).0,
        )
        .await
        .unwrap_err();

    assert!(error.to_string().contains("ended early"));
    server.verify().await;
}

#[tokio::test]
async fn streaming_reports_a_stalled_stream() {
    // The server sends one content chunk and then goes silent. The client
    // must give up after the stall timeout instead of waiting forever, and
    // must not retry once it has already shown the caller some text.
    let first = b"data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"hi\"}}]}\n\n".to_vec();
    let (base_url, listener) = raw_server_url().await.unwrap();
    spawn_raw_server(listener, vec![first], Duration::from_secs(30));
    let client = ChatClient::new(&config_from_base_url(base_url))
        .unwrap()
        .with_stall_timeout(Duration::from_millis(200));

    let (tx, rx) = tokio::sync::watch::channel(String::new());
    let error = client
        .complete_streaming(text_request(), tx)
        .await
        .unwrap_err();

    assert!(error.to_string().contains("stopped arriving"));
    // The first chunk reached the caller before the stall.
    assert_eq!(rx.borrow().as_str(), "hi");
}

// ---- picture memory ----

#[tokio::test]
async fn a_remembered_picture_still_sends_the_same_body() {
    let server = MockServer::start().await;
    let first = Arc::new(RgbImage::from_pixel(2, 2, Rgb([10, 20, 30])));
    let second = Arc::new(RgbImage::from_pixel(2, 2, Rgb([200, 100, 50])));
    let first_url = jpeg_data_url(first.as_ref(), 90).unwrap();
    let second_url = jpeg_data_url(second.as_ref(), 90).unwrap();
    let request = ChatRequest {
        turns: vec![ChatTurn {
            role: ChatRole::User,
            parts: vec![
                ChatPart::Text("look".into()),
                ChatPart::Image(Arc::clone(&first)),
                ChatPart::Text("and".into()),
                ChatPart::Image(Arc::clone(&second)),
            ],
        }],
        schema: None,
        effort: Effort::Low,
        max_tokens: 100,
    };
    // The body must be exactly the one a client without any memory would
    // send: same parts, same order, same encoded URLs.
    let expected = json!({
        "model": "test-model",
        "messages": [{"role": "user", "content": [
            {"type": "text", "text": "look"},
            {"type": "image_url", "image_url": {"url": first_url}},
            {"type": "text", "text": "and"},
            {"type": "image_url", "image_url": {"url": second_url}},
        ]}],
        "max_tokens": 100,
        "temperature": 1.0,
        "top_p": 1.0,
        "reasoning_effort": "low",
        "stream": false,
    });
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(body_json(expected))
        .respond_with(ResponseTemplate::new(200).set_body_json(completion("done")))
        .expect(2)
        .mount(&server)
        .await;
    let client = ChatClient::new(&config(&server)).unwrap();
    // The first call encodes both pictures; the second must send the very
    // same body from the memory.
    client.complete(request.clone()).await.unwrap();
    client.complete(request).await.unwrap();
    server.verify().await;
}

#[tokio::test]
async fn the_streaming_call_sends_the_picture_body() {
    let server = MockServer::start().await;
    let image = Arc::new(RgbImage::from_pixel(2, 2, Rgb([10, 20, 30])));
    let data_url = jpeg_data_url(image.as_ref(), 90).unwrap();
    let mut request = text_request();
    request.turns[0].parts = vec![ChatPart::Image(Arc::clone(&image))];
    let expected = json!({
        "model": "test-model",
        "messages": [{"role": "user", "content": [
            {"type": "image_url", "image_url": {"url": data_url}},
        ]}],
        "max_tokens": 100,
        "temperature": 1.0,
        "top_p": 1.0,
        "reasoning_effort": "low",
        "stream": true,
        "stream_options": {"include_usage": true},
    });
    let chunks = [content_delta("answer"), finish_chunk("stop")];
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(body_json(expected))
        .respond_with(sse_response(sse_body(&chunks)))
        .expect(1)
        .mount(&server)
        .await;

    let (tx, _rx) = tokio::sync::watch::channel(String::new());
    let response = ChatClient::new(&config(&server))
        .unwrap()
        .complete_streaming(request, tx)
        .await
        .unwrap();

    assert_eq!(response.text, "answer");
    server.verify().await;
}
