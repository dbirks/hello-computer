//! Native AmphionLive VoiceControl client and WAV replay helpers.

mod client;
mod dedup;
mod handshake;
mod negation;
mod protocol;
mod record;
mod replay;
mod replay_judge;
mod replay_report;
pub mod wav;

pub use client::VoiceClient;
pub use dedup::IntentDedup;
pub use negation::is_negated_cancel;
pub use record::{ToolCallOutcome, ToolCallRecord};
pub use replay::{ClipOutcome, ReplayClip, ReplaySettings, TimedRecord, replay_all};
pub use replay_report::{json_report, render_table, totals};
pub use wav::stream_wav;
