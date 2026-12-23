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
