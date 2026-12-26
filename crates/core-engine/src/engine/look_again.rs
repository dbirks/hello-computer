//! The last look before an action: one fresh picture for the point actions
//! that did not go through the confirmation step. Between the picture the
//! planner saw and the click one or two seconds can pass, and in that time a
//! news bar can slide in and move the target away. When the fresh picture
//! shows the screen moved, the action is not carried out: the engine records
//! an escalation, counts the turn and lets the policy decide again on a fresh
//! picture. A target that has had two stale screens in a row is acted on
//! anyway, so a page that never settles cannot block the run.

use std::sync::Arc;

use agent_types::{
    Action, DesktopBackend, Frame, SessionCommand, SessionStatus, TakeoverEvent, TraceEvent,
};
use tokio::sync::{broadcast, mpsc};

use super::{RunIo, RunState, control::capture_with_controls, progress::confirmation_change};

/// Stale screens the engine accepts in a row for one target before it acts
/// anyway.
const MAX_STALE_SKIPS: u32 = 2;

/// What the fresh picture means for the action that waits to run.
pub(super) enum Recheck {
    /// The screen still matches: act on this picture.
    Act { frame: Frame },
    /// The screen moved: the action is not carried out and the loop decides
    /// again on the next turn.
    Skip,
}

/// Whether an action gets the last look: the point actions aim at a spot a
/// moving screen can carry away. A scroll aims at the page rather than at a
/// pixel, so it is left out.
pub(super) fn looks_again(action: &Action) -> bool {
    matches!(
        action,
        Action::Click { .. } | Action::Fill { .. } | Action::Hover { .. }
    )
}

#[allow(clippy::too_many_arguments)] // the action, its target, the planned screen and the run plumbing
pub(super) async fn look_again_before_act(
    backend: &Arc<dyn DesktopBackend>,
    action: &Action,
    target: &str,
    frame: &Frame,
    commands: &mut mpsc::Receiver<SessionCommand>,
    io: &mut RunIo<'_>,
    takeover: &mut broadcast::Receiver<TakeoverEvent>,
    state: &mut RunState,
) -> Result<Recheck, SessionStatus> {
    let revision = state.revision;
    let fresh = capture_with_controls(backend, commands, io, takeover, state).await?;
    if state.revision != revision {
        // A correction, a pause or a pointer takeover landed while the
        // picture was taken: the decision made on the old screen is not
        // carried out. The loop goes on and the policy decides again.
        return Ok(Recheck::Skip);
    }
    let (_, stale) = confirmation_change(frame, &fresh, action);
    if !stale {
        state.look_again_target = None;
        state.look_again_streak = 0;
        return Ok(Recheck::Act { frame: fresh });
    }
    let repeated = state.look_again_target.as_deref() == Some(target);
    if repeated && state.look_again_streak >= MAX_STALE_SKIPS {
        // The screen already moved away from this target twice: acting
        // anyway beats waiting for a screen that never settles.
        state.look_again_target = None;
        state.look_again_streak = 0;
        return Ok(Recheck::Act { frame: fresh });
    }
    state.look_again_target = Some(target.to_owned());
    state.look_again_streak = if repeated {
        state.look_again_streak.saturating_add(1)
    } else {
        1
    };
    io.trace(TraceEvent::Escalation {
        tick: state.tick,
        reason: "moved_before_click".into(),
    });
    // The turn counts against the budget, but the history stays clean: the
    // action never ran, so the ledger must not claim that it did.
    state.tick = state.tick.saturating_add(1);
    Ok(Recheck::Skip)
}
