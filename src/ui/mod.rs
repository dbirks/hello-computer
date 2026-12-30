#[cfg(feature = "gui")]
pub mod gtk_pill;

use serde::{Deserialize, Serialize};
use std::sync::Mutex;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PillStatus {
    Idle,
    Listening,
    Acting,
    Confirm,
    Error,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConfirmPrompt {
    pub action_summary: String,
    pub reason: String,
    pub timeout_secs: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConfirmDecision {
    Approved,
    Denied,
    TimedOut,
}

#[async_trait::async_trait]
pub trait PillUi: Send + Sync {
    async fn set_status(&self, status: PillStatus);
    async fn set_reply_text(&self, text: String);
    async fn append_reply_delta(&self, delta: &str);
    async fn set_muted(&self, muted: bool);
    async fn set_tts_enabled(&self, enabled: bool);
    async fn request_confirmation(&self, prompt: ConfirmPrompt) -> ConfirmDecision;
}

/// Headless PillUi implementation for Docker evals and unit tests.
/// Defaults to denying confirmations (never auto-approves destructive actions).
#[derive(Debug)]
pub struct HeadlessPillUi {
    status: Mutex<PillStatus>,
    reply: Mutex<String>,
    muted: Mutex<bool>,
    tts_enabled: Mutex<bool>,
    default_confirm: ConfirmDecision,
}

impl Default for HeadlessPillUi {
    fn default() -> Self {
        Self::new(ConfirmDecision::Denied)
    }
}

impl HeadlessPillUi {
    pub fn new(default_confirm: ConfirmDecision) -> Self {
        Self {
            status: Mutex::new(PillStatus::Idle),
            reply: Mutex::new(String::new()),
            muted: Mutex::new(false),
            tts_enabled: Mutex::new(false),
            default_confirm,
        }
    }

    pub fn current_status(&self) -> PillStatus {
        self.status.lock().map(|g| *g).unwrap_or(PillStatus::Error)
    }

    pub fn current_reply(&self) -> String {
        self.reply.lock().map(|g| g.clone()).unwrap_or_default()
    }
}

#[async_trait::async_trait]
impl PillUi for HeadlessPillUi {
    async fn set_status(&self, status: PillStatus) {
        if let Ok(mut g) = self.status.lock() {
            *g = status;
        }
        tracing::info!(?status, "pill status");
    }

    async fn set_reply_text(&self, text: String) {
        tracing::info!(reply = %text, "pill reply");
        if let Ok(mut g) = self.reply.lock() {
            *g = text;
        }
    }

    async fn append_reply_delta(&self, delta: &str) {
        if let Ok(mut g) = self.reply.lock() {
            g.push_str(delta);
        }
    }

    async fn set_muted(&self, muted: bool) {
        if let Ok(mut g) = self.muted.lock() {
            *g = muted;
        }
    }

    async fn set_tts_enabled(&self, enabled: bool) {
        if let Ok(mut g) = self.tts_enabled.lock() {
            *g = enabled;
        }
    }

    async fn request_confirmation(&self, prompt: ConfirmPrompt) -> ConfirmDecision {
        tracing::warn!(
            action = %prompt.action_summary,
            reason = %prompt.reason,
            decision = ?self.default_confirm,
            "headless safety confirmation gate triggered"
        );
        self.default_confirm
    }
}
