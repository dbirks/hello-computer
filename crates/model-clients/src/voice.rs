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
mod stop_command;
pub mod wav;

pub use client::{TaskEnd, VoiceCall, VoiceClient};
pub use dedup::IntentDedup;
pub use negation::is_negated_cancel;
pub use record::{ToolCallOutcome, ToolCallRecord};
pub use replay::{ClipOutcome, ReceiptMode, ReplayClip, ReplaySettings, TimedRecord, replay_all};
pub use replay_report::{json_report, render_table, totals};
pub use stop_command::is_plain_stop_command;
pub use wav::stream_wav;
