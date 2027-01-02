//! Append-only JSONL flight recorder.

use std::{
    fs::{File, OpenOptions},
    io::{BufRead, BufReader, BufWriter, Write},
    path::Path,
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

use crate::core::bus::AppEvent;

use super::skycua::RouteName;

const REDACTED: &str = "[REDACTED]";

#[derive(Debug, Error)]
pub enum RecorderError {
    #[error("flight recorder I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("flight recorder JSON error: {0}")]
    Json(#[from] serde_json::Error),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TraceRecord {
    pub ts_ms: u64,
    pub event: AppEvent,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TraceSummary {
    pub total_steps: usize,
    pub fast_steps: usize,
    pub native_steps: usize,
    pub stall_events: usize,
    pub takeover_events: usize,
    pub safety_confirm_events: usize,
    pub median_rtt_ms: u64,
    pub p95_rtt_ms: u64,
    pub max_rtt_ms: u64,
}

impl TraceSummary {
    pub fn summarize(records: &[TraceRecord]) -> TraceSummary {
        let mut summary = TraceSummary::default();
        let mut rtts_ms = Vec::new();

        for record in records {
            match &record.event {
                AppEvent::StepTelemetry {
                    route,
                    rtt_ms,
                    routing,
                    ..
                } => {
                    summary.total_steps += 1;
                    match route {
                        RouteName::Fast => summary.fast_steps += 1,
                        RouteName::Native => summary.native_steps += 1,
                    }
                    if routing.stall_detected {
                        summary.stall_events += 1;
                    }
                    rtts_ms.push(*rtt_ms);
                }
                AppEvent::TakeoverDetected { .. } => summary.takeover_events += 1,
                AppEvent::SafetyConfirmRequested { .. } => {
                    summary.safety_confirm_events += 1;
                }
                _ => {}
            }
        }

        rtts_ms.sort_unstable();
        summary.median_rtt_ms = percentile(&rtts_ms, 50.0);
        summary.p95_rtt_ms = percentile(&rtts_ms, 95.0);
        summary.max_rtt_ms = rtts_ms.last().copied().unwrap_or(0);
        summary
    }
}

/// Summarizes typed flight-recorder records.
pub fn summarize(records: &[TraceRecord]) -> TraceSummary {
    TraceSummary::summarize(records)
}

/// Linear-interpolation percentile of an already sorted, non-empty slice.
/// Empty input has no latency samples and therefore reports zero.
fn percentile(sorted: &[u64], percent: f64) -> u64 {
    let Some((&only, rest)) = sorted.split_first() else {
        return 0;
    };
    if rest.is_empty() {
        return only;
    }

    let rank = (percent / 100.0) * (sorted.len() - 1) as f64;
    let low = rank.floor() as usize;
    let high = rank.ceil() as usize;
    if low == high {
        return sorted[low];
    }

    let fraction = rank - low as f64;
    let low_value = sorted[low] as f64;
    let high_value = sorted[high] as f64;
    (low_value + (high_value - low_value) * fraction).round() as u64
}

#[derive(Debug)]
struct RecorderState {
    writer: BufWriter<File>,
    last_ts_ms: u64,
}

/// A cheaply cloneable recorder. Clones share the same append lock and file.
#[derive(Debug, Clone, Default)]
pub struct FlightRecorder {
    state: Option<Arc<Mutex<RecorderState>>>,
}

impl FlightRecorder {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, RecorderError> {
        let path = path.as_ref();
        if let Some(parent) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            std::fs::create_dir_all(parent)?;
        }

        let file = OpenOptions::new().create(true).append(true).open(path)?;
        let last_ts_ms = last_timestamp(path)?;
        Ok(Self {
            state: Some(Arc::new(Mutex::new(RecorderState {
                writer: BufWriter::new(file),
                last_ts_ms,
            }))),
        })
    }

    pub fn noop() -> Self {
        Self::default()
    }

    pub fn record_event(&self, event: &AppEvent) -> Result<(), RecorderError> {
        if self.state.is_none() {
            return Ok(());
        }
        let record = TraceRecord {
            ts_ms: 0,
            event: event.clone(),
        };
        self.append_value(serde_json::to_value(record)?)
    }

    /// Appends a diagnostic record with a top-level `kind` and `detail`.
    /// Custom records are not `AppEvent`s, so typed readers skip them.
    pub fn record_custom(&self, kind: &str, detail: Value) -> Result<(), RecorderError> {
        if self.state.is_none() {
            return Ok(());
        }
        self.append_value(serde_json::json!({
            "kind": kind,
            "detail": detail,
        }))
    }

    pub fn read_records(path: impl AsRef<Path>) -> Result<Vec<TraceRecord>, RecorderError> {
        read_records(path)
    }

    fn append_value(&self, mut value: Value) -> Result<(), RecorderError> {
        let Some(shared) = self.state.as_ref() else {
            return Ok(());
        };
        let mut state = shared.lock().map_err(|_| {
            RecorderError::Io(std::io::Error::other("flight recorder lock is poisoned"))
        })?;

        let now_ms = epoch_ms()?;
        // Keep timestamps monotonic even for same-millisecond writes or a
        // backwards system-clock adjustment.
        let ts_ms = now_ms.max(state.last_ts_ms.saturating_add(1));
        state.last_ts_ms = ts_ms;
        if let Value::Object(map) = &mut value {
            map.insert("ts_ms".to_owned(), Value::from(ts_ms));
        }

        redact_sensitive(&mut value);
        let mut line = serde_json::to_string(&value)?;
        line.push('\n');
        state.writer.write_all(line.as_bytes())?;
        state.writer.flush()?;
        Ok(())
    }
}

/// Best-effort timestamp recovery; a damaged historical line must not block
/// reopening the append-only file. Typed reads still report malformed JSON.
fn last_timestamp(path: &Path) -> Result<u64, RecorderError> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(error) => return Err(error.into()),
    };
    let mut last = 0;
    for line in BufReader::new(file).lines() {
        let line = match line {
            Ok(line) => line,
            Err(_) => break,
        };
        if line.trim().is_empty() {
            continue;
        }
        let value: Value = match serde_json::from_str(&line) {
            Ok(value) => value,
            Err(_) => continue,
        };
        if let Some(ts_ms) = value.get("ts_ms").and_then(Value::as_u64) {
            last = last.max(ts_ms);
        }
    }
    Ok(last)
}

fn epoch_ms() -> Result<u64, RecorderError> {
    let duration = SystemTime::now().duration_since(UNIX_EPOCH).map_err(|_| {
        RecorderError::Io(std::io::Error::other(
            "system clock is before the Unix epoch",
        ))
    })?;
    u64::try_from(duration.as_millis())
        .map_err(|_| RecorderError::Io(std::io::Error::other("timestamp does not fit in u64")))
}

/// Reads typed `AppEvent` records from JSONL. Custom diagnostic records use a
/// separate shape and are skipped because they cannot be represented by
/// `TraceRecord` without changing the established public event contract.
pub fn read_records(path: impl AsRef<Path>) -> Result<Vec<TraceRecord>, RecorderError> {
    let file = File::open(path)?;
    let mut records = Vec::new();
    for line in BufReader::new(file).lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let value: Value = serde_json::from_str(&line)?;
        let is_custom = value.get("event").is_none()
            && value.get("kind").is_some()
            && value.get("detail").is_some();
        if is_custom {
            continue;
        }
        records.push(serde_json::from_value(value)?);
    }
    Ok(records)
}

fn is_sensitive_key(key: &str) -> bool {
    let normalized: String = key
        .to_ascii_lowercase()
        .chars()
        .filter(|character| character.is_ascii_alphanumeric())
        .collect();
    normalized.contains("apikey")
        || normalized.contains("authorization")
        || normalized.contains("accesstoken")
        || normalized.contains("refreshtoken")
        || normalized.contains("authtoken")
        || normalized == "token"
        || normalized.contains("password")
        || normalized.contains("passwd")
        || normalized.contains("secret")
        || normalized.contains("cookie")
        || normalized.contains("image")
        || normalized.contains("audio")
        || normalized.contains("pcm")
        || normalized.contains("video")
        || normalized.contains("pngbytes")
        || normalized.contains("jpegbytes")
        || normalized.contains("rawbytes")
}

fn is_sensitive_string(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("://")
        || lower.contains("localhost")
        || lower.contains(".ts.net")
        || lower.contains(".internal")
        || lower.contains(".local")
        || lower.contains("bearer ")
        || lower.contains("api key")
        || lower.contains("api-key")
        || lower.contains("api_key")
        || lower.contains("apikey")
        || lower.contains("access_token")
        || lower.contains("refresh_token")
        || lower.contains("password=")
        || lower.contains("secret=")
        || lower.contains("token=")
        || lower.starts_with("sk-")
        || lower.starts_with("sk_live_")
        || lower.starts_with("ghp_")
        || lower.starts_with("xox")
}

/// Redacts values before they reach the trace file. In particular, action
/// `raw_args` remains a map so typed records can still be deserialized.
fn redact_sensitive(value: &mut Value) {
    match value {
        Value::Object(map) => {
            for (key, mut value) in std::mem::take(map) {
                if is_sensitive_key(&key) {
                    map.insert(key, Value::String(REDACTED.to_owned()));
                    continue;
                }
                if is_sensitive_string(&key) {
                    map.insert(REDACTED.to_owned(), Value::String(REDACTED.to_owned()));
                    continue;
                }
                redact_sensitive(&mut value);
                map.insert(key, value);
            }
        }
        Value::Array(values) => {
            for value in values {
                redact_sensitive(value);
            }
        }
        Value::String(text) if is_sensitive_string(text) => {
            *text = REDACTED.to_owned();
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use tempfile::tempdir;

    use super::*;
    use crate::core::skycua::{AtomicAction, RoutingState, SkyCuaMode};

    fn episode_state() -> AppEvent {
        AppEvent::EpisodeStateChanged {
            episode_id: Some("episode-1".to_owned()),
            state: "fast_acting".to_owned(),
            mode: SkyCuaMode::SkycuaDual,
            detail: None,
        }
    }

    fn telemetry(step: u32, route: RouteName, rtt_ms: u64, stall: bool) -> AppEvent {
        AppEvent::StepTelemetry {
            episode_id: "episode-1".to_owned(),
            step,
            route,
            rtt_ms,
            diff_ratio: 0.1,
            routing: RoutingState {
                stall_detected: stall,
                ..RoutingState::default()
            },
            short_plan: None,
            actions: vec![AtomicAction::default()],
        }
    }

    fn takeover() -> AppEvent {
        AppEvent::TakeoverDetected {
            reason: "human input".to_owned(),
            delta_px: 80.0,
        }
    }

    fn safety_confirm() -> AppEvent {
        AppEvent::SafetyConfirmRequested {
            reason: "confirmation required".to_owned(),
            action_summary: "click".to_owned(),
            timeout_secs: 60,
        }
    }

    #[test]
    fn appends_and_reads_jsonl() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempdir()?;
        let path = dir.path().join("nested").join("trace.jsonl");
        let recorder = FlightRecorder::open(&path)?;
        recorder.record_event(&episode_state())?;
        recorder.record_event(&telemetry(0, RouteName::Fast, 100, false))?;
        recorder.record_event(&takeover())?;
        recorder.record_event(&safety_confirm())?;
        drop(recorder);

        // Re-opening must append rather than truncate the existing trace.
        let recorder = FlightRecorder::open(&path)?;
        recorder.record_event(&telemetry(1, RouteName::Native, 250, true))?;
        drop(recorder);

        let contents = std::fs::read_to_string(&path)?;
        let json_lines = contents
            .lines()
            .map(serde_json::from_str::<Value>)
            .collect::<Result<Vec<_>, _>>()?;
        assert_eq!(json_lines.len(), 5);

        let records = read_records(&path)?;
        assert_eq!(records.len(), 5);
        assert!(records.windows(2).all(|pair| pair[0].ts_ms < pair[1].ts_ms));
        assert!(matches!(
            records[0].event,
            AppEvent::EpisodeStateChanged { .. }
        ));
        assert!(matches!(
            records[4].event,
            AppEvent::StepTelemetry {
                route: RouteName::Native,
                ..
            }
        ));
        Ok(())
    }

    #[test]
    fn noop_does_not_touch_disk() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempdir()?;
        let recorder = FlightRecorder::noop();
        recorder.record_event(&episode_state())?;
        recorder.record_custom("diagnostic", json!({"value": 1}))?;
        assert_eq!(std::fs::read_dir(dir.path())?.count(), 0);
        Ok(())
    }

    #[test]
    fn summarizes_steps_events_and_latency() {
        let records = vec![
            TraceRecord {
                ts_ms: 1,
                event: telemetry(0, RouteName::Fast, 100, false),
            },
            TraceRecord {
                ts_ms: 2,
                event: telemetry(1, RouteName::Native, 200, true),
            },
            TraceRecord {
                ts_ms: 3,
                event: telemetry(2, RouteName::Fast, 300, false),
            },
            TraceRecord {
                ts_ms: 4,
                event: telemetry(3, RouteName::Native, 400, false),
            },
            TraceRecord {
                ts_ms: 5,
                event: episode_state(),
            },
            TraceRecord {
                ts_ms: 6,
                event: takeover(),
            },
            TraceRecord {
                ts_ms: 7,
                event: safety_confirm(),
            },
        ];

        let summary = TraceSummary::summarize(&records);
        assert_eq!(summary.total_steps, 4);
        assert_eq!(summary.fast_steps, 2);
        assert_eq!(summary.native_steps, 2);
        assert_eq!(summary.stall_events, 1);
        assert_eq!(summary.takeover_events, 1);
        assert_eq!(summary.safety_confirm_events, 1);
        assert_eq!(summary.median_rtt_ms, 250);
        assert_eq!(summary.p95_rtt_ms, 385);
        assert_eq!(summary.max_rtt_ms, 400);
        assert_eq!(summarize(&records), summary);
        assert_eq!(TraceSummary::summarize(&[]), TraceSummary::default());
    }

    #[test]
    fn custom_records_are_json_and_sensitive_values_are_redacted(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempdir()?;
        let path = dir.path().join("custom.jsonl");
        let recorder = FlightRecorder::open(&path)?;
        recorder.record_custom(
            "diagnostic",
            json!({
                "api_key": "test-only-value",
                "url": "https://example.com/private",
                "image_bytes": [1, 2, 3]
            }),
        )?;

        let contents = std::fs::read_to_string(&path)?;
        let value: Value = serde_json::from_str(contents.trim_end())?;
        assert_eq!(value["kind"], "diagnostic");
        assert_eq!(value["detail"]["api_key"], REDACTED);
        assert!(!contents.contains("test-only-value"));
        assert!(!contents.contains("example.com"));
        assert!(read_records(&path)?.is_empty());
        Ok(())
    }
}
