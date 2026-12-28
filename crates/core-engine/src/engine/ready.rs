//! The early end of the post-action wait. A recipe step knows the picture
//! of the step that follows it; when that button is on the screen after
//! the action, and the screen really changed, there is nothing left to
//! wait for and the next turn starts at once.

use std::{sync::Arc, time::Duration};

use agent_types::{DesktopBackend, Frame, NormPoint, SessionCommand, SessionStatus, TakeoverEvent};
use tokio::sync::{broadcast, mpsc};

use crate::{
    replay::picture::{self, Found, StepPicture},
    screen_diff::changed_fraction,
};

use super::{
    control::{capture_with_controls, wait_for_duration},
    state::{RunIo, RunState, duration_millis},
};

/// The wait before the first picture of the short wait.
const FIRST_PICTURE_MS: u64 = 100;
/// The gap between the pictures of the short wait.
const PICTURE_GAP_MS: u64 = 60;
/// How much of the screen the action must have changed, against the
/// picture before the action, for the wait to end early. A button that
/// was already there before the action proves nothing: only a screen
/// that really moved on can have put it there.
const CHANGED_FRACTION: f64 = 0.0005;

/// What the short wait ended with.
pub(crate) enum ReadyWait {
    /// Two pictures in a row showed the changed screen with the patch at
    /// one and the same place: the wait ends here, with the last picture
    /// and how long the short wait took.
    Ready { frame: Frame, elapsed_ms: u64 },
    /// `settle_ms` passed without that: the plain wait carries on from
    /// `last`, the last picture taken, exactly as it would have after
    /// its own fixed wait.
    NotReady { last: Frame },
}

/// Waits for the saved button of the recipe's next step: the first
/// picture [`FIRST_PICTURE_MS`] after the start, then one every
/// [`PICTURE_GAP_MS`], until two pictures in a row both show a screen
/// that changed against `before` and hold the patch at one place. Ends
/// [`ReadyWait::NotReady`] once `settle_ms` has passed, so the plain
/// wait can carry on from the last picture. Every wait goes through
/// [`wait_for_duration`] and every picture through
/// [`capture_with_controls`], so a stop, a pause or a correction lands
/// during the short wait too.
// One argument per piece of the run plumbing, like the helpers it calls.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn wait_ready(
    backend: &Arc<dyn DesktopBackend>,
    before: &Frame,
    patch: &StepPicture,
    settle_ms: u64,
    commands: &mut mpsc::Receiver<SessionCommand>,
    io: &mut RunIo<'_>,
    takeover: &mut broadcast::Receiver<TakeoverEvent>,
    state: &mut RunState,
) -> Result<ReadyWait, SessionStatus> {
    let start = tokio::time::Instant::now();
    let deadline = start + Duration::from_millis(settle_ms);
    let mut last: Option<Frame> = None;
    let mut last_changed = false;
    let mut last_point: Option<NormPoint> = None;
    loop {
        let now = tokio::time::Instant::now();
        if now >= deadline {
            break;
        }
        let gap = if last.is_none() {
            FIRST_PICTURE_MS
        } else {
            PICTURE_GAP_MS
        };
        let delay = Duration::from_millis(gap).min(deadline - now);
        wait_for_duration(delay, commands, io, takeover, state).await?;
        let current = capture_with_controls(backend, commands, io, takeover, state).await?;
        let changed = changed_fraction(&before.image, &current.image) > CHANGED_FRACTION;
        let point = match picture::find(patch, &current.image) {
            Found::One(point) => Some(point),
            _ => None,
        };
        // Both conditions in two pictures in a row: the screen moved on
        // from the one before the action, and the button sat at the same
        // place both times.
        let ready = changed && last_changed && point.is_some() && point == last_point;
        if ready {
            return Ok(ReadyWait::Ready {
                frame: current,
                elapsed_ms: duration_millis(start.elapsed()),
            });
        }
        last = Some(current);
        last_changed = changed;
        last_point = point;
    }
    let last = match last {
        Some(frame) => frame,
        None => capture_with_controls(backend, commands, io, takeover, state).await?,
    };
    Ok(ReadyWait::NotReady { last })
}
