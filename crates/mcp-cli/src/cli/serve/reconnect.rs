//! Opening the voice session with retries.
//!
//! The live voice server accepts a new session only about 20 s after the
//! last one ended and closes a session started too soon until then. A
//! microphone-on attempt therefore keeps reconnecting inside a budget
//! instead of ending at the first refusal; a click on the button (an Off)
//! cancels the attempt at once.

use std::{sync::Arc, time::Duration};

use agent_types::config::VoiceConfig;
use anyhow::Result;
use tokio::sync::mpsc;

use super::{ServiceFactory, VoiceParts, voice::MicCommand};

/// How long one microphone-on attempt keeps reconnecting.
#[derive(Debug, Clone, Copy)]
pub struct VoiceRetry {
    /// The whole time one attempt may spend reconnecting. The live server
    /// needs about 20 s between sessions, so the default is 40 s.
    pub budget: Duration,
    /// The pause between two tries.
    pub backoff: Duration,
}

impl Default for VoiceRetry {
    fn default() -> Self {
        Self {
            budget: Duration::from_secs(40),
            backoff: Duration::from_secs(2),
        }
    }
}

/// Tries to open the voice session, retrying inside the budget.
///
/// Returns `None` when a client turns the microphone off first (an Off
/// beats both the connect and the pause between tries); `Some(Ok)` when a
/// session opened; `Some(Err)` when the budget ran out first.
pub(super) async fn connect<F: ServiceFactory>(
    config: &VoiceConfig,
    factory: &Arc<F>,
    commands: &mut mpsc::Receiver<MicCommand>,
    timing: VoiceRetry,
) -> Option<Result<VoiceParts>> {
    let deadline = tokio::time::Instant::now() + timing.budget;
    loop {
        // Connecting can take a moment. An Off that arrives while it runs
        // must win, so the command channel stays in view for the whole
        // connect.
        let connecting = factory.voice(config);
        tokio::pin!(connecting);
        let started = loop {
            // Biased: a connect that is already done wins, so quick
            // toggles still announce every state. A connect that is
            // still working falls through to the command channel, so
            // an Off beats it at once.
            tokio::select! {
                biased;
                result = &mut connecting => break Some(result),
                command = commands.recv() => match command {
                    Some(MicCommand::Off) | None => break None,
                    // Already connecting; keep going.
                    Some(MicCommand::On) => {}
                },
            }
        };
        match started {
            Some(Ok(parts)) => return Some(Ok(parts)),
            Some(Err(error)) => {
                tracing::warn!("the voice session did not open: {error}");
                if tokio::time::Instant::now() >= deadline {
                    return Some(Err(error));
                }
            }
            // Off beat the connect, so nothing opened.
            None => return None,
        }
        // Wait before the next try, but an Off beats the pause too.
        tokio::select! {
            biased;
            _ = tokio::time::sleep(timing.backoff) => {}
            command = commands.recv() => match command {
                Some(MicCommand::Off) | None => return None,
                Some(MicCommand::On) => {}
            },
        }
    }
}
