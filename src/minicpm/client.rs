//! MiniCPM-o 5.5 full-duplex WebSocket client.

use std::{
    collections::{HashMap, HashSet},
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};

use base64::{engine::general_purpose::STANDARD, Engine as _};
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;
use tokio::{
    sync::{mpsc, oneshot, Mutex},
    task::JoinHandle,
    time::MissedTickBehavior,
};
use tokio_tungstenite::{
    connect_async,
    tungstenite::{
        client::IntoClientRequest,
        handshake::client::Request,
        http::{header::AUTHORIZATION, HeaderValue},
        Message,
    },
};
use tokio_util::sync::CancellationToken;

use crate::{
    capture::{AudioSink, AudioSource, CaptureError, FrameSource, CHUNK_SAMPLES_16K},
    config::{MiniCpmConfig, WireDialect},
    cua::{router::CuaRouter, safety::KillSwitch},
    trace::{TraceKind, TraceRecorder},
    ui::{PillStatus, PillUi},
};

use super::protocol::{
    companion_system_prompt, companion_tools_json, decode_server_event, encode_client_frame,
    encode_pcm_f32_le_base64, sanitize_for_wire_sample, ClientFrame, ProtocolError, ServerEvent,
};

const ABORT_USER: &str = r#"{"ok":false,"aborted":true,"reason":"user_abort"}"#;
const ABORT_KILL_SWITCH: &str = r#"{"ok":false,"aborted":true,"reason":"kill_switch_active"}"#;

#[derive(Debug, Error)]
pub enum ClientError {
    #[error("WebSocket connection failed: {0}")]
    Connect(String),
    #[error("WebSocket error: {0}")]
    WebSocket(String),
    #[error("protocol error: {0}")]
    Protocol(#[from] ProtocolError),
    #[error("capture error: {0}")]
    Capture(#[from] CaptureError),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("operation timed out")]
    Timeout,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProbeResult {
    pub connected: bool,
    pub dialect: WireDialect,
    pub received_events: Vec<String>,
    pub roundtrip_ms: u64,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DuplexControl {
    Abort,
    SetTts(bool),
    SetMuted(bool),
    Shutdown,
}

#[async_trait::async_trait]
pub trait ToolExecutor: Send + Sync {
    async fn execute_tool(&self, tool_call_id: &str, name: &str, args: Value) -> String;
}

#[async_trait::async_trait]
impl ToolExecutor for CuaRouter {
    async fn execute_tool(&self, tool_call_id: &str, name: &str, args: Value) -> String {
        self.dispatch_tool(tool_call_id, name, args)
            .await
            .compact_json()
    }
}

#[derive(Default)]
struct ToolRegistry {
    in_flight: HashMap<String, JoinHandle<()>>,
    settled: HashSet<String>,
}

#[derive(Default)]
struct ToolCoordinator {
    registry: Mutex<ToolRegistry>,
    // Serializes result/abort ordering without holding the registry lock during I/O.
    settlement: Mutex<()>,
}

type SharedToolRegistry = Arc<ToolCoordinator>;

#[derive(Default)]
struct PendingToolCall {
    name: String,
    arguments: String,
}

pub struct DuplexClient {
    cfg: MiniCpmConfig,
    frames: Arc<dyn FrameSource>,
    audio_in: Arc<dyn AudioSource>,
    audio_out: Arc<dyn AudioSink>,
    ui: Arc<dyn PillUi>,
    executor: Arc<dyn ToolExecutor>,
    kill_switch: KillSwitch,
    trace: TraceRecorder,
    tts_enabled: Arc<AtomicBool>,
    control_tx: mpsc::UnboundedSender<DuplexControl>,
    control_rx: Mutex<mpsc::UnboundedReceiver<DuplexControl>>,
    shutdown_requested: Arc<AtomicBool>,
}

/// The runtime and client share the same single-session implementation.
pub type DuplexRuntime = DuplexClient;

impl DuplexClient {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        cfg: MiniCpmConfig,
        frames: Arc<dyn FrameSource>,
        audio_in: Arc<dyn AudioSource>,
        audio_out: Arc<dyn AudioSink>,
        ui: Arc<dyn PillUi>,
        executor: Arc<dyn ToolExecutor>,
        kill_switch: KillSwitch,
        trace: TraceRecorder,
    ) -> Self {
        let tts_enabled = Arc::new(AtomicBool::new(cfg.tts_enabled));
        let (control_tx, control_rx) = mpsc::unbounded_channel();
        Self {
            cfg,
            frames,
            audio_in,
            audio_out,
            ui,
            executor,
            kill_switch,
            trace,
            tts_enabled,
            control_tx,
            control_rx: Mutex::new(control_rx),
            shutdown_requested: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn control_sender(&self) -> mpsc::UnboundedSender<DuplexControl> {
        self.control_tx.clone()
    }

    pub fn control_tx(&self) -> mpsc::UnboundedSender<DuplexControl> {
        self.control_sender()
    }

    pub fn tts_enabled(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.tts_enabled)
    }
}

fn authorized_request(cfg: &MiniCpmConfig) -> Result<Request, ClientError> {
    let mut request = cfg
        .ws_url
        .as_str()
        .into_client_request()
        .map_err(|error| ClientError::Connect(error.to_string()))?;
    if let Some(api_key) = cfg.api_key() {
        let value = HeaderValue::from_str(&format!("Bearer {api_key}"))
            .map_err(|_| ClientError::Connect("invalid authorization header".to_string()))?;
        request.headers_mut().insert(AUTHORIZATION, value);
    }
    Ok(request)
}

fn websocket_error(error: tokio_tungstenite::tungstenite::Error) -> ClientError {
    ClientError::WebSocket(error.to_string())
}

fn session_init_frame(generate_audio: bool) -> ClientFrame {
    ClientFrame::SessionInit {
        generate_audio,
        system_prompt: companion_system_prompt(),
        tools: companion_tools_json(),
        tts_prompt_audio: None,
    }
}

async fn enqueue_frame(
    outbound: &mpsc::Sender<String>,
    frame: &ClientFrame,
    dialect: WireDialect,
) -> Result<(), ClientError> {
    let raw = encode_client_frame(frame, dialect)?;
    outbound
        .send(raw)
        .await
        .map_err(|_| ClientError::WebSocket("outbound WebSocket queue closed".to_string()))
}

async fn settle_tool_call(
    registry: &SharedToolRegistry,
    outbound: &mpsc::Sender<String>,
    dialect: WireDialect,
    tool_call_id: String,
    content: String,
    abort_handle: bool,
) -> Result<(), ClientError> {
    let _settlement = registry.settlement.lock().await;
    let mut state = registry.registry.lock().await;
    if state.settled.contains(&tool_call_id) {
        return Ok(());
    }
    if let Some(handle) = state.in_flight.remove(&tool_call_id) {
        if abort_handle {
            handle.abort();
        }
    }
    state.settled.insert(tool_call_id.clone());
    drop(state);
    enqueue_frame(
        outbound,
        &ClientFrame::ToolResult {
            tool_call_id,
            content,
        },
        dialect,
    )
    .await
}

fn event_name(event: &ServerEvent) -> &'static str {
    match event {
        ServerEvent::SessionReady { .. } => "session.ready",
        ServerEvent::UnitStarted { .. } => "response.unit.started",
        ServerEvent::UnitCommitted { .. } => "response.unit.committed",
        ServerEvent::Listen => "response.output.delta:listen",
        ServerEvent::ThinkDelta(_) => "response.think.delta",
        ServerEvent::TextDelta(_) => "response.spoken.delta",
        ServerEvent::TextDone => "response.spoken.end",
        ServerEvent::AudioDeltaPcm24k(_) => "response.audio.delta",
        ServerEvent::ToolCallBegin { .. } => "response.tool_call.begin",
        ServerEvent::ToolCallArgsDelta { .. } => "response.tool_call.delta",
        ServerEvent::ToolCallDone { .. } => "response.tool_call.done",
        ServerEvent::BargeIn => "response.barge_in",
        ServerEvent::Error { .. } => "response.error",
        ServerEvent::Ignored { .. } => "ignored",
    }
}

fn write_wire_sample(path: &Path, lines: &[String]) -> Result<(), ClientError> {
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        std::fs::create_dir_all(parent)?;
    }
    let mut output = String::new();
    for raw in lines {
        output.push_str(&sanitize_for_wire_sample(raw));
        output.push('\n');
    }
    std::fs::write(path, output)?;
    Ok(())
}

/// Probe the configured endpoint with one silent input unit and save only sanitized JSONL.
pub async fn probe_endpoint(
    cfg: &MiniCpmConfig,
    save_wire_sample: Option<&Path>,
) -> Result<ProbeResult, ClientError> {
    let dialect = cfg.dialect;
    let started = Instant::now();
    let mut wire_lines = Vec::new();
    let result = async {
        let request = authorized_request(cfg)?;
        let (mut socket, _) = connect_async(request)
            .await
            .map_err(|error| ClientError::Connect(error.to_string()))?;
        let mut probe = ProbeResult {
            connected: true,
            dialect,
            received_events: Vec::new(),
            roundtrip_ms: 0,
            error: None,
        };

        let init = session_init_frame(false);
        let raw = encode_client_frame(&init, dialect)?;
        wire_lines.push(raw.clone());
        socket
            .send(Message::text(raw))
            .await
            .map_err(websocket_error)?;

        let append = ClientFrame::InputAppend {
            input_id: "unit_000000".to_string(),
            audio_base64: encode_pcm_f32_le_base64(&vec![0.0_f32; CHUNK_SAMPLES_16K]),
            // Minimal valid 1x1 baseline JPEG so live SGLang-Omni image decoders accept the probe.
            video_frames: vec![
                "/9j/4AAQSkZJRgABAQEASABIAAD/2wBDAP//////////////////////////////////////////////////////////////////////////////////////wgALCAABAAEBAREA/8QAFBABAAAAAAAAAAAAAAAAAAAAAP/aAAgBAQABPxA=".to_string(),
            ],
        };
        let raw = encode_client_frame(&append, dialect)?;
        wire_lines.push(raw.clone());
        socket
            .send(Message::text(raw))
            .await
            .map_err(websocket_error)?;

        let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        loop {
            let message = match tokio::time::timeout_at(deadline, socket.next()).await {
                Ok(message) => message,
                Err(_) => {
                    probe.error = Some("probe timed out".to_string());
                    break;
                }
            };
            let Some(message) = message else {
                probe.error = Some("WebSocket closed during probe".to_string());
                break;
            };
            let message = message.map_err(websocket_error)?;
            match message {
                Message::Text(text) => {
                    let raw = text.to_string();
                    wire_lines.push(raw.clone());
                    let event = decode_server_event(&raw, dialect)?;
                    probe.received_events.push(event_name(&event).to_string());
                    match event {
                        ServerEvent::SessionReady { .. } | ServerEvent::UnitCommitted { .. } => {
                            break
                        }
                        ServerEvent::Error { message, .. } => {
                            probe.error = Some(message);
                            break;
                        }
                        _ => {}
                    }
                }
                Message::Ping(payload) => {
                    socket
                        .send(Message::Pong(payload))
                        .await
                        .map_err(websocket_error)?;
                }
                Message::Close(_) => {
                    probe.error = Some("WebSocket closed during probe".to_string());
                    break;
                }
                _ => {}
            }
        }

        let close = encode_client_frame(&ClientFrame::SessionClose, dialect)?;
        wire_lines.push(close.clone());
        socket
            .send(Message::text(close))
            .await
            .map_err(websocket_error)?;
        probe.roundtrip_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        Ok(probe)
    }
    .await;

    if let Some(path) = save_wire_sample {
        write_wire_sample(path, &wire_lines)?;
    }
    result
}

impl DuplexClient {
    async fn capture_inputs(&self) -> Result<(Vec<f32>, Vec<String>), ClientError> {
        let timeout_ms = self
            .cfg
            .tick_interval_ms
            .max(1)
            .min(self.cfg.max_tick_stall_ms.max(1));
        let timeout = Duration::from_millis(timeout_ms);
        let (audio, frame) = tokio::join!(
            tokio::time::timeout(timeout, self.audio_in.next_chunk_16k()),
            tokio::time::timeout(timeout, self.frames.next_frame())
        );
        let audio = match audio {
            Ok(Ok(samples)) => samples,
            Ok(Err(error)) => return Err(error.into()),
            Err(_) => {
                self.trace.record(TraceKind::Error {
                    stage: "audio_capture".to_string(),
                    message: "audio capture timed out; sent silence".to_string(),
                });
                vec![0.0_f32; CHUNK_SAMPLES_16K]
            }
        };
        let video_frames = match frame {
            Ok(Ok(frame)) if !frame.jpeg_bytes.is_empty() => {
                vec![STANDARD.encode(frame.jpeg_bytes)]
            }
            Ok(Ok(_)) => Vec::new(),
            Ok(Err(error)) => return Err(error.into()),
            Err(_) => {
                self.trace.record(TraceKind::Error {
                    stage: "frame_capture".to_string(),
                    message: "frame capture timed out; omitted video frame".to_string(),
                });
                Vec::new()
            }
        };
        Ok((audio, video_frames))
    }

    async fn settle_tool(
        &self,
        registry: &SharedToolRegistry,
        outbound: &mpsc::Sender<String>,
        tool_call_id: String,
        content: String,
        abort_handle: bool,
    ) -> Result<(), ClientError> {
        settle_tool_call(
            registry,
            outbound,
            self.cfg.dialect,
            tool_call_id,
            content,
            abort_handle,
        )
        .await
    }

    fn spawn_tool(
        &self,
        tool_call_id: String,
        name: String,
        arguments: Value,
        start: oneshot::Receiver<()>,
        registry: SharedToolRegistry,
        outbound: mpsc::Sender<String>,
    ) -> JoinHandle<()> {
        let ui = Arc::clone(&self.ui);
        let executor = Arc::clone(&self.executor);
        let kill_switch = self.kill_switch.clone();
        let dialect = self.cfg.dialect;
        tokio::spawn(async move {
            if start.await.is_err() {
                return;
            }
            if kill_switch.is_triggered() {
                let _ = settle_tool_call(
                    &registry,
                    &outbound,
                    dialect,
                    tool_call_id,
                    ABORT_USER.to_string(),
                    false,
                )
                .await;
                return;
            }
            ui.set_status(PillStatus::Acting).await;
            let content = executor.execute_tool(&tool_call_id, &name, arguments).await;
            let content = if kill_switch.is_triggered() {
                ABORT_USER.to_string()
            } else {
                content
            };
            let _ =
                settle_tool_call(&registry, &outbound, dialect, tool_call_id, content, false).await;
            let no_tools_running = registry.registry.lock().await.in_flight.is_empty();
            if no_tools_running {
                ui.set_status(PillStatus::Idle).await;
            }
        })
    }

    async fn start_tool(
        &self,
        tool_call_id: String,
        name: String,
        arguments: Value,
        pending: &mut HashMap<String, PendingToolCall>,
        registry: &SharedToolRegistry,
        outbound: &mpsc::Sender<String>,
    ) -> Result<(), ClientError> {
        let pending = pending.remove(&tool_call_id).unwrap_or_default();
        let arguments = if pending.arguments.is_empty() {
            arguments
        } else {
            match serde_json::from_str(&pending.arguments) {
                Ok(parsed) => parsed,
                Err(_) => arguments,
            }
        };
        let name = if name.is_empty() { pending.name } else { name };

        {
            let registry_guard = registry.registry.lock().await;
            if registry_guard.settled.contains(&tool_call_id)
                || registry_guard.in_flight.contains_key(&tool_call_id)
            {
                return Ok(());
            }
        }

        if self.kill_switch.is_triggered() {
            return self
                .settle_tool(
                    registry,
                    outbound,
                    tool_call_id,
                    ABORT_KILL_SWITCH.to_string(),
                    true,
                )
                .await;
        }

        let (start_tx, start_rx) = oneshot::channel();
        let handle = self.spawn_tool(
            tool_call_id.clone(),
            name,
            arguments,
            start_rx,
            Arc::clone(registry),
            outbound.clone(),
        );
        {
            let mut registry_guard = registry.registry.lock().await;
            if registry_guard.settled.contains(&tool_call_id)
                || registry_guard.in_flight.contains_key(&tool_call_id)
            {
                handle.abort();
                return Ok(());
            }
            registry_guard
                .in_flight
                .insert(tool_call_id.clone(), handle);
        }
        // The task waits for this signal, so its handle is registered before it can settle.
        let _ = start_tx.send(());
        Ok(())
    }

    async fn handle_server_event(
        &self,
        event: ServerEvent,
        pending: &mut HashMap<String, PendingToolCall>,
        registry: &SharedToolRegistry,
        outbound: &mpsc::Sender<String>,
    ) -> Result<(), ClientError> {
        match event {
            ServerEvent::SessionReady { .. } | ServerEvent::Listen => {
                self.ui.set_status(PillStatus::Listening).await;
            }
            ServerEvent::TextDelta(delta) => {
                self.ui.append_reply_delta(&delta).await;
                self.trace.record(TraceKind::PillReply { text: delta });
            }
            ServerEvent::AudioDeltaPcm24k(pcm) => {
                if self.tts_enabled.load(Ordering::SeqCst) {
                    self.audio_out.push_pcm_24k(&pcm);
                }
            }
            ServerEvent::BargeIn => self.audio_out.flush(),
            ServerEvent::ToolCallBegin { tool_call_id, name } => {
                pending.insert(
                    tool_call_id,
                    PendingToolCall {
                        name,
                        arguments: String::new(),
                    },
                );
            }
            ServerEvent::ToolCallArgsDelta {
                tool_call_id,
                delta,
            } => {
                pending
                    .entry(tool_call_id)
                    .or_default()
                    .arguments
                    .push_str(&delta);
            }
            ServerEvent::ToolCallDone {
                tool_call_id,
                name,
                arguments,
            } => {
                self.start_tool(tool_call_id, name, arguments, pending, registry, outbound)
                    .await?;
            }
            ServerEvent::Error { code, message } => {
                self.trace.record(TraceKind::Error {
                    stage: "minicpm_server".to_string(),
                    message: code.unwrap_or_else(|| "server_error".to_string()),
                });
                return Err(ClientError::WebSocket(message));
            }
            _ => {}
        }
        Ok(())
    }

    async fn handle_abort(
        &self,
        registry: &SharedToolRegistry,
        outbound: &mpsc::Sender<String>,
    ) -> Result<(), ClientError> {
        self.audio_out.flush();
        self.trace.record(TraceKind::KillSwitch {
            reason: "kill_switch".to_string(),
        });
        let send_result = async {
            let _settlement = registry.settlement.lock().await;
            let mut state = registry.registry.lock().await;
            let drained: Vec<(String, JoinHandle<()>)> = state.in_flight.drain().collect();
            for (tool_call_id, handle) in &drained {
                state.settled.insert(tool_call_id.clone());
                handle.abort();
            }
            drop(state);
            for (tool_call_id, _) in drained {
                enqueue_frame(
                    outbound,
                    &ClientFrame::ToolResult {
                        tool_call_id,
                        content: ABORT_USER.to_string(),
                    },
                    self.cfg.dialect,
                )
                .await?;
            }
            enqueue_frame(
                outbound,
                &ClientFrame::StandaloneEvent {
                    event_type: "abort".to_string(),
                    content: "User aborted actions".to_string(),
                },
                self.cfg.dialect,
            )
            .await
        }
        .await;
        self.kill_switch.reset();
        self.ui.set_status(PillStatus::Idle).await;
        send_result
    }

    async fn cleanup_tools(&self, registry: &SharedToolRegistry) {
        let mut state = registry.registry.lock().await;
        let tool_call_ids: Vec<String> = state.in_flight.keys().cloned().collect();
        state.settled.extend(tool_call_ids);
        let handles: Vec<JoinHandle<()>> =
            state.in_flight.drain().map(|(_, handle)| handle).collect();
        drop(state);
        for handle in &handles {
            handle.abort();
        }
        for handle in handles {
            let _ = handle.await;
        }
    }

    /// Run one WebSocket session. Tool execution is always delegated to spawned tasks.
    pub async fn run_session_once(&self, shutdown: CancellationToken) -> Result<(), ClientError> {
        if shutdown.is_cancelled() || self.shutdown_requested.load(Ordering::SeqCst) {
            return Ok(());
        }
        let request = authorized_request(&self.cfg)?;
        let (mut socket, _) = tokio::select! {
            _ = shutdown.cancelled() => return Ok(()),
            connected = connect_async(request) => {
                connected.map_err(|error| ClientError::Connect(error.to_string()))?
            }
        };
        let init = session_init_frame(self.tts_enabled.load(Ordering::SeqCst));
        let raw = encode_client_frame(&init, self.cfg.dialect)?;
        socket
            .send(Message::text(raw))
            .await
            .map_err(websocket_error)?;
        self.trace.record(TraceKind::SessionStart {
            dialect: match self.cfg.dialect {
                WireDialect::OpenbmbFcDuplex => "openbmb_fc_duplex".to_string(),
                WireDialect::OpenaiCompat => "openai_compat".to_string(),
            },
            tts_enabled: self.tts_enabled.load(Ordering::SeqCst),
        });
        self.ui
            .set_tts_enabled(self.tts_enabled.load(Ordering::SeqCst))
            .await;
        self.ui.set_muted(self.audio_in.is_muted()).await;

        let (mut ws_sink, mut ws_stream) = socket.split();
        let (outbound_tx, outbound_rx) = mpsc::channel::<String>(64);
        let mut writer = tokio::spawn(async move {
            let mut outbound_rx = outbound_rx;
            while let Some(raw) = outbound_rx.recv().await {
                ws_sink
                    .send(Message::text(raw))
                    .await
                    .map_err(websocket_error)?;
            }
            Ok::<(), ClientError>(())
        });
        let registry = SharedToolRegistry::default();
        let mut pending = HashMap::new();
        let tick_interval = Duration::from_millis(self.cfg.tick_interval_ms.max(1));
        let mut ticker = tokio::time::interval(tick_interval);
        ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let mut next_input = 0_u64;
        let mut last_tick = Instant::now();
        let mut close_requested = false;
        let mut writer_finished = false;

        let mut result = async {
            'session: loop {
                let kill_token = self.kill_switch.token();
                let mut control_rx = self.control_rx.lock().await;
                tokio::select! {
                    biased;
                    _ = shutdown.cancelled() => {
                        close_requested = true;
                        break 'session;
                    }
                    _ = kill_token.cancelled() => {
                        pending.clear();
                        self.handle_abort(&registry, &outbound_tx).await?;
                        continue 'session;
                    }
                    control = control_rx.recv() => {
                        match control {
                            Some(DuplexControl::Abort) => {
                                self.kill_switch.trigger("control");
                                pending.clear();
                                self.handle_abort(&registry, &outbound_tx).await?;
                            }
                            Some(DuplexControl::SetTts(enabled)) => {
                                self.tts_enabled.store(enabled, Ordering::SeqCst);
                                if !enabled {
                                    self.audio_out.flush();
                                }
                                self.ui.set_tts_enabled(enabled).await;
                            }
                            Some(DuplexControl::SetMuted(muted)) => {
                                self.audio_in.set_muted(muted);
                                self.ui.set_muted(muted).await;
                            }
                            Some(DuplexControl::Shutdown) => {
                                self.shutdown_requested.store(true, Ordering::SeqCst);
                                close_requested = true;
                                break 'session;
                            }
                            None => {
                                close_requested = true;
                                break 'session;
                            }
                        }
                    }
                    _ = ticker.tick() => {
                        let now = Instant::now();
                        let interval_ms = u64::try_from(now.duration_since(last_tick).as_millis())
                            .unwrap_or(u64::MAX);
                        last_tick = now;
                        let input_id = format!("unit_{next_input:06}");
                        next_input = next_input.saturating_add(1);
                        let capture_shutdown = shutdown.clone();
                        let capture_kill_token = self.kill_switch.token();
                        let capture = self.capture_inputs();
                        tokio::pin!(capture);
                        let captured = tokio::select! {
                            biased;
                            _ = capture_shutdown.cancelled() => {
                                close_requested = true;
                                break 'session;
                            }
                            _ = capture_kill_token.cancelled() => {
                                pending.clear();
                                self.handle_abort(&registry, &outbound_tx).await?;
                                continue 'session;
                            }
                            captured = &mut capture => captured?,
                        };
                        let (audio, video_frames) = captured;
                        let audio = if self.audio_in.is_muted() {
                            vec![0.0_f32; CHUNK_SAMPLES_16K]
                        } else {
                            audio
                        };
                        self.trace.record(TraceKind::Tick {
                            input_id: input_id.clone(),
                            interval_ms,
                            stall_ms: interval_ms.saturating_sub(self.cfg.tick_interval_ms),
                        });
                        enqueue_frame(
                            &outbound_tx,
                            &ClientFrame::InputAppend {
                                input_id,
                                audio_base64: encode_pcm_f32_le_base64(&audio),
                                video_frames,
                            },
                            self.cfg.dialect,
                        )
                        .await?;
                    }
                    writer_result = &mut writer => {
                        writer_finished = true;
                        match writer_result {
                            Ok(Ok(())) => break 'session,
                            Ok(Err(error)) => return Err(error),
                            Err(error) => {
                                return Err(ClientError::WebSocket(format!(
                                    "WebSocket writer task failed: {error}"
                                )));
                            }
                        }
                    }
                    message = ws_stream.next() => {
                        let Some(message) = message else {
                            break 'session;
                        };
                        let message = message.map_err(websocket_error)?;
                        match message {
                            Message::Text(text) => {
                                let event = decode_server_event(text.as_str(), self.cfg.dialect)?;
                                self.handle_server_event(
                                    event,
                                    &mut pending,
                                    &registry,
                                    &outbound_tx,
                                ).await?;
                            }
                            // Tungstenite queues the automatic pong on the shared socket.
                            Message::Ping(_) => {}
                            Message::Close(_) => break 'session,
                            _ => {}
                        }
                    }
                }
            }
            Ok(())
        }
        .await;

        self.cleanup_tools(&registry).await;
        if close_requested && !writer_finished {
            if let Err(error) =
                enqueue_frame(&outbound_tx, &ClientFrame::SessionClose, self.cfg.dialect).await
            {
                if result.is_ok() {
                    result = Err(error);
                }
            }
        }
        drop(outbound_tx);
        if !writer_finished {
            match tokio::time::timeout(Duration::from_secs(1), &mut writer).await {
                Ok(Ok(Ok(()))) => {}
                Ok(Ok(Err(error))) => {
                    if result.is_ok() {
                        result = Err(error);
                    }
                }
                Ok(Err(error)) => {
                    if result.is_ok() {
                        result = Err(ClientError::WebSocket(format!(
                            "WebSocket writer task failed: {error}"
                        )));
                    }
                }
                Err(_) => {
                    writer.abort();
                    let _ = writer.await;
                }
            }
        }
        result
    }

    /// Reconnect with capped exponential backoff until either cancellation token fires.
    pub async fn run_with_reconnect(&self, shutdown: CancellationToken) {
        let minimum = self.cfg.reconnect_min_ms.max(1);
        let maximum = self.cfg.reconnect_max_ms.max(minimum);
        let mut delay_ms = minimum;
        loop {
            if shutdown.is_cancelled() || self.shutdown_requested.load(Ordering::SeqCst) {
                return;
            }
            let result = self.run_session_once(shutdown.clone()).await;
            if let Err(_error) = result {
                self.trace.record(TraceKind::Error {
                    stage: "minicpm_session".to_string(),
                    message: "session ended; reconnecting".to_string(),
                });
            }
            if shutdown.is_cancelled() || self.shutdown_requested.load(Ordering::SeqCst) {
                return;
            }
            tokio::select! {
                _ = shutdown.cancelled() => return,
                _ = tokio::time::sleep(Duration::from_millis(delay_ms)) => {}
            }
            delay_ms = delay_ms.saturating_mul(2).min(maximum);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{
        future::Future,
        time::{SystemTime, UNIX_EPOCH},
    };

    use serde_json::json;
    use tokio::{
        net::{TcpListener, TcpStream},
        sync::Notify,
        time::timeout,
    };
    use tokio_tungstenite::{accept_async, WebSocketStream};

    use super::*;
    use crate::{
        capture::{NullAudioSink, SilentAudioSource, StaticFrameSource},
        ui::HeadlessPillUi,
    };

    struct MockExecutor {
        delay: Duration,
        started: Option<Arc<Notify>>,
    }

    #[async_trait::async_trait]
    impl ToolExecutor for MockExecutor {
        async fn execute_tool(&self, _tool_call_id: &str, name: &str, args: Value) -> String {
            if let Some(started) = &self.started {
                started.notify_one();
            }
            tokio::time::sleep(self.delay).await;
            json!({"ok": true, "name": name, "args": args}).to_string()
        }
    }

    struct Harness {
        client: Arc<DuplexClient>,
        ui: Arc<HeadlessPillUi>,
        kill_switch: KillSwitch,
        trace: TraceRecorder,
    }

    fn harness(cfg: MiniCpmConfig, executor: Arc<dyn ToolExecutor>) -> Harness {
        harness_with_audio(cfg, executor, Arc::new(NullAudioSink::default()))
    }

    fn harness_with_audio(
        cfg: MiniCpmConfig,
        executor: Arc<dyn ToolExecutor>,
        audio_out: Arc<NullAudioSink>,
    ) -> Harness {
        let ui = Arc::new(HeadlessPillUi::default());
        let kill_switch = KillSwitch::new();
        let trace = TraceRecorder::noop();
        let client = Arc::new(DuplexClient::new(
            cfg,
            Arc::new(StaticFrameSource::blank(320, 240)),
            Arc::new(SilentAudioSource::new(false)),
            audio_out.clone(),
            ui.clone(),
            executor,
            kill_switch.clone(),
            trace.clone(),
        ));
        Harness {
            client,
            ui,
            kill_switch,
            trace,
        }
    }

    async fn bind_listener() -> TcpListener {
        let seed = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.subsec_nanos())
            .unwrap_or(0);
        for offset in 0..1_000_u32 {
            let port = 9_000 + ((seed + offset) % 1_000) as u16;
            if let Ok(listener) = TcpListener::bind(("127.0.0.1", port)).await {
                return listener;
            }
        }
        panic!("no test WebSocket port available");
    }

    async fn spawn_mock_server<F, Fut>(handler: F) -> (String, JoinHandle<()>)
    where
        F: FnOnce(WebSocketStream<TcpStream>) -> Fut + Send + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        let listener = bind_listener().await;
        let address = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let socket = accept_async(stream).await.unwrap();
            handler(socket).await;
        });
        (format!("ws://{address}/v1/realtime"), handle)
    }

    async fn next_value(socket: &mut WebSocketStream<TcpStream>) -> Value {
        let message = timeout(Duration::from_secs(2), socket.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let text = message.into_text().unwrap();
        serde_json::from_str(text.as_str()).unwrap()
    }

    async fn send_value(socket: &mut WebSocketStream<TcpStream>, value: Value) {
        socket.send(Message::text(value.to_string())).await.unwrap();
    }

    async fn close_gracefully(socket: &mut WebSocketStream<TcpStream>) {
        socket.send(Message::Close(None)).await.unwrap();
        // Give the peer a chance to consume the close frame before TCP teardown.
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    async fn run_client(client: Arc<DuplexClient>) -> Result<(), ClientError> {
        timeout(
            Duration::from_secs(5),
            client.run_session_once(CancellationToken::new()),
        )
        .await
        .unwrap()
    }

    #[derive(Default)]
    struct PacingRecord {
        ticks: Vec<Instant>,
        results: Vec<String>,
    }

    #[tokio::test]
    async fn slow_tool_does_not_stall_five_input_ticks() {
        let record = Arc::new(std::sync::Mutex::new(PacingRecord::default()));
        let server_record = Arc::clone(&record);
        let (url, server) = spawn_mock_server(move |mut socket| async move {
            let init = next_value(&mut socket).await;
            assert_eq!(init["type"], "session.init");
            let mut input_count = 0;
            let mut ticks = Vec::new();
            let mut results = Vec::new();
            while input_count < 5 || results.is_empty() {
                let value = next_value(&mut socket).await;
                match value["type"].as_str().unwrap() {
                    "input.append" => {
                        input_count += 1;
                        ticks.push(Instant::now());
                        if input_count == 1 {
                            send_value(
                                &mut socket,
                                json!({
                                    "type": "response.tool_call.done",
                                    "tool_call_id": "slow-call",
                                    "name": "act",
                                    "arguments": {"target": "Save", "action": "click"}
                                }),
                            )
                            .await;
                        }
                    }
                    "input.tool_result" => {
                        results.push(value["content"].as_str().unwrap().to_string());
                    }
                    _ => {}
                }
            }
            *server_record.lock().unwrap() = PacingRecord { ticks, results };
            close_gracefully(&mut socket).await;
        })
        .await;
        let cfg = MiniCpmConfig {
            ws_url: url,
            tick_interval_ms: 200,
            max_tick_stall_ms: 200,
            ..Default::default()
        };
        let harness = harness(
            cfg,
            Arc::new(MockExecutor {
                delay: Duration::from_millis(700),
                started: None,
            }),
        );

        run_client(Arc::clone(&harness.client)).await.unwrap();
        server.await.unwrap();
        let record = record.lock().unwrap();
        assert_eq!(record.ticks.len(), 5);
        let max_gap = record
            .ticks
            .windows(2)
            .map(|pair| pair[1].duration_since(pair[0]).as_millis())
            .max()
            .unwrap_or(0);
        assert!(max_gap < 450, "maximum input tick gap was {max_gap} ms");
        assert_eq!(record.results.len(), 1);
        assert!(record.results[0].contains("\"ok\":true"));
        assert!(
            harness
                .trace
                .events()
                .iter()
                .filter(|event| matches!(event.kind, TraceKind::Tick { .. }))
                .count()
                >= 5
        );
    }

    #[tokio::test]
    async fn barge_in_flushes_buffered_audio() {
        let audio_out = Arc::new(NullAudioSink::default());
        let server_audio = Arc::clone(&audio_out);
        let observed_audio = Arc::new(AtomicBool::new(false));
        let server_observed = Arc::clone(&observed_audio);
        let (url, server) = spawn_mock_server(move |mut socket| async move {
            let _init = next_value(&mut socket).await;
            let audio = encode_pcm_f32_le_base64(&[0.0, 1.0]);
            send_value(
                &mut socket,
                json!({"type": "response.audio.delta", "audio": audio}),
            )
            .await;
            for _ in 0..100 {
                if server_audio.sample_count() > 0 {
                    server_observed.store(true, Ordering::SeqCst);
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            send_value(&mut socket, json!({"type": "response.barge_in"})).await;
            for _ in 0..100 {
                if server_audio.sample_count() == 0 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            close_gracefully(&mut socket).await;
        })
        .await;
        let cfg = MiniCpmConfig {
            ws_url: url,
            tts_enabled: true,
            tick_interval_ms: 10_000,
            ..Default::default()
        };
        let harness = harness_with_audio(
            cfg,
            Arc::new(MockExecutor {
                delay: Duration::ZERO,
                started: None,
            }),
            audio_out.clone(),
        );

        run_client(Arc::clone(&harness.client)).await.unwrap();
        server.await.unwrap();
        assert!(observed_audio.load(Ordering::SeqCst));
        assert_eq!(audio_out.sample_count(), 0);
    }

    #[tokio::test]
    async fn text_deltas_update_headless_pill() {
        let (url, server) = spawn_mock_server(|mut socket| async move {
            let _init = next_value(&mut socket).await;
            send_value(
                &mut socket,
                json!({"type": "response.spoken.delta", "delta": "Yes, "}),
            )
            .await;
            send_value(
                &mut socket,
                json!({"type": "response.spoken.delta", "delta": "build passed."}),
            )
            .await;
            close_gracefully(&mut socket).await;
        })
        .await;
        let cfg = MiniCpmConfig {
            ws_url: url,
            tick_interval_ms: 10_000,
            ..Default::default()
        };
        let harness = harness(
            cfg,
            Arc::new(MockExecutor {
                delay: Duration::ZERO,
                started: None,
            }),
        );

        run_client(Arc::clone(&harness.client)).await.unwrap();
        server.await.unwrap();
        assert_eq!(harness.ui.current_reply(), "Yes, build passed.");
    }

    #[tokio::test]
    async fn probe_writes_sanitized_wire_sample() {
        let (url, server) = spawn_mock_server(|mut socket| async move {
            let init = next_value(&mut socket).await;
            assert_eq!(init["type"], "session.init");
            assert_eq!(init["payload"]["generate_audio"], false);
            let append = next_value(&mut socket).await;
            assert_eq!(append["type"], "input.append");
            assert_eq!(append["input"]["input_id"], "unit_000000");
            send_value(
                &mut socket,
                json!({"type": "response.unit.committed", "input_id": "unit_000000"}),
            )
            .await;
            let close = next_value(&mut socket).await;
            assert_eq!(close["type"], "session.close");
        })
        .await;
        let directory = tempfile::tempdir().unwrap();
        let sample_path = directory.path().join("wire.jsonl");
        let cfg = MiniCpmConfig {
            ws_url: url,
            ..Default::default()
        };

        let result = probe_endpoint(&cfg, Some(&sample_path)).await.unwrap();
        server.await.unwrap();
        assert!(result.connected);
        assert!(result
            .received_events
            .contains(&"response.unit.committed".to_string()));
        let sample = std::fs::read_to_string(sample_path).unwrap();
        let lines: Vec<Value> = sample
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        let append = lines
            .iter()
            .find(|line| line["type"] == "input.append")
            .unwrap();
        assert!(append["input"]["audio"]
            .as_str()
            .unwrap()
            .starts_with("<redacted:"));
        assert!(!sample.contains("AAAA"));
    }

    #[tokio::test]
    async fn kill_switch_settles_slow_tool_exactly_once_before_abort_event() {
        #[derive(Default)]
        struct AbortRecord {
            events: Vec<(String, String)>,
        }

        let record = Arc::new(std::sync::Mutex::new(AbortRecord::default()));
        let server_record = Arc::clone(&record);
        let (url, server) = spawn_mock_server(move |mut socket| async move {
            let _init = next_value(&mut socket).await;
            let first_input = next_value(&mut socket).await;
            assert_eq!(first_input["type"], "input.append");
            send_value(
                &mut socket,
                json!({
                    "type": "response.tool_call.done",
                    "tool_call_id": "abort-call",
                    "name": "act",
                    "arguments": {"target": "Save", "action": "click"}
                }),
            )
            .await;
            let mut events = Vec::new();
            let mut saw_abort = false;
            while !saw_abort {
                let value = next_value(&mut socket).await;
                let event_type = value["type"].as_str().unwrap().to_string();
                if event_type == "input.tool_result" {
                    events.push((event_type, value["content"].as_str().unwrap().to_string()));
                } else if event_type == "input.standalone_event" {
                    events.push((event_type, value["content"].as_str().unwrap().to_string()));
                    saw_abort = true;
                }
            }

            // Input ticks continue after abort; use a fixed deadline so they cannot
            // keep the observation window open and hide a late duplicate result.
            let deadline = tokio::time::Instant::now() + Duration::from_millis(700);
            loop {
                let message = match tokio::time::timeout_at(deadline, socket.next()).await {
                    Ok(Some(Ok(message))) => message,
                    _ => break,
                };
                let text = message.into_text().unwrap();
                let value: Value = serde_json::from_str(text.as_str()).unwrap();
                let event_type = value["type"].as_str().unwrap().to_string();
                if event_type == "input.tool_result" || event_type == "input.standalone_event" {
                    events.push((
                        event_type,
                        value["content"].as_str().unwrap_or_default().to_string(),
                    ));
                }
            }
            *server_record.lock().unwrap() = AbortRecord { events };
            close_gracefully(&mut socket).await;
        })
        .await;
        let started = Arc::new(Notify::new());
        let cfg = MiniCpmConfig {
            ws_url: url,
            tick_interval_ms: 200,
            max_tick_stall_ms: 200,
            ..Default::default()
        };
        let harness = harness(
            cfg,
            Arc::new(MockExecutor {
                delay: Duration::from_millis(400),
                started: Some(Arc::clone(&started)),
            }),
        );
        let client = Arc::clone(&harness.client);
        let client_task = tokio::spawn(async move { run_client(client).await });
        timeout(Duration::from_secs(2), started.notified())
            .await
            .unwrap();
        harness.kill_switch.trigger("unit test");
        client_task.await.unwrap().unwrap();
        server.await.unwrap();

        let record = record.lock().unwrap();
        let results: Vec<&(String, String)> = record
            .events
            .iter()
            .filter(|(event_type, _)| event_type == "input.tool_result")
            .collect();
        assert_eq!(
            results.len(),
            1,
            "duplicate tool results: {:?}",
            record.events
        );
        let result_index = record
            .events
            .iter()
            .position(|(event_type, _)| event_type == "input.tool_result")
            .unwrap();
        let abort_index = record
            .events
            .iter()
            .position(|(event_type, _)| event_type == "input.standalone_event")
            .unwrap();
        assert!(result_index < abort_index, "abort event preceded result");
        let content: Value = serde_json::from_str(&results[0].1).unwrap();
        assert_eq!(content["ok"], false);
        assert_eq!(content["aborted"], true);
        assert_eq!(
            record
                .events
                .iter()
                .filter(|(event_type, _)| event_type == "input.standalone_event")
                .count(),
            1
        );
    }
}
