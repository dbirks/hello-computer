//! How a user interface, voice client or benchmark drives a running engine.

use serde::{Deserialize, Serialize};

use crate::trace::TraceEvent;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SessionCommand {
    Start {
        goal: String,
    },
    /// Change the running task without restarting it.
    Correct {
        text: String,
    },
    /// Answer a confirmation request.
    Confirm {
        approved: bool,
    },
    Pause,
    Resume,
    Cancel,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum SessionStatus {
    Idle,
    Running,
    Paused,
    /// Waiting for [`SessionCommand::Confirm`].
    AwaitingConfirmation {
        question: String,
    },
    /// The agent believes the goal is met.
    Done {
        message: String,
    },
    /// The agent needs something only the user can give.
    NeedsUser {
        question: String,
    },
    Failed {
        reason: String,
    },
    Cancelled,
}

impl SessionStatus {
    /// True when the run is over and no more actions will happen.
    #[must_use]
    pub fn is_terminal(&self) -> bool {
        matches!(
            self,
            Self::Done { .. } | Self::NeedsUser { .. } | Self::Failed { .. } | Self::Cancelled
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SessionEvent {
    Status { status: SessionStatus },
    Trace { event: TraceEvent },
}
