//! The replay engine behind the `voice_replay` example: one fresh session
//! per clip, the clip streamed at real speed (or as fast as the socket
//! allows), then silence while polling for the answer, so the delay column
//! shows when the answer actually arrived rather than when a fixed tail
//! finished.
//!
//! Interrupt and cancel clips set the running task up the way real use does:
//! the first request clip is spoken in the same session, at real speed, with
//! about 1.5 s of silence after it; the replay takes the model's delegate for
//! that task, then streams the correction clip. The typed `input.text` route
//! is gone: the native runtime inserts typed text as `[USER TEXT #n]` and the
//! model only ever names it `[paste #n]` (runtime.py, AmphionLive docs), so
//! it never knew a task was running and answered "stop" with a new task.
//!
//! Whether the first task's receipt goes out at once
//! (`ReceiptMode::ImmediateDone`, what the client used to do) or stays open
//! until after the correction clip (`ReceiptMode::Deferred`) is the
//! experiment this engine runs against the live model; the measured table is
//! in docs/voice.md.

use std::{
    path::Path,
    time::{Duration, Instant},
};

use agent_types::{ModelError, config::VoiceConfig};
use hound::{SampleFormat, WavReader};
use serde::Deserialize;

use super::{
    client::{TaskEnd, VoiceClient},
    record::{ToolCallOutcome, ToolCallRecord},
    replay_judge::{delivered_intents, judge},
};

const SAMPLE_RATE: u32 = 16_000;
const CHUNK_SAMPLES: usize = 1_280; // 80 ms; the client splits into 640-byte packets.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(10);
const POLL_WINDOW: Duration = Duration::from_millis(15);
/// The quiet after the spoken setup clip, before the correction is streamed.
const SETUP_SILENCE: Duration = Duration::from_millis(1_500);
/// How long to wait for the setup delegate. The live model answers a request
/// in about a second; the fake answers mid-clip.
const SETUP_ANSWER_TIMEOUT: Duration = Duration::from_secs(10);
/// After the first setup decision, wait only this long for follow-ups
/// instead of the whole answer timeout.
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

/// When the receipt for the spoken setup task goes out in interrupt and
/// cancel sessions. The live experiment measured which one the model
/// handles: with `done` at once the task is over before the correction
/// arrives and "stop" becomes a new task; left open, the model still has the
/// task in hand when the correction is spoken. See docs/voice.md.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ReceiptMode {
    /// Report `done` for the setup task as soon as its delegate arrives.
    ImmediateDone,
    /// Leave the setup task open until the correction clip has been answered.
    #[default]
    Deferred,
}

impl ReceiptMode {
    /// The stable name the CLI and the JSON report use.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            ReceiptMode::ImmediateDone => "done",
            ReceiptMode::Deferred => "deferred",
        }
    }

    /// Parses the CLI's `--receipt-mode` values.
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "done" => Some(ReceiptMode::ImmediateDone),
            "deferred" => Some(ReceiptMode::Deferred),
            _ => None,
        }
    }
}

/// What one replay run covers.
#[derive(Debug, Clone, Default)]
pub struct ReplaySettings {
    /// Directory holding the manifest and the WAV files.
    pub clips_dir: std::path::PathBuf,
    pub repeats: u32,
    /// Pace the audio at recording speed; without it the clip replays as
    /// fast as the socket allows, which tests routing but not latency.
    pub realtime: bool,
    /// When the setup task's receipt goes out (the live experiment).
    pub receipt_mode: ReceiptMode,
    /// Pause between clips. The live server needs about 20 s between
    /// sessions; the fake needs none, so this defaults to zero.
    pub session_gap: Duration,
}

/// A decided tool call with the wall-clock moment it arrived.
pub type TimedRecord = (Instant, ToolCallRecord);

/// The spoken task the interrupt and cancel clips correct.
#[derive(Debug, Clone)]
struct SetupClip {
    file: String,
    text: String,
}

/// Everything the table and the JSON report need about one clip run.
#[derive(Debug, Clone)]
pub struct ClipOutcome {
    pub file: String,
    pub text: String,
    pub category: String,
    pub expected: String,
    pub repeat: u32,
    /// The spoken task setup before an interrupt or cancel clip, if any.
    pub setup_text: Option<String>,
    /// Decisions the model made about the setup clip, if any.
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
    // clip, spoken in the same session before the correction.
    let setup = clips
        .iter()
        .find(|clip| clip.category == "request")
        .map(|clip| SetupClip {
            file: clip.file.clone(),
            text: clip.text.clone(),
        });

    let mut outcomes = Vec::new();
    // Repeat-major: every pass covers all clips in manifest order, so clip
    // `i` keeps the same session slot in every pass. The fake server in
    // replay mode cycles its script this way.
    let mut first = true;
    for repeat in 1..=settings.repeats {
        for clip in clips {
            if !first {
                // The live server needs about 20 s between sessions; the gap
                // keeps that wait out of the connect retries.
                tokio::time::sleep(settings.session_gap).await;
            }
            first = false;
            outcomes.push(replay_clip(config, settings, clip, repeat, setup.as_ref()).await?);
        }
    }
    Ok(outcomes)
}
async fn replay_clip(
    config: &VoiceConfig,
    settings: &ReplaySettings,
    clip: &ReplayClip,
    repeat: u32,
    setup: Option<&SetupClip>,
) -> Result<ClipOutcome, ModelError> {
    let mut client = connect(config).await?;
    let mut setup_decisions = Vec::new();
    let mut setup_call: Option<String> = None;
    let needs_setup = matches!(clip.expected.as_str(), "interrupt" | "cancel");
    if needs_setup && let Some(setup) = setup {
        // Speak the request clip first, in the same session, the way a
        // real caller's task starts; the model delegates it like any
        // other request. Typed setup cannot do this: the model would
        // only ever see `[paste #1]`.
        let path = settings.clips_dir.join(&setup.file);
        stream_clip(&mut client, &path, settings.realtime).await?;
        // About 1.5 s of silence after it, so the task is clearly
        // running — and clearly not finished — when the correction
        // arrives.
        stream_silence(&mut client, SETUP_SILENCE, settings.realtime).await?;
        setup_decisions = await_setup_answer(&mut client).await?;
        setup_call = setup_decisions
            .iter()
            .find_map(|record| match &record.outcome {
                ToolCallOutcome::Delivered(_) => Some(record.call_id.clone()),
                ToolCallOutcome::Dropped { .. } => None,
            });
        if settings.receipt_mode == ReceiptMode::ImmediateDone {
            // Experiment arm (a): the receipt at once, as the client
            // used to send it. The task is over before the correction.
            if let Some(call_id) = &setup_call {
                client
                    .report_task_end(call_id, TaskEnd::Done, "replay: receipt at once")
                    .await?;
            }
        }
    }

    let path = settings.clips_dir.join(&clip.file);
    let end_of_speech = stream_clip(&mut client, &path, settings.realtime).await?;
    let decisions = await_answer(&mut client, settings.realtime).await?;

    if needs_setup && settings.receipt_mode == ReceiptMode::Deferred {
        // Experiment arm (b): the task was still open while the correction
        // was spoken; report it stopped now that the correction is answered.
        if let Some(call_id) = &setup_call {
            client
                .report_task_end(
                    call_id,
                    TaskEnd::Stopped,
                    "replay: task open during the correction",
                )
                .await?;
        }
    }
    // Whatever is still open — the correction's own call — gets reported
    // too, so no session ends with calls the server still waits on.
    for call_id in client.open_call_ids() {
        client
            .report_task_end(&call_id, TaskEnd::Done, "replay: session finished")
            .await?;
    }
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
        setup_text: if needs_setup {
            setup.map(|setup| setup.text.clone())
        } else {
            None
        },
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
    let samples = read_wav(path)?;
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

/// Streams paced silence, the quiet after the spoken setup clip. The
/// client's keepalive would also hold the clock, but the setup needs a real
/// gap before the correction, and silence keeps the model's speech detector
/// from seeing a new utterance.
async fn stream_silence(
    client: &mut VoiceClient,
    duration: Duration,
    realtime: bool,
) -> Result<(), ModelError> {
    let silence = vec![0i16; CHUNK_SAMPLES];
    let mut elapsed = Duration::ZERO;
    while elapsed < duration {
        client.send_audio(&silence).await?;
        elapsed += chunk_duration(CHUNK_SAMPLES);
        if realtime {
            tokio::time::sleep(chunk_duration(CHUNK_SAMPLES)).await;
        }
    }
    Ok(())
}

/// Reads a 16 kHz mono signed PCM16 WAV into samples.
fn read_wav(path: &Path) -> Result<Vec<i16>, ModelError> {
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
    reader
        .samples::<i16>()
        .map(|sample| {
            sample.map_err(|error| {
                ModelError::BadResponse(format!("could not decode {}: {error}", path.display()))
            })
        })
        .collect()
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

/// Waits for the model's answer to the spoken setup clip and returns every
/// decision it makes about it, in arrival order. The replay needs the
/// delivered delegate's call id to report the task's end later; decisions
/// that are not delivered (dropped by a safety rule) are kept for the
/// report but do not end the wait.
async fn await_setup_answer(client: &mut VoiceClient) -> Result<Vec<ToolCallRecord>, ModelError> {
    let mut collected: Vec<ToolCallRecord> = Vec::new();
    let deadline = Instant::now() + SETUP_ANSWER_TIMEOUT;
    while Instant::now() < deadline {
        // Once a delivered delegate has arrived, a short tail catches
        // follow-ups instead of waiting out the whole timeout.
        let delivered = collected
            .iter()
            .any(|record| matches!(record.outcome, ToolCallOutcome::Delivered(_)));
        let stop = if delivered {
            Instant::now() + SETUP_TAIL
        } else {
            deadline
        };
        let remaining = stop.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        match tokio::time::timeout(remaining, client.next_tool_call()).await {
            Ok(Ok(Some(record))) => collected.push(record),
            // The session ended without an answer to the setup.
            Ok(Ok(None)) => break,
            Ok(Err(error)) => return Err(error),
            // Nothing yet; the client's keepalive holds the server's clock.
            Err(_) => {}
        }
    }
    Ok(collected)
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
