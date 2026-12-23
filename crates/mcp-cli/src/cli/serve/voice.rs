//! The microphone: capture, the voice session and the intent mapping.
//!
//! The microphone starts off and only turns on because a client asked. While
//! on, captured audio streams to the voice session and every intent becomes
//! a command. When the voice server drops, the microphone turns off and
//! clients are told.

use std::sync::{Arc, Mutex, atomic::AtomicBool};

use agent_types::{
    ClientMessage, Recorder, ServerMessage, ServiceState, SessionCommand, SessionEvent, TraceEvent,
    VoiceIntent, config::VoiceConfig,
};
use anyhow::{Context, Result};
use std::process::Stdio;
use tokio::{
    io::AsyncReadExt,
    process::Command,
    sync::{broadcast, mpsc},
};

use super::{BoxFuture, ServiceFactory, VoiceParts};

/// What the supervisor asks the microphone to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MicCommand {
    On,
    Off,
}

/// The microphone feed: raw PCM16 little-endian bytes from the capture
/// process.
pub trait MicSource: Send {
    /// The next chunk of bytes, or `None` when capture has ended.
    fn next_chunk(&mut self) -> BoxFuture<'_, Option<Vec<u8>>>;

    /// Stops the capture. Safe to call more than once.
    fn stop(&mut self);
}

/// The real microphone: `pw-record` writing raw samples to stdout. The `-`
/// argument makes it write raw PCM16 to stdout instead of a file.
// The test target pulls this file in directly; only the real factory builds
// this in the agent binary.
#[allow(dead_code)]
pub struct PwRecordMic {
    child: tokio::process::Child,
    chunks: mpsc::Receiver<Vec<u8>>,
    reader: tokio::task::JoinHandle<()>,
}

impl PwRecordMic {
    /// Starts `pw-record` at 16 kHz mono signed 16-bit, the format the voice
    /// model expects.
    pub fn spawn() -> Result<Self> {
        let mut child = Command::new("pw-record")
            .arg("--rate")
            .arg("16000")
            .arg("--channels")
            .arg("1")
            .arg("--format")
            .arg("s16")
            .arg("-")
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            // If the service forgets to stop the mic, the recorder must not
            // outlive it.
            .kill_on_drop(true)
            .spawn()
            .context("could not start pw-record; check that PipeWire is running")?;
        let stdout = child
            .stdout
            .take()
            .context("pw-record gave no stdout to read")?;
        let (sender, chunks) = mpsc::channel(8);
        let reader = tokio::spawn(async move {
            let mut stdout = stdout;
            let mut buffer = vec![0u8; 8 * 1024];
            loop {
                match stdout.read(&mut buffer).await {
                    Ok(0) | Err(_) => break,
                    Ok(read) => {
                        if sender.send(buffer[..read].to_vec()).await.is_err() {
                            break;
                        }
                    }
                }
            }
        });
        Ok(Self {
            child,
            chunks,
            reader,
        })
    }
}

impl MicSource for PwRecordMic {
    fn next_chunk(&mut self) -> BoxFuture<'_, Option<Vec<u8>>> {
        Box::pin(async move { self.chunks.recv().await })
    }

    fn stop(&mut self) {
        // Killing the child closes its stdout, which ends the reader; the
        // abort is belt and braces.
        let _ = self.child.start_kill();
        self.reader.abort();
    }
}

/// Maps one voice intent onto the command the supervisor understands. A
/// delegate while a run is live corrects that run instead of replacing it.
#[must_use]
pub fn map_intent(intent: &VoiceIntent, running: bool) -> SessionCommand {
    match intent {
        VoiceIntent::Delegate { instruction } if running => SessionCommand::Correct {
            text: instruction.clone(),
        },
        VoiceIntent::Delegate { instruction } => SessionCommand::Start {
            goal: instruction.clone(),
        },
        VoiceIntent::Interrupt { correction } => SessionCommand::Correct {
            text: correction.clone(),
        },
        VoiceIntent::Cancel => SessionCommand::Cancel,
    }
}

/// Runs the microphone side of the service until the command channel closes.
#[allow(clippy::too_many_arguments)] // One argument per piece of shared service state.
pub async fn run<F: ServiceFactory>(
    config: VoiceConfig,
    factory: Arc<F>,
    mut commands: mpsc::Receiver<MicCommand>,
    events: broadcast::Sender<SessionEvent>,
    states: mpsc::Sender<ServerMessage>,
    out: mpsc::Sender<ClientMessage>,
    running: Arc<AtomicBool>,
    recorders: Arc<Mutex<Option<Arc<dyn Recorder>>>>,
) {
    let mut open: Option<VoiceParts> = None;
    loop {
        // With a session open, feed audio and collect intents until it ends.
        if let Some(parts) = open.take() {
            open = session(parts, &mut commands, &events, &out, &running, &recorders).await;
            if open.is_none() {
                // The session ended, whether by request, by the voice server
                // dropping or by the capture dying; clients are told.
                announce(&states, false).await;
            }
            continue;
        }
        // The microphone is off: wait for a client to turn it on.
        match commands.recv().await {
            Some(MicCommand::On) => {
                // Connecting to the voice server can take a moment. An Off
                // that arrives while it runs must win, so the command channel
                // stays in view for the whole connect.
                let connecting = factory.voice(&config);
                tokio::pin!(connecting);
                let started = loop {
                    // Biased: a connect that is already done wins, so quick
                    // toggles still announce every state. A connect that is
                    // still working falls through to the command channel, so
                    // an Off beats it at once.
                    tokio::select! {
                        biased;
                        result = &mut connecting => break Some(result),
                        command = commands.recv() => match command {
                            Some(MicCommand::Off) | None => break None,
                            // Already connecting; keep going.
                            Some(MicCommand::On) => {}
                        },
                    }
                };
                match started {
                    Some(Ok(parts)) => {
                        open = Some(parts);
                        announce(&states, true).await;
                    }
                    // The microphone failed to start: tell the clients so a
                    // toggle goes back instead of sticking.
                    Some(Err(error)) => {
                        tracing::warn!("the microphone did not start: {error}");
                        announce(&states, false).await;
                    }
                    // Off beat the connect, so nothing opened; the clients
                    // still see on: false.
                    None => announce(&states, false).await,
                }
            }
            Some(MicCommand::Off) => {}
            None => return,
        }
    }
}

/// Feeds one open session. Returns the parts to keep, or `None` when the
/// microphone has turned off: a client asked, the voice server dropped, the
/// capture died, or the session stopped accepting audio.
async fn session(
    mut open: VoiceParts,
    commands: &mut mpsc::Receiver<MicCommand>,
    events: &broadcast::Sender<SessionEvent>,
    out: &mpsc::Sender<ClientMessage>,
    running: &AtomicBool,
    recorders: &Arc<Mutex<Option<Arc<dyn Recorder>>>>,
) -> Option<VoiceParts> {
    loop {
        tokio::select! {
            command = commands.recv() => {
                match command {
                    // Kill the recorder and close the connection at once;
                    // returning drops the session.
                    Some(MicCommand::Off) | None => {
                        open.mic.stop();
                        return None;
                    }
                    Some(MicCommand::On) => {} // already on
                }
            }
            chunk = open.mic.next_chunk() => {
                match chunk {
                    Some(bytes) => {
                        // A stalled voice server must not hold up an Off:
                        // the send is watched beside the command channel, and
                        // Off stops the capture first.
                        let samples = pcm16_samples(&bytes);
                        let sending = open.session.send_audio(&samples);
                        tokio::pin!(sending);
                        tokio::select! {
                            result = &mut sending => {
                                if result.is_err() {
                                    tracing::warn!("the voice session stopped accepting audio");
                                    open.mic.stop();
                                    return None;
                                }
                            }
                            command = commands.recv() => {
                                match command {
                                    Some(MicCommand::Off) | None => {
                                        open.mic.stop();
                                        return None;
                                    }
                                    Some(MicCommand::On) => {}
                                }
                            }
                        }
                    }
                    None => {
                        tracing::warn!("the microphone capture ended on its own");
                        open.mic.stop();
                        return None;
                    }
                }
            }
            intent = open.session.next_intent() => {
                match intent {
                    Ok(Some(intent)) => {
                        record_intent(recorders, &intent);
                        // Clients see the intent in the trace, live and for
                        // late joiners.
                        let _ = events.send(SessionEvent::Trace {
                            event: TraceEvent::VoiceEvent {
                                intent: intent.clone(),
                            },
                        });
                        let command =
                            map_intent(&intent, running.load(std::sync::atomic::Ordering::Relaxed));
                        if out.send(ClientMessage::Command(command)).await.is_err() {
                            open.mic.stop();
                            return None;
                        }
                    }
                    // The voice server dropped the session.
                    Ok(None) => {
                        tracing::info!("the voice server ended the session");
                        open.mic.stop();
                        return None;
                    }
                    Err(error) => {
                        tracing::warn!("the voice session failed: {error}");
                        open.mic.stop();
                        return None;
                    }
                }
            }
        }
    }
}

/// Tells every client the microphone state changed.
async fn announce(states: &mpsc::Sender<ServerMessage>, on: bool) {
    let state = ServerMessage::State(ServiceState::Microphone {
        on,
        // This task only runs when voice is configured.
        available: true,
    });
    if states.send(state).await.is_err() {
        tracing::warn!("the client hub is gone; microphone state will not be announced");
    }
}

/// Writes the voice event into the live run's trace, when there is one.
fn record_intent(recorders: &Arc<Mutex<Option<Arc<dyn Recorder>>>>, intent: &VoiceIntent) {
    let recorder = super::recover_lock(recorders.lock(), "recorder slot").clone();
    if let Some(recorder) = recorder {
        recorder.record(&TraceEvent::VoiceEvent {
            intent: intent.clone(),
        });
    }
}

/// Raw little-endian PCM16 bytes as samples. An odd trailing byte is dropped.
fn pcm16_samples(bytes: &[u8]) -> Vec<i16> {
    bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| i16::from_le_bytes([pair[0], pair[1]]))
        .collect()
}
