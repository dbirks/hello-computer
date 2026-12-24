//! The decide step: one policy call per turn, made while commands,
//! takeovers and the deadline are still watched. A correction that lands
//! while the model thinks restarts the call on the updated ledger, and a
//! pause or a cancel ends the call at once. It is its own file because this
//! select! is the busiest concurrency in the run, and keeping it away from
//! the loop keeps both readable.

use std::sync::Arc;

use agent_types::{ModelError, SessionCommand, SessionStatus, TakeoverEvent, TraceEvent};
use tokio::sync::{broadcast, mpsc};

use super::{
    Engine,
    control::{apply_command, apply_takeover, push_ledger},
    state::{
        CommandEffect, EventRecorder, PolicyOutcome, RunIo, RunState, StepInput, status_message,
    },
};
use crate::policy::StepContext;

impl Engine {
    pub(super) async fn policy_step(
        &mut self,
        input: StepInput<'_>,
        commands: &mut mpsc::Receiver<SessionCommand>,
        io: &mut RunIo<'_>,
        takeover: &mut broadcast::Receiver<TakeoverEvent>,
        state: &mut RunState,
    ) -> PolicyOutcome {
        let StepInput {
            goal,
            frame,
            window,
        } = input;
        let mut retries = 0u8;
        'call: loop {
            // Corrections arrive while the model future is alive. Use a snapshot
            // for that future so the ledger can be updated immediately afterward.
            let ledger_snapshot = state.ledger.clone();
            let last_snapshot = state.last.clone();
            let ctx = StepContext {
                goal,
                ledger: &ledger_snapshot,
                frame,
                window,
                tick: state.tick,
                last: last_snapshot.as_ref(),
                effort: state.effort,
                // The policy shows the turn line from these two values;
                // the run always has the limit from its config.
                turn_limit: Some(self.config.max_ticks),
            };
            let recorder = EventRecorder {
                recorder: Arc::clone(&self.recorder),
                events: io.events.clone(),
            };
            let mut model = Box::pin(self.policy.next_step(ctx, &recorder));
            loop {
                tokio::select! {
                    // Commands win ties with an already-completed model call. A
                    // correction must not be lost just because the response is ready.
                    biased;
                    command = commands.recv(), if state.commands_open => {
                        match command {
                            Some(command) => {
                                match apply_command(command, state, io) {
                                    CommandEffect::Cancelled => {
                                        return PolicyOutcome::Cancelled;
                                    }
                                    CommandEffect::Corrected => {
                                        retries = 0;
                                        continue 'call;
                                    }
                                    CommandEffect::Paused => {
                                        io.status(SessionStatus::Paused);
                                        return PolicyOutcome::Paused;
                                    }
                                    CommandEffect::Resumed => {
                                        io.status(SessionStatus::Running);
                                    }
                                    CommandEffect::Continue => {}
                                }
                            }
                            None => state.commands_open = false,
                        }
                    }
                    event = takeover.recv(), if state.takeover_open => {
                        match event {
                            Ok(event) => {
                                if let Some(status) = apply_takeover(event, io, state) {
                                    return match status {
                                        SessionStatus::Cancelled => PolicyOutcome::Cancelled,
                                        other => PolicyOutcome::Failed(status_message(&other)),
                                    };
                                }
                                if state.paused {
                                    io.status(SessionStatus::Paused);
                                    return PolicyOutcome::Paused;
                                }
                            }
                            Err(broadcast::error::RecvError::Lagged(_)) => {}
                            Err(broadcast::error::RecvError::Closed) => {
                                state.takeover_open = false;
                            }
                        }
                    }
                    _ = tokio::time::sleep_until(state.deadline) => {
                        return PolicyOutcome::Failed("maximum run time reached".into());
                    }
                    result = model.as_mut() => {
                        match result {
                            Ok(step) => {
                                // A raised effort is a one-step escalation, not a new
                                // default: the request goes back to the run's normal
                                // effort.
                                state.effort = self.config.effort;
                                return PolicyOutcome::Step(step);
                            }
                            Err(error) => {
                                if retries == 0 {
                                    if matches!(&error, ModelError::BadResponse(_)) {
                                        let line = format!(
                                            "MISTAKE: model response failed: {error}. Retrying once."
                                        );
                                        push_ledger(state, line, io);
                                    } else {
                                        io.trace(TraceEvent::Error {
                                            message: format!("model request failed: {error}"),
                                        });
                                    }
                                    retries += 1;
                                    continue 'call;
                                }
                                return PolicyOutcome::Failed(format!(
                                    "model failed after one retry: {error}"
                                ));
                            }
                        }
                    }
                }
            }
        }
    }
}
