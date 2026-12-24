//! Command waiting, confirmation and screen-settling helpers.

use std::{sync::Arc, time::Duration};

use agent_types::{
    DesktopBackend, Frame, SessionCommand, SessionStatus, TakeoverEvent, TraceEvent,
};
use tokio::sync::{broadcast, mpsc};

use super::state::{CommandEffect, RunIo, RunState, duration_millis, failed};
use super::{settle_wait, settle_wait::Settling};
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

#[allow(clippy::too_many_arguments)] // the settle wait's own plumbing, plus the short-wait switch
pub(crate) async fn settle(
    backend: &Arc<dyn DesktopBackend>,
    before: &Frame,
    settle_ms: u64,
    short_wait: bool,
    commands: &mut mpsc::Receiver<SessionCommand>,
    io: &mut RunIo<'_>,
    takeover: &mut broadcast::Receiver<TakeoverEvent>,
    state: &mut RunState,
) -> Result<(Frame, f64), SessionStatus> {
    if short_wait {
        return settle_short(backend, before, settle_ms, commands, io, takeover, state).await;
    }
    wait_for_duration(
        Duration::from_millis(settle_ms),
        commands,
        io,
        takeover,
        state,
    )
    .await?;
    let mut previous = capture_with_controls(backend, commands, io, takeover, state).await?;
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

/// The short settle wait: the first picture [`settle_wait::FIRST_POLL_MS`]
/// after the action, then one every [`settle_wait::POLL_MS`], ending when
/// [`settle_wait::may_stop`] says the screen has settled or at today's
/// limit. Commands, pauses, takeovers and the deadline land in every wait
/// and capture exactly as they do in the full loop.
async fn settle_short(
    backend: &Arc<dyn DesktopBackend>,
    before: &Frame,
    settle_ms: u64,
    commands: &mut mpsc::Receiver<SessionCommand>,
    io: &mut RunIo<'_>,
    takeover: &mut broadcast::Receiver<TakeoverEvent>,
    state: &mut RunState,
) -> Result<(Frame, f64), SessionStatus> {
    let started = tokio::time::Instant::now();
    let limit = started + Duration::from_millis(settle_ms + settle_wait::WAIT_LIMIT_MS);
    let mut settling = Settling::new();
    let mut delay = Duration::from_millis(settle_wait::FIRST_POLL_MS);
    loop {
        wait_for_duration(delay, commands, io, takeover, state).await?;
        let current = capture_with_controls(backend, commands, io, takeover, state).await?;
        settling.push(current);
        delay = Duration::from_millis(settle_wait::POLL_MS);
        let since_action =
            duration_millis(tokio::time::Instant::now().saturating_duration_since(started));
        if settling.may_stop(since_action, settle_ms, before)
            || tokio::time::Instant::now() >= limit
        {
            break;
        }
    }
    // The loop captures before it can break, so there is always a picture.
    let settled = settling
        .newest()
        .cloned()
        .ok_or_else(|| failed(io, "the screen produced no picture".into()))?;
    let changed = changed_fraction(&before.image, &settled.image);
    Ok((settled, changed))
}
