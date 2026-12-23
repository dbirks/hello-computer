//! Speech in, intents out. The voice model can only ask for these three things.

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::ModelError;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum VoiceIntent {
    /// Start a new task.
    Delegate { instruction: String },
    /// Correct the task that is running.
    Interrupt { correction: String },
    /// Stop the task that is running.
    Cancel,
}

/// An open connection to a voice model.
#[async_trait]
pub trait VoiceSession: Send {
    /// Sends 16 kHz mono samples. Any length works; the client splits them into packets.
    async fn send_audio(&mut self, samples: &[i16]) -> Result<(), ModelError>;
    /// Waits for the next intent. `None` means the session ended.
    async fn next_intent(&mut self) -> Result<Option<VoiceIntent>, ModelError>;
}
