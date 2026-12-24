//! What one action left behind: the text it typed, the ledger lines for an
//! interrupted action, and how much the screen changed, which becomes the
//! mistake and escalation bookkeeping. The loop asks for this after acting
//! and gets back either the status that ends the run or nothing, meaning the
//! turn is over and the next one begins.

use std::time::Instant as StdInstant;

use agent_types::{Action, Frame, SessionCommand, SessionStatus, TakeoverEvent, TraceEvent};
use tokio::sync::{broadcast, mpsc};

use super::{
    Engine,
    action::ActionOutcome,
    control::{push_ledger, settle},
    finish::{FinishPlan, finish_plan},
    head_start::HeadStartEnd,
    progress::{ActionProgress, action_progress},
    settle_wait,
    state::{RunIo, RunState, duration_millis, failed},
};
use crate::policy::Step;

impl Engine {
    /// Records what one action left behind: the text it typed, the ledger
    /// lines an interrupted action leaves, and how much the screen changed.
    /// `Ok` carries the decision of the next turn when head start kept an
    /// early call for it, and `None` when the next turn must look and decide
    /// as usual; `Err` is the status that ends the run.
    #[allow(clippy::too_many_arguments)] // one argument per piece of the turn's result, plus the run plumbing
    pub(super) async fn record_turn(
        &mut self,
        goal: &str,
        action: Action,
        target: String,
        note: Option<String>,
        frame: &Frame,
        outcome: ActionOutcome,
        started: StdInstant,
        decision_revision: u64,
        commands: &mut mpsc::Receiver<SessionCommand>,
        io: &mut RunIo<'_>,
        takeover: &mut broadcast::Receiver<TakeoverEvent>,
        state: &mut RunState,
    ) -> Result<Option<(Step, Frame)>, SessionStatus> {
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
            return Ok(None);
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
            return Ok(None);
        }
        // The recipient check is fed every action that really ran. The
        // interrupted actions above stopped part way and never get here.
        if state.check_recipient {
            state.recipient.observe(&action, &target);
        }

        // With head start on, the settle loop and the planner call for the
        // next turn share this stretch: the early call is made on the first
        // picture and kept only when the settled screen agrees with it. The
        // revision the decision was made on tells the head start which
        // corrections, pauses and takeovers landed after that decision.
        // The short settle wait is a property of the action: a wait, an
        // Enter and a submit fill can load a page, and those always take
        // today's full loop.
        let short_wait = self.config.short_wait && !settle_wait::full_wait_action(&action);
        let (after, changed, kept) = if self.config.head_start && self.policy.allows_head_start() {
            match super::head_start::run(
                &self.backend,
                &mut *self.policy,
                std::sync::Arc::clone(&self.recorder),
                goal,
                &action,
                &target,
                note.as_ref(),
                frame,
                self.config.settle_ms,
                short_wait,
                self.config.head_start_ms,
                self.config.max_ticks,
                self.config.no_progress_limit,
                decision_revision,
                commands,
                io,
                takeover,
                state,
            )
            .await?
            {
                HeadStartEnd::Kept {
                    step,
                    frame,
                    changed,
                } => (frame.clone(), changed, Some((step, frame))),
                HeadStartEnd::Dropped { frame, changed } => (frame, changed, None),
            }
        } else {
            let (after, changed) = settle(
                &self.backend,
                frame,
                self.config.settle_ms,
                short_wait,
                commands,
                io,
                takeover,
                state,
            )
            .await?;
            (after, changed, None)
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
        Ok(kept)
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
        let plan = finish_plan(
            &action,
            &target,
            note.as_ref(),
            &progress,
            self.config.no_progress_limit,
            state,
        );
        let FinishPlan {
            repeated_line,
            stale_line,
            did_line,
            escalation,
            last,
            effort,
            no_progress,
            escalations,
            previous_mistake,
            last_note,
            failure,
        } = plan;
        if let Some(line) = repeated_line {
            push_ledger(state, line, io);
        }
        if escalation {
            io.trace(TraceEvent::Escalation {
                tick: state.tick,
                reason: "no_visual_change".into(),
            });
        }
        if let Some(line) = stale_line {
            push_ledger(state, line, io);
        }
        push_ledger(state, did_line, io);
        state.last = Some(last);
        state.effort = effort;
        state.no_progress = no_progress;
        state.escalations = escalations;
        state.previous_mistake = previous_mistake;
        state.last_note = last_note;
        failure.map(|reason| failed(io, reason))
    }
}
