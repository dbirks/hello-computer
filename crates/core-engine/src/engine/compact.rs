//! Ledger upkeep: past the configured token count, the policy summarizes
//! the ledger and the run continues on that summary. It happens between
//! turns, still yields to commands, takeovers and the deadline, and a failed
//! summary must not stop the run or lose the ledger. It is its own file
//! because it is upkeep, not a turn of the loop.

use agent_types::{SessionCommand, SessionStatus, TakeoverEvent, TraceEvent};
use tokio::sync::{broadcast, mpsc};

use super::{
    Engine,
    control::{apply_command, apply_takeover, wait_until_resumed},
    state::{CommandEffect, RunIo, RunState, failed},
};

impl Engine {
    /// Summarizes the ledger when it grows past the threshold, and reports
    /// whether the ledger changed: a kept head-start decision was built on
    /// the ledger as it was, so a compaction invalidates it.
    pub(super) async fn maybe_compact(
        &mut self,
        state: &mut RunState,
        io: &mut RunIo<'_>,
        commands: &mut mpsc::Receiver<SessionCommand>,
        takeover: &mut broadcast::Receiver<TakeoverEvent>,
    ) -> Result<bool, SessionStatus> {
        if !state
            .ledger
            .needs_compaction(self.config.ledger_compact_threshold)
        {
            return Ok(false);
        }
        loop {
            let before = state.ledger.tokens();
            let lines = state.ledger.lines().to_vec();
            let summarize = self.policy.summarize(&lines);
            let result = tokio::select! {
                biased;
                command = commands.recv(), if state.commands_open => {
                    match command {
                        Some(command) => {
                            if apply_command(command, state, io) == CommandEffect::Cancelled {
                                return Err(SessionStatus::Cancelled);
                            }
                            if state.paused {
                                wait_until_resumed(commands, io, takeover, state).await?;
                            }
                        }
                        None => state.commands_open = false,
                    }
                    continue;
                }
                event = takeover.recv(), if state.takeover_open => {
                    match event {
                        Ok(event) => {
                            if let Some(status) = apply_takeover(event, io, state) {
                                return Err(status);
                            }
                            if state.paused {
                                wait_until_resumed(commands, io, takeover, state).await?;
                            }
                        }
                        Err(broadcast::error::RecvError::Lagged(_)) => {}
                        Err(broadcast::error::RecvError::Closed) => {
                            state.takeover_open = false;
                        }
                    }
                    continue;
                }
                _ = tokio::time::sleep_until(state.deadline) => {
                    return Err(failed(io, "maximum run time reached".into()));
                }
                result = summarize => result,
            };
            match result {
                Ok(summary) => {
                    state.ledger.compact(summary);
                    let after = state.ledger.tokens();
                    io.trace(TraceEvent::Compaction {
                        before_tokens: before,
                        after_tokens: after,
                    });
                }
                Err(_error) => {
                    // Compaction is an optimization; a failed summary must not
                    // stop the run or discard the existing ledger.
                    tracing::warn!("ledger summarization failed");
                    // The ledger is as it was, so a kept head-start decision
                    // still matches the prompt.
                    return Ok(false);
                }
            }
            return Ok(true);
        }
    }
}
