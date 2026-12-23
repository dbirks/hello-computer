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

/// One line sent to `agent serve` by the UI, the GNOME extension or another client.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ClientMessage {
    Command(SessionCommand),
    Control(ControlMessage),
}

/// Requests that concern the service rather than a run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ControlMessage {
    Microphone { on: bool },
}

/// One line sent by `agent serve` to every client.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ServerMessage {
    Event(SessionEvent),
    State(ServiceState),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServiceState {
    /// `available` is false when no voice server is configured.
    /// `connecting` is true while the microphone is on but the voice
    /// session has not opened yet. It defaults to false, so a message
    /// without the field — an older service or client — still parses.
    Microphone {
        on: bool,
        available: bool,
        #[serde(default)]
        connecting: bool,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn client_lines_are_flat_json() {
        let start = ClientMessage::Command(SessionCommand::Start { goal: "hi".into() });
        let line = serde_json::to_string(&start).unwrap();
        assert_eq!(line, r#"{"type":"start","goal":"hi"}"#);
        assert_eq!(serde_json::from_str::<ClientMessage>(&line).unwrap(), start);
        assert_eq!(
            serde_json::from_str::<ClientMessage>(r#"{"type":"microphone","on":true}"#).unwrap(),
            ClientMessage::Control(ControlMessage::Microphone { on: true })
        );
    }

    /// A microphone state without `connecting` — sent by an older service
    /// or read by an older client — still parses, as not connecting.
    #[test]
    fn an_older_microphone_state_without_connecting_still_parses() {
        let state: ServiceState =
            serde_json::from_str(r#"{"type":"microphone","on":true,"available":true}"#).unwrap();
        assert_eq!(
            state,
            ServiceState::Microphone {
                on: true,
                available: true,
                connecting: false,
            }
        );
        // And the field round-trips when present.
        let state = ServiceState::Microphone {
            on: true,
            available: true,
            connecting: true,
        };
        let line = serde_json::to_string(&state).unwrap();
        assert!(line.contains(r#""connecting":true"#), "{line}");
        assert_eq!(serde_json::from_str::<ServiceState>(&line).unwrap(), state);
    }
}
