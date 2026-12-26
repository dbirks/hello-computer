//! The run supervisor: one run at a time, and the command queue that feeds
//! it. `Start` during a run is a change of goal; `Correct` while idle starts
//! a run; `Confirm`, `Pause`, `Resume` and `Cancel` while idle do nothing.

use std::{
    sync::{Arc, atomic::AtomicBool},
    time::Duration,
};

use agent_types::{
    ClientMessage, ControlMessage, Recorder, SessionCommand, SessionEvent, SessionStatus,
    TraceEvent,
};
use core_engine::Engine;
use tokio::sync::{broadcast, mpsc, oneshot};

use super::ServiceFactory;
use super::voice::MicCommand;

/// How long a stopping service waits for the live run to end before it lets
/// the process go.
const STOP_GRACE: Duration = Duration::from_secs(5);

/// How long after a run ends a correction still belongs to it. A
/// correction that arrives by voice or socket just after the end would
/// otherwise start a bare run the agent cannot make sense of: "make it
/// Alex Moreno instead" without knowing what "it" is.
const LATE_CORRECTION_WINDOW: Duration = Duration::from_secs(60);

/// The live run: the channel its commands travel on and the receiver that
/// reports its end. The final status and the engine come back through the
/// receiver so the next run can start; dropping it releases the run's
/// recorder.
struct Run {
    commands: mpsc::Sender<SessionCommand>,
    finished: oneshot::Receiver<RunEnd>,
    /// The goal the engine runs with, as the run started.
    goal: String,
    /// For a follow-up run started by a late correction: what the task
    /// behind it was, so the next follow-up keeps the original goal and
    /// the corrections in order. `None` for a run with a plain goal.
    history: Option<FollowUp>,
    /// Every correction the user gave while this run was live, in order:
    /// a follow-up goal lists the whole conversation, not just the
    /// corrections that started the run.
    corrections: Vec<String>,
}

/// What a follow-up run remembers about the task it continues.
#[derive(Clone)]
struct FollowUp {
    /// The goal the first run worked on, without any follow-up wrapper.
    goal: String,
    /// The corrections that led to this run, in order.
    corrections: Vec<String>,
}

/// What the supervisor remembers about the last run that ended, so a
/// correction arriving just after the end still knows what it is about.
struct LastRun {
    /// The goal the run worked on, without any follow-up wrapper.
    goal: String,
    /// The corrections that led to this run, in order; empty when the run
    /// started with a plain goal.
    corrections: Vec<String>,
    /// How the run ended.
    status: SessionStatus,
    /// When the run ended, on the service clock.
    ended: std::time::Instant,
}

/// What a run task reports back when it ends.
enum RunEnd {
    /// The run finished; its status already reached the clients through the
    /// event channel.
    Finished(SessionStatus, Engine),
    /// The run could not start (the backend, policy or recorder failed);
    /// the failure reason was reported through the event channel too.
    Unstarted,
    /// The run was cancelled while the desktop was still connecting; the
    /// cancelled status already reached the clients through the event
    /// channel.
    Cancelled,
}

/// What the supervisor waits for next.
enum ServiceEvent {
    Command(Option<ClientMessage>),
    RunEnded(Result<RunEnd, oneshot::error::RecvError>),
    Stop,
    /// The stop channel closed without a signal: the service itself is
    /// gone, so there is nothing left to supervise.
    StopChannelGone,
}

/// Runs the supervisor until the command channel closes or the service asks
/// it to stop. `stopping` is fed once, when the first stop signal arrives.
#[allow(clippy::too_many_arguments)] // One argument per piece of shared service state.
pub async fn run<F: ServiceFactory>(
    config: agent_types::Config,
    display: Option<String>,
    factory: Arc<F>,
    commands: mpsc::Receiver<ClientMessage>,
    events: broadcast::Sender<SessionEvent>,
    voice_tx: Option<mpsc::Sender<MicCommand>>,
    running: Arc<AtomicBool>,
    recorders: Arc<std::sync::Mutex<Option<Arc<dyn Recorder>>>>,
    stopping: mpsc::Receiver<()>,
) {
    let mut supervisor = Supervisor {
        config,
        display,
        factory,
        events,
        recorders,
        running,
        voice_tx,
        active: None,
        pending: None,
        last: None,
    };
    supervisor.run(commands, stopping).await;
}

struct Supervisor<F: ServiceFactory> {
    config: agent_types::Config,
    display: Option<String>,
    factory: Arc<F>,
    events: broadcast::Sender<SessionEvent>,
    /// The live run's recorder, so voice events reach its trace. `None`
    /// while idle.
    recorders: Arc<std::sync::Mutex<Option<Arc<dyn Recorder>>>>,
    running: Arc<AtomicBool>,
    voice_tx: Option<mpsc::Sender<MicCommand>>,
    active: Option<Run>,
    /// A `Start` that arrived while the previous run was being replaced.
    pending: Option<String>,
    /// What the last run that ended was about, for a correction that
    /// arrives just after the end.
    last: Option<LastRun>,
}

impl<F: ServiceFactory> Supervisor<F> {
    async fn run(
        &mut self,
        mut commands: mpsc::Receiver<ClientMessage>,
        mut stopping: mpsc::Receiver<()>,
    ) {
        loop {
            // While a run is live, watch the command queue, the run's end and
            // the stop signal. Biased: the stop signal wins over everything,
            // and a run that has just ended is reaped before a command behind
            // it. Without the bias a correction sent the moment the client saw
            // the terminal status could reach the dying run and be dropped;
            // with it, the run is reaped first and the correction takes the
            // late-correction path instead.
            let event = match self.active.as_mut() {
                Some(run) => tokio::select! {
                    biased;
                    stopped = stopping.recv() => match stopped {
                        Some(()) => ServiceEvent::Stop,
                        None => ServiceEvent::StopChannelGone,
                    },
                    engine = &mut run.finished => ServiceEvent::RunEnded(engine),
                    message = commands.recv() => ServiceEvent::Command(message),
                },
                None => tokio::select! {
                    message = commands.recv() => ServiceEvent::Command(message),
                    stopped = stopping.recv() => match stopped {
                        Some(()) => ServiceEvent::Stop,
                        None => ServiceEvent::StopChannelGone,
                    },
                },
            };
            match event {
                ServiceEvent::RunEnded(engine) => self.run_ended(engine),
                ServiceEvent::Command(None) => return,
                ServiceEvent::Stop => {
                    self.stop_service().await;
                    return;
                }
                // The service is already gone; leave the run to the process
                // exit rather than supervising an orphan.
                ServiceEvent::StopChannelGone => return,
                ServiceEvent::Command(Some(ClientMessage::Control(
                    ControlMessage::Microphone { on },
                ))) => self.microphone(on).await,
                ServiceEvent::Command(Some(ClientMessage::Command(command))) => {
                    self.command(command).await;
                }
            }
        }
    }

    async fn command(&mut self, command: SessionCommand) {
        match command {
            SessionCommand::Start { goal } => {
                if self.active.is_some() {
                    // A change of goal: cancel the live run and start the new
                    // one as soon as it ends. A second Start replaces the
                    // pending goal.
                    self.send_to_engine(SessionCommand::Cancel).await;
                    self.pending = Some(goal);
                } else {
                    self.start_run(goal);
                }
            }
            SessionCommand::Correct { text } => {
                if let Some(pending) = self.pending.take() {
                    // The correction belongs to the pending goal, not to the
                    // run that is dying to make room for it.
                    self.pending = Some(format!("{pending}\n{text}"));
                } else if self.active.is_some() {
                    // A correction the user gives while the run is live:
                    // remember it in order, so a follow-up goal can list
                    // every correction, not just the ones that started the
                    // run. Voice and socket corrections arrive the same
                    // way; confirmations, pauses and stops are not
                    // corrections and are never recorded here.
                    if let Some(run) = self.active.as_mut() {
                        run.corrections.push(text.clone());
                    }
                    self.send_to_engine(SessionCommand::Correct { text }).await;
                } else if let Some((goal, history)) = self.late_correction(&text) {
                    // No run is active, but one ended recently: the
                    // correction still points at it, so the new run's goal
                    // carries what the last task was.
                    self.start_follow_up(goal, history);
                } else {
                    // Nothing ran recently: the correction is the whole
                    // task, as it always was.
                    self.start_run(text);
                }
            }
            SessionCommand::Cancel => {
                // Cancel wins over everything queued, including a pending
                // replacement goal: after a Cancel nothing else starts.
                self.pending = None;
                self.send_to_engine(SessionCommand::Cancel).await;
            }
            // These reach the engine as they arrive, even when other commands
            // are queued behind them. While idle they do nothing.
            SessionCommand::Pause => self.send_to_engine(SessionCommand::Pause).await,
            SessionCommand::Resume => self.send_to_engine(SessionCommand::Resume).await,
            SessionCommand::Confirm { approved } => {
                self.send_to_engine(SessionCommand::Confirm { approved })
                    .await;
            }
        }
    }

    /// Sends one command to the live run. Idle commands do nothing, and the
    /// service never answers a confirmation on its own.
    async fn send_to_engine(&mut self, command: SessionCommand) {
        match self.active.as_mut() {
            Some(run) => {
                if run.commands.send(command).await.is_err() {
                    tracing::warn!("the live run stopped accepting commands");
                }
            }
            None => tracing::debug!("ignoring {command:?} while idle"),
        }
    }

    async fn microphone(&mut self, on: bool) {
        let command = if on { MicCommand::On } else { MicCommand::Off };
        match &self.voice_tx {
            Some(voice) => {
                if voice.send(command).await.is_err() {
                    tracing::warn!("the microphone stopped listening for commands");
                }
            }
            // Voice is not configured: report `available: false` and refuse.
            None => tracing::info!("voice is not configured; the microphone stays off"),
        }
    }

    fn run_ended(&mut self, end: Result<RunEnd, oneshot::error::RecvError>) {
        let ended_run = self.active.take();
        self.running
            .store(false, std::sync::atomic::Ordering::Relaxed);
        match end {
            Ok(RunEnd::Finished(status, engine)) => {
                if matches!(status, SessionStatus::Failed { .. }) {
                    // The desktop may be gone: a closed session ends its
                    // capture streams. A factory that reuses one backend
                    // should drop it, so the next run reconnects instead
                    // of running against a dead desktop.
                    self.factory.forget_backend();
                }
                // The run is over; dropping the engine releases its recorder.
                drop(engine);
                tracing::info!("the run ended");
                self.remember_end(ended_run.as_ref(), status);
            }
            Ok(RunEnd::Unstarted) => {
                // The reason already reached the clients.
                tracing::debug!("the run did not start");
                self.remember_end(
                    ended_run.as_ref(),
                    SessionStatus::Failed {
                        reason: "the run did not start".to_owned(),
                    },
                );
            }
            Ok(RunEnd::Cancelled) => {
                // The status already reached the clients; a pending goal,
                // if one arrived, starts below.
                tracing::info!("the run was cancelled before it started");
                self.remember_end(ended_run.as_ref(), SessionStatus::Cancelled);
            }
            Err(error) => {
                // The run task died without reporting, for example by
                // panicking. Clients must not sit on Running for ever.
                tracing::warn!("the run task ended without reporting: {error}");
                let _ = self.events.send(SessionEvent::Status {
                    status: SessionStatus::Failed {
                        reason: format!("the run task ended without reporting: {error}"),
                    },
                });
                self.remember_end(
                    ended_run.as_ref(),
                    SessionStatus::Failed {
                        reason: "the run task ended without reporting".to_owned(),
                    },
                );
            }
        }
        // The recorder writes its summary when the last reference goes, so
        // hand it back here rather than waiting for the next run.
        {
            let mut slot = super::recover_lock(self.recorders.lock(), "recorder slot");
            *slot = None;
        }
        if let Some(goal) = self.pending.take() {
            self.start_run(goal);
        }
    }

    /// Ends the service on the first stop signal: refuse new work, drop any
    /// pending goal, cancel the live run and wait briefly for it to end so
    /// the recorder can finish, then stop the microphone.
    async fn stop_service(&mut self) {
        self.pending = None;
        if let Some(mut run) = self.active.take() {
            if run.commands.send(SessionCommand::Cancel).await.is_err() {
                tracing::debug!("the live run stopped accepting commands");
            }
            // A run that cannot be cancelled (a hung desktop call, say) must
            // not hold the service forever; after the grace the process is
            // left to exit and take everything with it.
            tokio::select! {
                reported = &mut run.finished => {
                    if let Ok(RunEnd::Finished(_, engine)) = reported {
                        drop(engine);
                    }
                }
                _ = tokio::time::sleep(STOP_GRACE) => {
                    tracing::warn!("the run did not end within {STOP_GRACE:?}");
                }
            }
        }
        self.running
            .store(false, std::sync::atomic::Ordering::Relaxed);
        // Dropping the sender ends the voice task, which stops the capture.
        self.voice_tx = None;
        tracing::info!("the service is stopping");
    }

    /// The goal for a correction that arrives while no run is active, when
    /// a run ended within [`LATE_CORRECTION_WINDOW`]: the correction keeps
    /// its meaning because the new goal says what the last task was. The
    /// history carries the original goal and the corrections in order, so
    /// a follow-up after this one never nests a goal in a goal. `None`
    /// when the correction stands alone.
    fn late_correction(&self, correction: &str) -> Option<(String, FollowUp)> {
        let last = self.last.as_ref()?;
        // A clock that went backwards leaves the correction alone rather
        // than guessing.
        let since = self.factory.now().checked_duration_since(last.ended)?;
        if since > LATE_CORRECTION_WINDOW {
            return None;
        }
        let mut corrections = last.corrections.clone();
        corrections.push(correction.to_owned());
        let history = FollowUp {
            goal: last.goal.clone(),
            corrections,
        };
        Some((follow_up_goal(last, correction), history))
    }

    /// Starts one run with a plain goal: a new task, or a correction that
    /// stands alone.
    fn start_run(&mut self, goal: String) {
        self.begin_run(goal, None);
    }

    /// Starts one run whose goal was built by a late correction. The
    /// history keeps the original goal and the corrections in order, for
    /// the correction that may follow this run.
    fn start_follow_up(&mut self, goal: String, history: FollowUp) {
        self.begin_run(goal, Some(history));
    }

    /// Starts one run: the backend connect, the policy and the recorder
    /// happen in the run's own task, because the Wayland connect waits on
    /// the portal consent dialog, which can take minutes, and this command
    /// loop must keep answering Cancel, a new goal and the stop signal
    /// while it does. Problems are reported to the clients as a failed
    /// status rather than dying or passing silently.
    fn begin_run(&mut self, task_goal: String, history: Option<FollowUp>) {
        let factory = Arc::clone(&self.factory);
        let display = self.display.clone();
        let config = self.config.clone();
        let recorders = Arc::clone(&self.recorders);
        let events = self.events.clone();
        let (commands, mut command_rx) = mpsc::channel(16);
        let (end_tx, end_rx) = oneshot::channel();
        let run_goal = task_goal.clone();
        tokio::spawn(async move {
            // The clients see that the service is waiting for the desktop;
            // the portal consent dialog is the permission it waits on. It
            // is a notice, not a user update: these are the service's words.
            let _ = events.send(SessionEvent::Trace {
                event: TraceEvent::Notice {
                    text: "connecting to the desktop; if the portal opens a \
                           permission dialog, approve it and the run continues"
                        .to_owned(),
                },
            });
            // The backend and the policy come first: a failed start must
            // not leave an empty run directory behind. The connect waits on
            // the portal consent dialog, which can take minutes, so while
            // it is pending the run reads the command channel: a Cancel ends
            // the attempt at once, a Correct joins the goal, Pause/Resume/
            // Confirm are read and dropped, and the channel never fills up
            // behind the dialog.
            let mut goal = task_goal;
            let backend = loop {
                let connecting = factory.backend(display.as_deref());
                tokio::select! {
                    // Commands first: a Cancel that arrives together with the
                    // connection must win.
                    biased;
                    command = command_rx.recv() => match command {
                        // The channel closed, or the user cancelled: the
                        // attempt is over. The connect may still settle
                        // later; the factory keeps that connection for the
                        // next run instead of asking the portal twice.
                        None | Some(SessionCommand::Cancel) => {
                            let _ = events.send(SessionEvent::Status {
                                status: SessionStatus::Cancelled,
                            });
                            let _ = end_tx.send(RunEnd::Cancelled);
                            return;
                        }
                        Some(SessionCommand::Correct { text }) => {
                            // The correction joins the goal, the way a
                            // pending goal is corrected.
                            goal = format!("{goal}\n{text}");
                        }
                        // Pause, Resume and Confirm are read and dropped:
                        // there is no engine to answer them yet, and a
                        // Confirm must never carry over to a later question.
                        Some(_) => {}
                    },
                    result = connecting => match result {
                        Ok(backend) => break backend,
                        Err(error) => {
                            unstarted(&events, error, end_tx);
                            return;
                        }
                    },
                }
            };
            let policy = match factory.policy(&config) {
                Ok(policy) => policy,
                Err(error) => {
                    unstarted(&events, error, end_tx);
                    return;
                }
            };
            // The recipient look is optional: it asks only when the check
            // is on and the config names a decider. It comes before the
            // recorder, the way the policy does: a failed start must not
            // leave an empty run directory behind.
            let recipient_decider = match super::super::run::recipient_look_decider(&config) {
                Ok(decider) => decider,
                Err(error) => {
                    unstarted(&events, error, end_tx);
                    return;
                }
            };
            let recorder = match factory.recorder(&goal, &config) {
                Ok(recorder) => recorder,
                Err(error) => {
                    unstarted(&events, error, end_tx);
                    return;
                }
            };
            // The recorder is live from here on, so voice events during the
            // run reach its trace.
            {
                let mut slot = super::recover_lock(recorders.lock(), "recorder slot");
                *slot = Some(Arc::clone(&recorder));
            }
            // The engine reads its planner effort from the config's normal effort.
            let mut engine_config = config.engine.clone();
            engine_config.effort = config.planner.effort;
            let mut engine = Engine::new(backend, policy, recorder, engine_config)
                .with_recipient_decider(recipient_decider);
            let status = engine.run(&goal, &mut command_rx, &events).await;
            tracing::info!("the run finished: {status:?}");
            let _ = end_tx.send(RunEnd::Finished(status, engine));
        });
        self.running
            .store(true, std::sync::atomic::Ordering::Relaxed);
        self.active = Some(Run {
            commands,
            finished: end_rx,
            goal: run_goal,
            history,
            corrections: Vec::new(),
        });
    }

    /// Remembers how the run ended for a correction that arrives just
    /// after: the goal it worked on, the corrections that led to it and
    /// when it ended. A follow-up run keeps the original goal and the
    /// corrections in order, so the next follow-up never nests a goal in
    /// a goal.
    fn remember_end(&mut self, run: Option<&Run>, status: SessionStatus) {
        let Some(run) = run else { return };
        let (goal, mut corrections) = match &run.history {
            Some(history) => (history.goal.clone(), history.corrections.clone()),
            None => (run.goal.clone(), Vec::new()),
        };
        // The corrections given while this run was live come after the
        // ones that started it, in the order the user gave them.
        corrections.extend(run.corrections.iter().cloned());
        self.last = Some(LastRun {
            goal,
            corrections,
            status,
            ended: self.factory.now(),
        });
    }
}

/// Ends every follow-up goal. Without it the agent only made the change it
/// heard: it put the new recipient in a draft and never sent it.
const FINISH_IT: &str = "Carry out the corrected task completely, to its end.";

/// The goal of a run that a correction started after the last run ended,
/// in plain words: what the last task was, how it ended and what the user
/// now says. When the last run was itself a follow-up, the original goal
/// and the corrections in order appear, instead of a goal nested in a
/// goal.
fn follow_up_goal(last: &LastRun, correction: &str) -> String {
    let ended = ended_words(&last.status);
    if last.corrections.is_empty() {
        format!(
            "The last task was: \"{}\". It ended as {ended}. The user now says: \"{correction}\" \
             {FINISH_IT}",
            last.goal
        )
    } else {
        let history = last.corrections.join("\", \"");
        format!(
            "The last task was: \"{}\". It ended as {ended} after the user said: \"{history}\". \
             The user now says: \"{correction}\" {FINISH_IT}",
            last.goal
        )
    }
}

/// How a finished run is named in a follow-up goal, in plain words.
fn ended_words(status: &SessionStatus) -> &'static str {
    match status {
        SessionStatus::Done { .. } => "done",
        SessionStatus::Failed { .. } => "failed",
        SessionStatus::Cancelled => "cancelled",
        SessionStatus::NeedsUser { .. } => "waiting for the user",
        // Only terminal statuses are remembered in practice; the words
        // stay honest if another one ever arrives.
        _ => "ended",
    }
}

/// Reports a start that could not happen, with the readable error, and ends
/// the run task so the supervisor hears about it like any other.
fn unstarted(
    events: &broadcast::Sender<SessionEvent>,
    error: anyhow::Error,
    end_tx: oneshot::Sender<RunEnd>,
) {
    tracing::error!("could not start the run: {error}");
    let _ = events.send(SessionEvent::Status {
        status: SessionStatus::Failed {
            reason: format!("could not start the run: {error:#}"),
        },
    });
    let _ = end_tx.send(RunEnd::Unstarted);
}
