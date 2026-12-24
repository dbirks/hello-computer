//! What one action left behind: the text it typed, the ledger lines for an
//! interrupted action, and how much the screen changed, which becomes the
//! mistake and escalation bookkeeping. The loop asks for this after acting
//! and gets back either the status that ends the run or nothing, meaning the
//! turn is over and the next one begins.

use std::time::Instant as StdInstant;

use agent_types::{
    Action, Effort, Frame, SessionCommand, SessionStatus, TakeoverEvent, TraceEvent,
};
use tokio::sync::{broadcast, mpsc};

use super::{
    Engine,
    action::{ActionOutcome, same_action},
    control::{push_ledger, settle},
    progress::{ActionProgress, action_progress, screen_wording},
    state::{Mistake, RunIo, RunState, duration_millis, failed},
};
use crate::policy::{LastAction, action_label, action_phrase};

impl Engine {
    /// Records what one action left behind: the text it typed, the ledger
    /// lines an interrupted action leaves, and how much the screen changed.
    /// `Ok` means the turn is over and the loop goes on; `Err` is the status
    /// that ends the run.
    #[allow(clippy::too_many_arguments)] // one argument per piece of the turn's result, plus the run plumbing
    pub(super) async fn record_turn(
        &mut self,
        action: Action,
        target: String,
        note: Option<String>,
        frame: &Frame,
        outcome: ActionOutcome,
        started: StdInstant,
        commands: &mut mpsc::Receiver<SessionCommand>,
        io: &mut RunIo<'_>,
        takeover: &mut broadcast::Receiver<TakeoverEvent>,
        state: &mut RunState,
    ) -> Result<(), SessionStatus> {
        // The typed text of this run is what the confirmation checks
        // against the user's words. An interrupted typing leaves the
        // part that did land on screen, and so does a fill that stopped
        // part way; a fill that ran to the end left its whole text.
        let typed = match (&action, &outcome) {
            (Action::Type { text }, ActionOutcome::Completed)
            | (Action::Fill { text, .. }, ActionOutcome::Completed) => Some(text.clone()),
            (Action::Type { text }, ActionOutcome::Interrupted { typed, .. }) => {
                Some(text.chars().take(*typed).collect())
            }
            (Action::Fill { text, .. }, ActionOutcome::FillInterrupted { typed, .. }) => {
                Some(text.chars().take(*typed).collect())
            }
            _ => None,
        };
        if let Some(typed) = typed.filter(|typed| !typed.is_empty()) {
            state.typed_text.push(typed);
        }
        let took_ms = duration_millis(started.elapsed());
        io.trace(TraceEvent::ActionExec {
            tick: state.tick,
            action: action.clone(),
            target: target.clone(),
            took_ms,
        });
        if let ActionOutcome::Interrupted { typed, total } = outcome {
            let line = format!("Typing interrupted after {typed} of {total} characters.");
            push_ledger(state, line, io);
            state.tick = state.tick.saturating_add(1);
            return Ok(());
        }
        if let ActionOutcome::FillInterrupted {
            replaced,
            typed,
            total,
        } = outcome
        {
            // Say exactly what ran before the stop: the click, whether the
            // old text was selected, and how much of the text was typed.
            let selected = if replaced {
                " and selected the old text"
            } else {
                ""
            };
            let line = if typed == 0 {
                format!("Fill interrupted: clicked the field{selected}; nothing was typed.")
            } else {
                format!(
                    "Fill interrupted: clicked the field{selected}; typed {typed} of {total} characters."
                )
            };
            push_ledger(state, line, io);
            state.tick = state.tick.saturating_add(1);
            return Ok(());
        }
        // The recipient check is fed every action that really ran. The
        // interrupted actions above stopped part way and never get here.
        if state.check_recipient {
            state.recipient.observe(&action, &target);
        }

        let (after, changed) = match settle(
            &self.backend,
            frame,
            self.config.settle_ms,
            commands,
            io,
            takeover,
            state,
        )
        .await
        {
            Ok(result) => result,
            Err(status) => return Err(status),
        };
        io.trace(TraceEvent::ScreenDiff {
            tick: state.tick,
            changed,
        });
        let progress = action_progress(&action, frame, &after, changed);
        if let Some(status) = self.finish_action(action, target, note, progress, state, io) {
            return Err(status);
        }
        state.last_stale_target = None;
        state.tick = state.tick.saturating_add(1);
        Ok(())
    }

    pub(super) fn finish_action(
        &mut self,
        action: Action,
        target: String,
        note: Option<String>,
        progress: ActionProgress,
        state: &mut RunState,
        io: &mut RunIo<'_>,
    ) -> Option<SessionStatus> {
        let counts_for_progress = !matches!(action, Action::Hover { .. } | Action::Wait { .. });
        let mut failure = None;

        if progress.visually_changed {
            state.no_progress = 0;
            state.escalations = 0;
            state.previous_mistake = None;
        } else if counts_for_progress {
            let repeated = state
                .previous_mistake
                .as_ref()
                .is_some_and(|previous| same_action(&previous.action, &action));
            if repeated {
                let line = format!(
                    "MISTAKE: repeated {} on \"{}\".",
                    action_label(&action),
                    target
                );
                push_ledger(state, line, io);
                state.effort = Effort::High;
            }
            state.previous_mistake = Some(Mistake {
                action: action.clone(),
            });
            state.no_progress = state.no_progress.saturating_add(1);
            if state.no_progress >= self.config.no_progress_limit {
                state.escalations = state.escalations.saturating_add(1);
                state.no_progress = 0;
                io.trace(TraceEvent::Escalation {
                    tick: state.tick,
                    reason: "no_visual_change".into(),
                });
                let line = format!(
                    "MISTAKE: {} on \"{}\" changed nothing.",
                    action_label(&action),
                    target
                );
                push_ledger(state, line, io);
                state.effort = Effort::High;
                if state.escalations >= 3 {
                    failure = Some(failed(io, "three no-progress escalations in a row".into()));
                }
            }
        }

        state.last = Some(LastAction::new(
            action.clone(),
            target.clone(),
            progress.changed,
        ));
        let mut line = format!(
            "Did: {}. {}",
            action_phrase(&action, &target),
            screen_wording(&progress)
        );
        let note = note.filter(|note| !note.trim().is_empty());
        let repeated_note = note
            .as_ref()
            .is_some_and(|note| state.last_note.as_ref() == Some(note));
        if let Some(note) = note {
            if !repeated_note {
                line.push(' ');
                line.push_str(&note);
            }
            state.last_note = Some(note);
        } else {
            state.last_note = None;
        }
        push_ledger(state, line, io);
        failure
    }
}
