//! Deterministic local safety gates, kill switch, and UNIX control socket.
//! Full implementation + unit test vectors per docs/safety-rules.md in task v2-m0-safety.

use crate::config::SafetyConfig;
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum SafetyError {
    #[error("invalid safety regex pattern '{pattern}': {source}")]
    InvalidPattern {
        pattern: String,
        #[source]
        source: regex::Error,
    },
    #[error("control socket I/O error: {0}")]
    Io(#[from] std::io::Error),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SafetyVerdict {
    Allow,
    RequireConfirm { reason: String },
    Deny { reason: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActKind {
    Click,
    DoubleClick,
    RightClick,
    Type,
    ScrollUp,
    ScrollDown,
}

#[derive(Debug, Clone)]
pub struct SafetyGate {
    _cfg: SafetyConfig,
}

impl SafetyGate {
    pub fn new(cfg: SafetyConfig) -> Result<Self, SafetyError> {
        Ok(Self { _cfg: cfg })
    }
}
