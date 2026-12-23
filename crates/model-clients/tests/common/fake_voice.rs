//! Shared strict fake for the native VoiceControl WebSocket protocol.

use std::{
    net::SocketAddr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use axum::{
    Router,
    extract::{
        State, WebSocketUpgrade,
        ws::{CloseFrame, Message, WebSocket},
    },
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::{net::TcpListener, sync::oneshot, task::JoinHandle, time::timeout};

pub const VOICE_PATH: &str = "/v1/voice-control";
pub const TEST_TOKEN: &str = "voice-test-token-123456789";

#[derive(Debug, Clone, Deserialize)]
pub struct ScriptEntry {
    pub after_ms: u64,
    pub tool: Value,
}

#[derive(Debug, Clone)]
struct PendingEntry {
    entry: ScriptEntry,
    emitted: bool,
}

struct ServerState {
    token: String,
    script: Mutex<Vec<PendingEntry>>,
    packets: Mutex<Vec<Vec<u8>>>,
    text: Mutex<Vec<Value>>,
    next_call: AtomicU64,
}

pub struct FakeVoiceServer {
    addr: SocketAddr,
    token: String,
    state: Arc<ServerState>,
    shutdown: Option<oneshot::Sender<()>>,
    task: JoinHandle<()>,
}

impl std::fmt::Debug for FakeVoiceServer {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("FakeVoiceServer")
            .field("addr", &self.addr)
            .finish_non_exhaustive()
    }
}

impl FakeVoiceServer {
    /// Starts a server from the JSON script format used by the example.
    pub async fn start(script_json: &str, token: &str) -> Result<Self, String> {
        let entries: Vec<ScriptEntry> =
            serde_json::from_str(script_json).map_err(|error| error.to_string())?;
        Self::start_with_script(entries, token.to_owned()).await
    }

    pub async fn start_with_script(
        entries: Vec<ScriptEntry>,
        token: String,
    ) -> Result<Self, String> {
        validate_token(&token)?;
        let mut pending: Vec<PendingEntry> = entries
            .into_iter()
            .map(|entry| PendingEntry {
                entry,
                emitted: false,
            })
            .collect();
        pending.sort_by_key(|entry| entry.entry.after_ms);
        let state = Arc::new(ServerState {
            token: token.clone(),
            script: Mutex::new(pending),
            packets: Mutex::new(Vec::new()),
            text: Mutex::new(Vec::new()),
            next_call: AtomicU64::new(1),
        });
        let listener = TcpListener::bind(("127.0.0.1", 0))
            .await
            .map_err(|error| error.to_string())?;
        let addr = listener.local_addr().map_err(|error| error.to_string())?;
        let app = Router::new()
            .route(VOICE_PATH, get(voice_handler))
            .fallback(reject_handshake)
            .with_state(Arc::clone(&state));
        let (shutdown, shutdown_rx) = oneshot::channel();
        let task = tokio::spawn(async move {
            let result = axum::serve(listener, app)
                .with_graceful_shutdown(async {
                    let _ = shutdown_rx.await;
                })
                .await;
            if let Err(error) = result {
                tracing::warn!("fake voice server stopped: {error}");
            }
        });
        Ok(Self {
            addr,
            token,
            state,
            shutdown: Some(shutdown),
            task,
        })
    }

    #[must_use]
    pub fn url(&self) -> String {
        format!("ws://{}{}", self.addr, VOICE_PATH)
    }

    #[must_use]
    pub fn port(&self) -> u16 {
        self.addr.port()
    }

    #[must_use]
    pub fn token(&self) -> &str {
        &self.token
    }

    #[must_use]
    pub fn packets(&self) -> Vec<Vec<u8>> {
        self.state
            .packets
            .lock()
            .map(|packets| packets.clone())
            .unwrap_or_default()
    }

    #[must_use]
    pub fn text_messages(&self) -> Vec<Value> {
        self.state
            .text
            .lock()
            .map(|messages| messages.clone())
            .unwrap_or_default()
    }

    #[must_use]
    pub fn starts(&self) -> Vec<Value> {
        self.text_messages()
            .into_iter()
            .filter(|message| message.get("type").and_then(Value::as_str) == Some("session.start"))
            .collect()
    }
}

impl Drop for FakeVoiceServer {
    fn drop(&mut self) {
        if let Some(shutdown) = self.shutdown.take() {
            let _ = shutdown.send(());
        }
        self.task.abort();
    }
}

async fn voice_handler(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Response {
    if !authenticated(&headers, &state.token) {
        return StatusCode::FORBIDDEN.into_response();
    }
    upgrade.on_upgrade(move |socket| handle_socket(socket, state))
}

async fn reject_handshake() -> Response {
    StatusCode::FORBIDDEN.into_response()
}

fn authenticated(headers: &HeaderMap, token: &str) -> bool {
    let mut values = headers.get_all(header::AUTHORIZATION).iter();
    let Some(value) = values.next() else {
        return false;
    };
    if values.next().is_some() || headers.contains_key(header::ORIGIN) {
        return false;
    }
    value
        .to_str()
        .ok()
        .and_then(|value| value.strip_prefix("Bearer "))
        == Some(token)
}

async fn handle_socket(mut socket: WebSocket, state: Arc<ServerState>) {
    let first = match timeout(Duration::from_secs(5), socket.recv()).await {
        Ok(Some(Ok(Message::Text(text)))) => text,
        _ => {
            close_socket(&mut socket, "session.start required").await;
            return;
        }
    };
    let start: Value = match serde_json::from_str(first.as_str()) {
        Ok(start) => start,
        Err(_) => {
            close_socket(&mut socket, "invalid session.start").await;
            return;
        }
    };
    if !valid_start(&start) {
        close_socket(&mut socket, "invalid session.start").await;
        return;
    }
    record_text(&state, start.clone());
    let tools: Vec<Value> = start
        .get("session_tools")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let names: Vec<Value> = tools
        .iter()
        .filter_map(|tool| tool.get("name").cloned())
        .collect();
    let ready = json!({
        "type": "session.ready",
        "model": "AmphionLive-VoiceControl-9B",
        "step": 0,
        "tools": names
    });
    if socket.send(Message::text(ready.to_string())).await.is_err() {
        return;
    }

    let mut audio_ms = 0_u64;
    loop {
        match socket.recv().await {
            Some(Ok(Message::Binary(bytes))) => {
                if bytes.len() != 640 {
                    close_socket(&mut socket, "audio packet must be 640 bytes").await;
                    return;
                }
                if let Ok(mut packets) = state.packets.lock() {
                    packets.push(bytes.to_vec());
                }
                audio_ms = audio_ms.saturating_add(20);
                for tool in take_due(&state, audio_ms) {
                    if is_close_tool(&tool) {
                        close_socket(&mut socket, "script closed session").await;
                        return;
                    }
                    let Some(event) = make_tool_event(&state, tool, audio_ms) else {
                        close_socket(&mut socket, "invalid script tool").await;
                        return;
                    };
                    if socket.send(Message::text(event.to_string())).await.is_err() {
                        return;
                    }
                }
            }
            Some(Ok(Message::Text(text))) => {
                let message: Value = match serde_json::from_str(text.as_str()) {
                    Ok(message) => message,
                    Err(_) => {
                        close_socket(&mut socket, "invalid client JSON").await;
                        return;
                    }
                };
                record_text(&state, message.clone());
                if !valid_client_message(&message) {
                    close_socket(&mut socket, "invalid client event").await;
                    return;
                }
            }
            Some(Ok(Message::Close(_))) | None => return,
            Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
            Some(Err(_)) => return,
        }
    }
}

async fn close_socket(socket: &mut WebSocket, reason: &'static str) {
    let _ = socket
        .send(Message::Close(Some(CloseFrame {
            code: 1008,
            reason: reason.into(),
        })))
        .await;
}

fn record_text(state: &ServerState, message: Value) {
    if let Ok(mut messages) = state.text.lock() {
        messages.push(message);
    }
}

fn take_due(state: &ServerState, audio_ms: u64) -> Vec<Value> {
    let Ok(mut script) = state.script.lock() else {
        return Vec::new();
    };
    let mut due = Vec::new();
    for pending in script.iter_mut() {
        if !pending.emitted && pending.entry.after_ms <= audio_ms {
            pending.emitted = true;
            due.push(pending.entry.tool.clone());
        }
    }
    due
}

fn is_close_tool(tool: &Value) -> bool {
    matches!(
        tool.get("type").and_then(Value::as_str),
        Some("close" | "session.close")
    )
}

fn make_tool_event(state: &ServerState, mut tool: Value, audio_ms: u64) -> Option<Value> {
    let object = tool.as_object_mut()?;
    if !object.get("arguments").is_some_and(Value::is_object) {
        return None;
    }
    let call_id = state.next_call.fetch_add(1, Ordering::Relaxed);
    object.insert("type".into(), json!("tool_call"));
    if !object.get("call_id").is_some_and(Value::is_string) {
        object.insert("call_id".into(), json!(format!("call-{call_id}")));
    }
    object
        .entry("frame")
        .or_insert_with(|| json!(audio_ms / 20));
    Some(tool)
}

fn valid_client_message(message: &Value) -> bool {
    match message.get("type").and_then(Value::as_str) {
        Some("input.text") => {
            message.get("role").and_then(Value::as_str) == Some("user")
                && message.get("text").is_some_and(Value::is_string)
        }
        Some("tool.result") => {
            message
                .get("call_id")
                .and_then(Value::as_str)
                .is_some_and(|id| !id.is_empty())
                && message
                    .get("status")
                    .and_then(Value::as_str)
                    .is_some_and(|status| matches!(status, "done" | "failed" | "stopped"))
                && message.get("detail").is_none_or(|detail| {
                    detail
                        .as_str()
                        .is_some_and(|text| text.chars().count() <= 2_048)
                })
        }
        _ => false,
    }
}

fn validate_token(token: &str) -> Result<(), String> {
    if (24..=256).contains(&token.len())
        && token.is_ascii()
        && token.bytes().all(|byte| (33..127).contains(&byte))
    {
        Ok(())
    } else {
        Err("token must be 24–256 printable ASCII characters without spaces".into())
    }
}

fn valid_start(start: &Value) -> bool {
    let Some(object) = start.as_object() else {
        return false;
    };
    if object.get("type").and_then(Value::as_str) != Some("session.start") {
        return false;
    }
    if object
        .get("model")
        .and_then(Value::as_str)
        .is_some_and(|model| model != "AmphionLive-VoiceControl-9B")
    {
        return false;
    }
    if object
        .get("lang")
        .and_then(Value::as_str)
        .is_some_and(|lang| !matches!(lang, "en" | "zh"))
    {
        return false;
    }
    let Some(tools) = object.get("session_tools").and_then(Value::as_array) else {
        return false;
    };
    (1..=24).contains(&tools.len()) && tools.iter().all(valid_provider_tool)
}

fn valid_provider_tool(tool: &Value) -> bool {
    let Some(object) = tool.as_object() else {
        return false;
    };
    if object.len() != 3 {
        return false;
    }
    let Some(name) = object.get("name").and_then(Value::as_str) else {
        return false;
    };
    if !valid_identifier(name) || matches!(name, "delegate" | "memory") {
        return false;
    }
    object
        .get("description")
        .and_then(Value::as_str)
        .is_some_and(|description| plain_text(description, 512))
        && object.get("parameters").is_some_and(valid_parameters)
}

fn valid_identifier(name: &str) -> bool {
    let mut bytes = name.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    first.is_ascii_lowercase()
        && bytes.all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
        && !name.ends_with('_')
        && !name.contains("__")
}

fn plain_text(text: &str, limit: usize) -> bool {
    !text.is_empty()
        && text.len() <= limit
        && !text.trim().is_empty()
        && !text.contains(['<', '>'])
        && text.chars().all(|character| !character.is_control())
}

fn valid_parameters(parameters: &Value) -> bool {
    let Some(object) = parameters.as_object() else {
        return false;
    };
    if object.len() != 4
        || object.get("type").and_then(Value::as_str) != Some("object")
        || object.get("additionalProperties").and_then(Value::as_bool) != Some(false)
    {
        return false;
    }
    let Some(properties) = object.get("properties").and_then(Value::as_object) else {
        return false;
    };
    let Some(required) = object.get("required").and_then(Value::as_array) else {
        return false;
    };
    if properties.len() > 4
        || required.len() != properties.len()
        || !required.iter().all(|value| {
            value
                .as_str()
                .is_some_and(|key| properties.contains_key(key))
        })
        || !properties
            .keys()
            .all(|key| required.iter().any(|value| value.as_str() == Some(key)))
    {
        return false;
    }
    properties.values().all(valid_string_rule)
}

fn valid_string_rule(rule: &Value) -> bool {
    let Some(object) = rule.as_object() else {
        return false;
    };
    if object.len() != 2 || object.get("type").and_then(Value::as_str) != Some("string") {
        return false;
    }
    let Some(choices) = object.get("enum").and_then(Value::as_array) else {
        return false;
    };
    (1..=32).contains(&choices.len())
        && choices
            .iter()
            .all(|choice| choice.as_str().is_some_and(|text| plain_text(text, 64)))
        && choices
            .iter()
            .enumerate()
            .all(|(index, choice)| !choices[..index].contains(choice))
}
