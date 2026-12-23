//! Types and traits shared by every crate in the workspace.
//!
//! Crates talk to each other only through what is defined here. That lets the engine run
//! against a real desktop, a sandbox or a test fake without knowing which one it has.

pub mod chat;
pub mod config;
pub mod decision;
pub mod desktop;
pub mod geometry;
pub mod session;
pub mod trace;
pub mod voice;

pub use chat::{ChatModel, ChatPart, ChatRequest, ChatResponse, ChatRole, ChatTurn, Effort, Usage};
pub use config::Config;
pub use decision::{Answer, Decider, DecisionRequest, DecisionResponse, Question, QuestionKind};
pub use desktop::{
    BackendError, DesktopBackend, Frame, Key, KeyCombo, Modifier, MouseButton, TakeoverEvent,
    WindowInfo,
};
pub use geometry::{NormBox, NormPoint, ScreenSize};
pub use session::{
    ClientMessage, ControlMessage, ServerMessage, ServiceState, SessionCommand, SessionEvent,
    SessionStatus,
};
pub use trace::{Action, Annotation, Recorder, RunSummary, TraceEvent};
pub use voice::{VoiceIntent, VoiceSession};

/// Errors from any model server.
#[derive(Debug, thiserror::Error)]
pub enum ModelError {
    /// The request never got a usable HTTP or WebSocket reply. Usually worth retrying.
    #[error("transport error: {0}")]
    Transport(String),
    /// The server answered with an error status.
    #[error("server returned {status}: {body}")]
    Status { status: u16, body: String },
    /// The server answered, but not in the shape we asked for.
    #[error("unexpected response: {0}")]
    BadResponse(String),
    /// This model cannot answer this kind of request.
    #[error("not supported by this model: {0}")]
    Unsupported(String),
}
