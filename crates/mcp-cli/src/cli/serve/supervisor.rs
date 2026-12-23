//! The run supervisor: one run at a time, and the command queue that feeds
//! it. `Start` during a run is a change of goal; `Correct` while idle starts
//! a run; `Confirm`, `Pause`, `Resume` and `Cancel` while idle do nothing.

use std::{
    sync::{Arc, atomic::AtomicBool},
    time::Duration,
};

use agent_types::{
    ClientMessage, ControlMessage, Recorder, SessionCommand, SessionEvent, SessionStatus,
};
use core_engine::Engine;
use tokio::sync::{broadcast, mpsc, oneshot};

use super::ServiceFactory;
use super::voice::MicCommand;

/// How long a stopping service waits for the live run to end before it lets
/// the process go.
const STOP_GRACE: Duration = Duration::from_secs(5);

/// The live run: the channel its commands travel on and the receiver that
/// reports its end. The engine comes back through the receiver so the next
/// run can start; dropping it releases the run's recorder.
struct Run {
    commands: mpsc::Sender<SessionCommand>,
    finished: oneshot::Receiver<Engine>,
}

/// What the supervisor waits for next.
enum ServiceEvent {
    Command(Option<ClientMessage>),
    RunEnded(Result<Engine, oneshot::error::RecvError>),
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
}

impl<F: ServiceFactory> Supervisor<F> {
    async fn run(
        &mut self,
        mut commands: mpsc::Receiver<ClientMessage>,
        mut stopping: mpsc::Receiver<()>,
    ) {
        loop {
            // While a run is live, watch both the command queue and the run's
            // end, so a Cancel is never held up behind another command. The
            // stop signal is watched everywhere: it must end the supervisor
            // even while a run refuses to finish.
            let event = match self.active.as_mut() {
                Some(run) => tokio::select! {
                    message = commands.recv() => ServiceEvent::Command(message),
                    engine = &mut run.finished => ServiceEvent::RunEnded(engine),
                    stopped = stopping.recv() => match stopped {
                        Some(()) => ServiceEvent::Stop,
                        None => ServiceEvent::StopChannelGone,
                    },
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
                    self.send_to_engine(SessionCommand::Correct { text }).await;
                } else {
                    // Correct while idle starts a run with that text.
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

    fn run_ended(&mut self, engine: Result<Engine, oneshot::error::RecvError>) {
        self.active = None;
        self.running
            .store(false, std::sync::atomic::Ordering::Relaxed);
        match engine {
            Ok(engine) => {
                // The run is over; dropping the engine releases its recorder.
                drop(engine);
                tracing::info!("the run ended");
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
                    if let Ok(engine) = reported {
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

    /// Starts one run: a fresh backend, policy, recorder and engine, driven
    /// by its own command channel. Problems are reported to the clients as a
    /// failed status rather than dying or passing silently.
    fn start_run(&mut self, goal: String) {
        // The backend and the policy come first: a failed start must not
        // leave an empty run directory behind.
        let backend = match self.factory.backend(self.display.as_deref()) {
            Ok(backend) => backend,
            Err(error) => return self.failed_start(error),
        };
        let policy = match self.factory.policy(&self.config) {
            Ok(policy) => policy,
            Err(error) => return self.failed_start(error),
        };
        let recorder = match self.factory.recorder(&goal, &self.config) {
            Ok(recorder) => recorder,
            Err(error) => return self.failed_start(error),
        };
        let mut engine = Engine::new(
            backend,
            policy,
            Arc::clone(&recorder),
            self.config.engine.clone(),
        );
        let (commands, mut command_rx) = mpsc::channel(16);
        let (end_tx, end_rx) = oneshot::channel();
        let task_goal = goal.clone();
        let events = self.events.clone();
        tokio::spawn(async move {
            let status = engine.run(&task_goal, &mut command_rx, &events).await;
            tracing::info!("the run finished: {status:?}");
            let _ = end_tx.send(engine);
        });
        let mut slot = super::recover_lock(self.recorders.lock(), "recorder slot");
        *slot = Some(recorder);
        self.running
            .store(true, std::sync::atomic::Ordering::Relaxed);
        self.active = Some(Run {
            commands,
            finished: end_rx,
        });
    }

    /// Reports a start that could not happen, with the readable error.
    fn failed_start(&mut self, error: anyhow::Error) {
        tracing::error!("could not start the run: {error}");
        let _ = self.events.send(SessionEvent::Status {
            status: SessionStatus::Failed {
                reason: format!("could not start the run: {error:#}"),
            },
        });
    }
}
