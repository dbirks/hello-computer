use std::{
    fmt,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use agent_types::{ModelError, VoiceIntent, VoiceSession, config::VoiceConfig};
use async_trait::async_trait;
use futures_util::{
    SinkExt, StreamExt,
    stream::{SplitSink, SplitStream},
};
use serde_json::{Value, json};
use tokio::{
    net::TcpStream,
    sync::mpsc,
    time::{MissedTickBehavior, interval},
};
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream, connect_async,
    tungstenite::{
        self, Message,
        client::IntoClientRequest,
        http::{HeaderValue, header},
    },
};

use super::{
    dedup::IntentDedup,
    handshake::{connect_error, wait_ready},
    protocol::{decide_tool_call, session_start, tool_result},
    record::{ToolCallOutcome, ToolCallRecord, tool_call_record},
};

const PACKET_BYTES: usize = 640;
const PACKET_DURATION: Duration = Duration::from_millis(20);
const IDLE_BEFORE_SILENCE: Duration = Duration::from_millis(100);

type VoiceSocket = WebSocketStream<MaybeTlsStream<TcpStream>>;
type VoiceWriter = SplitSink<VoiceSocket, Message>;
pub(crate) type VoiceReader = SplitStream<VoiceSocket>;

/// How a delivered delegate task ended, as the caller reports it. The native
/// server feeds the status back to the model as `result <status>`, which is
/// how the model learns the task is over; the desktop prompt tells it to wait
/// for the result before a brief acknowledgment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskEnd {
    /// The task finished and produced its result.
    Done,
    /// The task could not be completed.
    Failed,
    /// The task was stopped, by a cancel or an interrupt.
    Stopped,
}

impl TaskEnd {
    fn as_str(self) -> &'static str {
        match self {
            TaskEnd::Done => "done",
            TaskEnd::Failed => "failed",
            TaskEnd::Stopped => "stopped",
        }
    }
}

/// One delivered voice call: the intent for the engine and the call id the
/// server waits a receipt for.
#[derive(Debug, Clone)]
pub struct VoiceCall {
    /// The server's call id; the id [`VoiceClient::report_task_end`] needs.
    pub call_id: String,
    /// The delivered intent.
    pub intent: VoiceIntent,
}

#[derive(Debug)]
enum Outbound {
    Audio(Vec<u8>),
    Text(Value),
    /// A receipt for a delivered call, sent when the caller reports the end
    /// of the task.
    Receipt {
        call_id: String,
        status: String,
        detail: String,
    },
}

/// State the socket task shares with the client.
#[derive(Debug)]
struct SocketShared {
    transcript: Arc<Mutex<String>>,
    last_instruction: Arc<Mutex<Option<String>>>,
    /// Call ids of delivered calls the server still waits a receipt for.
    /// The client reports them; this task flushes them when the session ends.
    open_calls: Arc<Mutex<Vec<String>>>,
}

#[derive(Debug)]
enum Incoming {
    Intent(VoiceIntent),
    ToolCall(ToolCallRecord),
    Error(String),
}

/// An open native VoiceControl session. Dropping it closes the outgoing
/// channel, which makes the socket task flush a `stopped` receipt for every
/// call still open before the connection ends, so a session never ends with
/// calls the server still waits on.
pub struct VoiceClient {
    outgoing: mpsc::Sender<Outbound>,
    incoming: mpsc::Receiver<Incoming>,
    audio_remainder: Vec<u8>,
    transcript: Arc<Mutex<String>>,
    last_instruction: Arc<Mutex<Option<String>>>,
    /// Call ids of delivered calls the server still waits a receipt for.
    /// Shared with the socket task, which flushes them when the session ends.
    open_calls: Arc<Mutex<Vec<String>>>,
    closed: bool,
}

impl fmt::Debug for VoiceClient {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The URL and credential are intentionally not part of this value.
        formatter
            .debug_struct("VoiceClient")
            .field("closed", &self.closed)
            .finish_non_exhaustive()
    }
}

impl VoiceClient {
    /// Connects and waits for the native `session.ready` event.
    pub async fn connect(config: &VoiceConfig) -> Result<Self, ModelError> {
        let mut request = config
            .ws_url
            .as_str()
            .into_client_request()
            .map_err(|_| ModelError::BadResponse("invalid voice WebSocket URL".into()))?;
        let authorization = format!("Bearer {}", config.api_key.expose());
        let authorization = HeaderValue::from_str(&authorization).map_err(|_| {
            ModelError::BadResponse("voice credential is not a valid header".into())
        })?;
        request
            .headers_mut()
            .insert(header::AUTHORIZATION, authorization);
        // Browsers add Origin automatically; the native server rejects it.
        request.headers_mut().remove(header::ORIGIN);

        let (socket, _) = connect_async(request).await.map_err(connect_error)?;
        let (mut writer, mut reader) = socket.split();
        writer
            .send(Message::text(session_start().to_string()))
            .await
            .map_err(|_| ModelError::Transport("could not start voice session".into()))?;
        wait_ready(&mut reader).await?;

        let (outgoing_tx, outgoing_rx) = mpsc::channel(128);
        let (incoming_tx, incoming_rx) = mpsc::channel(128);
        let transcript = Arc::new(Mutex::new(String::new()));
        let last_instruction = Arc::new(Mutex::new(None));
        let dedup = IntentDedup::with_window_secs(config.dedup_secs);
        let shared = Arc::new(SocketShared {
            transcript: Arc::clone(&transcript),
            last_instruction: Arc::clone(&last_instruction),
            open_calls: Arc::new(Mutex::new(Vec::new())),
        });
        // Detached on purpose: the task flushes receipts for open calls when
        // this client drops, then exits by itself.
        tokio::spawn(run_socket(
            reader,
            writer,
            outgoing_rx,
            incoming_tx,
            dedup,
            Arc::clone(&shared),
        ));

        Ok(Self {
            outgoing: outgoing_tx,
            incoming: incoming_rx,
            audio_remainder: Vec::new(),
            transcript,
            last_instruction,
            open_calls: Arc::clone(&shared.open_calls),
            closed: false,
        })
    }

    /// Buffers PCM16 samples and queues only complete 640-byte packets.
    pub async fn send_audio(&mut self, samples: &[i16]) -> Result<(), ModelError> {
        for sample in samples {
            self.audio_remainder
                .extend_from_slice(&sample.to_le_bytes());
        }
        while self.audio_remainder.len() >= PACKET_BYTES {
            let packet: Vec<u8> = self.audio_remainder.drain(..PACKET_BYTES).collect();
            self.queue_audio(packet).await?;
        }
        Ok(())
    }

    /// Sends typed text as `input.text` with role `user`. The native server
    /// treats it like speech: fresh user activity the model may answer.
    pub async fn send_input_text(&mut self, text: &str) -> Result<(), ModelError> {
        let message = json!({
            "type": "input.text",
            "role": "user",
            "text": text
        });
        self.outgoing
            .send(Outbound::Text(message))
            .await
            .map_err(|_| ModelError::Transport("voice session is closed".into()))
    }

    /// Pads a partial packet and appends the requested amount of silence.
    /// A final partial millisecond is rounded up to a whole packet.
    pub async fn finish_with_silence(&mut self, ms: u64) -> Result<(), ModelError> {
        if !self.audio_remainder.is_empty() {
            let mut packet = std::mem::take(&mut self.audio_remainder);
            packet.resize(PACKET_BYTES, 0);
            self.queue_audio(packet).await?;
        }

        let whole_packets = ms / PACKET_DURATION.as_millis() as u64;
        for _ in 0..whole_packets {
            self.queue_audio(vec![0; PACKET_BYTES]).await?;
        }
        let remaining_ms = ms % PACKET_DURATION.as_millis() as u64;
        if remaining_ms > 0 {
            let bytes = (remaining_ms as usize) * 32;
            let mut packet = vec![0; bytes];
            packet.resize(PACKET_BYTES, 0);
            self.queue_audio(packet).await?;
        }
        Ok(())
    }

    /// Waits for the next whitelisted intent. A normal server close is `Ok(None)`.
    pub async fn next_intent(&mut self) -> Result<Option<VoiceIntent>, ModelError> {
        loop {
            if self.closed {
                return Ok(None);
            }
            match self.incoming.recv().await {
                Some(Incoming::Intent(intent)) => return Ok(Some(intent)),
                // Tool call records ride the same channel; skip them here.
                Some(Incoming::ToolCall(_)) => continue,
                Some(Incoming::Error(message)) => {
                    self.closed = true;
                    return Err(ModelError::Transport(message));
                }
                None => {
                    self.closed = true;
                    return Ok(None);
                }
            }
        }
    }

    /// Waits for the next delivered intent together with the call id that
    /// carried it, the id [`VoiceClient::report_task_end`] needs. Calls the
    /// safety rules dropped never appear here: the client receipts them at
    /// once and they never enter `open_call_ids`.
    ///
    /// This and [`VoiceClient::next_intent`] read the same queue, so use
    /// one or the other for a session: whichever reads first takes the
    /// events.
    pub async fn next_delivered_call(&mut self) -> Result<Option<VoiceCall>, ModelError> {
        loop {
            if self.closed {
                return Ok(None);
            }
            match self.incoming.recv().await {
                Some(Incoming::ToolCall(record)) => {
                    // Only a delivered call carries a task to report; a
                    // dropped one was receipted by the client already.
                    if let ToolCallOutcome::Delivered(intent) = record.outcome {
                        return Ok(Some(VoiceCall {
                            call_id: record.call_id,
                            intent,
                        }));
                    }
                }
                // Skipped, not returned: this method is meant to be the
                // session's only reader, and leaving intents in the queue
                // would one day fill it and stall the socket task.
                Some(Incoming::Intent(_)) => continue,
                Some(Incoming::Error(message)) => {
                    self.closed = true;
                    return Err(ModelError::Transport(message));
                }
                None => {
                    self.closed = true;
                    return Ok(None);
                }
            }
        }
    }

    /// Waits for the next tool call record, including calls the safety rules
    /// dropped. A normal server close is `Ok(None)`.
    pub async fn next_tool_call(&mut self) -> Result<Option<ToolCallRecord>, ModelError> {
        loop {
            if self.closed {
                return Ok(None);
            }
            match self.incoming.recv().await {
                Some(Incoming::ToolCall(record)) => return Ok(Some(record)),
                // Delivered intents ride the same channel; skip them here.
                Some(Incoming::Intent(_)) => continue,
                Some(Incoming::Error(message)) => {
                    self.closed = true;
                    return Err(ModelError::Transport(message));
                }
                None => {
                    self.closed = true;
                    return Ok(None);
                }
            }
        }
    }

    /// A snapshot of native `reply.text` deltas received so far.
    #[must_use]
    pub fn transcript(&self) -> String {
        self.transcript
            .lock()
            .map(|text| text.clone())
            .unwrap_or_default()
    }

    /// The call ids of delivered calls the server still waits a receipt for.
    /// Every delivered call needs exactly one `report_task_end` before the
    /// session ends; a session that ends anyway gets `stopped` receipts.
    #[must_use]
    pub fn open_call_ids(&self) -> Vec<String> {
        self.open_calls
            .lock()
            .map(|open| open.clone())
            .unwrap_or_default()
    }

    /// Reports how a delivered task ended and sends its receipt now.
    ///
    /// The native server feeds every `tool.result` back to the model as
    /// `result <status>`; that feedback is how the model learns the task is
    /// over and can give its brief acknowledgment. Delivered calls therefore
    /// stay open until the caller reports them: a task the server never hears
    /// the end of looks to the model like a task still running, and a spoken
    /// "stop" then corrects the open task instead of starting a new one.
    ///
    /// `call_id` is the one on the `ToolCallRecord` that delivered the
    /// intent; reporting an id that is not open is an error and sends nothing.
    /// `detail` must be at most 2048 characters and is never printed.
    pub async fn report_task_end(
        &mut self,
        call_id: &str,
        end: TaskEnd,
        detail: &str,
    ) -> Result<(), ModelError> {
        {
            let mut open = self
                .open_calls
                .lock()
                .map_err(|_| ModelError::Transport("voice call state lock was poisoned".into()))?;
            if !open.iter().any(|id| id == call_id) {
                return Err(ModelError::BadResponse(
                    "no open voice call with this id".into(),
                ));
            }
            open.retain(|id| id != call_id);
        }
        self.outgoing
            .send(Outbound::Receipt {
                call_id: call_id.to_owned(),
                status: end.as_str().to_owned(),
                detail: detail.to_owned(),
            })
            .await
            .map_err(|_| ModelError::Transport("voice session is closed".into()))
    }

    /// The most recent verbatim delegate text, including negated instructions.
    #[must_use]
    pub fn last_instruction(&self) -> Option<String> {
        self.last_instruction
            .lock()
            .ok()
            .and_then(|text| text.clone())
    }

    async fn queue_audio(&self, packet: Vec<u8>) -> Result<(), ModelError> {
        self.outgoing
            .send(Outbound::Audio(packet))
            .await
            .map_err(|_| ModelError::Transport("voice session is closed".into()))
    }
}

#[async_trait]
impl VoiceSession for VoiceClient {
    async fn send_audio(&mut self, samples: &[i16]) -> Result<(), ModelError> {
        VoiceClient::send_audio(self, samples).await
    }

    async fn next_intent(&mut self) -> Result<Option<VoiceIntent>, ModelError> {
        VoiceClient::next_intent(self).await
    }
}

async fn run_socket(
    mut reader: VoiceReader,
    mut writer: VoiceWriter,
    mut outgoing: mpsc::Receiver<Outbound>,
    incoming: mpsc::Sender<Incoming>,
    mut dedup: IntentDedup,
    shared: Arc<SocketShared>,
) {
    let mut last_audio_sent = Instant::now();
    let mut keepalive = interval(PACKET_DURATION);
    keepalive.set_missed_tick_behavior(MissedTickBehavior::Delay);
    keepalive.tick().await;

    loop {
        tokio::select! {
            message = reader.next() => {
                match message {
                    Some(Ok(Message::Text(text))) => {
                        let event: Value = match serde_json::from_str(text.as_str()) {
                            Ok(event) => event,
                            Err(_) => {
                                let _ = incoming.send(Incoming::Error("invalid voice server event".into())).await;
                                return;
                            }
                        };
                        match event.get("type").and_then(Value::as_str) {
                            Some("tool_call") => {
                                let decision = decide_tool_call(&event, &mut dedup, Instant::now());
                                let record = tool_call_record(&event, &decision);
                                if let Some(text) = decision.verbatim {
                                    set_last_instruction(&shared.last_instruction, text);
                                }
                                // A delivered call stays open until the caller
                                // reports the end of the task; dropped calls
                                // receipt below and never enter this list.
                                if decision.intent.is_some()
                                    && let Ok(mut open) = shared.open_calls.lock()
                                {
                                    open.push(record.call_id.clone());
                                }
                                if let Some(receipt) = decision.receipt
                                    && writer.send(Message::text(receipt.to_string())).await.is_err()
                                {
                                    let _ = incoming.send(Incoming::Error("voice WebSocket write failed".into())).await;
                                    return;
                                }
                                if incoming.send(Incoming::ToolCall(record)).await.is_err() {
                                    return;
                                }
                                if let Some(intent) = decision.intent
                                    && incoming.send(Incoming::Intent(intent)).await.is_err()
                                {
                                    return;
                                }
                            }
                            Some("reply.text") => {
                                if let Some(delta) = event.get("delta").and_then(Value::as_str) {
                                    push_transcript(&shared.transcript, delta);
                                }
                            }
                            Some("tool_call.rejected") => {
                                tracing::warn!("voice server rejected a tool call");
                            }
                            Some("session.updated" | "yield" | "reply.done" |
                                  "tool_call.started") => {}
                            _ => tracing::warn!("ignoring unknown voice server event"),
                        }
                    }
                    Some(Ok(Message::Close(_))) | None => return,
                    Some(Ok(Message::Ping(_) | Message::Pong(_) | Message::Binary(_) | Message::Frame(_))) => {}
                    Some(Err(tungstenite::Error::ConnectionClosed | tungstenite::Error::AlreadyClosed)) => return,
                    Some(Err(_)) => {
                        let _ = incoming.send(Incoming::Error("voice WebSocket read failed".into())).await;
                        return;
                    }
                }
            }
            packet = outgoing.recv() => {
                match packet {
                    Some(Outbound::Audio(packet)) => {
                        if writer.send(Message::binary(packet)).await.is_err() {
                            let _ = incoming.send(Incoming::Error("voice WebSocket write failed".into())).await;
                            return;
                        }
                        last_audio_sent = Instant::now();
                    }
                    Some(Outbound::Text(message)) => {
                        if writer.send(Message::text(message.to_string())).await.is_err() {
                            let _ = incoming.send(Incoming::Error("voice WebSocket write failed".into())).await;
                            return;
                        }
                    }
                    Some(Outbound::Receipt { call_id, status, detail }) => {
                        let receipt = tool_result(&call_id, &status, &detail);
                        if writer.send(Message::text(receipt.to_string())).await.is_err() {
                            let _ = incoming.send(Incoming::Error("voice WebSocket write failed".into())).await;
                            return;
                        }
                    }
                    None => {
                        // The client is gone: receipt every call still open so
                        // the server never waits on a call from a dead session.
                        flush_open_receipts(&mut writer, &shared.open_calls).await;
                        return;
                    }
                }
            }
            _ = keepalive.tick() => {
                if last_audio_sent.elapsed() >= IDLE_BEFORE_SILENCE
                    && writer.send(Message::binary(vec![0; PACKET_BYTES])).await.is_err()
                {
                    let _ = incoming.send(Incoming::Error("voice WebSocket write failed".into())).await;
                    return;
                }
            }
        }
    }
}

fn push_transcript(transcript: &Arc<Mutex<String>>, delta: &str) {
    match transcript.lock() {
        Ok(mut text) => text.push_str(delta),
        Err(_) => tracing::warn!("voice transcript lock was poisoned"),
    }
}

/// Sends a `stopped` receipt for every call still open when the session ends.
/// The server closes a session on a stale call id, but an unreceipted call is
/// worse: the model never learns the task ended. A dead peer must not hold the
/// shutdown hostage; the session is over either way, so each write is bounded.
async fn flush_open_receipts(writer: &mut VoiceWriter, open_calls: &Arc<Mutex<Vec<String>>>) {
    let ids: Vec<String> = open_calls
        .lock()
        .map(|mut open| std::mem::take(&mut *open))
        .unwrap_or_default();
    for call_id in ids {
        let receipt = tool_result(
            &call_id,
            "stopped",
            "the voice session ended before the task was reported",
        );
        let sent = tokio::time::timeout(
            Duration::from_secs(2),
            writer.send(Message::text(receipt.to_string())),
        )
        .await;
        if !matches!(sent, Ok(Ok(()))) {
            return;
        }
    }
}

fn set_last_instruction(instruction: &Arc<Mutex<Option<String>>>, text: String) {
    match instruction.lock() {
        Ok(mut current) => *current = Some(text),
        Err(_) => tracing::warn!("voice instruction lock was poisoned"),
    }
}
