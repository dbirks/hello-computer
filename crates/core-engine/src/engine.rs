//! The shared desktop execution loop.

use std::{
    fmt,
    sync::Arc,
    time::{Duration, Instant as StdInstant},
};

pub use agent_types::config::EngineConfig;
use agent_types::{
    Action, Annotation, DesktopBackend, Effort, Frame, NormPoint, Recorder, SessionCommand,
    SessionEvent, SessionStatus, TakeoverEvent, TraceEvent, WindowInfo,
};
use tokio::sync::{broadcast, mpsc};

use crate::{
    ledger::Ledger,
    policy::{LastAction, Policy, Step, StepContext, action_label, action_point},
    safety::is_risky,
    screen_diff::changed_fraction,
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

            let (action, target, note, risk) = match step {
                Step::Done { message } => return SessionStatus::Done { message },
                Step::AskUser { question } => {
                    return SessionStatus::NeedsUser { question };
                }
                Step::Act {
                    action,
                    target,
                    note,
                    risk,
                } => (action, target, note, risk),
            };

            if risk || is_risky(&target, &action) {
                match confirm_risky(
                    state.tick, &action, &target, commands, io, takeover, &mut state,
                )
                .await
                {
                    Ok(true) => {}
                    Ok(false) => {
                        let line = format!("Rejected: {} \"{}\".", action_label(&action), target);
                        push_ledger(&mut state, line, io);
                        state.tick = state.tick.saturating_add(1);
                        continue;
                    }
                    Err(status) => return status,
                }
            }

            // A confirmation can be answered while paused. Do not act until the
            // user explicitly resumes.
            if state.paused
                && let Err(status) = wait_until_resumed(commands, io, takeover, &mut state).await
            {
                return status;
            }

            let annotation = Annotation {
                banner: format!("{} {}", action_label(&action), target),
                bbox: None,
                point: action_point(&action),
            };
            io.recorder.frame(state.tick, &frame, Some(&annotation));

            let started = StdInstant::now();
            if let Err(status) =
                perform_action(&self.backend, &action, commands, io, takeover, &mut state).await
            {
                return status;
            }
            let took_ms = duration_millis(started.elapsed());
            io.trace(TraceEvent::ActionExec {
                tick: state.tick,
                action: action.clone(),
                target: target.clone(),
                took_ms,
            });

            let (_after, changed) = match settle(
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
            if let Some(status) = self.finish_action(action, target, note, changed, &mut state, io)
            {
                return status;
            }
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
                                    let line = format!(
                                        "MISTAKE: model response failed: {error}. Retrying once."
                                    );
                                    push_ledger(state, line, io);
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
        changed: f64,
        state: &mut RunState,
        io: &mut RunIo<'_>,
    ) -> Option<SessionStatus> {
        let visually_changed = changed >= 0.001;
        let counts_for_progress = !matches!(action, Action::Hover { .. } | Action::Wait { .. });
        let mut failure = None;

        if visually_changed {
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

        state.last = Some(LastAction::new(action.clone(), target.clone(), changed));
        let screen = if visually_changed {
            "Screen changed."
        } else {
            "Screen unchanged."
        };
        let mut line = format!("Did: {} \"{}\". {}", action_label(&action), target, screen);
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

struct StepInput<'a> {
    goal: &'a str,
    frame: &'a Frame,
    window: Option<&'a WindowInfo>,
}

struct RunState {
    ledger: Ledger,
    tick: u32,
    last: Option<LastAction>,
    effort: Effort,
    no_progress: u32,
    escalations: u32,
    last_note: Option<String>,
    previous_mistake: Option<Mistake>,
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
            tick: 0,
            last: None,
            effort: Effort::Low,
            no_progress: 0,
            escalations: 0,
            last_note: None,
            previous_mistake: None,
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

fn apply_command(
    command: SessionCommand,
    state: &mut RunState,
    io: &mut RunIo<'_>,
) -> CommandEffect {
    match command {
        SessionCommand::Cancel => CommandEffect::Cancelled,
        SessionCommand::Correct { text } => {
            add_user_update(state, text, io);
            CommandEffect::Corrected
        }
        SessionCommand::Pause => {
            state.paused = true;
            CommandEffect::Paused
        }
        SessionCommand::Resume => {
            state.paused = false;
            CommandEffect::Resumed
        }
        SessionCommand::Confirm { .. } | SessionCommand::Start { .. } => CommandEffect::Continue,
    }
}

fn apply_takeover(
    event: TakeoverEvent,
    io: &mut RunIo<'_>,
    state: &mut RunState,
) -> Option<SessionStatus> {
    io.trace(TraceEvent::Takeover { kind: event });
    match event {
        TakeoverEvent::DoubleEscape => Some(SessionStatus::Cancelled),
        TakeoverEvent::PointerMoved => {
            state.paused = true;
            None
        }
    }
}

fn add_user_update(state: &mut RunState, text: String, io: &mut RunIo<'_>) {
    let line = format!("UserUpdate: {text}");
    state.ledger.push(line.clone());
    io.trace(TraceEvent::UserUpdate { text });
    io.trace(TraceEvent::Ledger {
        tick: state.tick,
        line,
    });
}

fn push_ledger(state: &mut RunState, line: String, io: &mut RunIo<'_>) {
    state.ledger.push(line.clone());
    io.trace(TraceEvent::Ledger {
        tick: state.tick,
        line,
    });
}

async fn wait_until_resumed(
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

async fn wait_for_duration(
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

async fn confirm_risky(
    tick: u32,
    action: &Action,
    target: &str,
    commands: &mut mpsc::Receiver<SessionCommand>,
    io: &mut RunIo<'_>,
    takeover: &mut broadcast::Receiver<TakeoverEvent>,
    state: &mut RunState,
) -> Result<bool, SessionStatus> {
    let question = format!("Confirm {} \"{}\"?", action_label(action), target);
    io.status(SessionStatus::AwaitingConfirmation {
        question: question.clone(),
    });
    loop {
        tokio::select! {
            biased;
            command = commands.recv(), if state.commands_open => {
                match command {
                    Some(SessionCommand::Confirm { approved }) => {
                        io.trace(TraceEvent::Confirmation {
                            tick,
                            question: question.clone(),
                            approved,
                        });
                        if !state.paused {
                            io.status(SessionStatus::Running);
                        }
                        return Ok(approved);
                    }
                    Some(command) => {
                        let effect = apply_command(command, state, io);
                        if effect == CommandEffect::Cancelled {
                            return Err(SessionStatus::Cancelled);
                        }
                        match effect {
                            CommandEffect::Paused => io.status(SessionStatus::Paused),
                            CommandEffect::Resumed => {
                                io.status(SessionStatus::AwaitingConfirmation {
                                    question: question.clone(),
                                });
                            }
                            _ => {}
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

async fn capture_with_controls(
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

async fn perform_action(
    backend: &Arc<dyn DesktopBackend>,
    action: &Action,
    commands: &mut mpsc::Receiver<SessionCommand>,
    io: &mut RunIo<'_>,
    takeover: &mut broadcast::Receiver<TakeoverEvent>,
    state: &mut RunState,
) -> Result<(), SessionStatus> {
    let result = match action {
        Action::Click { at, button, count } => backend.click(*at, *button, *count).await,
        Action::Hover { at } => backend.move_pointer(*at).await,
        Action::Type { text } => backend.type_text(text).await,
        Action::Press { combo } => backend.press(combo).await,
        Action::Scroll { at, dx, dy } => backend.scroll(*at, *dx, *dy).await,
        Action::Wait { ms } => {
            return wait_for_duration(Duration::from_millis(*ms), commands, io, takeover, state)
                .await;
        }
    };
    result.map_err(|error| failed(io, format!("desktop action failed: {error}")))
}

async fn settle(
    backend: &Arc<dyn DesktopBackend>,
    before: &Frame,
    settle_ms: u64,
    commands: &mut mpsc::Receiver<SessionCommand>,
    io: &mut RunIo<'_>,
    takeover: &mut broadcast::Receiver<TakeoverEvent>,
    state: &mut RunState,
) -> Result<(Frame, f64), SessionStatus> {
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

fn same_action(previous: &Action, current: &Action) -> bool {
    match (previous, current) {
        (
            Action::Click {
                at: previous_at,
                button: previous_button,
                count: previous_count,
            },
            Action::Click {
                at: current_at,
                button: current_button,
                count: current_count,
            },
        ) => {
            previous_button == current_button
                && previous_count == current_count
                && points_close(*previous_at, *current_at)
        }
        (Action::Hover { at: previous }, Action::Hover { at: current }) => {
            points_close(*previous, *current)
        }
        (
            Action::Scroll {
                at: previous_at,
                dx: previous_dx,
                dy: previous_dy,
            },
            Action::Scroll {
                at: current_at,
                dx: current_dx,
                dy: current_dy,
            },
        ) => {
            previous_dx == current_dx
                && previous_dy == current_dy
                && points_close(*previous_at, *current_at)
        }
        (Action::Type { text: previous }, Action::Type { text: current }) => previous == current,
        (Action::Press { combo: previous }, Action::Press { combo: current }) => {
            previous == current
        }
        (Action::Wait { .. }, Action::Wait { .. }) => true,
        _ => false,
    }
}

fn points_close(a: NormPoint, b: NormPoint) -> bool {
    let dx = a.x - b.x;
    let dy = a.y - b.y;
    (dx * dx + dy * dy).sqrt() <= 0.01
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
