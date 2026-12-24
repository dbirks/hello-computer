//! Head start: the planner call for the next turn, started on an early
//! picture while the screen is still settling. Most screens are final within
//! a fraction of a second, so the call usually finishes around the time the
//! settle loop does. After an action this module takes a first picture after
//! `head_start_ms`, starts the policy call on it, and lets the settle loop
//! run exactly as `control::settle` does. The early answer is kept only when
//! the settled picture is alike with the early one (the settle loop's own
//! 0.002 limit), the active window did not change and the history the next
//! turn sees matches the one computed from the early picture; anything else
//! drops the call and the turn proceeds as it does without head start.
//!
//! The policy is borrowed mutably during a call, so the settle loop and the
//! call share one task: every wait lives in [`wait`] and polls the call
//! alongside, and [`trace`] holds the early response back until the engine
//! knows whether the call is kept. Nothing here is spawned.

mod trace;
mod wait;

use std::{sync::Arc, time::Duration};

use agent_types::{
    Action, DesktopBackend, Frame, ModelError, Recorder, SessionCommand, SessionStatus,
    TakeoverEvent, TraceEvent,
};
use tokio::sync::{broadcast, mpsc};

use super::{
    control::{capture_with_controls, wait_for_duration},
    finish::{FinishPlan, finish_plan},
    progress::action_progress,
    state::{RunIo, RunState, duration_millis, failed},
};
use crate::{
    policy::{Policy, Step, StepContext, last_action_line},
    screen_diff::changed_fraction,
};
use trace::{HeadStartTrace, with_waited};
use wait::{settle_loop, wait_for_answer};

/// The pinned future of one early policy call.
pub(super) type EarlyCall<'a> =
    std::pin::Pin<Box<dyn std::future::Future<Output = Result<Step, ModelError>> + Send + 'a>>;

/// The outcome of one head-start attempt for the turn after an action.
pub(super) enum HeadStartEnd {
    /// The early call was kept: its answer is the next turn's decision, to
    /// be checked against the settled picture like any other decision.
    Kept {
        step: Step,
        frame: Frame,
        changed: f64,
    },
    /// No early call was made, or it was dropped: the turn records as it
    /// does today, from the settled picture, and the next turn looks and
    /// decides as it does today.
    Dropped { frame: Frame, changed: f64 },
}

#[allow(clippy::too_many_arguments)] // one argument per piece of the turn, plus the run plumbing
pub(super) async fn run(
    backend: &Arc<dyn DesktopBackend>,
    policy: &mut dyn Policy,
    recorder: Arc<dyn Recorder>,
    goal: &str,
    action: &Action,
    target: &str,
    note: Option<&String>,
    before: &Frame,
    settle_ms: u64,
    short_wait: bool,
    head_start_ms: u64,
    turn_limit: u32,
    no_progress_limit: u32,
    revision: u64,
    commands: &mut mpsc::Receiver<SessionCommand>,
    io: &mut RunIo<'_>,
    takeover: &mut broadcast::Receiver<TakeoverEvent>,
    state: &mut RunState,
) -> Result<HeadStartEnd, SessionStatus> {
    let started = tokio::time::Instant::now();

    // Wait out the head-start delay, watching commands, takeovers and the
    // deadline like the settle wait does. A correction, pause or takeover
    // here drops the head start before any call, so nothing is escalated.
    wait_for_duration(
        Duration::from_millis(head_start_ms),
        commands,
        io,
        takeover,
        state,
    )
    .await?;
    let early = match capture_with_controls(backend, commands, io, takeover, state).await {
        Ok(frame) => frame,
        Err(status) => return Err(status),
    };
    let window_early = match tokio::time::timeout_at(state.deadline, backend.active_window()).await
    {
        Ok(Ok(window)) => window,
        Ok(Err(_error)) => {
            tracing::warn!("could not read the active window");
            None
        }
        Err(_elapsed) => return Err(failed(io, "maximum run time reached".into())),
    };
    if state.paused || state.revision != revision {
        let (frame, changed) = settle_loop(
            backend, before, &mut None, &mut None, &mut None, started, settle_ms, short_wait,
            commands, io, takeover, state,
        )
        .await?;
        return Ok(HeadStartEnd::Dropped { frame, changed });
    }

    // The history and the early call, computed from the early picture. The
    // call runs while the settle loop goes on; both are polled by the same
    // waits, because the policy is borrowed mutably and nothing is spawned.
    let progress_early = action_progress(
        action,
        before,
        &early,
        changed_fraction(&before.image, &early.image),
    );
    let plan_early = finish_plan(
        action,
        target,
        note,
        &progress_early,
        no_progress_limit,
        state,
    );
    let mut predicted = state.ledger.clone();
    if let Some(line) = &plan_early.repeated_line {
        predicted.push(line.clone());
    }
    if let Some(line) = &plan_early.stale_line {
        predicted.push(line.clone());
    }
    predicted.push(plan_early.did_line.clone());
    let ctx = StepContext {
        goal,
        ledger: &predicted,
        frame: &early,
        window: window_early.as_ref(),
        tick: state.tick + 1,
        last: Some(&plan_early.last),
        effort: plan_early.effort,
        turn_limit: Some(turn_limit),
    };
    let trace = HeadStartTrace::new(Arc::clone(&recorder), io.events.clone());
    let mut model: Option<EarlyCall<'_>> = Some(policy.next_step(ctx, &trace));

    // The settle loop goes on exactly as `control::settle`, with the call
    // polled by every wait.
    let mut answer: Option<Result<Step, ModelError>> = None;
    let mut answer_at: Option<tokio::time::Instant> = None;
    let (settled, changed) = settle_loop(
        backend,
        before,
        &mut model,
        &mut answer,
        &mut answer_at,
        started,
        settle_ms,
        short_wait,
        commands,
        io,
        takeover,
        state,
    )
    .await?;
    let settled_at = tokio::time::Instant::now();

    // A correction, pause or takeover that landed during a settle capture
    // ends the head start: the capture applies the command but does not
    // clear the running call, so the revision is what tells us the next
    // decision must be made fresh, even when the answer already came back.
    if state.paused || state.revision != revision {
        return Ok(dropped(io, state, settled, changed));
    }

    // The settled picture replaces the early one only when it agrees: same
    // screen under the settle loop's own limit, same window, and the same
    // history. Judged before the answer is waited for, so a changing screen
    // drops the call at once instead of waiting for an answer thrown away.
    let progress_settled = action_progress(action, before, &settled, changed);
    let plan_settled = finish_plan(
        action,
        target,
        note,
        &progress_settled,
        no_progress_limit,
        state,
    );
    let window_settled = read_window(backend, state).await;
    let alike = changed_fraction(&early.image, &settled.image) < 0.002
        && window_early == window_settled
        && plans_agree(&plan_early, &plan_settled);
    if !alike {
        return Ok(dropped(io, state, settled, changed));
    }

    // Alike: the answer must be in hand before it can be kept. A call still
    // running waits here like a decision normally waits; a correction, pause
    // or takeover drops it. The deadline leaves the turn to record as today.
    if answer.is_none() && model.is_some() {
        wait_for_answer(
            &mut model,
            &mut answer,
            &mut answer_at,
            commands,
            io,
            takeover,
            state,
        )
        .await?;
    }
    let answer = match answer {
        Some(Ok(step)) => step,
        // The call was dropped on the way, or it failed: the next turn's
        // decision makes its own call, with the retries it would make
        // anyway.
        Some(Err(_)) | None => {
            return Ok(dropped(io, state, settled, changed));
        }
    };

    // A correction, pause or takeover that landed while waiting ends the
    // head start too, for the same reason as after the settle.
    if state.paused || state.revision != revision {
        return Ok(dropped(io, state, settled, changed));
    }

    // Kept: the response goes down with the latency the user really waited,
    // from the end of the action to the moment the answer was verified, and
    // one escalation marks the turn.
    let usable_at = answer_at.map_or(settled_at, |at| at.max(settled_at));
    let waited_ms = duration_millis(usable_at.saturating_duration_since(started));
    if let Some(event) = trace.take_held() {
        io.trace(with_waited(event, waited_ms));
    }
    io.trace(TraceEvent::Escalation {
        tick: state.tick + 1,
        reason: "head_start_used".into(),
    });
    Ok(HeadStartEnd::Kept {
        step: answer,
        frame: settled,
        changed,
    })
}

/// The turn records as it does without head start, and one escalation marks
/// that the early call was dropped.
fn dropped(io: &mut RunIo<'_>, state: &RunState, frame: Frame, changed: f64) -> HeadStartEnd {
    io.trace(TraceEvent::Escalation {
        tick: state.tick + 1,
        reason: "head_start_dropped".into(),
    });
    HeadStartEnd::Dropped { frame, changed }
}

/// Whether the early and the settled plan describe the same next turn. The
/// exact changed fraction is not compared: the prompt shows it only as the
/// yes/no of the "Screen changed" wording and a three-digit number, and
/// `circles.ran` reads only the action and the target, so a blinking caret
/// within the same wording and number leaves the prompt unchanged.
fn plans_agree(early: &FinishPlan, settled: &FinishPlan) -> bool {
    early.repeated_line == settled.repeated_line
        && early.stale_line == settled.stale_line
        && early.did_line == settled.did_line
        && early.escalation == settled.escalation
        && early.effort == settled.effort
        && early.no_progress == settled.no_progress
        && early.escalations == settled.escalations
        && early.failure == settled.failure
        && early.last_note == settled.last_note
        && early.last.action == settled.last.action
        && early.last.target == settled.last.target
        && last_action_line(Some(&early.last)) == last_action_line(Some(&settled.last))
}

/// The active window for the settled side: a window that cannot be read
/// warns and leaves the slot empty, and the run deadline here only means
/// there is no window to check, leaving the turn to record as today.
async fn read_window(
    backend: &Arc<dyn DesktopBackend>,
    state: &RunState,
) -> Option<agent_types::WindowInfo> {
    match tokio::time::timeout_at(state.deadline, backend.active_window()).await {
        Ok(Ok(window)) => window,
        Ok(Err(_error)) => {
            tracing::warn!("could not read the active window");
            None
        }
        Err(_elapsed) => None,
    }
}
