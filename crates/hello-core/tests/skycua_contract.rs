use std::{
    collections::BTreeMap,
    sync::{
        atomic::{AtomicU16, Ordering},
        Arc, Mutex,
    },
};

use anyhow::{anyhow, Result};
use hello_core::core::{
    routing::RoutingTracker,
    skycua::{
        ActRequest, ActionPlan, AtomicAction, ObservationMeta, ReadyzResponse, RouteName,
        RoutingState, SkyCuaClient, SkyCuaDomain, SkyCuaError, SkyCuaMode, SKYCUA_PROTOCOL_VERSION,
    },
};
use serde_json::{json, Value};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    task::JoinHandle,
};

const PNG_MAGIC: &[u8] = b"\x89PNG\r\n\x1a\n";
static NEXT_PORT: AtomicU16 = AtomicU16::new(9000);

#[derive(Clone, Debug)]
struct RecordedRequest {
    request_line: String,
    headers: BTreeMap<String, String>,
    body: Vec<u8>,
}

impl RecordedRequest {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .get(&name.to_ascii_lowercase())
            .map(String::as_str)
    }
}

struct TestResponse {
    status: u16,
    body: Vec<u8>,
}

impl TestResponse {
    fn json(status: u16, value: Value) -> Self {
        Self {
            status,
            body: value.to_string().into_bytes(),
        }
    }
}

struct MockServer {
    url: String,
    requests: Arc<Mutex<Vec<RecordedRequest>>>,
    task: JoinHandle<()>,
}

impl MockServer {
    fn recorded(&self) -> Result<Vec<RecordedRequest>> {
        let requests = self
            .requests
            .lock()
            .map_err(|_| anyhow!("request log poisoned"))?;
        Ok(requests.clone())
    }

    fn stop(self) {
        self.task.abort();
    }
}

async fn spawn_server<F>(handler: F) -> Result<MockServer>
where
    F: Fn(&RecordedRequest) -> Result<TestResponse> + Send + Sync + 'static,
{
    let listener = bind_listener().await?;
    let address = listener.local_addr()?;
    let requests = Arc::new(Mutex::new(Vec::new()));
    let server_requests = Arc::clone(&requests);
    let handler = Arc::new(handler);
    let task = tokio::spawn(async move {
        loop {
            let (mut stream, _) = match listener.accept().await {
                Ok(connection) => connection,
                Err(_) => break,
            };
            let request = match read_http_request(&mut stream).await {
                Ok(request) => request,
                Err(_) => continue,
            };
            let response = match handler(&request) {
                Ok(response) => response,
                Err(error) => TestResponse::json(500, json!({"error": error.to_string()})),
            };
            if let Ok(mut recorded) = server_requests.lock() {
                recorded.push(request);
            } else {
                break;
            }
            let reason = match response.status {
                200 => "OK",
                422 => "Unprocessable Entity",
                503 => "Service Unavailable",
                _ => "Response",
            };
            let header = format!(
                "HTTP/1.1 {} {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                response.status,
                reason,
                response.body.len()
            );
            if stream.write_all(header.as_bytes()).await.is_err()
                || stream.write_all(&response.body).await.is_err()
            {
                break;
            }
        }
    });
    Ok(MockServer {
        url: format!("http://{address}"),
        requests,
        task,
    })
}

async fn bind_listener() -> Result<TcpListener> {
    for _ in 0..1000 {
        let candidate = NEXT_PORT.fetch_add(1, Ordering::Relaxed);
        let port = 9000 + (candidate % 1000);
        if let Ok(listener) = TcpListener::bind(("127.0.0.1", port)).await {
            return Ok(listener);
        }
    }
    Err(anyhow!(
        "could not bind a loopback test port in 9000..=9999"
    ))
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() {
        return Some(0);
    }
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn invalid_data(message: impl Into<String>) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::InvalidData, message.into())
}

fn content_length(headers: &str) -> std::io::Result<usize> {
    for line in headers.lines() {
        if let Some((name, value)) = line.split_once(':') {
            if name.eq_ignore_ascii_case("content-length") {
                return value
                    .trim()
                    .parse::<usize>()
                    .map_err(|_| invalid_data("invalid Content-Length"));
            }
        }
    }
    // GET requests commonly have no body and therefore no Content-Length.
    Ok(0)
}

async fn read_http_request(stream: &mut TcpStream) -> std::io::Result<RecordedRequest> {
    let mut raw = Vec::new();
    let mut expected_len = None;
    let mut buffer = [0u8; 8192];
    loop {
        let count = stream.read(&mut buffer).await?;
        if count == 0 {
            return Err(invalid_data("connection closed before request completed"));
        }
        raw.extend_from_slice(&buffer[..count]);
        if expected_len.is_none() {
            if let Some(header_end) = find_bytes(&raw, b"\r\n\r\n") {
                let headers = std::str::from_utf8(&raw[..header_end])
                    .map_err(|error| invalid_data(error.to_string()))?;
                expected_len = Some(header_end + 4 + content_length(headers)?);
            }
        }
        if expected_len.is_some_and(|length| raw.len() >= length) {
            break;
        }
    }

    let header_end = find_bytes(&raw, b"\r\n\r\n")
        .ok_or_else(|| invalid_data("missing HTTP header terminator"))?;
    let headers_text =
        std::str::from_utf8(&raw[..header_end]).map_err(|error| invalid_data(error.to_string()))?;
    let mut lines = headers_text.split("\r\n");
    let request_line = lines
        .next()
        .ok_or_else(|| invalid_data("missing HTTP request line"))?
        .to_string();
    let mut headers = BTreeMap::new();
    for line in lines {
        let (name, value) = line
            .split_once(':')
            .ok_or_else(|| invalid_data("malformed HTTP header"))?;
        headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_string());
    }
    let body_start = header_end + 4;
    let body_end = expected_len.ok_or_else(|| invalid_data("missing request length"))?;
    Ok(RecordedRequest {
        request_line,
        headers,
        body: raw[body_start..body_end].to_vec(),
    })
}

fn multipart_part_body<'a>(body: &'a [u8], name: &str) -> Result<&'a [u8]> {
    let marker = format!("name=\"{name}\"");
    let marker_start = find_bytes(body, marker.as_bytes())
        .ok_or_else(|| anyhow!("missing multipart part name {name}"))?;
    let header_end = find_bytes(&body[marker_start..], b"\r\n\r\n")
        .ok_or_else(|| anyhow!("missing multipart part headers for {name}"))?
        + marker_start;
    let content_start = header_end + 4;
    let content_end = find_bytes(&body[content_start..], b"\r\n--")
        .ok_or_else(|| anyhow!("missing multipart part boundary for {name}"))?
        + content_start;
    body.get(content_start..content_end)
        .ok_or_else(|| anyhow!("invalid multipart part bounds for {name}"))
}

fn metadata_value(request: &RecordedRequest) -> Result<Value> {
    let metadata = multipart_part_body(&request.body, "metadata")?;
    Ok(serde_json::from_slice(metadata)?)
}

fn metadata_request(request: &RecordedRequest) -> Result<ActRequest> {
    Ok(serde_json::from_value(metadata_value(request)?)?)
}

fn png(red: u8) -> Result<Vec<u8>> {
    let mut output = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(1, 1, image::Rgb([red, 0, 0])))
        .write_to(&mut output, image::ImageFormat::Png)?;
    Ok(output.into_inner())
}

fn click_plan(x: f32, y: f32) -> ActionPlan {
    ActionPlan {
        actions: vec![AtomicAction {
            kind: "click".to_string(),
            point: Some([x, y]),
            ..AtomicAction::default()
        }],
        ..ActionPlan::default()
    }
}

fn request(mode: SkyCuaMode, request_id: &str) -> ActRequest {
    let max_slow_steps_per_ep = if mode.is_native_only() { 0 } else { 12 };
    ActRequest {
        version: SKYCUA_PROTOCOL_VERSION,
        task: format!("contract task {request_id}"),
        domain: SkyCuaDomain::Desktop,
        mode,
        request_id: request_id.to_string(),
        episode_id: "contract-episode".to_string(),
        step: 2,
        profile: "default".to_string(),
        observation: ObservationMeta::png(1, 1, "current"),
        history: Vec::new(),
        history_frames: Vec::new(),
        context: BTreeMap::new(),
        routing: RoutingState {
            verify_before_finish: true,
            max_slow_steps_per_ep,
            ..RoutingState::default()
        },
        capabilities: None,
        max_new_tokens: None,
    }
}

fn act_response(version: u32, request_id: String) -> TestResponse {
    TestResponse::json(
        200,
        json!({
            "version": version,
            "request_id": request_id,
            "status": "ok",
            "plan": {
                "actions": [{"kind": "click", "point": [0.5, 0.5]}]
            },
            "route": {"accepted": "fast"}
        }),
    )
}

fn echo_act_response(request: &RecordedRequest) -> Result<TestResponse> {
    let metadata = metadata_request(request)?;
    Ok(act_response(metadata.version, metadata.request_id.clone()))
}

fn readyz_response() -> TestResponse {
    TestResponse::json(
        200,
        json!({
            "ready": true,
            "status": "ok",
            "backend": "vllm_unified",
            "supported_modes": [
                "skycua_fast",
                "skycua_dual",
                "native_think",
                "native_no_think"
            ],
            "protocol_version": 1
        }),
    )
}

async fn act_error(
    client: &SkyCuaClient,
    request: &ActRequest,
    current_png: Vec<u8>,
    history_pngs: &[Vec<u8>],
) -> Result<SkyCuaError> {
    match client.act(request, current_png, history_pngs).await {
        Ok(_) => Err(anyhow!("expected act request to fail")),
        Err(error) => Ok(error),
    }
}

#[tokio::test]
async fn readyz_happy_path_parses_response_and_controls_auth_header() -> Result<()> {
    let server = spawn_server(|_| Ok(readyz_response())).await?;
    let authenticated = SkyCuaClient::new(server.url.clone(), Some("test-token".to_string()))?;
    let ready: ReadyzResponse = authenticated.readyz().await?;
    assert!(ready.ready);
    assert_eq!(ready.status, "ok");
    assert_eq!(ready.backend, "vllm_unified");
    assert_eq!(
        ready.supported_modes,
        vec![
            SkyCuaMode::SkycuaFast,
            SkyCuaMode::SkycuaDual,
            SkyCuaMode::NativeThink,
            SkyCuaMode::NativeNoThink,
        ]
    );
    assert_eq!(ready.protocol_version, Some(1));

    let anonymous = SkyCuaClient::new(server.url.clone(), None)?;
    let anonymous_ready = anonymous.readyz().await?;
    assert!(anonymous_ready.ready);

    let requests = server.recorded()?;
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].request_line, "GET /readyz HTTP/1.1");
    assert_eq!(
        requests[0].header("authorization"),
        Some("Bearer test-token")
    );
    assert_eq!(requests[1].request_line, "GET /readyz HTTP/1.1");
    assert_eq!(requests[1].header("authorization"), None);
    server.stop();
    Ok(())
}

#[tokio::test]
async fn multipart_act_contract_covers_dual_and_native_modes() -> Result<()> {
    let server = spawn_server(echo_act_response).await?;
    let client = SkyCuaClient::new(server.url.clone(), None)?;
    let mut tracker = RoutingTracker::new(true);
    for step in 0..2u32 {
        let red = step as u8 + 1;
        tracker.record_executed_turn(
            step,
            1,
            1,
            png(red)?,
            vec![red],
            click_plan(0.25 + step as f32 * 0.25, 0.5),
            RouteName::Fast,
            String::new(),
        );
    }
    let (history, history_frames, history_pngs) = tracker.build_wire_history();
    assert_eq!(history.len(), 2);
    assert_eq!(history_frames.len(), 2);
    assert_eq!(history_pngs.len(), 2);

    let (dual_routing, _) = tracker.evaluate_before_request(&[3], SkyCuaMode::SkycuaDual);
    let mut dual_request = request(SkyCuaMode::SkycuaDual, "dual-request");
    dual_request.history = history.clone();
    dual_request.history_frames = history_frames.clone();
    dual_request.routing = dual_routing;
    let dual_result = client.act(&dual_request, png(3)?, &history_pngs).await?;
    assert_eq!(dual_result.version, 1);
    assert_eq!(dual_result.request_id, "dual-request");
    assert_eq!(dual_result.route.accepted, RouteName::Fast);
    assert_eq!(dual_result.plan.actions.len(), 1);

    let (native_routing, _) = tracker.evaluate_before_request(&[3], SkyCuaMode::NativeThink);
    let mut native_request = request(SkyCuaMode::NativeThink, "native-request");
    native_request.history = history;
    native_request.history_frames = history_frames;
    native_request.routing = native_routing;
    let native_result = client.act(&native_request, png(3)?, &history_pngs).await?;
    assert_eq!(native_result.version, 1);
    assert_eq!(native_result.request_id, "native-request");

    let requests = server.recorded()?;
    assert_eq!(requests.len(), 2);
    for recorded in &requests {
        assert_eq!(recorded.request_line, "POST /v1/cua/act HTTP/1.1");
        assert!(recorded
            .header("content-type")
            .is_some_and(|value| { value.starts_with("multipart/form-data; boundary=") }));
        for part_name in ["current", "history_0", "history_1"] {
            let part = multipart_part_body(&recorded.body, part_name)?;
            assert!(
                part.starts_with(PNG_MAGIC),
                "missing PNG magic in {part_name}"
            );
        }
        let metadata = metadata_value(recorded)?;
        assert_eq!(metadata["version"], 1);
        assert_eq!(metadata["observation"]["image"], "current");
        assert_eq!(
            metadata["history"].as_array().map(|items| items.len()),
            Some(2)
        );
        assert_eq!(
            metadata["history_frames"]
                .as_array()
                .map(|items| items.len()),
            Some(2)
        );
        assert_eq!(metadata["history_frames"][0]["image"], "history_0");
        assert_eq!(metadata["history_frames"][1]["image"], "history_1");
    }

    let dual_metadata = metadata_value(&requests[0])?;
    assert_eq!(dual_metadata["task"], "contract task dual-request");
    assert_eq!(dual_metadata["mode"], "skycua_dual");
    assert_eq!(dual_metadata["routing"]["max_slow_steps_per_ep"], 12);
    let native_metadata = metadata_value(&requests[1])?;
    assert_eq!(native_metadata["task"], "contract task native-request");
    assert_eq!(native_metadata["mode"], "native_think");
    assert!(native_metadata["routing"]
        .get("max_slow_steps_per_ep")
        .is_none());
    server.stop();
    Ok(())
}

#[tokio::test]
async fn protocol_mismatch_rejects_request_id_and_version() -> Result<()> {
    let server = spawn_server(|recorded| {
        let metadata = metadata_request(recorded)?;
        let response = match metadata.request_id.as_str() {
            "wrong-request-id" => {
                act_response(metadata.version, "different-request-id".to_string())
            }
            "wrong-version" => act_response(2, metadata.request_id.clone()),
            _ => act_response(metadata.version, metadata.request_id.clone()),
        };
        Ok(response)
    })
    .await?;
    let client = SkyCuaClient::new(server.url.clone(), None)?;

    for request_id in ["wrong-request-id", "wrong-version"] {
        let act_request = request(SkyCuaMode::SkycuaDual, request_id);
        let error = act_error(&client, &act_request, png(4)?, &[]).await?;
        assert!(
            matches!(error, SkyCuaError::ProtocolMismatch(_)),
            "expected ProtocolMismatch for {request_id}"
        );
    }
    assert_eq!(server.recorded()?.len(), 2);
    server.stop();
    Ok(())
}

#[tokio::test]
async fn http_error_status_is_propagated() -> Result<()> {
    let server = spawn_server(|recorded| {
        let metadata = metadata_request(recorded)?;
        let status = if metadata.request_id == "http-422" {
            422
        } else {
            503
        };
        Ok(TestResponse::json(status, json!({"error": "mock failure"})))
    })
    .await?;
    let client = SkyCuaClient::new(server.url.clone(), None)?;

    for (request_id, expected_status) in [("http-422", 422), ("http-503", 503)] {
        let act_request = request(SkyCuaMode::SkycuaDual, request_id);
        let error = act_error(&client, &act_request, png(5)?, &[]).await?;
        match error {
            SkyCuaError::HttpStatus {
                endpoint, status, ..
            } => {
                assert_eq!(endpoint, "/v1/cua/act");
                assert_eq!(status, expected_status);
            }
            other => panic!("expected HttpStatus error, got {other:?}"),
        }
    }
    assert_eq!(server.recorded()?.len(), 2);
    server.stop();
    Ok(())
}

#[tokio::test]
async fn multipart_length_mismatch_fails_before_network() -> Result<()> {
    let server = spawn_server(|_| Ok(TestResponse::json(200, json!({})))).await?;
    let client = SkyCuaClient::new(server.url.clone(), None)?;
    let mut act_request = request(SkyCuaMode::SkycuaDual, "length-mismatch");
    act_request.history_frames = vec![ObservationMeta::png(1, 1, "history_0")];

    let error = act_error(&client, &act_request, png(6)?, &[]).await?;
    assert!(matches!(error, SkyCuaError::Multipart(_)));
    assert!(server.recorded()?.is_empty());
    server.stop();
    Ok(())
}
