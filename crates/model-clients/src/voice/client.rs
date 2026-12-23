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
use serde_json::Value;
use tokio::{
    net::TcpStream,
    sync::mpsc,
    task::JoinHandle,
    time::{MissedTickBehavior, interval, timeout},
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
    protocol::{decide_tool_call, session_start},
};

const PACKET_BYTES: usize = 640;
const PACKET_DURATION: Duration = Duration::from_millis(20);
const IDLE_BEFORE_SILENCE: Duration = Duration::from_millis(100);
const READY_TIMEOUT: Duration = Duration::from_secs(15);

type VoiceSocket = WebSocketStream<MaybeTlsStream<TcpStream>>;
type VoiceWriter = SplitSink<VoiceSocket, Message>;
type VoiceReader = SplitStream<VoiceSocket>;

#[derive(Debug)]
enum Outbound {
    Audio(Vec<u8>),
}

#[derive(Debug)]
enum Incoming {
    Intent(VoiceIntent),
    Error(String),
}

/// An open native VoiceControl session.
pub struct VoiceClient {
    outgoing: mpsc::Sender<Outbound>,
    incoming: mpsc::Receiver<Incoming>,
    audio_remainder: Vec<u8>,
    transcript: Arc<Mutex<String>>,
    last_instruction: Arc<Mutex<Option<String>>>,
    closed: bool,
    task: JoinHandle<()>,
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
        let task_transcript = Arc::clone(&transcript);
        let task_instruction = Arc::clone(&last_instruction);
        let task = tokio::spawn(run_socket(
            reader,
            writer,
            outgoing_rx,
            incoming_tx,
            dedup,
            task_transcript,
            task_instruction,
        ));

        Ok(Self {
            outgoing: outgoing_tx,
            incoming: incoming_rx,
            audio_remainder: Vec::new(),
            transcript,
            last_instruction,
            closed: false,
            task,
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
        if self.closed {
            return Ok(None);
        }
        match self.incoming.recv().await {
            Some(Incoming::Intent(intent)) => Ok(Some(intent)),
            Some(Incoming::Error(message)) => {
                self.closed = true;
                Err(ModelError::Transport(message))
            }
            None => {
                self.closed = true;
                Ok(None)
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

impl Drop for VoiceClient {
    fn drop(&mut self) {
        self.task.abort();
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

fn connect_error(error: tungstenite::Error) -> ModelError {
    match error {
        tungstenite::Error::Http(response) => ModelError::Status {
            status: response.status().as_u16(),
            body: "voice WebSocket handshake rejected".into(),
        },
        _ => ModelError::Transport("could not connect voice WebSocket".into()),
    }
}

async fn wait_ready(reader: &mut VoiceReader) -> Result<(), ModelError> {
    let ready = timeout(READY_TIMEOUT, async {
        loop {
            match reader.next().await {
                Some(Ok(Message::Text(text))) => {
                    let event: Value = serde_json::from_str(text.as_str()).map_err(|_| {
                        ModelError::BadResponse("invalid session.start reply".into())
                    })?;
                    if event.get("type").and_then(Value::as_str) == Some("session.ready") {
                        return Ok(());
                    }
                    return Err(ModelError::BadResponse(
                        "expected session.ready from voice server".into(),
                    ));
                }
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                Some(Ok(Message::Close(_))) | None => {
                    return Err(ModelError::Transport(
                        "voice server closed before session.ready".into(),
                    ));
                }
                Some(Ok(_)) => {
                    return Err(ModelError::BadResponse(
                        "unexpected binary voice event before session.ready".into(),
                    ));
                }
                Some(Err(
                    tungstenite::Error::ConnectionClosed | tungstenite::Error::AlreadyClosed,
                )) => {
                    return Err(ModelError::Transport(
                        "voice server closed before session.ready".into(),
                    ));
                }
                Some(Err(_)) => {
                    return Err(ModelError::Transport(
                        "voice WebSocket failed during session.ready".into(),
                    ));
                }
            }
        }
    })
    .await;
    match ready {
        Ok(result) => result,
        Err(_) => Err(ModelError::Transport(
            "timed out waiting for voice session.ready".into(),
        )),
    }
}

async fn run_socket(
    mut reader: VoiceReader,
    mut writer: VoiceWriter,
    mut outgoing: mpsc::Receiver<Outbound>,
    incoming: mpsc::Sender<Incoming>,
    mut dedup: IntentDedup,
    transcript: Arc<Mutex<String>>,
    last_instruction: Arc<Mutex<Option<String>>>,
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
                                if let Some(text) = decision.verbatim {
                                    set_last_instruction(&last_instruction, text);
                                }
                                if let Some(receipt) = decision.receipt
                                    && writer.send(Message::text(receipt.to_string())).await.is_err()
                                {
                                    let _ = incoming.send(Incoming::Error("voice WebSocket write failed".into())).await;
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
                                    push_transcript(&transcript, delta);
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
                    None => return,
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

fn set_last_instruction(instruction: &Arc<Mutex<Option<String>>>, text: String) {
    match instruction.lock() {
        Ok(mut current) => *current = Some(text),
        Err(_) => tracing::warn!("voice instruction lock was poisoned"),
    }
}
