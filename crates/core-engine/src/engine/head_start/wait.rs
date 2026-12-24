//! The waits of the head start: the settle loop itself, and the waits that
//! poll the early call alongside. The policy is borrowed mutably during a
//! call, so nothing is spawned: every wait below is one `select!` that also
//! polls the call.

use std::{sync::Arc, time::Duration};

use agent_types::{
    DesktopBackend, Frame, ModelError, SessionCommand, SessionStatus, TakeoverEvent,
};
use tokio::sync::{broadcast, mpsc};

use super::EarlyCall;
use crate::{
    engine::{
        control::{apply_command, apply_takeover, capture_with_controls, wait_until_resumed},
        settle_wait::{self, Settling},
        state::{CommandEffect, RunIo, RunState, duration_millis, failed},
    },
    policy::Step,
    screen_diff::changed_fraction,
};

/// The settle loop of `control::settle`, with the early call polled by every
/// wait: the first wait has the same duration, measured from the end of the
/// action, and the polls are the same 100 ms pictures until two agree, under
/// the same 0.002 limit and the same 1500 ms deadline. With `short_wait` the
/// first wait is [`settle_wait::FIRST_POLL_MS`], the polls
/// [`settle_wait::POLL_MS`] apart, and [`settle_wait::may_stop`] decides
/// when the loop ends, exactly as in `control::settle_short`.
#[allow(clippy::too_many_arguments)] // the settle loop's own plumbing, plus the early call
pub(super) async fn settle_loop(
    backend: &Arc<dyn DesktopBackend>,
    before: &Frame,
    model: &mut Option<EarlyCall<'_>>,
    answer: &mut Option<Result<Step, ModelError>>,
    answer_at: &mut Option<tokio::time::Instant>,
    started: tokio::time::Instant,
    settle_ms: u64,
    short_wait: bool,
    commands: &mut mpsc::Receiver<SessionCommand>,
    io: &mut RunIo<'_>,
    takeover: &mut broadcast::Receiver<TakeoverEvent>,
    state: &mut RunState,
) -> Result<(Frame, f64), SessionStatus> {
    let elapsed = tokio::time::Instant::now().saturating_duration_since(started);
    let first_wait_ms = if short_wait {
        settle_wait::FIRST_POLL_MS
    } else {
        settle_ms
    };
    let remaining = Duration::from_millis(first_wait_ms).saturating_sub(elapsed);
    wait_with_model(
        remaining, model, answer, answer_at, commands, io, takeover, state,
    )
    .await?;
    if short_wait {
        return settle_loop_short(
            backend, before, model, answer, answer_at, started, settle_ms, commands, io, takeover,
            state,
        )
        .await;
    }
    let mut previous = capture_with_controls(backend, commands, io, takeover, state).await?;
    let poll_deadline = tokio::time::Instant::now() + Duration::from_millis(1500);
    loop {
        let now = tokio::time::Instant::now();
        if now >= poll_deadline {
            break;
        }
        let delay = (poll_deadline - now).min(Duration::from_millis(100));
        wait_with_model(
            delay, model, answer, answer_at, commands, io, takeover, state,
        )
        .await?;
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

/// The short settle wait of the head start: the same rule and the same
/// limit as `control::settle_short`, with the early call polled by every
/// wait instead of plain command waits. The first wait already ran in
/// [`settle_loop`], so the first delay here is zero.
#[allow(clippy::too_many_arguments)] // the short loop's own plumbing, plus the early call
async fn settle_loop_short(
    backend: &Arc<dyn DesktopBackend>,
    before: &Frame,
    model: &mut Option<EarlyCall<'_>>,
    answer: &mut Option<Result<Step, ModelError>>,
    answer_at: &mut Option<tokio::time::Instant>,
    started: tokio::time::Instant,
    settle_ms: u64,
    commands: &mut mpsc::Receiver<SessionCommand>,
    io: &mut RunIo<'_>,
    takeover: &mut broadcast::Receiver<TakeoverEvent>,
    state: &mut RunState,
) -> Result<(Frame, f64), SessionStatus> {
    let limit = started + Duration::from_millis(settle_ms + settle_wait::WAIT_LIMIT_MS);
    let mut settling = Settling::new();
    let mut delay = Duration::ZERO;
    loop {
        wait_with_model(
            delay, model, answer, answer_at, commands, io, takeover, state,
        )
        .await?;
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

/// One wait of the settle loop: commands, takeovers and the deadline land
/// exactly as they do in `control::wait_for_duration`, and the early call is
/// polled alongside. A correction, a pause or a takeover ends the early
/// call; the wait itself still runs to its end, so the settle loop keeps its
/// timing.
#[allow(clippy::too_many_arguments)] // the wait's own plumbing, plus the early call
async fn wait_with_model(
    duration: Duration,
    model: &mut Option<EarlyCall<'_>>,
    answer: &mut Option<Result<Step, ModelError>>,
    answer_at: &mut Option<tokio::time::Instant>,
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
                            *model = None;
                            return Err(SessionStatus::Cancelled);
                        }
                        // A correction or a pause ends the head start; the
                        // screen still settles as it does today.
                        *model = None;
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
                            *model = None;
                            return Err(status);
                        }
                        *model = None;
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
            result = poll_model(model) => {
                *answer = Some(result);
                *answer_at = Some(tokio::time::Instant::now());
                *model = None;
            }
        }
    }
}

/// The wait for an early call that is still running when the screen has
/// settled: it waits like a decision normally waits, and any command or
/// takeover that lands drops the call and ends the wait. The deadline ends
/// the wait with no answer; the turn then records as today and the loop's
/// stop check ends the run.
pub(super) async fn wait_for_answer(
    model: &mut Option<EarlyCall<'_>>,
    answer: &mut Option<Result<Step, ModelError>>,
    answer_at: &mut Option<tokio::time::Instant>,
    commands: &mut mpsc::Receiver<SessionCommand>,
    io: &mut RunIo<'_>,
    takeover: &mut broadcast::Receiver<TakeoverEvent>,
    state: &mut RunState,
) -> Result<(), SessionStatus> {
    loop {
        tokio::select! {
            biased;
            command = commands.recv(), if state.commands_open => {
                match command {
                    Some(command) => {
                        if apply_command(command, state, io) == CommandEffect::Cancelled {
                            return Err(SessionStatus::Cancelled);
                        }
                        // Any command that lands here ends the head start:
                        // the call is dropped and the turn goes on as today.
                        *model = None;
                        if state.paused {
                            io.status(SessionStatus::Paused);
                            wait_until_resumed(commands, io, takeover, state).await?;
                        }
                        return Ok(());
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
                        *model = None;
                        if state.paused {
                            io.status(SessionStatus::Paused);
                            wait_until_resumed(commands, io, takeover, state).await?;
                        }
                        return Ok(());
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => {}
                    Err(broadcast::error::RecvError::Closed) => {
                        state.takeover_open = false;
                    }
                }
            }
            _ = tokio::time::sleep_until(state.deadline) => return Ok(()),
            result = poll_model(model) => {
                *answer = Some(result);
                *answer_at = Some(tokio::time::Instant::now());
                *model = None;
                return Ok(());
            }
        }
    }
}

/// Polls the early call while it is alive; once it is gone the future
/// never completes, and the waits that hold it end another way.
async fn poll_model(model: &mut Option<EarlyCall<'_>>) -> Result<Step, ModelError> {
    match model.as_mut() {
        Some(call) => call.as_mut().await,
        None => std::future::pending().await,
    }
}
