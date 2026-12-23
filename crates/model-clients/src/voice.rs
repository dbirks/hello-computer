//! Native AmphionLive VoiceControl client and WAV replay helpers.

mod client;
mod dedup;
mod protocol;
pub mod wav;

pub use client::VoiceClient;
pub use dedup::IntentDedup;
pub use protocol::is_negated_cancel;
pub use wav::stream_wav;
