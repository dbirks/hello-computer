//! Deterministic local safety confirmation gate (`docs/safety-rules.md`).
//! Contract locked here; full rule engine + test vectors owned by `v3-p1-config-safety`.

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::config::SafetyConfig;
use crate::core::skycua::AtomicAction;

#[derive(Debug, Error)]
pub enum SafetyError {
    #[error("invalid safety regex pattern '{pattern}': {source}")]
    InvalidRegex {
        pattern: String,
        #[source]
        source: regex::Error,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "verdict", rename_all = "snake_case")]
pub enum SafetyDecision {
    Allow,
    Confirm { reason: String },
    Deny { reason: String },
}

#[derive(Debug, Clone, Default)]
pub struct SafetyGate;

impl SafetyGate {
    pub fn from_config(_cfg: &SafetyConfig) -> Result<Self, SafetyError> {
        Ok(Self)
    }

    pub fn check_target_click(&self, _target: &str) -> SafetyDecision {
        SafetyDecision::Allow
    }

    pub fn check_hotkey(&self, _keys: &str) -> SafetyDecision {
        SafetyDecision::Allow
    }

    pub fn check_typed_text(&self, _text: &str) -> SafetyDecision {
        SafetyDecision::Allow
    }

    pub fn check_action(
        &self,
        _action: &AtomicAction,
        _target_label: Option<&str>,
    ) -> SafetyDecision {
        SafetyDecision::Allow
    }
}
