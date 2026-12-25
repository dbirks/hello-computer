//! The confirmation before a risky action runs: the question, the approval,
//! and what a refusal, a retry or a changed screen mean for the turn.
//! Refusals go on the ledger, and a repeated refusal or a screen that keeps
//! changing asks the user what to do instead. It is its own file because
//! this exchange is long and the loop should only show that it happens.

use std::sync::Arc;

use agent_types::{
    Action, DesktopBackend, Frame, SessionCommand, SessionStatus, TakeoverEvent, TraceEvent,
};
use tokio::sync::{broadcast, mpsc};

use super::{
    RunIo, RunState,
    control::{ConfirmOutcome, capture_with_controls, confirm_risky, push_ledger},
    details::confirmation_question,
    progress::confirmation_change,
    state::{Refusal, record_frame},
};
use crate::policy::{action_label, action_point};

/// What the user's answer to the confirmation means for the action.
pub(super) enum Confirmation {
    /// The user approved and the screen still matches: act on this frame.
    Approved { frame: Frame },
    /// The action is skipped and the loop goes on with the next turn.
    Skipped,
    /// The user said no: the action is skipped, and the step is spent —
    /// the policy hears [`crate::policy::Policy::action_refused`] so it
    /// does not propose it again.
    Refused,
}

#[allow(clippy::too_many_arguments)] // the action to confirm, the screen it was planned on, and the run plumbing
pub(super) async fn confirm_before_act(
    backend: &Arc<dyn DesktopBackend>,
    action: &Action,
    target: &str,
    risk: bool,
    why_risky: &str,
    goal: &str,
    frame: &Frame,
    commands: &mut mpsc::Receiver<SessionCommand>,
    io: &mut RunIo<'_>,
    takeover: &mut broadcast::Receiver<TakeoverEvent>,
    state: &mut RunState,
) -> Result<Confirmation, SessionStatus> {
    // The question carries the model's sentence and any typed
    // detail the user never gave, so the approval shows what
    // will actually happen.
    let question = confirmation_question(
        action,
        target,
        risk,
        why_risky,
        goal,
        &state.user_text,
        &state.typed_text,
    );
    let confirmation_revision = state.revision;
    match confirm_risky(state.tick, &question, commands, io, takeover, state).await {
        Ok(ConfirmOutcome::Retry) => {
            state.last_stale_target = None;
            Ok(Confirmation::Skipped)
        }
        Ok(ConfirmOutcome::Refused) => {
            state.last_stale_target = None;
            record_frame(
                io,
                state.tick,
                frame,
                format!("refused {} \"{}\"", action_label(action), target),
                action_point(action),
            );
            let line = format!(
                "The user refused: {} \"{}\". Do not do this again.",
                action_label(action),
                target
            );
            push_ledger(state, line, io);
            let repeated = state
                .refusals
                .iter()
                .any(|previous| previous.matches(action, target));
            if repeated {
                return Err(SessionStatus::NeedsUser {
                    question: "What should I do instead?".into(),
                });
            }
            state.refusals.push(Refusal {
                action: action.clone(),
                target: target.to_owned(),
            });
            state.tick = state.tick.saturating_add(1);
            Ok(Confirmation::Refused)
        }
        Ok(ConfirmOutcome::Approved) => {
            let fresh = match capture_with_controls(backend, commands, io, takeover, state).await {
                Ok(frame) => frame,
                Err(status) => return Err(status),
            };
            if state.revision != confirmation_revision {
                state.last_stale_target = None;
                let line = format!(
                    "Skipped {} \"{}\" because the instructions or screen changed.",
                    action_label(action),
                    target
                );
                push_ledger(state, line, io);
                return Ok(Confirmation::Skipped);
            }
            let (changed, stale) = confirmation_change(frame, &fresh, action);
            io.trace(TraceEvent::ScreenDiff {
                tick: state.tick,
                changed,
            });
            if stale {
                let line = format!(
                    "Screen changed while awaiting confirmation; skipped {} \"{}\".",
                    action_label(action),
                    target
                );
                push_ledger(state, line, io);
                record_frame(
                    io,
                    state.tick,
                    &fresh,
                    format!("skipped {} \"{}\"", action_label(action), target),
                    action_point(action),
                );
                if state.last_stale_target.as_deref() == Some(target) {
                    return Err(SessionStatus::NeedsUser {
                        question: "The screen keeps changing. What should I do?".into(),
                    });
                }
                state.last_stale_target = Some(target.to_owned());
                return Ok(Confirmation::Skipped);
            }
            state.last_stale_target = None;
            Ok(Confirmation::Approved { frame: fresh })
        }
        Err(status) => Err(status),
    }
}
