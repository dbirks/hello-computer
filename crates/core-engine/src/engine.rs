//! The shared desktop execution loop.

mod action;
mod compact;
mod confirm;
mod control;
mod decide;
mod details;
mod fill;
mod finish;
/// Shared with both policies: see the module for what it carries.
pub(crate) mod goal_now;
mod head_start;
mod look_again;
mod progress;
/// The recipient look: one question to the decider before a bare Enter
/// or Tab on an open name; see the module for the rules.
mod recipient_look;
mod record;
/// The type-at-cursor safety net: a replace-fill that follows a selection
/// types over it instead of selecting everything.
mod selection;
/// The short settle wait's rule, shared by both settle loops; its items
/// are visible to the engine's child modules only.
mod settle_wait;
mod state;

use std::{fmt, sync::Arc, time::Instant as StdInstant};

pub use agent_types::config::EngineConfig;
use agent_types::{
    Decider, DesktopBackend, Frame, Recorder, SessionCommand, SessionEvent, SessionStatus,
    TakeoverEvent, TraceEvent,
};
use tokio::sync::{broadcast, mpsc};

use crate::recipient::{BARE_RECIPIENT, SendCheck, refusal_line};
use crate::{
    policy::{Policy, Step, action_label, action_point},
    safety::is_risky,
};
use action::perform_action;
use confirm::{Confirmation, confirm_before_act};
use control::{capture_with_controls, push_ledger, wait_until_resumed};
use look_again::{Recheck, look_again_before_act, looks_again};
use state::{
    PolicyOutcome, RunIo, RunState, StepInput, failed, outcome_name, record_frame, status_message,
};

pub struct Engine {
    backend: Arc<dyn DesktopBackend>,
    policy: Box<dyn Policy>,
    recorder: Arc<dyn Recorder>,
    config: EngineConfig,
    /// The decider the recipient look asks when the engine is about to
    /// press Enter or Tab on a bare name. Without one, or with
    /// `[engine] check_recipient` off, every press runs as today.
    recipient_decider: Option<Arc<dyn Decider>>,
}

impl fmt::Debug for Engine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Engine")
            .field("policy", &self.policy.name())
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

impl Engine {
    #[must_use]
    pub fn new(
        backend: Arc<dyn DesktopBackend>,
        policy: Box<dyn Policy>,
        recorder: Arc<dyn Recorder>,
        config: EngineConfig,
    ) -> Self {
        Self {
            backend,
            policy,
            recorder,
            config,
            recipient_decider: None,
        }
    }

    /// Gives the engine the decider the recipient look asks: with
    /// `[engine] check_recipient` on and a bare name open, a press of
    /// Enter or Tab asks the decider whether a list of suggested
    /// contacts is open, and a name with no list stays open so the next
    /// send is refused. Without this call, or with the check off, every
    /// press resolves the name as today.
    #[must_use]
    pub fn with_recipient_decider(mut self, decider: Option<Arc<dyn Decider>>) -> Self {
        self.recipient_decider = decider;
        self
    }

    /// Runs one goal to a terminal status.
    pub async fn run(
        &mut self,
        goal: &str,
        commands: &mut mpsc::Receiver<SessionCommand>,
        events: &broadcast::Sender<SessionEvent>,
    ) -> SessionStatus {
        let mut io = RunIo::new(events, Arc::clone(&self.recorder));
        io.trace(TraceEvent::RunStarted {
            goal: goal.into(),
            policy: self.policy.name().into(),
        });
        io.status(SessionStatus::Running);
        let mut takeover = self.backend.takeover_events();
        let outcome = self.run_loop(goal, commands, &mut io, &mut takeover).await;
        io.status(outcome.clone());
        io.trace(TraceEvent::RunFinished {
            outcome: outcome_name(&outcome).into(),
            message: status_message(&outcome),
        });
        outcome
    }

    /// One turn of the loop, in order: check stop and corrections, keep the
    /// ledger small, look, decide, confirm if risky, act, record. The steps
    /// below are those words; the modules declared above hold the details.
    async fn run_loop(
        &mut self,
        goal: &str,
        commands: &mut mpsc::Receiver<SessionCommand>,
        io: &mut RunIo<'_>,
        takeover: &mut broadcast::Receiver<TakeoverEvent>,
    ) -> SessionStatus {
        let mut state = RunState::new(&self.config);
        // The decision of the next turn when head start kept an early call
        // for it, together with the settled picture its checks run against.
        let mut early_decision: Option<(Step, Frame)> = None;
        loop {
            // Stop when the budget is used up, and wait while the run is paused.
            if state.tick >= self.config.max_ticks {
                return failed(io, "maximum ticks reached".into());
            }
            if tokio::time::Instant::now() >= state.deadline {
                return failed(io, "maximum run time reached".into());
            }
            if state.paused
                && let Err(status) = wait_until_resumed(commands, io, takeover, &mut state).await
            {
                return status;
            }
            // Keep the ledger small before the next model call.
            let compacted = match self.maybe_compact(&mut state, io, commands, takeover).await {
                Ok(compacted) => compacted,
                Err(status) => return status,
            };
            if compacted {
                // The ledger the early call was built on is gone; its
                // decision no longer matches the prompt of this turn.
                early_decision = None;
            }

            // Look and decide, or carry the kept early decision: its checks
            // below run against the settled picture like any decision's. A
            // kept decision is a successful policy answer, so the one-step
            // effort it may have raised is spent, as the decide step's own
            // reset makes it for a normal call.
            let (step, mut frame) = match early_decision.take() {
                Some((step, frame)) => {
                    state.effort = self.config.effort;
                    (step, frame)
                }
                None => {
                    // Look: the screen and the active window.
                    let frame = match capture_with_controls(
                        &self.backend,
                        commands,
                        io,
                        takeover,
                        &mut state,
                    )
                    .await
                    {
                        Ok(frame) => frame,
                        Err(status) => return status,
                    };
                    let window =
                        match tokio::time::timeout_at(state.deadline, self.backend.active_window())
                            .await
                        {
                            Ok(Ok(window)) => window,
                            Ok(Err(_error)) => {
                                tracing::warn!("could not read the active window");
                                None
                            }
                            Err(_elapsed) => {
                                return failed(io, "maximum run time reached".into());
                            }
                        };

                    // Decide: the policy's next step, with commands and
                    // takeovers landing while the model thinks.
                    let step = match self
                        .policy_step(
                            StepInput {
                                goal,
                                frame: &frame,
                                window: window.as_ref(),
                            },
                            commands,
                            io,
                            takeover,
                            &mut state,
                        )
                        .await
                    {
                        PolicyOutcome::Step(step) => step,
                        PolicyOutcome::Paused => continue,
                        PolicyOutcome::Cancelled => return SessionStatus::Cancelled,
                        PolicyOutcome::Failed(reason) => return failed(io, reason),
                    };
                    (step, frame)
                }
            };

            // The picture the decision was made on: the recipient look
            // asks on this one even when a confirmation later replaces
            // `frame` with a fresh picture.
            let decision_frame = frame.clone();

            // The step ends the run, or carries the action to take.
            let (mut action, target, note, mut risk, mut why_risky) = match step {
                Step::Done { message } => {
                    record_frame(io, state.tick, &frame, format!("done: {message}"), None);
                    return SessionStatus::Done { message };
                }
                Step::AskUser { question } => {
                    record_frame(
                        io,
                        state.tick,
                        &frame,
                        format!("ask_user: {question}"),
                        None,
                    );
                    return SessionStatus::NeedsUser { question };
                }
                Step::Act {
                    action,
                    target,
                    note,
                    risk,
                    why_risky,
                } => (action, target, note, risk, why_risky),
            };

            // The type-at-cursor safety net: a replace-fill that follows
            // directly on a selection types over it instead of clicking and
            // selecting everything. The engine reads `[engine]
            // type_at_cursor` for this; with the option off the fill runs as
            // before.
            if self.config.type_at_cursor
                && let Some(converted) =
                    selection::kept_selection_action(&action, state.last.as_ref())
            {
                io.trace(TraceEvent::Escalation {
                    tick: state.tick,
                    reason: selection::KEPT_SELECTION.into(),
                });
                action = converted;
            }

            // The bare-recipient check runs on every action, so it covers
            // every policy: a send on a bare name is refused with one line,
            // twice per text, then goes to the user through the confirmation.
            if state.check_recipient {
                match state.recipient.send_check(&action, &target) {
                    SendCheck::Run => {}
                    SendCheck::Refuse {
                        recipient,
                        stayed_open,
                    } => {
                        push_ledger(&mut state, refusal_line(&recipient, stayed_open), io);
                        io.trace(TraceEvent::Escalation {
                            tick: state.tick,
                            reason: BARE_RECIPIENT.into(),
                        });
                        state.tick = state.tick.saturating_add(1);
                        self.policy.action_not_run();
                        continue;
                    }
                    SendCheck::AskUser {
                        recipient,
                        stayed_open,
                    } => {
                        risk = true;
                        let reason = refusal_line(&recipient, stayed_open);
                        why_risky = if why_risky.trim().is_empty() {
                            reason
                        } else {
                            format!("{why_risky} {reason}")
                        };
                    }
                }
            }

            // Confirm a risky action; a refusal or a changed screen skips it.
            let mut confirmed = false;
            if risk || is_risky(&target, &action) {
                match confirm_before_act(
                    &self.backend,
                    &action,
                    &target,
                    risk,
                    &why_risky,
                    goal,
                    &frame,
                    commands,
                    io,
                    takeover,
                    &mut state,
                )
                .await
                {
                    Ok(Confirmation::Approved { frame: fresh }) => {
                        frame = fresh;
                        confirmed = true;
                    }
                    Ok(Confirmation::Skipped) => {
                        self.policy.action_not_run();
                        continue;
                    }
                    Err(status) => return status,
                }
            }

            // A pause that started during the confirmation still waits.
            if state.paused
                && let Err(status) = wait_until_resumed(commands, io, takeover, &mut state).await
            {
                return status;
            }

            // Look again: a point action that did not go through the
            // confirmation step gets one fresh picture right before it
            // acts; a screen that moved in the meantime skips the action.
            if self.config.look_again && !confirmed && looks_again(&action) {
                match look_again_before_act(
                    &self.backend,
                    &action,
                    &target,
                    &frame,
                    commands,
                    io,
                    takeover,
                    &mut state,
                )
                .await
                {
                    Ok(Recheck::Act { frame: fresh }) => frame = fresh,
                    Ok(Recheck::Skip) => {
                        self.policy.action_not_run();
                        continue;
                    }
                    Err(status) => return status,
                }
            }

            // Act.
            state.last_stale_target = None;
            // The revision the decision was made on: anything that lands
            // after it ends a head start, because the next decision must
            // see whatever the user or the desktop changed.
            let decision_revision = state.revision;
            state.look_again_target = None;
            state.look_again_streak = 0;
            record_frame(
                io,
                state.tick,
                &frame,
                format!("{} {}", action_label(&action), target),
                action_point(&action),
            );

            // The recipient look: a bare Enter or Tab about to press onto
            // an open name asks the decider, on the picture the decision
            // was made on, whether a list of suggested contacts is open.
            // A list, an error or no answer resolves the name as today;
            // no list keeps it open, so the next send is refused with the
            // line for it. The look never fails the run.
            if state.check_recipient
                && recipient_look::is_bare_enter_or_tab(&action)
                && let Some(decider) = self.recipient_decider.as_deref()
                && let Some(open) = state.recipient.open()
            {
                let name = open.to_owned();
                let keep =
                    recipient_look::look(decider, io, state.tick, &decision_frame, &name).await;
                state.recipient.keep_open_on_press(keep);
            }

            let started = StdInstant::now();
            let outcome =
                match perform_action(&self.backend, &action, commands, io, takeover, &mut state)
                    .await
                {
                    Ok(outcome) => outcome,
                    Err(status) => return status,
                };
            // Record what the action did, then go on with the next turn or stop.
            match self
                .record_turn(
                    goal,
                    action,
                    target,
                    note,
                    &frame,
                    outcome,
                    started,
                    decision_revision,
                    commands,
                    io,
                    takeover,
                    &mut state,
                )
                .await
            {
                Ok(kept) => early_decision = kept,
                Err(status) => return status,
            }
        }
    }
}
