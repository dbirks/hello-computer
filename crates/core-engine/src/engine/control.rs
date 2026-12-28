//! Command waiting, confirmation and screen-settling helpers.

use std::{sync::Arc, time::Duration};

use agent_types::{
    DesktopBackend, Frame, SessionCommand, SessionStatus, TakeoverEvent, TraceEvent,
};
use tokio::sync::{broadcast, mpsc};

use super::state::{CommandEffect, RunIo, RunState, failed, status_message};
use crate::replay::picture::StepPicture;
use crate::screen_diff::changed_fraction;

#[derive(Clone, Copy)]
pub(crate) enum ConfirmOutcome {
    Approved,
    Refused,
    Retry,
}

pub(crate) fn apply_command(
    command: SessionCommand,
    state: &mut RunState,
    io: &mut RunIo<'_>,
) -> CommandEffect {
    match command {
        SessionCommand::Cancel => CommandEffect::Cancelled,
        SessionCommand::Correct { text } => {
            add_user_update(state, text, io);
            state.paused = false;
            state.revision = state.revision.saturating_add(1);
            io.status(SessionStatus::Running);
            CommandEffect::Corrected
        }
        SessionCommand::Pause => {
            state.paused = true;
            state.revision = state.revision.saturating_add(1);
            CommandEffect::Paused
        }
        SessionCommand::Resume => {
            state.paused = false;
            CommandEffect::Resumed
        }
        SessionCommand::Confirm { .. } | SessionCommand::Start { .. } => CommandEffect::Continue,
    }
}

pub(crate) fn apply_takeover(
    event: TakeoverEvent,
    io: &mut RunIo<'_>,
    state: &mut RunState,
) -> Option<SessionStatus> {
    io.trace(TraceEvent::Takeover { kind: event });
    match event {
        TakeoverEvent::DoubleEscape => Some(SessionStatus::Cancelled),
        TakeoverEvent::PointerMoved => {
            state.paused = true;
            state.revision = state.revision.saturating_add(1);
            None
        }
    }
}

fn add_user_update(state: &mut RunState, text: String, io: &mut RunIo<'_>) {
    let line = format!("UserUpdate: {text}");
    state.ledger.push(line.clone());
    // Kept apart from the ledger so a compaction cannot lose the user's
    // own words: the confirmation checks typed text against them.
    state.user_text.push(text.clone());
    io.trace(TraceEvent::UserUpdate { text });
    io.trace(TraceEvent::Ledger {
        tick: state.tick,
        line,
    });
}

pub(crate) fn push_ledger(state: &mut RunState, line: String, io: &mut RunIo<'_>) {
    state.ledger.push(line.clone());
    io.trace(TraceEvent::Ledger {
        tick: state.tick,
        line,
    });
}

pub(crate) async fn wait_until_resumed(
    commands: &mut mpsc::Receiver<SessionCommand>,
    io: &mut RunIo<'_>,
    takeover: &mut broadcast::Receiver<TakeoverEvent>,
    state: &mut RunState,
) -> Result<(), SessionStatus> {
    loop {
        if !state.paused {
            io.status(SessionStatus::Running);
            return Ok(());
        }
        tokio::select! {
            biased;
            command = commands.recv(), if state.commands_open => {
                match command {
                    Some(command) => {
                        if apply_command(command, state, io) == CommandEffect::Cancelled {
                            return Err(SessionStatus::Cancelled);
                        }
                        if !state.paused {
                            io.status(SessionStatus::Running);
                            return Ok(());
                        }
                        io.status(SessionStatus::Paused);
                    }
                    None => state.commands_open = false,
                }
            }
            event = takeover.recv(), if state.takeover_open => {
                match event {
                    Ok(event) => {
                        if let Some(status) = apply_takeover(event, io, state) {
                            return Err(status);
                        }
                        io.status(SessionStatus::Paused);
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => {}
                    Err(broadcast::error::RecvError::Closed) => {
                        state.takeover_open = false;
                    }
                }
            }
            _ = tokio::time::sleep_until(state.deadline) => {
                return Err(failed(io, "maximum run time reached".into()));
            }
        }
    }
}

pub(crate) async fn wait_for_duration(
    duration: Duration,
    commands: &mut mpsc::Receiver<SessionCommand>,
    io: &mut RunIo<'_>,
    takeover: &mut broadcast::Receiver<TakeoverEvent>,
    state: &mut RunState,
) -> Result<(), SessionStatus> {
    if duration.is_zero() {
        return Ok(());
    }
    let until = tokio::time::Instant::now() + duration;
    loop {
        tokio::select! {
            biased;
            command = commands.recv(), if state.commands_open => {
                match command {
                    Some(command) => {
                        if apply_command(command, state, io) == CommandEffect::Cancelled {
                            return Err(SessionStatus::Cancelled);
                        }
                        if state.paused {
                            io.status(SessionStatus::Paused);
                            wait_until_resumed(commands, io, takeover, state).await?;
                        } else {
                            io.status(SessionStatus::Running);
                        }
                    }
                    None => state.commands_open = false,
                }
            }
            event = takeover.recv(), if state.takeover_open => {
                match event {
                    Ok(event) => {
                        if let Some(status) = apply_takeover(event, io, state) {
                            return Err(status);
                        }
                        if state.paused {
                            io.status(SessionStatus::Paused);
                            wait_until_resumed(commands, io, takeover, state).await?;
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => {}
                    Err(broadcast::error::RecvError::Closed) => {
                        state.takeover_open = false;
                    }
                }
            }
            _ = tokio::time::sleep_until(state.deadline) => {
                return Err(failed(io, "maximum run time reached".into()));
            }
            _ = tokio::time::sleep_until(until) => return Ok(()),
        }
    }
}

pub(crate) async fn confirm_risky(
    tick: u32,
    question: &str,
    commands: &mut mpsc::Receiver<SessionCommand>,
    io: &mut RunIo<'_>,
    takeover: &mut broadcast::Receiver<TakeoverEvent>,
    state: &mut RunState,
) -> Result<ConfirmOutcome, SessionStatus> {
    io.status(SessionStatus::AwaitingConfirmation {
        question: question.to_owned(),
    });
    loop {
        tokio::select! {
            biased;
            // Drain takeover events before an approval. In particular, moving
            // to the approval button must not become a pause after approval.
            event = takeover.recv(), if state.takeover_open => {
                match event {
                    Ok(TakeoverEvent::DoubleEscape) => {
                        io.trace(TraceEvent::Takeover {
                            kind: TakeoverEvent::DoubleEscape,
                        });
                        return Err(SessionStatus::Cancelled);
                    }
                    Ok(TakeoverEvent::PointerMoved) => {
                        io.trace(TraceEvent::Takeover {
                            kind: TakeoverEvent::PointerMoved,
                        });
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => {}
                    Err(broadcast::error::RecvError::Closed) => {
                        state.takeover_open = false;
                    }
                }
            }
            command = commands.recv(), if state.commands_open => {
                match command {
                    Some(SessionCommand::Confirm { approved }) => {
                        io.trace(TraceEvent::Confirmation {
                            tick,
                            question: question.to_owned(),
                            approved,
                        });
                        let outcome = if approved {
                            ConfirmOutcome::Approved
                        } else {
                            ConfirmOutcome::Refused
                        };
                        return finish_confirmation(
                            outcome,
                            tick,
                            question,
                            commands,
                            takeover,
                            io,
                            state,
                        );
                    }
                    Some(command) => {
                        match apply_command(command, state, io) {
                            CommandEffect::Cancelled => {
                                return Err(SessionStatus::Cancelled);
                            }
                            CommandEffect::Corrected => {
                                return finish_confirmation(
                                    ConfirmOutcome::Retry,
                                    tick,
                                    question,
                                    commands,
                                    takeover,
                                    io,
                                    state,
                                );
                            }
                            CommandEffect::Paused => {
                                io.status(SessionStatus::Paused);
                                return finish_confirmation(
                                    ConfirmOutcome::Retry,
                                    tick,
                                    question,
                                    commands,
                                    takeover,
                                    io,
                                    state,
                                );
                            }
                            CommandEffect::Resumed => {
                                io.status(SessionStatus::AwaitingConfirmation {
                                    question: question.to_owned(),
                                });
                            }
                            CommandEffect::Continue => {}
                        }
                    }
                    None => state.commands_open = false,
                }
            }
            _ = tokio::time::sleep_until(state.deadline) => {
                return Err(failed(io, "maximum run time reached".into()));
            }
        }
    }
}

fn finish_confirmation(
    mut outcome: ConfirmOutcome,
    tick: u32,
    question: &str,
    commands: &mut mpsc::Receiver<SessionCommand>,
    takeover: &mut broadcast::Receiver<TakeoverEvent>,
    io: &mut RunIo<'_>,
    state: &mut RunState,
) -> Result<ConfirmOutcome, SessionStatus> {
    let mut retry = matches!(outcome, ConfirmOutcome::Retry);
    loop {
        match takeover.try_recv() {
            Ok(TakeoverEvent::DoubleEscape) => {
                io.trace(TraceEvent::Takeover {
                    kind: TakeoverEvent::DoubleEscape,
                });
                return Err(SessionStatus::Cancelled);
            }
            Ok(TakeoverEvent::PointerMoved) => {
                io.trace(TraceEvent::Takeover {
                    kind: TakeoverEvent::PointerMoved,
                });
            }
            Err(broadcast::error::TryRecvError::Empty) => break,
            Err(broadcast::error::TryRecvError::Lagged(_)) => continue,
            Err(broadcast::error::TryRecvError::Closed) => {
                state.takeover_open = false;
                break;
            }
        }
    }

    loop {
        match commands.try_recv() {
            Ok(SessionCommand::Confirm { approved }) => {
                io.trace(TraceEvent::Confirmation {
                    tick,
                    question: question.to_owned(),
                    approved,
                });
                outcome = if approved {
                    ConfirmOutcome::Approved
                } else {
                    ConfirmOutcome::Refused
                };
            }
            Ok(command) => match apply_command(command, state, io) {
                CommandEffect::Cancelled => return Err(SessionStatus::Cancelled),
                CommandEffect::Corrected => retry = true,
                CommandEffect::Paused => {
                    retry = true;
                    io.status(SessionStatus::Paused);
                }
                CommandEffect::Resumed | CommandEffect::Continue => {}
            },
            Err(mpsc::error::TryRecvError::Empty) => break,
            Err(mpsc::error::TryRecvError::Disconnected) => {
                state.commands_open = false;
                break;
            }
        }
    }
    if retry {
        if !state.paused {
            io.status(SessionStatus::Running);
        }
        return Ok(ConfirmOutcome::Retry);
    }
    if !state.paused {
        io.status(SessionStatus::Running);
    }
    Ok(outcome)
}

pub(crate) async fn capture_with_controls(
    backend: &Arc<dyn DesktopBackend>,
    commands: &mut mpsc::Receiver<SessionCommand>,
    io: &mut RunIo<'_>,
    takeover: &mut broadcast::Receiver<TakeoverEvent>,
    state: &mut RunState,
) -> Result<Frame, SessionStatus> {
    loop {
        tokio::select! {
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
            }
            _ = tokio::time::sleep_until(state.deadline) => {
                return Err(failed(io, "maximum run time reached".into()));
            }
            result = backend.capture() => {
                return result.map_err(|error| {
                    failed(io, format!("screen capture failed: {error}"))
                });
            }
        }
    }
}

/// Settles the screen after an action. Without `expected` the wait runs
/// exactly as it always did: the fixed `settle_ms`, then pictures every
/// 100 ms until two in a row are equal. With `expected`, the saved
/// picture of the recipe's next step, the short wait of
/// [`super::ready::wait_ready`] runs first; when it finds the button on
/// the changed screen the wait ends early, and when `settle_ms` passes
/// without it the plain poll below carries on from the last picture.
// One argument per piece of the turn's result, plus the run plumbing.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn settle(
    backend: &Arc<dyn DesktopBackend>,
    before: &Frame,
    settle_ms: u64,
    expected: Option<&StepPicture>,
    commands: &mut mpsc::Receiver<SessionCommand>,
    io: &mut RunIo<'_>,
    takeover: &mut broadcast::Receiver<TakeoverEvent>,
    state: &mut RunState,
) -> Result<(Frame, f64), SessionStatus> {
    let mut previous = match expected {
        None => {
            wait_for_duration(
                Duration::from_millis(settle_ms),
                commands,
                io,
                takeover,
                state,
            )
            .await?;
            capture_with_controls(backend, commands, io, takeover, state).await?
        }
        Some(patch) => {
            match super::ready::wait_ready(
                backend, before, patch, settle_ms, commands, io, takeover, state,
            )
            .await?
            {
                super::ready::ReadyWait::Ready { frame, elapsed_ms } => {
                    // The saved button is on the changed screen: the wait
                    // ends here, and the trace says how long it saved.
                    io.trace(TraceEvent::Escalation {
                        tick: state.tick,
                        reason: format!("ready_early ({elapsed_ms} ms)"),
                    });
                    let changed = changed_fraction(&before.image, &frame.image);
                    return Ok((frame, changed));
                }
                super::ready::ReadyWait::NotReady { last } => last,
            }
        }
    };
    let poll_deadline = tokio::time::Instant::now() + Duration::from_millis(1500);
    loop {
        let now = tokio::time::Instant::now();
        if now >= poll_deadline {
            break;
        }
        let delay = (poll_deadline - now).min(Duration::from_millis(100));
        wait_for_duration(delay, commands, io, takeover, state).await?;
        let current = capture_with_controls(backend, commands, io, takeover, state).await?;
        let between = changed_fraction(&previous.image, &current.image);
        previous = current;
        if between < 0.002 {
            break;
        }
    }
    let changed = changed_fraction(&before.image, &previous.image);
    Ok((previous, changed))
}

/// The outcome of [`watch`]: the future's own answer, or the user command,
/// takeover or deadline that ended the wait first. The variants mean the
/// same as the [`super::state::PolicyOutcome`] the policy call returns, so
/// the loop can end a turn the same way wherever it waits.
pub(crate) enum Watched<T> {
    Done(T),
    Cancelled,
    Paused,
    Corrected,
    Failed(String),
}

/// Runs `future` to completion while commands, takeovers and the deadline
/// are watched, exactly as the policy call is watched in decide.rs. The
/// future must not borrow the command channel, the `io`, the takeover
/// receiver or the state, so it can simply be dropped when the user
/// interrupts; commands win ties with an already-ready future, the way a
/// correction must not be lost just because the answer is ready.
pub(crate) async fn watch<F>(
    future: F,
    commands: &mut mpsc::Receiver<SessionCommand>,
    io: &mut RunIo<'_>,
    takeover: &mut broadcast::Receiver<TakeoverEvent>,
    state: &mut RunState,
) -> Watched<F::Output>
where
    F: std::future::Future,
{
    let mut future = Box::pin(future);
    loop {
        tokio::select! {
            biased;
            command = commands.recv(), if state.commands_open => {
                match command {
                    Some(command) => match apply_command(command, state, io) {
                        CommandEffect::Cancelled => return Watched::Cancelled,
                        CommandEffect::Corrected => return Watched::Corrected,
                        CommandEffect::Paused => {
                            io.status(SessionStatus::Paused);
                            return Watched::Paused;
                        }
                        CommandEffect::Resumed => {
                            io.status(SessionStatus::Running);
                        }
                        CommandEffect::Continue => {}
                    },
                    None => state.commands_open = false,
                }
            }
            event = takeover.recv(), if state.takeover_open => {
                match event {
                    Ok(event) => {
                        if let Some(status) = apply_takeover(event, io, state) {
                            return match status {
                                SessionStatus::Cancelled => Watched::Cancelled,
                                other => Watched::Failed(status_message(&other)),
                            };
                        }
                        if state.paused {
                            io.status(SessionStatus::Paused);
                            return Watched::Paused;
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => {}
                    Err(broadcast::error::RecvError::Closed) => {
                        state.takeover_open = false;
                    }
                }
            }
            _ = tokio::time::sleep_until(state.deadline) => {
                return Watched::Failed("maximum run time reached".into());
            }
            result = future.as_mut() => return Watched::Done(result),
        }
    }
}
