//! Structured JSONL flight recorder for evals and latency analysis.

use serde::{Deserialize, Serialize};
use std::{
    fs::{File, OpenOptions},
    io::{BufWriter, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
    time::{SystemTime, UNIX_EPOCH},
};
use thiserror::Error;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TraceEvent {
    pub ts_ms: u64,
    pub kind: TraceKind,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TraceKind {
    SessionStart {
        dialect: String,
        tts_enabled: bool,
    },
    Tick {
        input_id: String,
        interval_ms: u64,
        stall_ms: u64,
    },
    ToolCallStart {
        tool_call_id: String,
        tool: String,
        args_summary: String,
    },
    ToolCallEnd {
        tool_call_id: String,
        tool: String,
        ok: bool,
        atspi_hit: bool,
        used_grounder: bool,
        latency_ms: u64,
        result_summary: String,
    },
    SafetyGate {
        action: String,
        reason: String,
        decision: String,
    },
    PillReply {
        text: String,
    },
    KillSwitch {
        reason: String,
    },
    Error {
        stage: String,
        message: String,
    },
}

#[derive(Debug, Error)]
pub enum TraceError {
    #[error("trace I/O error for {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("invalid trace JSONL at {path}:{line}: {source}")]
    Parse {
        path: PathBuf,
        line: usize,
        #[source]
        source: serde_json::Error,
    },
}

fn io_error(path: &Path, source: std::io::Error) -> TraceError {
    TraceError::Io {
        path: path.to_path_buf(),
        source,
    }
}

struct RecorderInner {
    events: Vec<TraceEvent>,
    writer: Option<BufWriter<File>>,
}

#[derive(Clone)]
pub struct TraceRecorder {
    inner: Arc<Mutex<RecorderInner>>,
}

impl TraceRecorder {
    pub fn noop() -> Self {
        Self {
            inner: Arc::new(Mutex::new(RecorderInner {
                events: Vec::new(),
                writer: None,
            })),
        }
    }

    pub fn open(path: &Path) -> Result<Self, TraceError> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent).map_err(|error| io_error(path, error))?;
            }
        }
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .map_err(|error| io_error(path, error))?;
        Ok(Self {
            inner: Arc::new(Mutex::new(RecorderInner {
                events: Vec::new(),
                writer: Some(BufWriter::new(file)),
            })),
        })
    }

    fn lock_inner(&self) -> MutexGuard<'_, RecorderInner> {
        match self.inner.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    pub fn record(&self, kind: TraceKind) {
        let event = TraceEvent {
            ts_ms: unix_epoch_ms(),
            kind,
        };
        let json = serde_json::to_string(&event);
        let mut inner = self.lock_inner();
        inner.events.push(event);

        if let Some(writer) = inner.writer.as_mut() {
            match json {
                Ok(json) => {
                    let result = (|| -> std::io::Result<()> {
                        writer.write_all(json.as_bytes())?;
                        writer.write_all(b"\n")?;
                        writer.flush()
                    })();
                    if let Err(error) = result {
                        tracing::warn!(error = %error, "failed to write JSONL trace event");
                    }
                }
                Err(error) => {
                    tracing::warn!(error = %error, "failed to serialize JSONL trace event");
                }
            }
        }
    }

    pub fn events(&self) -> Vec<TraceEvent> {
        self.lock_inner().events.clone()
    }
}

fn unix_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| u64::try_from(duration.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct TraceSummary {
    pub total_ticks: usize,
    pub max_tick_stall_ms: u64,
    pub total_tool_calls: usize,
    pub successful_tool_calls: usize,
    pub atspi_hits: usize,
    pub grounder_fallbacks: usize,
    pub first_try_atspi_hit_rate: f64,
    pub median_tool_latency_ms: u64,
    pub safety_gate_triggers: usize,
    pub error_count: usize,
}

impl TraceSummary {
    pub fn from_events(events: &[TraceEvent]) -> Self {
        let mut total_ticks = 0;
        let mut max_tick_stall_ms = 0;
        let mut total_tool_calls = 0;
        let mut successful_tool_calls = 0;
        let mut atspi_hits = 0;
        let mut grounder_fallbacks = 0;
        let mut safety_gate_triggers = 0;
        let mut error_count = 0;
        let mut latencies = Vec::new();

        for event in events {
            match &event.kind {
                TraceKind::Tick { stall_ms, .. } => {
                    total_ticks += 1;
                    max_tick_stall_ms = max_tick_stall_ms.max(*stall_ms);
                }
                TraceKind::ToolCallEnd {
                    ok,
                    atspi_hit,
                    used_grounder,
                    latency_ms,
                    ..
                } => {
                    total_tool_calls += 1;
                    if *ok {
                        successful_tool_calls += 1;
                    }
                    if *atspi_hit {
                        atspi_hits += 1;
                    }
                    if *used_grounder {
                        grounder_fallbacks += 1;
                    }
                    latencies.push(*latency_ms);
                }
                TraceKind::SafetyGate { .. } => safety_gate_triggers += 1,
                TraceKind::Error { .. } => error_count += 1,
                _ => {}
            }
        }

        latencies.sort_unstable();
        let median_tool_latency_ms = match latencies.len() {
            0 => 0,
            len if len % 2 == 1 => latencies[len / 2],
            len => {
                let lower = latencies[len / 2 - 1];
                let upper = latencies[len / 2];
                lower + (upper - lower) / 2
            }
        };
        let first_try_atspi_hit_rate = if total_tool_calls == 0 {
            0.0
        } else {
            atspi_hits as f64 / total_tool_calls as f64
        };

        Self {
            total_ticks,
            max_tick_stall_ms,
            total_tool_calls,
            successful_tool_calls,
            atspi_hits,
            grounder_fallbacks,
            first_try_atspi_hit_rate,
            median_tool_latency_ms,
            safety_gate_triggers,
            error_count,
        }
    }

    pub fn from_jsonl(path: &Path) -> Result<Self, TraceError> {
        let raw = std::fs::read_to_string(path).map_err(|error| io_error(path, error))?;
        let mut events = Vec::new();
        for (index, line) in raw.lines().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            let event = serde_json::from_str(line).map_err(|source| TraceError::Parse {
                path: path.to_path_buf(),
                line: index + 1,
                source,
            })?;
            events.push(event);
        }
        Ok(Self::from_events(&events))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn tool_call_end(index: usize, latency_ms: u64) -> TraceKind {
        TraceKind::ToolCallEnd {
            tool_call_id: format!("call-{index}"),
            tool: "click".to_string(),
            ok: index != 1,
            atspi_hit: index.is_multiple_of(2),
            used_grounder: index == 1,
            latency_ms,
            result_summary: "done".to_string(),
        }
    }

    #[test]
    fn jsonl_summary_computes_odd_and_even_medians() {
        let dir = tempdir().unwrap();
        let cases = [(vec![10, 20, 30], 20), (vec![10, 20, 30, 40], 25)];

        for (case_index, (latencies, expected_median)) in cases.into_iter().enumerate() {
            let path = dir
                .path()
                .join("nested")
                .join(format!("trace-{case_index}.jsonl"));
            let recorder = TraceRecorder::open(&path).unwrap();
            recorder.record(TraceKind::SessionStart {
                dialect: "openbmb_fc_duplex".to_string(),
                tts_enabled: false,
            });

            for (index, latency_ms) in latencies.iter().copied().enumerate() {
                recorder.record(TraceKind::ToolCallStart {
                    tool_call_id: format!("call-{index}"),
                    tool: "click".to_string(),
                    args_summary: "{}".to_string(),
                });
                recorder.record(tool_call_end(index, latency_ms));
            }
            for stall_ms in [50, 1_234, 75] {
                recorder.record(TraceKind::Tick {
                    input_id: "input".to_string(),
                    interval_ms: 1_000,
                    stall_ms,
                });
            }
            for decision in ["confirm", "deny"] {
                recorder.record(TraceKind::SafetyGate {
                    action: "click".to_string(),
                    reason: "risky".to_string(),
                    decision: decision.to_string(),
                });
            }
            recorder.record(TraceKind::Error {
                stage: "tool".to_string(),
                message: "failed".to_string(),
            });
            drop(recorder);

            let summary = TraceSummary::from_jsonl(&path).unwrap();
            let total = latencies.len();
            let expected_atspi_hits = total.div_ceil(2);
            assert_eq!(summary.total_ticks, 3);
            assert_eq!(summary.max_tick_stall_ms, 1_234);
            assert_eq!(summary.total_tool_calls, total);
            assert_eq!(summary.successful_tool_calls, total - 1);
            assert_eq!(summary.atspi_hits, expected_atspi_hits);
            assert_eq!(summary.grounder_fallbacks, 1);
            assert_eq!(
                summary.first_try_atspi_hit_rate,
                expected_atspi_hits as f64 / total as f64
            );
            assert_eq!(summary.median_tool_latency_ms, expected_median);
            assert_eq!(summary.safety_gate_triggers, 2);
            assert_eq!(summary.error_count, 1);
        }
    }

    #[test]
    fn noop_recorder_captures_events_in_memory() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("must-not-be-created.jsonl");
        let recorder = TraceRecorder::noop();
        recorder.record(TraceKind::KillSwitch {
            reason: "test".to_string(),
        });

        let cloned = recorder.clone();
        assert_eq!(cloned.events().len(), 1);
        assert!(!path.exists());
    }
}
