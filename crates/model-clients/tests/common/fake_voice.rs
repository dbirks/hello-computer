//! Shared strict fake for the native VoiceControl WebSocket protocol.

use std::{
    net::SocketAddr,
    path::Path,
    sync::{
        Arc,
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
use hound::WavReader;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::{
    net::TcpListener,
    sync::oneshot,
    task::JoinHandle,
    time::{sleep, timeout},
};

pub const VOICE_PATH: &str = "/v1/voice-control";
pub const TEST_TOKEN: &str = "voice-test-token-123456789";
/// How long the fake "thinks" before answering a typed paste reference.
const SETUP_THINK: Duration = Duration::from_millis(150);

#[derive(Debug, Clone, Deserialize)]
pub struct ScriptEntry {
    pub after_ms: u64,
    pub tool: Value,
    /// When set, the entry fires only in that session (1-based). Entries
    /// without it fire in every session. In a replay-mode script the value
    /// is the 0-based clip index plus one and the fake cycles through the
    /// clips as sessions arrive.
    #[serde(default)]
    pub session: Option<u32>,
}

#[derive(Debug, Clone)]
struct PendingEntry {
    entry: ScriptEntry,
    /// The session this entry last fired in, so it fires once per session.
    last_fired: Option<u64>,
}

struct ServerState {
    token: String,
    script: std::sync::Mutex<Vec<PendingEntry>>,
    packets: std::sync::Mutex<Vec<Vec<u8>>>,
    text: std::sync::Mutex<Vec<Value>>,
    next_call: AtomicU64,
    sessions: AtomicU64,
    /// Set by replay-mode scripts: the number of clips they cycle through.
    clip_count: Option<usize>,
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
        Self::start_internal(entries, token, None).await
    }

    /// Starts a server that answers from an audio fixture manifest: clip `i`
    /// (0-based, manifest order) gets its expected intent in session `i`, and
    /// the clips cycle when more sessions arrive, so `--repeats` works. The
    /// cycle assumes a fresh server per replay run: the session counter's
    /// phase must line up, and reusing one server across runs with different
    /// clip counts can shift answers. A negation trap is scripted with a
    /// *wrong* `cancel` carrying the spoken text, the failure mode the
    /// client's safety rule exists for.
    ///
    /// Interrupt and cancel sessions get the two-burst setup the replay
    /// engine performs against the real model: the first request clip is
    /// spoken first and answered with a `task` delegate, then the correction
    /// clip is answered with the clip's expected intent. Both answers fire
    /// from the voiced-audio clock, inside their own burst.
    pub async fn start_replay(manifest_path: &Path, token: &str) -> Result<Self, String> {
        let raw = std::fs::read_to_string(manifest_path).map_err(|error| error.to_string())?;
        let manifest: Value = serde_json::from_str(&raw).map_err(|error| error.to_string())?;
        let clips = manifest
            .get("clips")
            .and_then(Value::as_array)
            .ok_or_else(|| "manifest has no clips array".to_owned())?;
        // The spoken task the interrupt and cancel clips correct: the first
        // request clip, the same one the replay engine speaks.
        let setup = clips
            .iter()
            .find(|clip| clip.get("category").and_then(Value::as_str) == Some("request"));
        let mut entries = Vec::new();
        for (index, clip) in clips.iter().enumerate() {
            let text = clip
                .get("text")
                .and_then(Value::as_str)
                .ok_or_else(|| "clip without text".to_owned())?;
            let kind = match clip
                .get("expected_intent")
                .and_then(Value::as_str)
                .ok_or_else(|| "clip without expected_intent".to_owned())?
            {
                "delegate" => "task",
                "interrupt" => "interrupt",
                "cancel" => "cancel",
                // The trap's failure mode: a wrong cancel over the negation.
                "none" => "cancel",
                other => return Err(format!("unknown expected_intent {other:?}")),
            };
            let category = clip
                .get("category")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let correction_ms = clip_response_ms(manifest_path.parent(), clip)?;
            let session = Some(index as u32 + 1);
            let correction = ScriptEntry {
                after_ms: correction_ms,
                session,
                tool: json!({
                    "name": "delegate",
                    "arguments": {"text": text, "kind": kind}
                }),
            };
            if matches!(category, "interrupt" | "cancel")
                && let Some(setup) = setup
            {
                let setup_text = setup
                    .get("text")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "setup clip without text".to_owned())?;
                let setup_ms = clip_response_ms(manifest_path.parent(), setup)?;
                // The clocks count voiced milliseconds (20 per voiced
                // 320-sample packet, so samples/16). The setup answer
                // fires inside the first burst; the correction answer
                // fires a quarter of the way into the second burst,
                // which is setup_voiced/16 + correction_speech/64.
                let correction_after = 4 * setup_ms + correction_ms;
                entries.push(ScriptEntry {
                    after_ms: setup_ms,
                    session,
                    tool: json!({
                        "name": "delegate",
                        "arguments": {"text": setup_text, "kind": "task"}
                    }),
                });
                entries.push(ScriptEntry {
                    after_ms: correction_after,
                    session,
                    tool: correction.tool,
                });
                continue;
            }
            entries.push(correction);
        }
        if entries.is_empty() {
            return Err("manifest has no clips".to_owned());
        }
        Self::start_internal(entries, token.to_owned(), Some(clips.len())).await
    }

    async fn start_internal(
        entries: Vec<ScriptEntry>,
        token: String,
        clip_count: Option<usize>,
    ) -> Result<Self, String> {
        validate_token(&token)?;
        let mut pending: Vec<PendingEntry> = entries
            .into_iter()
            .map(|entry| PendingEntry {
                entry,
                last_fired: None,
            })
            .collect();
        pending.sort_by_key(|entry| entry.entry.after_ms);
        let state = Arc::new(ServerState {
            token: token.clone(),
            script: std::sync::Mutex::new(pending),
            packets: std::sync::Mutex::new(Vec::new()),
            text: std::sync::Mutex::new(Vec::new()),
            next_call: AtomicU64::new(1),
            sessions: AtomicU64::new(0),
            clip_count,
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
    let session = state.sessions.fetch_add(1, Ordering::Relaxed) + 1;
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
    // Typed messages per session, so the fake can name each paste the way
    // the native runtime numbers them ([USER TEXT #n] -> [paste #n]).
    let mut typed = 0_u32;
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
                // In replay mode only voiced packets advance the script
                // clock, the way the real model's speech detector ignores
                // silence: keepalive silence during a setup pause must not
                // trigger an answer. Explicit scripts keep the packet-count
                // clock they were written against.
                let voiced = bytes.iter().any(|byte| *byte != 0);
                if state.clip_count.is_some() && !voiced {
                    continue;
                }
                audio_ms = audio_ms.saturating_add(20);
                for tool in take_due(&state, session, audio_ms) {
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
                // In replay mode the model only ever sees typed text as a
                // paste reference: the native runtime inserts it as
                // "[USER TEXT #n]" and the model names it "[paste #n]"
                // (AmphionLive runtime.py and docs/user-guide/voice.md), so
                // it never knows the typed content. Answering with the
                // reference, never the text, keeps the fake honest about
                // why input.text cannot set a running task up. Explicit
                // scripts never do, so their sessions keep their exact
                // behaviour.
                if state.clip_count.is_some()
                    && message.get("type").and_then(Value::as_str) == Some("input.text")
                    && message.get("text").is_some_and(Value::is_string)
                {
                    sleep(SETUP_THINK).await;
                    typed += 1;
                    let tool = json!({
                        "name": "delegate",
                        "arguments": {"text": format!("[paste #{typed}]"), "kind": "task"}
                    });
                    if let Some(event) = make_tool_event(&state, tool, 0)
                        && socket.send(Message::text(event.to_string())).await.is_err()
                    {
                        return;
                    }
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

fn take_due(state: &Arc<ServerState>, session: u64, audio_ms: u64) -> Vec<Value> {
    let Ok(mut script) = state.script.lock() else {
        return Vec::new();
    };
    let mut due = Vec::new();
    for pending in script.iter_mut() {
        let fires_here = match (pending.entry.session, state.clip_count) {
            // Replay mode: the stored session is the clip index; sessions
            // cycle through the clips.
            (Some(target), Some(count)) => {
                (session - 1) % count as u64 == u64::from(target).wrapping_sub(1)
            }
            (Some(target), None) => u64::from(target) == session,
            (None, _) => true,
        };
        if fires_here && pending.last_fired != Some(session) && pending.entry.after_ms <= audio_ms {
            pending.last_fired = Some(session);
            due.push(pending.entry.tool.clone());
        }
    }
    due
}

/// The moment in the clip, in milliseconds of voiced audio, where the fake
/// answers: once roughly a sixteenth of the speech is in, so the entry fires
/// well inside the clip even when pauses between words are digital silence.
/// The replay-mode clock counts voiced packets only; explicit scripts use
/// their own packet-count thresholds and do not go through here.
fn clip_response_ms(dir: Option<&Path>, clip: &Value) -> Result<u64, String> {
    let file = clip
        .get("file")
        .and_then(Value::as_str)
        .ok_or_else(|| "clip without file".to_owned())?;
    let path = dir
        .map(|dir| dir.join(file))
        .unwrap_or_else(|| Path::new(file).to_path_buf());
    let reader = WavReader::open(&path).map_err(|error| format!("{}: {error}", path.display()))?;
    let samples = u64::from(reader.len());
    // 16 kHz mono PCM16: 16 samples per millisecond; the fixtures carry
    // 8,000 samples (0.5 s) of silence at each end.
    let speech_samples = samples.saturating_sub(16_000);
    Ok((speech_samples / 64).max(40))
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
