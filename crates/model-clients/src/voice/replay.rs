//! The replay engine behind the `voice_replay` example: one fresh session
//! per clip, the clip streamed at real speed (or as fast as the socket
//! allows), then silence while polling for the answer, so the delay column
//! shows when the answer actually arrived rather than when a fixed tail
//! finished.
//!
//! Interrupt and cancel clips first send the running task as `input.text`
//! (role `user`). The native protocol has no task-state message; typed user
//! text is the only way to put a task in the model's prompt, and the server
//! treats it as fresh user activity it may answer.

use std::{
    path::Path,
    time::{Duration, Instant},
};

use agent_types::{ModelError, config::VoiceConfig};
use hound::{SampleFormat, WavReader};
use serde::Deserialize;

use super::{
    client::VoiceClient,
    record::ToolCallRecord,
    replay_judge::{delivered_intents, judge},
};

const SAMPLE_RATE: u32 = 16_000;
const CHUNK_SAMPLES: usize = 1_280; // 80 ms; the client splits into 640-byte packets.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(10);
const POLL_WINDOW: Duration = Duration::from_millis(15);
const SETUP_GRACE: Duration = Duration::from_millis(2_500);
/// After the first answer to the setup text, wait only this long for
/// follow-ups instead of the whole grace period.
const SETUP_TAIL: Duration = Duration::from_millis(250);
const EXTRA_DRAIN: Duration = Duration::from_millis(1_000);
const CONNECT_ATTEMPTS: u32 = 4;
const CONNECT_WAIT: Duration = Duration::from_secs(20);
/// -46 dBFS, the threshold the upstream probe uses to find the end of speech.
const VOICED_LEVEL: i64 = 164 * 164;

/// One clip of an audio fixture manifest.
#[derive(Debug, Clone, Deserialize)]
pub struct ReplayClip {
    pub file: String,
    pub text: String,
    pub category: String,
    #[serde(rename = "expected_intent")]
    pub expected: String,
}

/// What one replay run covers.
#[derive(Debug, Clone)]
pub struct ReplaySettings {
    /// Directory holding the manifest and the WAV files.
    pub clips_dir: std::path::PathBuf,
    pub repeats: u32,
    /// Pace the audio at recording speed; without it the clip replays as
    /// fast as the socket allows, which tests routing but not latency.
    pub realtime: bool,
}

/// A decided tool call with the wall-clock moment it arrived.
pub type TimedRecord = (Instant, ToolCallRecord);

/// Everything the table and the JSON report need about one clip run.
#[derive(Debug, Clone)]
pub struct ClipOutcome {
    pub file: String,
    pub text: String,
    pub category: String,
    pub expected: String,
    pub repeat: u32,
    /// The task text sent as `input.text` before interrupt/cancel clips.
    pub setup_text: Option<String>,
    /// Decisions the model made about the setup text, if any.
    pub setup_decisions: Vec<ToolCallRecord>,
    /// Decisions about the clip itself, in arrival order.
    pub decisions: Vec<TimedRecord>,
    /// Milliseconds from the end of speech to the first decision; negative
    /// when the answer arrived before the last voiced window was sent.
    pub delay_ms: Option<i64>,
    pub pass: bool,
    pub note: String,
}

/// Replays every clip, `repeats` times each, in manifest order. Returns one
/// outcome per (clip, repeat); the caller turns them into a table.
pub async fn replay_all(
    config: &VoiceConfig,
    clips: &[ReplayClip],
    settings: &ReplaySettings,
) -> Result<Vec<ClipOutcome>, ModelError> {
    // The task the interrupt and cancel clips correct: the first request
    // clip's text. Without one, those clips stream without setup.
    let setup_text = clips
        .iter()
        .find(|clip| clip.category == "request")
        .map(|clip| clip.text.clone());

    let mut outcomes = Vec::new();
    // Repeat-major: every pass covers all clips in manifest order, so clip
    // `i` keeps the same session slot in every pass. The fake server in
    // replay mode cycles its script this way.
    for repeat in 1..=settings.repeats {
        for clip in clips {
            outcomes
                .push(replay_clip(config, settings, clip, repeat, setup_text.as_deref()).await?);
        }
    }
    Ok(outcomes)
}

async fn replay_clip(
    config: &VoiceConfig,
    settings: &ReplaySettings,
    clip: &ReplayClip,
    repeat: u32,
    setup_text: Option<&str>,
) -> Result<ClipOutcome, ModelError> {
    let mut client = connect(config).await?;
    let mut setup_decisions = Vec::new();
    if setup_text.is_some() && matches!(clip.expected.as_str(), "interrupt" | "cancel") {
        // Put the running task in the model's prompt before the correction.
        if let Some(text) = setup_text {
            client.send_input_text(text).await?;
            // The model answers the typed text with decisions of its own;
            // consume them so they are not attributed to the clip. A short
            // tail after the first answer catches follow-ups without
            // waiting out the whole grace period every time.
            let deadline = Instant::now() + SETUP_GRACE;
            let mut tail = None;
            loop {
                let stop = tail.unwrap_or(deadline);
                let remaining = stop.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    break;
                }
                match tokio::time::timeout(remaining, client.next_tool_call()).await {
                    Ok(Ok(Some(record))) => {
                        setup_decisions.push(record);
                        tail = Some(Instant::now() + SETUP_TAIL);
                    }
                    _ => break,
                }
            }
        }
    }

    let path = settings.clips_dir.join(&clip.file);
    let end_of_speech = stream_clip(&mut client, &path, settings.realtime).await?;
    let decisions = await_answer(&mut client, settings.realtime).await?;
    drop(client);

    let delay_ms = match (end_of_speech, decisions.first()) {
        (Some(end), Some((arrival, _))) if *arrival >= end => {
            Some(arrival.saturating_duration_since(end).as_millis() as i64)
        }
        (Some(end), Some((arrival, _))) => {
            Some(-(end.saturating_duration_since(*arrival).as_millis() as i64))
        }
        _ => None,
    };
    let delivered = delivered_intents(&decisions);
    let (pass, note) = judge(&clip.expected, &clip.text, &delivered);
    Ok(ClipOutcome {
        file: clip.file.clone(),
        text: clip.text.clone(),
        category: clip.category.clone(),
        expected: clip.expected.clone(),
        repeat,
        setup_text: setup_text.map(str::to_owned),
        setup_decisions,
        decisions,
        delay_ms,
        pass,
        note,
    })
}

/// Connects with retries: the first connection to a cold server can take
/// minutes while CUDA kernels initialize (upstream README). Only transport
/// problems are retried; a malformed URL, a rejected handshake or a protocol
/// mismatch will not fix itself.
async fn connect(config: &VoiceConfig) -> Result<VoiceClient, ModelError> {
    let mut last_error = ModelError::Transport("could not connect voice WebSocket".into());
    for attempt in 1..=CONNECT_ATTEMPTS {
        match VoiceClient::connect(config).await {
            Ok(client) => return Ok(client),
            Err(ModelError::Transport(error)) if attempt < CONNECT_ATTEMPTS => {
                // CLI-only module: this engine runs from the replay example,
                // and the crate has no tracing subscriber of its own.
                eprintln!(
                    "voice server not ready ({error}); attempt {attempt}/{CONNECT_ATTEMPTS}, retrying in {} s",
                    CONNECT_WAIT.as_secs()
                );
                last_error = ModelError::Transport(error);
                tokio::time::sleep(CONNECT_WAIT).await;
            }
            Err(error) => return Err(error),
        }
    }
    Err(last_error)
}

/// Streams one clip and flushes the client's partial packet. Returns the
/// wall-clock moment the last voiced window was sent, for the delay column.
/// The silence that follows is streamed by `await_answer`.
async fn stream_clip(
    client: &mut VoiceClient,
    path: &Path,
    realtime: bool,
) -> Result<Option<Instant>, ModelError> {
    let mut reader = WavReader::open(path).map_err(|error| {
        ModelError::BadResponse(format!("could not read {}: {error}", path.display()))
    })?;
    let spec = reader.spec();
    if spec.sample_rate != SAMPLE_RATE
        || spec.channels != 1
        || spec.bits_per_sample != 16
        || spec.sample_format != SampleFormat::Int
    {
        return Err(ModelError::BadResponse(format!(
            "{} must be 16 kHz mono signed PCM16 (got {} Hz, {} channels, {} bits, {:?})",
            path.display(),
            spec.sample_rate,
            spec.channels,
            spec.bits_per_sample,
            spec.sample_format
        )));
    }
    let samples: Vec<i16> = reader
        .samples::<i16>()
        .map(|sample| {
            sample.map_err(|error| {
                ModelError::BadResponse(format!("could not decode {}: {error}", path.display()))
            })
        })
        .collect::<Result<_, _>>()?;
    let voiced_end = speech_end(&samples);

    let mut end_of_speech = None;
    let mut sent = 0;
    for chunk in samples.chunks(CHUNK_SAMPLES) {
        client.send_audio(chunk).await?;
        sent += chunk.len();
        if voiced_end.is_some_and(|end| sent >= end) {
            end_of_speech = Some(Instant::now());
        }
        if realtime {
            tokio::time::sleep(chunk_duration(chunk.len())).await;
        }
    }
    // Flush the client's partial packet; the trailing silence is streamed
    // by `await_answer`, which polls for the answer between packets.
    client.finish_with_silence(0).await?;
    Ok(end_of_speech)
}

fn chunk_duration(samples: usize) -> Duration {
    Duration::from_secs_f64(samples as f64 / SAMPLE_RATE as f64)
}

/// The end of the last 10 ms window at or above -46 dBFS, as a sample index.
fn speech_end(samples: &[i16]) -> Option<usize> {
    const WINDOW: usize = SAMPLE_RATE as usize / 100; // 10 ms
    let mut end = None;
    let mut start = 0;
    while start + WINDOW <= samples.len() {
        let energy: i64 = samples[start..start + WINDOW]
            .iter()
            .map(|&sample| i64::from(sample) * i64::from(sample))
            .sum();
        if energy >= VOICED_LEVEL * WINDOW as i64 {
            end = Some(start + WINDOW);
        }
        start += WINDOW;
    }
    end
}

/// Keeps the server's clock alive with paced silence while polling for the
/// answer, and timestamps each record as it comes off the socket's queue,
/// so the delay column shows when the answer actually arrived rather than
/// when a fixed silence tail finished.
async fn await_answer(
    client: &mut VoiceClient,
    realtime: bool,
) -> Result<Vec<TimedRecord>, ModelError> {
    let mut collected = Vec::new();
    let silence = vec![0i16; CHUNK_SAMPLES];
    let deadline = Instant::now() + ANSWER_TIMEOUT;
    while Instant::now() < deadline {
        // Poll first: the answer can already be buffered, having arrived
        // while the clip was still streaming. Timestamping here keeps the
        // delay column close to the moment of arrival instead of the
        // moment a fixed silence tail finished.
        match tokio::time::timeout(POLL_WINDOW, client.next_tool_call()).await {
            Ok(Ok(Some(record))) => {
                collected.push((Instant::now(), record));
                break;
            }
            // The session ended without an answer.
            Ok(Ok(None)) => return Ok(collected),
            Ok(Err(error)) => return Err(error),
            // Nothing arrived within the poll window; keep the silence going.
            Err(_) => {}
        }
        client.send_audio(&silence).await?;
        if realtime {
            tokio::time::sleep(chunk_duration(CHUNK_SAMPLES)).await;
        }
    }
    // A short drain for decisions that follow the first one.
    while let Ok(Ok(Some(record))) =
        tokio::time::timeout(EXTRA_DRAIN, client.next_tool_call()).await
    {
        collected.push((Instant::now(), record));
    }
    Ok(collected)
}
