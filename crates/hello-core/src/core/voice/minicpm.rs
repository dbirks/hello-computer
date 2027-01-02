//! Full-duplex MiniCPM-o 5.5 WebSocket client and audio/wire helpers.
//!
//! The wire adapter deliberately keeps the two server dialects behind small
//! pure functions.  The network loop only deals with those values, which makes
//! protocol tests possible without a model endpoint or an audio device.

use std::borrow::Borrow;
use std::collections::VecDeque;
use std::io::{Cursor, Read};
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, Once};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use futures_util::{SinkExt, StreamExt};
use hound::{SampleFormat, WavReader, WavSpec};
use serde::Serialize;
use serde_json::{json, Value};
use thiserror::Error;
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::{header, HeaderValue};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{connect_async, MaybeTlsStream, WebSocketStream};

use super::{format_tool_result, minicpm_cua_tools_schema, MiniCpmDialect, VoiceController};
use crate::core::bus::{AppCommand, AppEvent, EventBus};
use crate::core::skycua::SkyCuaMode;

pub const INPUT_SAMPLE_RATE: u32 = 16_000;
pub const UNIT_SAMPLES: usize = 16_000;
pub const PLAYBACK_SAMPLE_RATE: u32 = 24_000;
pub const DEFAULT_TRAILING_SILENCE_SECS: u32 = 2;
const DEFAULT_PLAYBACK_CAPACITY: usize = PLAYBACK_SAMPLE_RATE as usize * 5;

#[derive(Debug, Error)]
pub enum MiniCpmError {
    #[error("WAV decoding failed: {0}")]
    Wav(#[from] hound::Error),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("invalid PCM base64 length: {0} bytes")]
    InvalidPcmLength(usize),
    #[error("base64 decoding failed: {0}")]
    Base64(#[from] base64::DecodeError),
    #[error("JSON decoding failed: {0}")]
    Json(#[from] serde_json::Error),
    #[error("MiniCPM protocol error: {0}")]
    Protocol(String),
    #[error("MiniCPM server error: {0}")]
    Server(String),
    #[error("WebSocket error: {0}")]
    WebSocket(#[from] tokio_tungstenite::tungstenite::Error),
    #[error("invalid authorization header")]
    InvalidAuthorizationHeader,
    #[error("MiniCPM control channel unavailable: {0}")]
    Channel(String),
}

/// A finite, paced audio source.  Every emitted unit is exactly one second;
/// the final partial WAV unit is zero-padded, and silence is appended for VAD.
#[derive(Debug, Clone)]
pub struct WavReplaySource {
    chunks: Vec<Vec<f32>>,
    cursor: usize,
    trailing_silence_secs: u32,
}

impl WavReplaySource {
    /// Open a 16 kHz mono WAV with the default two seconds of trailing silence.
    pub fn new(path: impl AsRef<Path>) -> Result<Self, MiniCpmError> {
        Self::from_wav_file_with_trailing_silence(path, DEFAULT_TRAILING_SILENCE_SECS)
    }

    pub fn from_wav_file(path: impl AsRef<Path>) -> Result<Self, MiniCpmError> {
        Self::new(path)
    }

    pub fn from_wav_file_with_trailing_silence(
        path: impl AsRef<Path>,
        trailing_silence_secs: u32,
    ) -> Result<Self, MiniCpmError> {
        let reader = WavReader::open(path)?;
        Self::from_reader(reader, trailing_silence_secs)
    }

    pub fn from_wav_bytes(bytes: impl AsRef<[u8]>) -> Result<Self, MiniCpmError> {
        Self::from_wav_bytes_with_trailing_silence(bytes, DEFAULT_TRAILING_SILENCE_SECS)
    }

    pub fn from_wav_bytes_with_trailing_silence(
        bytes: impl AsRef<[u8]>,
        trailing_silence_secs: u32,
    ) -> Result<Self, MiniCpmError> {
        let cursor = Cursor::new(bytes.as_ref().to_vec());
        Self::from_reader(WavReader::new(cursor)?, trailing_silence_secs)
    }

    fn from_reader<R: Read>(
        mut reader: WavReader<R>,
        trailing_silence_secs: u32,
    ) -> Result<Self, MiniCpmError> {
        let spec = reader.spec();
        validate_wav_spec(spec)?;
        let samples = match spec.sample_format {
            SampleFormat::Int => {
                let scale = 2.0_f32.powi(i32::from(spec.bits_per_sample) - 1);
                reader
                    .samples::<i32>()
                    .map(|sample| sample.map(|value| value as f32 / scale))
                    .collect::<Result<Vec<_>, hound::Error>>()?
            }
            SampleFormat::Float => reader
                .samples::<f32>()
                .collect::<Result<Vec<_>, hound::Error>>()?,
        };
        Ok(Self::from_samples(&samples, trailing_silence_secs))
    }

    /// Build a source from already decoded samples (useful for generated WAVs).
    pub fn from_samples(samples: &[f32], trailing_silence_secs: u32) -> Self {
        let mut chunks: Vec<Vec<f32>> = samples
            .chunks(UNIT_SAMPLES)
            .map(|chunk| {
                let mut padded = chunk.to_vec();
                padded.resize(UNIT_SAMPLES, 0.0);
                padded
            })
            .collect();
        chunks.extend((0..trailing_silence_secs).map(|_| vec![0.0_f32; UNIT_SAMPLES]));
        Self {
            chunks,
            cursor: 0,
            trailing_silence_secs,
        }
    }

    pub fn with_trailing_silence_secs(self, seconds: u32) -> Self {
        let audio_chunks = self
            .chunks
            .iter()
            .take(
                self.chunks
                    .len()
                    .saturating_sub(self.trailing_silence_secs as usize),
            )
            .cloned()
            .collect::<Vec<_>>();
        Self::from_samples(
            &audio_chunks.into_iter().flatten().collect::<Vec<_>>(),
            seconds,
        )
    }

    pub fn next_chunk(&mut self) -> Option<Vec<f32>> {
        let chunk = self.chunks.get(self.cursor).cloned();
        if chunk.is_some() {
            self.cursor += 1;
        }
        chunk
    }

    pub fn reset(&mut self) {
        self.cursor = 0;
    }

    pub fn remaining(&self) -> usize {
        self.chunks.len().saturating_sub(self.cursor)
    }
}

impl Iterator for WavReplaySource {
    type Item = Vec<f32>;

    fn next(&mut self) -> Option<Self::Item> {
        self.next_chunk()
    }
}

fn validate_wav_spec(spec: WavSpec) -> Result<(), MiniCpmError> {
    if spec.sample_rate != INPUT_SAMPLE_RATE {
        return Err(MiniCpmError::Protocol(format!(
            "expected 16 kHz WAV, got {} Hz",
            spec.sample_rate
        )));
    }
    if spec.channels != 1 {
        return Err(MiniCpmError::Protocol(format!(
            "expected mono WAV, got {} channels",
            spec.channels
        )));
    }
    if !matches!(spec.bits_per_sample, 8 | 16 | 24 | 32) {
        return Err(MiniCpmError::Protocol(format!(
            "unsupported WAV bit depth: {}",
            spec.bits_per_sample
        )));
    }
    Ok(())
}

pub fn encode_pcm_f32_le_base64(samples: &[f32]) -> String {
    let mut bytes = Vec::with_capacity(samples.len().saturating_mul(4));
    for sample in samples {
        bytes.extend_from_slice(&sample.to_le_bytes());
    }
    BASE64.encode(bytes)
}

pub fn decode_pcm_f32_le_base64(b64: &str) -> Result<Vec<f32>, MiniCpmError> {
    let bytes = BASE64.decode(b64)?;
    if bytes.len() % 4 != 0 {
        return Err(MiniCpmError::InvalidPcmLength(bytes.len()));
    }
    Ok(bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|chunk| f32::from_le_bytes(*chunk))
        .collect())
}

/// A bounded, cloneable playback queue.  Poisoned mutexes are recovered so a
/// panic in one audio consumer cannot permanently disable barge-in.
#[derive(Debug, Clone)]
pub struct PcmRingBuffer {
    inner: Arc<Mutex<VecDeque<f32>>>,
    capacity: usize,
}

impl Default for PcmRingBuffer {
    fn default() -> Self {
        Self::with_capacity(DEFAULT_PLAYBACK_CAPACITY)
    }
}

impl PcmRingBuffer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            inner: Arc::new(Mutex::new(VecDeque::new())),
            capacity,
        }
    }

    fn lock(&self) -> MutexGuard<'_, VecDeque<f32>> {
        self.inner.lock().unwrap_or_else(|error| error.into_inner())
    }

    pub fn push(&self, samples: &[f32]) {
        let mut buffer = self.lock();
        if self.capacity == 0 {
            buffer.clear();
            return;
        }
        if samples.len() > self.capacity {
            buffer.clear();
            buffer.extend(samples[samples.len() - self.capacity..].iter().copied());
            return;
        }
        buffer.extend(samples.iter().copied());
        let excess = buffer.len().saturating_sub(self.capacity);
        if excess > 0 {
            buffer.drain(..excess);
        }
    }

    pub fn pop_chunk(&self, len: usize) -> Vec<f32> {
        let mut buffer = self.lock();
        let take = len.min(buffer.len());
        buffer.drain(..take).collect()
    }

    pub fn len(&self) -> usize {
        self.lock().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn flush(&self) {
        self.lock().clear();
    }
}

pub fn encode_session_init(
    dialect: MiniCpmDialect,
    generate_audio: bool,
    system_prompt: impl AsRef<str>,
) -> Value {
    let prompt = system_prompt.as_ref();
    match dialect {
        MiniCpmDialect::OpenbmbFcDuplex => json!({
            "type": "session.init",
            "payload": {
                "fc_duplex": true,
                "generate_audio": generate_audio,
                "system": { "segments": [{ "kind": "text", "text": prompt }] },
                "tools": minicpm_cua_tools_schema(dialect)
            }
        }),
        MiniCpmDialect::OpenaiCompat => json!({
            "type": "session.update",
            "session": {
                "fc_duplex": true,
                "generate_audio": generate_audio,
                "instructions": prompt,
                "tools": minicpm_cua_tools_schema(dialect)
            }
        }),
    }
}

pub fn encode_input_append(
    dialect: MiniCpmDialect,
    input_id: impl AsRef<str>,
    audio_b64: impl AsRef<str>,
    video_frames: &[String],
) -> Value {
    let input_id = input_id.as_ref();
    let audio_b64 = audio_b64.as_ref();
    match dialect {
        MiniCpmDialect::OpenbmbFcDuplex => json!({
            "type": "input.append",
            "input": {
                "input_id": input_id,
                "audio": audio_b64,
                "video_frames": video_frames
            }
        }),
        MiniCpmDialect::OpenaiCompat => json!({
            "type": "input.append",
            "input": {
                "input_id": input_id,
                "audio_base64": audio_b64,
                "video_frames": video_frames
            }
        }),
    }
}

pub fn encode_standalone_event(
    dialect: MiniCpmDialect,
    event_type: impl AsRef<str>,
    content: impl AsRef<str>,
) -> Value {
    let event_type = event_type.as_ref();
    let content = content.as_ref();
    match dialect {
        MiniCpmDialect::OpenbmbFcDuplex => json!({
            "type": "input.standalone_event",
            "event_type": event_type,
            "content": content
        }),
        MiniCpmDialect::OpenaiCompat => json!({
            "type": "conversation.item.create",
            "item": {
                "type": "message",
                "role": "user",
                "content": [{ "type": "input_text", "text": content }]
            }
        }),
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum MiniCpmServerEvent {
    SessionCreated {
        session_id: String,
    },
    SessionUpdated,
    TextDelta {
        text: String,
    },
    AudioDelta {
        audio_b64: String,
    },
    ToolCallBegin {
        tool_call_id: String,
        name: String,
    },
    ToolCallDone {
        tool_call_id: String,
        name: String,
        arguments: Value,
    },
    ResponseDone {
        unit_index: Option<u64>,
        text: Option<String>,
    },
    SessionClosed {
        session_id: Option<String>,
        reason: Option<String>,
    },
    BargeIn,
    Error {
        message: String,
    },
    /// Client-bound frames in the capture, duplicate tool deltas, and other
    /// informational events which need no foreground action.
    Ignored,
}

/// Decode either a bare server event or one of the `{dir, ev}` capture rows in
/// `docs/wire_sample.jsonl`.  Capture rows in the client-to-server direction are
/// intentionally ignored, allowing the complete trace to be replayed verbatim.
pub fn decode_server_event(raw: &str) -> Result<MiniCpmServerEvent, MiniCpmError> {
    let wire: Value = serde_json::from_str(raw)?;
    let event = if let Some(direction) = wire.get("dir").and_then(Value::as_str) {
        if direction != "s2c" {
            return Ok(MiniCpmServerEvent::Ignored);
        }
        wire.get("ev")
            .or_else(|| wire.get("event"))
            .cloned()
            .ok_or_else(|| MiniCpmError::Protocol("capture row has no event".to_string()))?
    } else if wire.get("ev").is_some() || wire.get("event").is_some() {
        wire.get("ev")
            .or_else(|| wire.get("event"))
            .cloned()
            .ok_or_else(|| MiniCpmError::Protocol("capture row has no event".to_string()))?
    } else {
        wire
    };
    decode_event_value(&event)
}

fn decode_event_value(event: &Value) -> Result<MiniCpmServerEvent, MiniCpmError> {
    let event_type = event
        .get("type")
        .and_then(Value::as_str)
        .ok_or_else(|| MiniCpmError::Protocol("event has no string type".to_string()))?;

    if matches!(event_type, "error" | "response.error") {
        if event.pointer("/sglang/fatal").and_then(Value::as_bool) == Some(false) {
            let message =
                error_message(event).unwrap_or_else(|| "non-fatal SGLang notice".to_string());
            tracing::warn!(%message, "ignoring non-fatal MiniCPM server notice");
            return Ok(MiniCpmServerEvent::Ignored);
        }
        return Ok(MiniCpmServerEvent::Error {
            message: error_message(event).unwrap_or_else(|| "server error".to_string()),
        });
    }

    match event_type {
        "session.created" => Ok(MiniCpmServerEvent::SessionCreated {
            session_id: required_string(event, "/session_id")?.to_string(),
        }),
        "session.updated" => Ok(MiniCpmServerEvent::SessionUpdated),
        "response.output.delta" => decode_output_delta(event),
        "response.audio.delta" => {
            let audio = optional_string(event, "/delta")
                .or_else(|| optional_string(event, "/audio"))
                .ok_or_else(|| MiniCpmError::Protocol("audio delta has no payload".to_string()))?;
            Ok(MiniCpmServerEvent::AudioDelta {
                audio_b64: audio.to_string(),
            })
        }
        "response.tool_call.begin" => Ok(MiniCpmServerEvent::ToolCallBegin {
            tool_call_id: required_string(event, "/tool_call_id")?.to_string(),
            name: optional_string(event, "/call/name")
                .or_else(|| optional_string(event, "/name"))
                .unwrap_or_default()
                .to_string(),
        }),
        "response.tool_call.done" => {
            let (tool_call_id, name, arguments) = decode_openbmb_tool_call(event)?;
            Ok(MiniCpmServerEvent::ToolCallDone {
                tool_call_id,
                name,
                arguments,
            })
        }
        "response.function_call_arguments.done" => {
            let tool_call_id = required_string(event, "/call_id")?.to_string();
            let name = required_string(event, "/name")?.to_string();
            let arguments = parse_arguments(event.get("arguments"))?;
            Ok(MiniCpmServerEvent::ToolCallDone {
                tool_call_id,
                name,
                arguments,
            })
        }
        "response.done" => Ok(MiniCpmServerEvent::ResponseDone {
            unit_index: event.get("unit_index").and_then(Value::as_u64),
            text: optional_string(event, "/text").map(str::to_string),
        }),
        "session.closed" => Ok(MiniCpmServerEvent::SessionClosed {
            session_id: optional_string(event, "/session_id").map(str::to_string),
            reason: optional_string(event, "/reason").map(str::to_string),
        }),
        "input_audio_buffer.speech_started" => Ok(MiniCpmServerEvent::BargeIn),
        // Unknown and client-originated event types are forward-compatible
        // no-ops rather than reasons to tear down a live duplex session.
        _ => Ok(MiniCpmServerEvent::Ignored),
    }
}

fn decode_output_delta(event: &Value) -> Result<MiniCpmServerEvent, MiniCpmError> {
    let kind = event
        .get("kind")
        .and_then(Value::as_str)
        .unwrap_or_default();
    match kind {
        // The authoritative done event follows; never dispatch this duplicate.
        "tool_call" => Ok(MiniCpmServerEvent::Ignored),
        "text" => Ok(MiniCpmServerEvent::TextDelta {
            text: optional_string(event, "/delta")
                .or_else(|| optional_string(event, "/text"))
                .unwrap_or_default()
                .to_string(),
        }),
        "audio" => {
            let audio = optional_string(event, "/audio")
                .or_else(|| optional_string(event, "/delta"))
                .ok_or_else(|| {
                    MiniCpmError::Protocol("audio output delta has no payload".to_string())
                })?;
            Ok(MiniCpmServerEvent::AudioDelta {
                audio_b64: audio.to_string(),
            })
        }
        // Listen deltas carry VAD probabilities, not a foreground command.
        "listen" => Ok(MiniCpmServerEvent::Ignored),
        _ => Ok(MiniCpmServerEvent::Ignored),
    }
}

fn decode_openbmb_tool_call(event: &Value) -> Result<(String, String, Value), MiniCpmError> {
    let tool_call_id = required_string(event, "/tool_call_id")?.to_string();
    let name = required_string(event, "/call/name")?.to_string();
    let arguments = parse_arguments(event.pointer("/call/arguments"))?;
    Ok((tool_call_id, name, arguments))
}

fn parse_arguments(value: Option<&Value>) -> Result<Value, MiniCpmError> {
    match value {
        None | Some(Value::Null) => Ok(json!({})),
        Some(Value::String(raw)) => serde_json::from_str(raw).map_err(|_| {
            MiniCpmError::Protocol("tool arguments string is not valid JSON".to_string())
        }),
        Some(value) => Ok(value.clone()),
    }
}

fn required_string<'a>(value: &'a Value, pointer: &str) -> Result<&'a str, MiniCpmError> {
    optional_string(value, pointer)
        .ok_or_else(|| MiniCpmError::Protocol(format!("missing string at {pointer}")))
}

fn optional_string<'a>(value: &'a Value, pointer: &str) -> Option<&'a str> {
    value.pointer(pointer).and_then(Value::as_str)
}

fn error_message(event: &Value) -> Option<String> {
    optional_string(event, "/error/message")
        .or_else(|| optional_string(event, "/message"))
        .or_else(|| event.get("error").and_then(Value::as_str))
        .map(str::to_string)
}

/// Execute one of the four foreground tools without awaiting the EventBus.
/// A full or closed command queue is reported to the model instead of blocking
/// the one-second input ticker.
pub fn dispatch_cua_tool(
    bus: &EventBus,
    dialect: MiniCpmDialect,
    call_id: &str,
    name: &str,
    arguments: impl Borrow<Value>,
) -> Value {
    let payload = dispatch_cua_payload(bus, name, arguments.borrow());
    format_tool_result(dialect, call_id, &payload)
}

/// Dialect-first convenience wrapper for callers which build wire frames in
/// the same order as `encode_session_init`.
pub fn dispatch_cua_tool_with_dialect(
    dialect: MiniCpmDialect,
    bus: &EventBus,
    call_id: &str,
    name: &str,
    arguments: impl Borrow<Value>,
) -> Value {
    dispatch_cua_tool(bus, dialect, call_id, name, arguments)
}

fn dispatch_cua_payload(bus: &EventBus, name: &str, arguments: &Value) -> Value {
    let arguments = match normalize_arguments(arguments) {
        Ok(value) => value,
        Err(message) => return tool_error(&message),
    };

    match name {
        "start_cua_task" => {
            let goal = match required_goal(&arguments) {
                Ok(goal) => goal,
                Err(message) => return tool_error(&message),
            };
            let mode = match parse_mode(arguments.get("mode")) {
                Ok(mode) => mode,
                Err(message) => return tool_error(&message),
            };
            send_tool_command(
                bus,
                AppCommand::StartTask { goal, mode },
                json!({ "ok": true, "status": "running" }),
            )
        }
        "update_cua_goal" => {
            let goal = match required_goal(&arguments) {
                Ok(goal) => goal,
                Err(message) => return tool_error(&message),
            };
            send_tool_command(
                bus,
                AppCommand::UpdateGoal { goal },
                json!({ "ok": true, "status": "updated" }),
            )
        }
        "pause_or_stop_cua" => {
            let action = arguments.get("action").and_then(Value::as_str);
            let (command, status) = match action {
                Some("pause") => (AppCommand::Pause, "paused"),
                Some("resume") => (AppCommand::Resume, "running"),
                Some("stop") => (AppCommand::Stop, "stopped"),
                _ => return tool_error("pause_or_stop_cua requires pause, resume, or stop"),
            };
            send_tool_command(bus, command, json!({ "ok": true, "status": status }))
        }
        "get_cua_status" => json!({
            "ok": true,
            "state": "idle",
            "step": 0,
            "route": "fast",
            "plan": null,
            "last_action": null
        }),
        _ => tool_error("unknown CUA tool"),
    }
}

fn normalize_arguments(arguments: &Value) -> Result<Value, String> {
    match arguments {
        Value::String(raw) => serde_json::from_str(raw)
            .map_err(|_| "tool arguments must be a JSON object".to_string()),
        Value::Object(_) => Ok(arguments.clone()),
        _ => Err("tool arguments must be a JSON object".to_string()),
    }
}

fn required_goal(arguments: &Value) -> Result<String, String> {
    let goal = arguments
        .get("goal")
        .and_then(Value::as_str)
        .ok_or_else(|| "tool requires a string goal".to_string())?;
    if goal.trim().is_empty() {
        return Err("tool goal must not be empty".to_string());
    }
    Ok(goal.to_string())
}

fn parse_mode(value: Option<&Value>) -> Result<Option<SkyCuaMode>, String> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(mode)) => match mode.as_str() {
            "dual" => Ok(Some(SkyCuaMode::SkycuaDual)),
            "fast" => Ok(Some(SkyCuaMode::SkycuaFast)),
            "think" => Ok(Some(SkyCuaMode::NativeThink)),
            _ => Err("CUA mode must be dual, fast, or think".to_string()),
        },
        _ => Err("CUA mode must be a string".to_string()),
    }
}

fn send_tool_command(bus: &EventBus, command: AppCommand, success: Value) -> Value {
    match bus.cmds_tx.try_send(command) {
        Ok(()) => success,
        Err(_) => tool_error("EventBus command queue is full or closed"),
    }
}

fn tool_error(message: &str) -> Value {
    json!({ "ok": false, "error": message })
}

enum ClientControl {
    Notify(Value),
    Stop,
}

/// Owns one live session.  Audio producers only enqueue samples; the session
/// task owns the socket and therefore remains responsive to barge-in and tools.
pub struct MiniCpmVoiceClient {
    ws_url: String,
    bearer_token: Option<String>,
    dialect: MiniCpmDialect,
    system_prompt: String,
    generate_audio: bool,
    pub bus: EventBus,
    pub audio_out: PcmRingBuffer,
    audio_queue: Arc<Mutex<VecDeque<Vec<f32>>>>,
    video_frames: Arc<Mutex<Vec<String>>>,
    control_tx: Option<mpsc::Sender<ClientControl>>,
    session_task: Option<JoinHandle<()>>,
}

impl MiniCpmVoiceClient {
    pub fn new(
        ws_url: impl Into<String>,
        bearer_token: Option<String>,
        dialect: MiniCpmDialect,
        system_prompt: impl Into<String>,
        bus: EventBus,
        audio_out: PcmRingBuffer,
    ) -> Self {
        Self {
            ws_url: ws_url.into(),
            bearer_token: bearer_token.filter(|token| !token.trim().is_empty()),
            dialect,
            system_prompt: system_prompt.into(),
            generate_audio: true,
            bus,
            audio_out,
            audio_queue: Arc::new(Mutex::new(VecDeque::new())),
            video_frames: Arc::new(Mutex::new(Vec::new())),
            control_tx: None,
            session_task: None,
        }
    }

    pub fn with_generate_audio(mut self, enabled: bool) -> Self {
        self.generate_audio = enabled;
        self
    }

    pub fn with_video_frames(self, frames: Vec<String>) -> Self {
        *lock_mutex(&self.video_frames) = frames;
        self
    }

    pub fn set_video_frames(&self, frames: Vec<String>) {
        *lock_mutex(&self.video_frames) = frames;
    }

    /// Queue a captured audio unit.  If no unit is available at a tick, the
    /// session sends silence so the full-duplex timeline stays alive.
    pub fn submit_audio(&self, samples: impl AsRef<[f32]>) {
        let mut queue = lock_mutex(&self.audio_queue);
        if queue.len() >= 128 {
            queue.pop_front();
        }
        let mut unit = samples.as_ref().to_vec();
        unit.resize(UNIT_SAMPLES, 0.0);
        unit.truncate(UNIT_SAMPLES);
        queue.push_back(unit);
    }

    pub fn audio_out(&self) -> PcmRingBuffer {
        self.audio_out.clone()
    }

    async fn connect(&self) -> Result<MiniCpmSocket, MiniCpmError> {
        connect_websocket(&self.ws_url, self.bearer_token.as_deref()).await
    }
}

#[async_trait]
impl VoiceController for MiniCpmVoiceClient {
    async fn start(&mut self) -> anyhow::Result<()> {
        if self
            .session_task
            .as_ref()
            .is_some_and(|task| !task.is_finished())
        {
            return Ok(());
        }
        self.session_task = None;
        self.control_tx = None;

        let mut socket = self.connect().await?;
        let init = encode_session_init(self.dialect, self.generate_audio, &self.system_prompt);
        socket.send(Message::text(init.to_string())).await?;

        let (control_tx, control_rx) = mpsc::channel(32);
        let bus = self.bus.clone();
        let audio_out = self.audio_out.clone();
        let audio_queue = Arc::clone(&self.audio_queue);
        let video_frames = Arc::clone(&self.video_frames);
        let dialect = self.dialect;
        let task = tokio::spawn(async move {
            if run_session(
                socket,
                control_rx,
                bus,
                audio_out,
                audio_queue,
                video_frames,
                dialect,
                false,
                Duration::from_millis(500),
            )
            .await
            .is_err()
            {
                // Do not include URLs, credentials, or audio in logs.
                tracing::warn!("MiniCPM live session ended with an error");
            }
        });
        self.control_tx = Some(control_tx);
        self.session_task = Some(task);
        Ok(())
    }

    async fn stop(&mut self) -> anyhow::Result<()> {
        if let Some(control) = self.control_tx.take() {
            let _ = control.try_send(ClientControl::Stop);
        }
        if let Some(mut task) = self.session_task.take() {
            if tokio::time::timeout(Duration::from_secs(1), &mut task)
                .await
                .is_err()
            {
                task.abort();
            }
        }
        self.audio_out.flush();
        Ok(())
    }

    async fn notify_cua_event(&mut self, event: &AppEvent) -> anyhow::Result<()> {
        let Some(content) = cua_notification(event) else {
            return Ok(());
        };
        let Some(control) = self.control_tx.as_ref() else {
            return Ok(());
        };
        let frame = encode_standalone_event(self.dialect, "cua_update", content);
        control
            .try_send(ClientControl::Notify(frame))
            .map_err(|_| {
                MiniCpmError::Channel("live session is not accepting updates".to_string())
            })?;
        Ok(())
    }
}

fn cua_notification(event: &AppEvent) -> Option<String> {
    match event {
        AppEvent::EpisodeStateChanged { state, .. }
            if matches!(
                state.as_str(),
                "completed" | "paused" | "paused_takeover" | "confirm_required" | "error"
            ) =>
        {
            Some(format!("SkyCUA {state}"))
        }
        AppEvent::TakeoverDetected { .. } => Some("SkyCUA paused for human takeover".to_string()),
        AppEvent::SafetyConfirmRequested { .. } => Some("SkyCUA confirmation required".to_string()),
        _ => None,
    }
}

fn lock_mutex<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|error| error.into_inner())
}

type MiniCpmSocket = WebSocketStream<MaybeTlsStream<TcpStream>>;

static RUSTLS_PROVIDER_ONCE: Once = Once::new();

fn install_rustls_provider() {
    RUSTLS_PROVIDER_ONCE.call_once(|| {
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}

async fn connect_websocket(
    url: &str,
    bearer_token: Option<&str>,
) -> Result<MiniCpmSocket, MiniCpmError> {
    install_rustls_provider();
    let mut request = url.into_client_request()?;
    if let Some(token) = bearer_token.filter(|token| !token.trim().is_empty()) {
        let value = HeaderValue::from_str(&format!("Bearer {token}"))
            .map_err(|_| MiniCpmError::InvalidAuthorizationHeader)?;
        request.headers_mut().insert(header::AUTHORIZATION, value);
    }
    let (socket, _) = connect_async(request).await?;
    Ok(socket)
}

#[derive(Debug, Default)]
struct SessionStats {
    session_id: Option<String>,
    units_sent: u64,
    tool_calls: u32,
    max_tick_stall_ms: u64,
    text_replies: Vec<String>,
}

#[allow(clippy::too_many_arguments)]
async fn run_session(
    socket: MiniCpmSocket,
    mut control_rx: mpsc::Receiver<ClientControl>,
    bus: EventBus,
    audio_out: PcmRingBuffer,
    audio_queue: Arc<Mutex<VecDeque<Vec<f32>>>>,
    video_frames: Arc<Mutex<Vec<String>>>,
    dialect: MiniCpmDialect,
    stop_after_drained: bool,
    drain_grace: Duration,
) -> Result<SessionStats, MiniCpmError> {
    let (mut socket_tx, mut socket_rx) = socket.split();
    // An unbounded outbound queue makes tool replies non-blocking even when a
    // remote peer stops reading.  The writer task provides the backpressure.
    let (outbound_tx, mut outbound_rx) = mpsc::unbounded_channel::<Value>();
    let mut writer = tokio::spawn(async move {
        while let Some(frame) = outbound_rx.recv().await {
            if socket_tx
                .send(Message::text(frame.to_string()))
                .await
                .is_err()
            {
                break;
            }
        }
    });

    let mut ticker = tokio::time::interval(Duration::from_secs(1));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    // Consume interval's immediate first tick; subsequent units are paced at
    // one-second intervals.
    ticker.tick().await;
    let mut stats = SessionStats::default();
    let mut unit_index = 0_u64;
    let mut previous_tick = Instant::now();
    let mut drained_at = None;
    let mut result = Ok(());

    loop {
        tokio::select! {
            _ = wait_for_drain(drained_at, drain_grace, stop_after_drained) => break,
            _ = ticker.tick() => {
                if stop_after_drained && drained_at.is_some() {
                    // The probe has finished its WAV units; keep listening for
                    // replies without adding silence units during a long grace.
                    continue;
                }
                let now = Instant::now();
                stats.max_tick_stall_ms = stats.max_tick_stall_ms.max(duration_ms(now.duration_since(previous_tick)));
                previous_tick = now;
                let chunk = lock_mutex(&audio_queue).pop_front();
                let samples = chunk.unwrap_or_else(|| vec![0.0_f32; UNIT_SAMPLES]);
                let input_id = format!("unit_{unit_index:06}");
                let frames = lock_mutex(&video_frames).clone();
                let frame = encode_input_append(
                    dialect,
                    input_id,
                    encode_pcm_f32_le_base64(&samples),
                    &frames,
                );
                if outbound_tx.send(frame).is_ok() {
                    stats.units_sent = stats.units_sent.saturating_add(1);
                }
                unit_index = unit_index.saturating_add(1);
                if stop_after_drained
                    && lock_mutex(&audio_queue).is_empty()
                    && drained_at.is_none()
                {
                    drained_at = Some(now);
                }
            }
            control = control_rx.recv() => {
                match control {
                    Some(ClientControl::Notify(frame)) => {
                        let _ = outbound_tx.send(frame);
                    }
                    Some(ClientControl::Stop) | None => break,
                }
            }
            incoming = socket_rx.next() => {
                match incoming {
                    Some(Ok(Message::Text(text))) => {
                        match decode_server_event(text.as_str()) {
                            Ok(event) => {
                                match handle_server_event(
                                    event,
                                    dialect,
                                    &bus,
                                    &audio_out,
                                    &outbound_tx,
                                    &mut stats,
                                ) {
                                    Ok(true) => break,
                                    Ok(false) => {}
                                    Err(error) => {
                                        result = Err(error);
                                        break;
                                    }
                                }
                            }
                            Err(_) => {
                                tracing::warn!("ignoring malformed MiniCPM server event");
                            }
                        }
                    }
                    Some(Ok(Message::Close(_))) | None => break,
                    Some(Ok(_)) => {}
                    Some(Err(error)) => {
                        result = Err(MiniCpmError::WebSocket(error));
                        break;
                    }
                }
            }
        }
    }

    drop(outbound_tx);
    // Let already queued tool results reach the peer before closing the socket.
    if tokio::time::timeout(Duration::from_millis(250), &mut writer)
        .await
        .is_err()
    {
        writer.abort();
    }
    result.map(|()| stats)
}

async fn wait_for_drain(drained_at: Option<Instant>, grace: Duration, enabled: bool) {
    if !enabled {
        std::future::pending::<()>().await;
        return;
    }
    if let Some(at) = drained_at {
        tokio::time::sleep_until(tokio::time::Instant::from_std(at + grace)).await;
    } else {
        std::future::pending::<()>().await;
    }
}

fn duration_ms(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

fn handle_server_event(
    event: MiniCpmServerEvent,
    dialect: MiniCpmDialect,
    bus: &EventBus,
    audio_out: &PcmRingBuffer,
    outbound_tx: &mpsc::UnboundedSender<Value>,
    stats: &mut SessionStats,
) -> Result<bool, MiniCpmError> {
    match event {
        MiniCpmServerEvent::SessionCreated { session_id } => {
            stats.session_id = Some(session_id);
        }
        MiniCpmServerEvent::SessionUpdated | MiniCpmServerEvent::Ignored => {}
        MiniCpmServerEvent::TextDelta { text } => record_text(stats, bus, text),
        MiniCpmServerEvent::AudioDelta { audio_b64 } => {
            match decode_pcm_f32_le_base64(&audio_b64) {
                Ok(samples) => audio_out.push(&samples),
                Err(_) => tracing::warn!("ignoring invalid MiniCPM audio delta"),
            }
        }
        MiniCpmServerEvent::ToolCallBegin { name, .. } => {
            bus.emit(AppEvent::VoiceEvent {
                kind: "tool_call".to_string(),
                text: Some(name),
            });
        }
        MiniCpmServerEvent::ToolCallDone {
            tool_call_id,
            name,
            arguments,
        } => {
            stats.tool_calls = stats.tool_calls.saturating_add(1);
            let frame = dispatch_cua_tool(bus, dialect, &tool_call_id, &name, &arguments);
            let _ = outbound_tx.send(frame);
        }
        MiniCpmServerEvent::ResponseDone { text, .. } => {
            if let Some(text) = text.filter(|text| !text.is_empty()) {
                record_text(stats, bus, text);
            }
        }
        MiniCpmServerEvent::SessionClosed { .. } => return Ok(true),
        MiniCpmServerEvent::BargeIn => {
            audio_out.flush();
            bus.emit(AppEvent::VoiceEvent {
                kind: "barge_in".to_string(),
                text: None,
            });
        }
        MiniCpmServerEvent::Error { message } => {
            return Err(MiniCpmError::Server(message));
        }
    }
    Ok(false)
}

fn record_text(stats: &mut SessionStats, bus: &EventBus, text: String) {
    if text.is_empty() || stats.text_replies.last() == Some(&text) {
        return;
    }
    stats.text_replies.push(text.clone());
    bus.emit(AppEvent::VoiceEvent {
        kind: "text".to_string(),
        text: Some(text),
    });
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct ProbeReport {
    pub connected: bool,
    pub session_id: Option<String>,
    pub dialect: MiniCpmDialect,
    pub units_sent: u64,
    pub tool_calls: u32,
    pub max_tick_stall_ms: u64,
    pub text_replies: Vec<String>,
}

/// Connect, replay a WAV at the one-second TDM cadence, and collect the
/// foreground protocol observations needed by the CLI smoke test.
pub async fn probe_and_replay(
    ws_url: impl Into<String>,
    bearer_token: Option<String>,
    dialect: MiniCpmDialect,
    wav_path: impl AsRef<Path>,
    video_frame: Option<String>,
    bus: EventBus,
) -> Result<ProbeReport, MiniCpmError> {
    let source = WavReplaySource::new(wav_path)?;
    probe_and_replay_with_options(
        ws_url,
        bearer_token,
        dialect,
        source,
        video_frame,
        bus,
        Duration::from_millis(500),
    )
    .await
}

/// Variant of `probe_and_replay` which accepts an in-memory source and a
/// bounded drain grace period.  This is useful for deterministic mock servers.
pub async fn probe_and_replay_with_options(
    ws_url: impl Into<String>,
    bearer_token: Option<String>,
    dialect: MiniCpmDialect,
    mut source: WavReplaySource,
    video_frame: Option<String>,
    bus: EventBus,
    drain_grace: Duration,
) -> Result<ProbeReport, MiniCpmError> {
    let url = ws_url.into();
    let chunks = source.by_ref().collect::<Vec<_>>();
    let audio_queue = Arc::new(Mutex::new(chunks.into()));
    let video_frames = Arc::new(Mutex::new(video_frame.into_iter().collect()));
    let audio_out = PcmRingBuffer::new();
    let mut socket = connect_websocket(&url, bearer_token.as_deref()).await?;
    let init = encode_session_init(
        dialect,
        true,
        "You are a concise Linux desktop companion. Answer in one short sentence or call a CUA tool.",
    );
    socket.send(Message::text(init.to_string())).await?;
    let (control_tx, control_rx) = mpsc::channel(8);
    // The probe owns the control sender only to keep the channel alive until
    // the session has drained; no background notifications are needed.
    let stats = run_session(
        socket,
        control_rx,
        bus,
        audio_out,
        audio_queue,
        video_frames,
        dialect,
        true,
        drain_grace,
    )
    .await;
    drop(control_tx);
    let stats = stats?;
    Ok(ProbeReport {
        connected: true,
        session_id: stats.session_id,
        dialect,
        units_sent: stats.units_sent,
        tool_calls: stats.tool_calls,
        max_tick_stall_ms: stats.max_tick_stall_ms,
        text_replies: stats.text_replies,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replays_every_captured_wire_row() {
        let trace = include_str!("../../../../../docs/wire_sample.jsonl");
        let mut rows = 0;
        let mut tool_calls = 0;
        let mut duplicate_deltas = 0;
        for line in trace.lines().filter(|line| !line.trim().is_empty()) {
            rows += 1;
            let is_duplicate = serde_json::from_str::<Value>(line)
                .ok()
                .and_then(|value| {
                    value
                        .pointer("/ev/kind")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                })
                .as_deref()
                == Some("tool_call");
            match decode_server_event(line) {
                Ok(MiniCpmServerEvent::ToolCallDone { .. }) => tool_calls += 1,
                Ok(MiniCpmServerEvent::Ignored) if is_duplicate => duplicate_deltas += 1,
                Ok(_) => {}
                Err(error) => panic!("wire row {rows} failed: {error}"),
            }
        }
        assert_eq!(rows, 56);
        assert_eq!(tool_calls, 5);
        assert_eq!(duplicate_deltas, 5);
    }

    #[test]
    fn ignores_nonfatal_sglang_notice() {
        let event = decode_server_event(
            r#"{"type":"error","sglang":{"fatal":false},"error":{"message":"frame unit already cut"}}"#,
        )
        .unwrap();
        assert!(matches!(event, MiniCpmServerEvent::Ignored));
    }

    #[test]
    fn decodes_openai_tool_arguments_and_barge_in() {
        let event = decode_server_event(
            r#"{"type":"response.function_call_arguments.done","call_id":"c-1","name":"update_cua_goal","arguments":"{\"goal\":\"new goal\"}"}"#,
        )
        .unwrap();
        match event {
            MiniCpmServerEvent::ToolCallDone {
                tool_call_id,
                name,
                arguments,
            } => {
                assert_eq!(tool_call_id, "c-1");
                assert_eq!(name, "update_cua_goal");
                assert_eq!(arguments["goal"], "new goal");
            }
            other => panic!("unexpected event: {other:?}"),
        }
        assert!(matches!(
            decode_server_event(r#"{"type":"input_audio_buffer.speech_started"}"#).unwrap(),
            MiniCpmServerEvent::BargeIn
        ));
    }

    #[test]
    fn encodes_both_dialects() {
        let openbmb = encode_session_init(MiniCpmDialect::OpenbmbFcDuplex, false, "prompt");
        assert_eq!(openbmb["type"], "session.init");
        assert_eq!(openbmb["payload"]["fc_duplex"], true);
        assert_eq!(
            openbmb["payload"]["system"]["segments"][0]["text"],
            "prompt"
        );
        assert_eq!(
            openbmb["payload"]["tools"].as_array().map(Vec::len),
            Some(4)
        );

        let openai = encode_session_init(MiniCpmDialect::OpenaiCompat, true, "prompt");
        assert_eq!(openai["type"], "session.update");
        assert_eq!(openai["session"]["instructions"], "prompt");
        assert_eq!(openai["session"]["generate_audio"], true);

        let frames = vec!["jpeg".to_string()];
        let openbmb_input = encode_input_append(
            MiniCpmDialect::OpenbmbFcDuplex,
            "unit_000000",
            "audio",
            &frames,
        );
        assert_eq!(openbmb_input["input"]["audio"], "audio");
        let openai_input = encode_input_append(
            MiniCpmDialect::OpenaiCompat,
            "unit_000000",
            "audio",
            &frames,
        );
        assert_eq!(openai_input["input"]["audio_base64"], "audio");
        assert!(openai_input["input"].get("audio").is_none());

        let standalone =
            encode_standalone_event(MiniCpmDialect::OpenaiCompat, "cua_update", "completed");
        assert_eq!(standalone["item"]["content"][0]["text"], "completed");
    }

    #[test]
    fn pcm_codec_and_playback_ring_roundtrip() {
        let samples = [0.0, 0.25, -1.0, f32::INFINITY];
        let encoded = encode_pcm_f32_le_base64(&samples);
        assert_eq!(
            decode_pcm_f32_le_base64(&encoded).unwrap().to_vec(),
            samples
        );
        assert!(decode_pcm_f32_le_base64("AA==").is_err());

        let ring = PcmRingBuffer::with_capacity(4);
        ring.push(&[1.0, 2.0, 3.0, 4.0, 5.0]);
        assert_eq!(ring.len(), 4);
        assert_eq!(ring.pop_chunk(2), vec![2.0, 3.0]);
        ring.push(&[6.0]);
        ring.flush();
        assert_eq!(ring.len(), 0);
        assert!(ring.pop_chunk(10).is_empty());
    }

    #[test]
    fn dispatches_all_four_tools_without_blocking() {
        let (bus, mut commands) = EventBus::new();
        let start = dispatch_cua_tool(
            &bus,
            MiniCpmDialect::OpenbmbFcDuplex,
            "call-start",
            "start_cua_task",
            json!({"goal": "open mail", "mode": "fast"}),
        );
        assert_eq!(start["tool_call_id"], "call-start");
        assert!(start["content"].as_str().unwrap().len() <= 3000);
        assert!(matches!(
            commands.try_recv().unwrap(),
            AppCommand::StartTask { goal, mode: Some(SkyCuaMode::SkycuaFast) } if goal == "open mail"
        ));

        let update = dispatch_cua_tool(
            &bus,
            MiniCpmDialect::OpenaiCompat,
            "call-update",
            "update_cua_goal",
            json!({"goal": "reply to Alex"}),
        );
        assert_eq!(update["item"]["call_id"], "call-update");
        assert!(matches!(
            commands.try_recv().unwrap(),
            AppCommand::UpdateGoal { goal } if goal == "reply to Alex"
        ));

        for (action, expected) in [
            ("pause", "paused"),
            ("resume", "running"),
            ("stop", "stopped"),
        ] {
            let result = dispatch_cua_tool(
                &bus,
                MiniCpmDialect::OpenbmbFcDuplex,
                "call-action",
                "pause_or_stop_cua",
                json!({"action": action}),
            );
            let payload: Value = serde_json::from_str(result["content"].as_str().unwrap()).unwrap();
            assert_eq!(payload["status"], expected);
            let _ = commands.try_recv().unwrap();
        }
        let status = dispatch_cua_tool(
            &bus,
            MiniCpmDialect::OpenbmbFcDuplex,
            "call-status",
            "get_cua_status",
            json!({}),
        );
        assert!(status["content"].as_str().unwrap().contains("state"));
        assert!(commands.try_recv().is_err());
    }

    #[test]
    fn wav_replay_pads_units_and_appends_silence() {
        let wav = generated_wav(&[0.25; UNIT_SAMPLES + 1]);
        let mut source = WavReplaySource::from_wav_bytes_with_trailing_silence(wav, 1).unwrap();
        let first = source.next_chunk().unwrap();
        let second = source.next_chunk().unwrap();
        let silence = source.next_chunk().unwrap();
        assert_eq!(first.len(), UNIT_SAMPLES);
        assert_eq!(second.len(), UNIT_SAMPLES);
        assert_eq!(second[1], 0.0);
        assert!(silence.iter().all(|sample| *sample == 0.0));
        assert!(source.next_chunk().is_none());
    }

    #[test]
    fn reads_repository_audio_fixture() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../eval/audio_fixtures/request-01-af_heart.wav");
        let mut source = WavReplaySource::from_wav_file_with_trailing_silence(path, 0).unwrap();
        let chunk = source.next_chunk().unwrap();
        assert_eq!(chunk.len(), UNIT_SAMPLES);
        assert!(chunk.iter().any(|sample| sample.abs() > 0.0));
    }

    pub(super) fn generated_wav(samples: &[f32]) -> Vec<u8> {
        let spec = WavSpec {
            channels: 1,
            sample_rate: INPUT_SAMPLE_RATE,
            bits_per_sample: 32,
            sample_format: SampleFormat::Float,
        };
        let mut cursor = Cursor::new(Vec::new());
        {
            let mut writer = hound::WavWriter::new(&mut cursor, spec).unwrap();
            for sample in samples {
                writer.write_sample(*sample).unwrap();
            }
            writer.finalize().unwrap();
        }
        cursor.into_inner()
    }
}

#[cfg(test)]
mod mock_tests {
    use super::*;
    use tokio::net::TcpListener;
    use tokio_tungstenite::accept_async;

    #[tokio::test]
    async fn mock_ws_dispatches_tools_and_flushes_for_both_dialects() {
        for dialect in [
            MiniCpmDialect::OpenbmbFcDuplex,
            MiniCpmDialect::OpenaiCompat,
        ] {
            run_mock_dialect(dialect).await;
        }
    }

    async fn run_mock_dialect(dialect: MiniCpmDialect) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut socket = accept_async(stream).await.unwrap();
            let mut input_count = 0_u32;
            let mut expected_calls = VecDeque::new();
            let mut results = 0_u32;
            while let Some(message) = socket.next().await {
                let message = message.unwrap();
                let text = match message {
                    Message::Text(text) => text.to_string(),
                    Message::Close(_) => break,
                    _ => continue,
                };
                let value: Value = serde_json::from_str(&text).unwrap();
                match value["type"].as_str() {
                    Some("session.init" | "session.update") => {
                        let tools = if dialect == MiniCpmDialect::OpenbmbFcDuplex {
                            value["payload"]["tools"].as_array().unwrap()
                        } else {
                            value["session"]["tools"].as_array().unwrap()
                        };
                        assert_eq!(tools.len(), 4);
                        socket
                            .send(Message::text(
                                json!({"type": "session.created", "session_id": "mock-session"})
                                    .to_string(),
                            ))
                            .await
                            .unwrap();
                    }
                    Some("input.append") => {
                        input_count += 1;
                        let audio = if dialect == MiniCpmDialect::OpenbmbFcDuplex {
                            value["input"]["audio"].as_str().unwrap()
                        } else {
                            value["input"]["audio_base64"].as_str().unwrap()
                        };
                        assert_eq!(decode_pcm_f32_le_base64(audio).unwrap().len(), UNIT_SAMPLES);
                        assert_eq!(value["input"]["video_frames"].as_array().unwrap().len(), 1);
                        if input_count == 1 {
                            expected_calls.push_back("start-call");
                            send_mock_tool(
                                &mut socket,
                                dialect,
                                "start-call",
                                "start_cua_task",
                                json!({"goal": "first goal", "mode": "dual"}),
                            )
                            .await;
                        } else if input_count == 2 {
                            expected_calls.push_back("update-call");
                            send_mock_tool(
                                &mut socket,
                                dialect,
                                "update-call",
                                "update_cua_goal",
                                json!({"goal": "second goal"}),
                            )
                            .await;
                        }
                    }
                    _ => {}
                }

                let result = match (dialect, value["type"].as_str()) {
                    (MiniCpmDialect::OpenbmbFcDuplex, Some("input.tool_result")) => Some((
                        value["tool_call_id"].as_str().unwrap(),
                        value["content"].as_str().unwrap(),
                    )),
                    (MiniCpmDialect::OpenaiCompat, Some("conversation.item.create"))
                        if value["item"]["type"] == "function_call_output" =>
                    {
                        Some((
                            value["item"]["call_id"].as_str().unwrap(),
                            value["item"]["output"].as_str().unwrap(),
                        ))
                    }
                    _ => None,
                };
                if let Some((call_id, output)) = result {
                    assert_eq!(expected_calls.pop_front(), Some(call_id));
                    assert!(!output.trim().is_empty());
                    assert!(output.chars().count() <= 3000);
                    let payload: Value = serde_json::from_str(output).unwrap();
                    assert_eq!(payload["ok"], true);
                    results += 1;
                    if results == 2 {
                        socket
                            .send(Message::text(
                                json!({"type": "input_audio_buffer.speech_started"}).to_string(),
                            ))
                            .await
                            .unwrap();
                        socket.send(Message::Close(None)).await.unwrap();
                        break;
                    }
                }
            }
        });

        let (bus, mut commands) = EventBus::new();
        let audio_out = PcmRingBuffer::new();
        audio_out.push(&[0.5_f32; 128]);
        let mut client = MiniCpmVoiceClient::new(
            format!("ws://{address}/v1/realtime"),
            None,
            dialect,
            "mock companion",
            bus,
            audio_out.clone(),
        )
        .with_video_frames(vec!["jpeg-frame".to_string()]);
        let wav = super::tests::generated_wav(&[0.0_f32; UNIT_SAMPLES]);
        let mut source = WavReplaySource::from_wav_bytes_with_trailing_silence(wav, 0).unwrap();
        client.submit_audio(source.next_chunk().unwrap());
        client.start().await.unwrap();

        let first = tokio::time::timeout(Duration::from_secs(6), commands.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(
            first,
            AppCommand::StartTask {
                goal,
                mode: Some(SkyCuaMode::SkycuaDual)
            } if goal == "first goal"
        ));
        let second = tokio::time::timeout(Duration::from_secs(6), commands.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(
            second,
            AppCommand::UpdateGoal { goal } if goal == "second goal"
        ));
        tokio::time::timeout(Duration::from_secs(6), async {
            while !audio_out.is_empty() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        client.stop().await.unwrap();
        tokio::time::timeout(Duration::from_secs(6), server)
            .await
            .unwrap()
            .unwrap();
    }

    #[tokio::test]
    async fn probe_replays_generated_wav_and_collects_report() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut socket = accept_async(stream).await.unwrap();
            while let Some(message) = socket.next().await {
                let message = message.unwrap();
                let Message::Text(text) = message else {
                    continue;
                };
                let value: Value = serde_json::from_str(text.as_str()).unwrap();
                match value["type"].as_str() {
                    Some("session.init" | "session.update") => {
                        socket
                            .send(Message::text(
                                json!({"type": "session.created", "session_id": "probe-session"})
                                    .to_string(),
                            ))
                            .await
                            .unwrap();
                    }
                    Some("input.append") => {
                        socket
                            .send(Message::text(
                                json!({
                                    "type": "response.output.delta",
                                    "kind": "text",
                                    "delta": "hello"
                                })
                                .to_string(),
                            ))
                            .await
                            .unwrap();
                        socket.send(Message::Close(None)).await.unwrap();
                        break;
                    }
                    _ => {}
                }
            }
        });
        let (bus, _commands) = EventBus::new();
        let wav = super::tests::generated_wav(&[0.0_f32; UNIT_SAMPLES]);
        let source = WavReplaySource::from_wav_bytes_with_trailing_silence(wav, 0).unwrap();
        let report = probe_and_replay_with_options(
            format!("ws://{address}/v1/realtime"),
            None,
            MiniCpmDialect::OpenbmbFcDuplex,
            source,
            Some("jpeg-frame".to_string()),
            bus,
            Duration::from_millis(50),
        )
        .await
        .unwrap();
        assert!(report.connected);
        assert_eq!(report.session_id.as_deref(), Some("probe-session"));
        assert_eq!(report.units_sent, 1);
        assert_eq!(report.tool_calls, 0);
        assert_eq!(report.text_replies, vec!["hello"]);
        server.await.unwrap();
    }

    async fn send_mock_tool(
        socket: &mut WebSocketStream<TcpStream>,
        dialect: MiniCpmDialect,
        call_id: &str,
        name: &str,
        arguments: Value,
    ) {
        let event = match dialect {
            MiniCpmDialect::OpenbmbFcDuplex => {
                let duplicate = json!({
                    "type": "response.output.delta",
                    "kind": "tool_call",
                    "call_id": call_id,
                    "name": name,
                    "arguments": arguments.to_string()
                });
                socket
                    .send(Message::text(
                        json!({
                            "type": "response.tool_call.done",
                            "tool_call_id": call_id,
                            "call": {"name": name, "arguments": arguments}
                        })
                        .to_string(),
                    ))
                    .await
                    .unwrap();
                socket
                    .send(Message::text(duplicate.to_string()))
                    .await
                    .unwrap();
                return;
            }
            MiniCpmDialect::OpenaiCompat => {
                let arguments = if call_id == "update-call" {
                    Value::String(arguments.to_string())
                } else {
                    arguments
                };
                json!({
                    "type": "response.function_call_arguments.done",
                    "call_id": call_id,
                    "name": name,
                    "arguments": arguments
                })
            }
        };
        socket.send(Message::text(event.to_string())).await.unwrap();
    }
}
