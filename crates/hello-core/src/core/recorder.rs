//! Append-only JSONL flight recorder.
//! Contract locked here; full implementation + tests owned by `v3-p1-recorder`.

use std::path::Path;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::core::bus::AppEvent;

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

#[derive(Debug, Default)]
pub struct FlightRecorder;

impl FlightRecorder {
    pub fn open(_path: impl AsRef<Path>) -> Result<Self, RecorderError> {
        Ok(Self)
    }

    pub fn noop() -> Self {
        Self
    }

    pub fn record_event(&self, _event: &AppEvent) -> Result<(), RecorderError> {
        Ok(())
    }
}
