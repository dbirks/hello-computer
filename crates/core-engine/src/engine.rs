//! The shared desktop execution loop.

mod action;
mod control;
mod details;
mod fill;

use std::{
    fmt,
    sync::Arc,
    time::{Duration, Instant as StdInstant},
};

pub use agent_types::config::EngineConfig;
use agent_types::{
    Action, Annotation, DesktopBackend, Effort, Frame, ModelError, NormPoint, Recorder,
    SessionCommand, SessionEvent, SessionStatus, TakeoverEvent, TraceEvent, WindowInfo,
};
use tokio::sync::{broadcast, mpsc};

use crate::{
    ledger::Ledger,
    policy::{LastAction, Policy, Step, StepContext, action_label, action_phrase, action_point},
    safety::is_risky,
    screen_diff::{ChangeSpot, change_spot, changed_fraction, changed_near, near_block_count},
};
use action::{ActionOutcome, perform_action, same_action};
use control::{
    ConfirmOutcome, apply_command, apply_takeover, capture_with_controls, confirm_risky,
    push_ledger, settle, wait_until_resumed,
};

pub struct Engine {
    backend: Arc<dyn DesktopBackend>,
    policy: Box<dyn Policy>,
    recorder: Arc<dyn Recorder>,
    config: EngineConfig,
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
        }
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

    async fn run_loop(
        &mut self,
        goal: &str,
        commands: &mut mpsc::Receiver<SessionCommand>,
        io: &mut RunIo<'_>,
        takeover: &mut broadcast::Receiver<TakeoverEvent>,
    ) -> SessionStatus {
        let mut state = RunState::new(&self.config);
        loop {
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
            if let Err(status) = self.maybe_compact(&mut state, io, commands, takeover).await {
                return status;
            }

            let mut frame = match capture_with_controls(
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
                match tokio::time::timeout_at(state.deadline, self.backend.active_window()).await {
                    Ok(Ok(window)) => window,
                    Ok(Err(_error)) => {
                        tracing::warn!("could not read the active window");
                        None
                    }
                    Err(_elapsed) => {
                        return failed(io, "maximum run time reached".into());
                    }
                };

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

            let (action, target, note, risk, why_risky) = match step {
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

            if risk || is_risky(&target, &action) {
                // The question carries the model's sentence and any typed
                // detail the user never gave, so the approval shows what
                // will actually happen.
                let question = details::confirmation_question(
                    &action,
                    &target,
                    risk,
                    &why_risky,
                    goal,
                    &state.user_text,
                    &state.typed_text,
                );
                let confirmation_revision = state.revision;
                match confirm_risky(state.tick, &question, commands, io, takeover, &mut state).await
                {
                    Ok(ConfirmOutcome::Retry) => {
                        state.last_stale_target = None;
                        continue;
                    }
                    Ok(ConfirmOutcome::Refused) => {
                        state.last_stale_target = None;
                        record_frame(
                            io,
                            state.tick,
                            &frame,
                            format!("refused {} \"{}\"", action_label(&action), target),
                            action_point(&action),
                        );
                        let line = format!(
                            "The user refused: {} \"{}\". Do not do this again.",
                            action_label(&action),
                            target
                        );
                        push_ledger(&mut state, line, io);
                        let repeated = state
                            .refusals
                            .iter()
                            .any(|previous| previous.matches(&action, &target));
                        if repeated {
                            return SessionStatus::NeedsUser {
                                question: "What should I do instead?".into(),
                            };
                        }
                        state.refusals.push(Refusal {
                            action: action.clone(),
                            target: target.clone(),
                        });
                        state.tick = state.tick.saturating_add(1);
                        continue;
                    }
                    Ok(ConfirmOutcome::Approved) => {
                        let fresh = match capture_with_controls(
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
                        if state.revision != confirmation_revision {
                            state.last_stale_target = None;
                            let line = format!(
                                "Skipped {} \"{}\" because the instructions or screen changed.",
                                action_label(&action),
                                target
                            );
                            push_ledger(&mut state, line, io);
                            continue;
                        }
                        let (changed, stale) = confirmation_change(&frame, &fresh, &action);
                        io.trace(TraceEvent::ScreenDiff {
                            tick: state.tick,
                            changed,
                        });
                        if stale {
                            let line = format!(
                                "Screen changed while awaiting confirmation; skipped {} \"{}\".",
                                action_label(&action),
                                target
                            );
                            push_ledger(&mut state, line, io);
                            record_frame(
                                io,
                                state.tick,
                                &fresh,
                                format!("skipped {} \"{}\"", action_label(&action), target),
                                action_point(&action),
                            );
                            if state.last_stale_target.as_deref() == Some(target.as_str()) {
                                return SessionStatus::NeedsUser {
                                    question: "The screen keeps changing. What should I do?".into(),
                                };
                            }
                            state.last_stale_target = Some(target.clone());
                            continue;
                        }
                        state.last_stale_target = None;
                        frame = fresh;
                    }
                    Err(status) => return status,
                }
            }

            if state.paused
                && let Err(status) = wait_until_resumed(commands, io, takeover, &mut state).await
            {
                return status;
            }

            state.last_stale_target = None;
            record_frame(
                io,
                state.tick,
                &frame,
                format!("{} {}", action_label(&action), target),
                action_point(&action),
            );
            let started = StdInstant::now();
            let outcome =
                match perform_action(&self.backend, &action, commands, io, takeover, &mut state)
                    .await
                {
                    Ok(outcome) => outcome,
                    Err(status) => return status,
                };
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
                push_ledger(&mut state, line, io);
                state.tick = state.tick.saturating_add(1);
                continue;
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
                push_ledger(&mut state, line, io);
                state.tick = state.tick.saturating_add(1);
                continue;
            }

            let (after, changed, brief) = match settle(
                &self.backend,
                &frame,
                self.config.settle_ms,
                commands,
                io,
                takeover,
                &mut state,
            )
            .await
            {
                Ok(result) => result,
                Err(status) => return status,
            };
            io.trace(TraceEvent::ScreenDiff {
                tick: state.tick,
                changed,
            });
            let mut progress = action_progress(&action, &frame, &after, changed);
            progress.brief = brief;
            if let Some(status) = self.finish_action(action, target, note, progress, &mut state, io)
            {
                return status;
            }
            state.last_stale_target = None;
            state.tick = state.tick.saturating_add(1);
        }
    }

    async fn policy_step(
        &mut self,
        input: StepInput<'_>,
        commands: &mut mpsc::Receiver<SessionCommand>,
        io: &mut RunIo<'_>,
        takeover: &mut broadcast::Receiver<TakeoverEvent>,
        state: &mut RunState,
    ) -> PolicyOutcome {
        let StepInput {
            goal,
            frame,
            window,
        } = input;
        let mut retries = 0u8;
        'call: loop {
            // Corrections arrive while the model future is alive. Use a snapshot
            // for that future so the ledger can be updated immediately afterward.
            let ledger_snapshot = state.ledger.clone();
            let last_snapshot = state.last.clone();
            let ctx = StepContext {
                goal,
                ledger: &ledger_snapshot,
                frame,
                window,
                tick: state.tick,
                last: last_snapshot.as_ref(),
                effort: state.effort,
            };
            let recorder = EventRecorder {
                recorder: Arc::clone(&self.recorder),
                events: io.events.clone(),
            };
            let mut model = Box::pin(self.policy.next_step(ctx, &recorder));
            loop {
                tokio::select! {
                    // Commands win ties with an already-completed model call. A
                    // correction must not be lost just because the response is ready.
                    biased;
                    command = commands.recv(), if state.commands_open => {
                        match command {
                            Some(command) => {
                                match apply_command(command, state, io) {
                                    CommandEffect::Cancelled => {
                                        return PolicyOutcome::Cancelled;
                                    }
                                    CommandEffect::Corrected => {
                                        retries = 0;
                                        continue 'call;
                                    }
                                    CommandEffect::Paused => {
                                        io.status(SessionStatus::Paused);
                                        return PolicyOutcome::Paused;
                                    }
                                    CommandEffect::Resumed => {
                                        io.status(SessionStatus::Running);
                                    }
                                    CommandEffect::Continue => {}
                                }
                            }
                            None => state.commands_open = false,
                        }
                    }
                    event = takeover.recv(), if state.takeover_open => {
                        match event {
                            Ok(event) => {
                                if let Some(status) = apply_takeover(event, io, state) {
                                    return match status {
                                        SessionStatus::Cancelled => PolicyOutcome::Cancelled,
                                        other => PolicyOutcome::Failed(status_message(&other)),
                                    };
                                }
                                if state.paused {
                                    io.status(SessionStatus::Paused);
                                    return PolicyOutcome::Paused;
                                }
                            }
                            Err(broadcast::error::RecvError::Lagged(_)) => {}
                            Err(broadcast::error::RecvError::Closed) => {
                                state.takeover_open = false;
                            }
                        }
                    }
                    _ = tokio::time::sleep_until(state.deadline) => {
                        return PolicyOutcome::Failed("maximum run time reached".into());
                    }
                    result = model.as_mut() => {
                        match result {
                            Ok(step) => {
                                // High effort is a one-step escalation, not a new default.
                                state.effort = Effort::Low;
                                return PolicyOutcome::Step(step);
                            }
                            Err(error) => {
                                if retries == 0 {
                                    if matches!(&error, ModelError::BadResponse(_)) {
                                        let line = format!(
                                            "MISTAKE: model response failed: {error}. Retrying once."
                                        );
                                        push_ledger(state, line, io);
                                    } else {
                                        io.trace(TraceEvent::Error {
                                            message: format!("model request failed: {error}"),
                                        });
                                    }
                                    retries += 1;
                                    continue 'call;
                                }
                                return PolicyOutcome::Failed(format!(
                                    "model failed after one retry: {error}"
                                ));
                            }
                        }
                    }
                }
            }
        }
    }

    async fn maybe_compact(
        &mut self,
        state: &mut RunState,
        io: &mut RunIo<'_>,
        commands: &mut mpsc::Receiver<SessionCommand>,
        takeover: &mut broadcast::Receiver<TakeoverEvent>,
    ) -> Result<(), SessionStatus> {
        if !state
            .ledger
            .needs_compaction(self.config.ledger_compact_threshold)
        {
            return Ok(());
        }
        loop {
            let before = state.ledger.tokens();
            let lines = state.ledger.lines().to_vec();
            let summarize = self.policy.summarize(&lines);
            let result = tokio::select! {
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
                    continue;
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
                    continue;
                }
                _ = tokio::time::sleep_until(state.deadline) => {
                    return Err(failed(io, "maximum run time reached".into()));
                }
                result = summarize => result,
            };
            match result {
                Ok(summary) => {
                    state.ledger.compact(summary);
                    let after = state.ledger.tokens();
                    io.trace(TraceEvent::Compaction {
                        before_tokens: before,
                        after_tokens: after,
                    });
                }
                Err(_error) => {
                    // Compaction is an optimization; a failed summary must not
                    // stop the run or discard the existing ledger.
                    tracing::warn!("ledger summarization failed");
                }
            }
            return Ok(());
        }
    }

    fn finish_action(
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

const POINT_RADIUS: f64 = 0.05;
const TEXT_CHANGE_BLOCKS: f64 = 3.0;
const WHOLE_SCREEN_CHANGE_FRACTION: f64 = 0.01;

fn confirmation_change(before: &Frame, after: &Frame, action: &Action) -> (f64, bool) {
    if before.image.dimensions() != after.image.dimensions() {
        return (1.0, true);
    }
    if let Some(point) = action_point(action) {
        let changed = changed_near(&before.image, &after.image, point, POINT_RADIUS);
        let blocks = near_block_count(&before.image, point, POINT_RADIUS);
        // Leave one block beyond the allowance so a whole-region change is
        // still detectable when the compared region is very small.
        let allowance = TEXT_CHANGE_BLOCKS.min(blocks.saturating_sub(1) as f64);
        let threshold = allowance / blocks as f64;
        (changed, changed > threshold)
    } else {
        let changed = changed_fraction(&before.image, &after.image);
        let threshold = whole_screen_change_threshold(before.image.width(), before.image.height());
        (changed, changed > threshold)
    }
}

struct ActionProgress {
    changed: f64,
    visually_changed: bool,
    /// Where the change happened, when the wording will mention it.
    spot: Option<ChangeSpot>,
    /// Where a change appeared and disappeared again while the screen
    /// settled, when the settled frame no longer shows it.
    brief: Option<ChangeSpot>,
}

// Step-1 sandbox measurements (20 runs at 1280x800 on the shop search
// field): an idle screen compares at exactly 0.0, a blinking caret at
// 0.000125 (2 blocks) and a ctrl+a text selection at 0.001313 (21 blocks).
// The selection is already above the 3-block progress threshold, so it
// reads "Screen changed."; the threshold below sits between the idle floor
// and the caret blink, so a caret or a sub-threshold selection reads "Small
// change." while a truly identical pair still reads "Screen unchanged.",
// which the planner interprets as "my action did nothing".
const SMALL_CHANGE_FRACTION: f64 = 0.00005;

/// How much an action changed the screen, in the wording the planner sees.
/// A change too small to count as progress is still a change: a blinking
/// caret or a selection highlight must not be reported as no change at all.
/// The changed wordings carry a short tail with the size and the area of the
/// change, so a small or short-lived result is still proof that the action
/// landed. "Small change" already says the size, so its tail carries only
/// the area. An unchanged screen keeps its exact wording.
fn screen_wording(progress: &ActionProgress) -> String {
    if progress.visually_changed {
        return match &progress.spot {
            Some(spot) => format!("Screen changed {}.", spot.tail()),
            None => "Screen changed.".to_owned(),
        };
    }
    if progress.changed > SMALL_CHANGE_FRACTION {
        return match &progress.spot {
            Some(spot) => format!("Small change ({}).", spot.area),
            None => "Small change.".to_owned(),
        };
    }
    // The settled frame shows nothing, but something may have appeared and
    // disappeared while the screen settled: that is still proof.
    progress
        .brief
        .map_or_else(|| "Screen unchanged.".to_owned(), ChangeSpot::brief_wording)
}

fn action_progress(
    action: &Action,
    before: &Frame,
    after: &Frame,
    global_changed: f64,
) -> ActionProgress {
    let (changed, visually_changed) = match action {
        Action::Click { at, .. } => {
            let near = changed_near(&before.image, &after.image, *at, POINT_RADIUS);
            (
                near.max(global_changed),
                near > 0.0 || global_changed >= 0.001,
            )
        }
        Action::Type { .. } | Action::Press { .. } | Action::Fill { .. } => {
            let threshold = text_change_threshold(before.image.width(), before.image.height());
            (global_changed, global_changed > threshold)
        }
        _ => (global_changed, global_changed >= 0.001),
    };
    // The area analysis is a full pass over both frames, so it only runs
    // when the wording will actually mention where the change happened.
    let spot = if visually_changed || changed > SMALL_CHANGE_FRACTION {
        change_spot(&before.image, &after.image)
    } else {
        None
    };
    ActionProgress {
        changed,
        visually_changed,
        spot,
        brief: None,
    }
}

fn text_change_threshold(width: u32, height: u32) -> f64 {
    TEXT_CHANGE_BLOCKS / block_count(width, height)
}

fn whole_screen_change_threshold(width: u32, height: u32) -> f64 {
    WHOLE_SCREEN_CHANGE_FRACTION.max(text_change_threshold(width, height))
}

fn block_count(width: u32, height: u32) -> f64 {
    let blocks = u64::from(width.div_ceil(8)) * u64::from(height.div_ceil(8));
    blocks.max(1) as f64
}

#[derive(Clone)]
struct EventRecorder {
    recorder: Arc<dyn Recorder>,
    events: broadcast::Sender<SessionEvent>,
}

impl Recorder for EventRecorder {
    fn record(&self, event: &TraceEvent) {
        self.recorder.record(event);
        let _ = self.events.send(SessionEvent::Trace {
            event: event.clone(),
        });
    }

    fn frame(&self, tick: u32, frame: &Frame, note: Option<&Annotation>) {
        self.recorder.frame(tick, frame, note);
    }
}

struct RunIo<'a> {
    events: &'a broadcast::Sender<SessionEvent>,
    recorder: Arc<dyn Recorder>,
    status: SessionStatus,
}

impl<'a> RunIo<'a> {
    fn new(events: &'a broadcast::Sender<SessionEvent>, recorder: Arc<dyn Recorder>) -> Self {
        Self {
            events,
            recorder,
            status: SessionStatus::Idle,
        }
    }

    fn trace(&self, event: TraceEvent) {
        self.recorder.record(&event);
        let _ = self.events.send(SessionEvent::Trace { event });
    }

    fn status(&mut self, status: SessionStatus) {
        if self.status == status {
            return;
        }
        self.status = status.clone();
        let _ = self.events.send(SessionEvent::Status { status });
    }
}

fn record_frame(
    io: &RunIo<'_>,
    tick: u32,
    frame: &Frame,
    banner: String,
    point: Option<NormPoint>,
) {
    io.recorder.frame(
        tick,
        frame,
        Some(&Annotation {
            banner,
            bbox: None,
            point,
        }),
    );
}

struct StepInput<'a> {
    goal: &'a str,
    frame: &'a Frame,
    window: Option<&'a WindowInfo>,
}

struct RunState {
    ledger: Ledger,
    /// The text typed in this run, for the confirmation to check against
    /// the user's words.
    typed_text: Vec<String>,
    /// The user's own words during the run: corrections and answers.
    /// Kept apart from the ledger so a compaction cannot lose them.
    user_text: Vec<String>,
    tick: u32,
    last: Option<LastAction>,
    effort: Effort,
    no_progress: u32,
    escalations: u32,
    last_note: Option<String>,
    previous_mistake: Option<Mistake>,
    refusals: Vec<Refusal>,
    last_stale_target: Option<String>,
    revision: u64,
    paused: bool,
    commands_open: bool,
    takeover_open: bool,
    deadline: tokio::time::Instant,
}

impl RunState {
    fn new(config: &EngineConfig) -> Self {
        let now = tokio::time::Instant::now();
        let deadline = now
            .checked_add(Duration::from_secs(config.max_run_secs))
            .unwrap_or(now);
        Self {
            ledger: Ledger::new(),
            typed_text: Vec::new(),
            user_text: Vec::new(),
            tick: 0,
            last: None,
            effort: Effort::Low,
            no_progress: 0,
            escalations: 0,
            last_note: None,
            previous_mistake: None,
            refusals: Vec::new(),
            last_stale_target: None,
            revision: 0,
            paused: false,
            commands_open: true,
            takeover_open: true,
            deadline,
        }
    }
}

struct Mistake {
    action: Action,
}

struct Refusal {
    action: Action,
    target: String,
}

impl Refusal {
    fn matches(&self, action: &Action, target: &str) -> bool {
        same_action(&self.action, action) && self.target == target
    }
}

enum PolicyOutcome {
    Step(Step),
    Paused,
    Cancelled,
    Failed(String),
}

#[derive(PartialEq, Eq)]
enum CommandEffect {
    Continue,
    Corrected,
    Paused,
    Resumed,
    Cancelled,
}

fn duration_millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

fn failed(io: &RunIo<'_>, reason: String) -> SessionStatus {
    io.trace(TraceEvent::Error {
        message: reason.clone(),
    });
    SessionStatus::Failed { reason }
}

fn outcome_name(status: &SessionStatus) -> &'static str {
    match status {
        SessionStatus::Done { .. } => "done",
        SessionStatus::NeedsUser { .. } => "needs_user",
        SessionStatus::Failed { .. } => "failed",
        SessionStatus::Cancelled => "cancelled",
        SessionStatus::Idle
        | SessionStatus::Running
        | SessionStatus::Paused
        | SessionStatus::AwaitingConfirmation { .. } => "running",
    }
}

fn status_message(status: &SessionStatus) -> String {
    match status {
        SessionStatus::Done { message } => message.clone(),
        SessionStatus::NeedsUser { question } => question.clone(),
        SessionStatus::Failed { reason } => reason.clone(),
        SessionStatus::Cancelled => "cancelled".into(),
        SessionStatus::Idle
        | SessionStatus::Running
        | SessionStatus::Paused
        | SessionStatus::AwaitingConfirmation { .. } => String::new(),
    }
}

#[cfg(test)]
mod progress_tests {
    use std::{sync::Arc, time::Duration};

    use agent_types::{Action, Frame, MouseButton, NormPoint};
    use image::{Rgb, RgbImage};

    use super::{ActionProgress, action_progress, confirmation_change, screen_wording};
    use crate::screen_diff::{ChangeSize, ChangeSpot, changed_fraction};

    fn frame(image: RgbImage) -> Frame {
        Frame {
            image: Arc::new(image),
            capture_time: Duration::ZERO,
        }
    }

    fn paint(image: &mut RgbImage, x1: u32, y1: u32, x2: u32, y2: u32) {
        for y in y1..y2 {
            for x in x1..x2 {
                image.put_pixel(x, y, Rgb([255, 255, 255]));
            }
        }
    }

    fn click() -> Action {
        Action::Click {
            at: NormPoint::new(0.5, 0.5),
            button: MouseButton::Left,
            count: 1,
        }
    }

    #[test]
    fn a_small_checkbox_change_counts_near_a_click() {
        let before = frame(RgbImage::from_pixel(1280, 800, Rgb([0, 0, 0])));
        let mut pixels = before.image.as_ref().clone();
        paint(&mut pixels, 640, 400, 656, 416);
        let after = frame(pixels);
        let global = changed_fraction(&before.image, &after.image);
        assert!(global < 0.001);
        let progress = action_progress(&click(), &before, &after, global);
        assert!(progress.visually_changed);
        assert!(progress.changed > 0.0);
    }

    #[test]
    fn no_point_confirmation_ignores_a_small_window_but_drops_a_large_change() {
        let before = frame(RgbImage::from_pixel(1280, 800, Rgb([0, 0, 0])));
        let action = Action::Type { text: "x".into() };
        let mut small_pixels = before.image.as_ref().clone();
        paint(&mut small_pixels, 0, 0, 16, 16);
        let small = frame(small_pixels);
        let (_, stale) = confirmation_change(&before, &small, &action);
        assert!(!stale);

        let mut large_pixels = before.image.as_ref().clone();
        paint(&mut large_pixels, 0, 0, 640, 800);
        let large = frame(large_pixels);
        let (_, stale) = confirmation_change(&before, &large, &action);
        assert!(stale);
    }

    #[test]
    fn confirmation_ignores_a_caret_but_drops_a_moved_button() {
        let before = frame(RgbImage::from_pixel(1280, 800, Rgb([0, 0, 0])));
        let action = click();
        let mut caret_pixels = before.image.as_ref().clone();
        paint(&mut caret_pixels, 640, 400, 642, 418);
        let caret = frame(caret_pixels);
        let (_, stale) = confirmation_change(&before, &caret, &action);
        assert!(!stale);

        let mut moved_pixels = before.image.as_ref().clone();
        paint(&mut moved_pixels, 600, 360, 704, 440);
        let moved = frame(moved_pixels);
        let (_, stale) = confirmation_change(&before, &moved, &action);
        assert!(stale);
    }

    #[test]
    fn screen_wording_has_three_states() {
        // A truly identical pair reads "Screen unchanged."; the boundary is
        // exclusive, so a change at the threshold still counts as small.
        let unchanged = ActionProgress {
            changed: 0.0,
            visually_changed: false,
            spot: None,
            brief: None,
        };
        assert_eq!(screen_wording(&unchanged), "Screen unchanged.");
        let boundary = ActionProgress {
            changed: 0.00005,
            visually_changed: false,
            spot: None,
            brief: None,
        };
        assert_eq!(screen_wording(&boundary), "Screen unchanged.");
        let small = ActionProgress {
            changed: 0.0001,
            visually_changed: false,
            spot: None,
            brief: None,
        };
        assert_eq!(screen_wording(&small), "Small change.");
        let changed = ActionProgress {
            changed: 0.5,
            visually_changed: true,
            spot: None,
            brief: None,
        };
        assert_eq!(screen_wording(&changed), "Screen changed.");
    }

    #[test]
    fn a_changed_wording_carries_the_size_and_area_tail() {
        let spot = ChangeSpot {
            area: "bottom right",
            size: ChangeSize::Small,
        };
        let changed = ActionProgress {
            changed: 0.5,
            visually_changed: true,
            spot: Some(spot),
            brief: None,
        };
        assert_eq!(
            screen_wording(&changed),
            "Screen changed (small, bottom right)."
        );
        let small = ActionProgress {
            changed: 0.0001,
            visually_changed: false,
            spot: Some(spot),
            brief: None,
        };
        assert_eq!(screen_wording(&small), "Small change (bottom right).");
    }

    #[test]
    fn a_brief_change_replaces_the_unchanged_wording() {
        let brief = ChangeSpot {
            area: "bottom right",
            size: ChangeSize::Large,
        };
        let unchanged = ActionProgress {
            changed: 0.0,
            visually_changed: false,
            spot: None,
            brief: Some(brief),
        };
        assert_eq!(
            screen_wording(&unchanged),
            "Something appeared briefly at the bottom right."
        );
        let across = ActionProgress {
            changed: 0.0,
            visually_changed: false,
            spot: None,
            brief: Some(ChangeSpot {
                area: "most of the screen",
                size: ChangeSize::Large,
            }),
        };
        assert_eq!(
            screen_wording(&across),
            "Something appeared briefly across most of the screen."
        );
        // A change still visible on the settled frame keeps the normal
        // wording: the brief flash is only mentioned when nothing is left.
        let changed = ActionProgress {
            changed: 0.5,
            visually_changed: true,
            spot: Some(brief),
            brief: Some(brief),
        };
        assert_eq!(
            screen_wording(&changed),
            "Screen changed (large, bottom right)."
        );
    }

    #[test]
    fn a_digit_counts_but_a_blinking_caret_does_not() {
        let before = frame(RgbImage::from_pixel(64, 64, Rgb([0, 0, 0])));
        let mut digit_pixels = before.image.as_ref().clone();
        paint(&mut digit_pixels, 8, 8, 18, 24);
        let digit = frame(digit_pixels);
        let global = changed_fraction(&before.image, &digit.image);
        let progress = action_progress(&Action::Type { text: "7".into() }, &before, &digit, global);
        assert!(progress.visually_changed);

        let mut caret_pixels = before.image.as_ref().clone();
        paint(&mut caret_pixels, 8, 8, 10, 26);
        let caret = frame(caret_pixels);
        let global = changed_fraction(&before.image, &caret.image);
        let progress = action_progress(
            &Action::Press {
                combo: "enter".parse().unwrap(),
            },
            &before,
            &caret,
            global,
        );
        assert!(!progress.visually_changed);
    }
}
