//! `agent serve`: the background service that owns the engine.
//!
//! The service listens on a private Unix socket and speaks one JSON message
//! per line, so the GTK window, the GNOME extension and other tools are all
//! ordinary clients and none of them can crash a run. See
//! docs/ARCHITECTURE.md and docs/adrs/0006.

// The submodules carry explicit paths because the test target pulls this
// file in with #[path], which would otherwise resolve them as siblings.
#[path = "serve/correction_wording.rs"]
pub mod correction_wording;
#[path = "serve/factory.rs"]
// The test target pulls this file in directly and does not build the real
// entry points; the agent binary does. The tests also reach the backend
// cache through it.
#[allow(dead_code)]
pub(crate) mod factory;
#[path = "serve/hub.rs"]
pub mod hub;
#[path = "serve/receipts.rs"]
pub mod receipts;
#[path = "serve/reconnect.rs"]
pub mod reconnect;
#[path = "serve/supervisor.rs"]
pub mod supervisor;
#[path = "serve/voice.rs"]
pub mod voice;

use std::{
    fs,
    future::Future,
    os::unix::fs::{FileTypeExt, PermissionsExt},
    path::{Path, PathBuf},
    pin::Pin,
    sync::{Arc, LockResult, Mutex, MutexGuard, atomic::AtomicBool},
};

use agent_types::{
    ClientMessage, Config, DesktopBackend, ModelError, Recorder, ServerMessage, ServiceState,
    config::VoiceConfig,
};
use anyhow::{Context, Result, anyhow};
use core_engine::Policy;
use model_clients::voice::{TaskEnd, VoiceCall};
use tokio::{
    net::UnixListener,
    sync::{broadcast, mpsc},
};

use reconnect::VoiceRetry;
use voice::MicCommand;

/// A future the service can hold behind a trait object.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// The socket file name inside `$XDG_RUNTIME_DIR`.
pub const SOCKET_NAME: &str = "hello-computer.sock";
/// Engine events buffered for the client hub.
const EVENT_CHANNEL: usize = 1024;
/// Client commands buffered for the run supervisor.
const COMMAND_QUEUE: usize = 64;
/// Microphone state changes buffered for the client hub.
const STATE_QUEUE: usize = 32;

/// Everything the service needs from the outside world.
///
/// The real service builds a desktop backend, a planner policy, a file
/// recorder and a native voice session. Tests inject fakes, so no test
/// needs a display, a microphone or a live model.
pub trait ServiceFactory: Send + Sync + 'static {
    /// The desktop the agent sees and controls.
    ///
    /// A future, not a plain function: the Wayland connect waits on the
    /// portal consent dialog, which can take minutes. The supervisor calls
    /// this inside the run's own task, so the wait never holds up the
    /// command loop; a factory that blocks here instead would freeze the
    /// service.
    fn backend<'a>(
        &'a self,
        display: Option<&str>,
    ) -> BoxFuture<'a, Result<Arc<dyn DesktopBackend>>>;

    /// The last run ended in failure: the desktop may be gone (a closed
    /// session ends its capture streams), so a factory that reuses one
    /// backend should drop it and let the next run reconnect. The default
    /// does nothing; factories that build fresh pieces need not care.
    fn forget_backend(&self) {}

    /// The policy that picks actions for the engine. One per run.
    fn policy(&self, config: &Config) -> Result<Box<dyn Policy>>;

    /// A fresh recorder for one run.
    fn recorder(&self, goal: &str, config: &Config) -> Result<Arc<dyn Recorder>>;

    /// Open a voice session and start microphone capture. Only called when
    /// voice is enabled in the config.
    fn voice<'a>(&'a self, config: &'a VoiceConfig) -> BoxFuture<'a, Result<VoiceParts>>;

    /// How long one microphone-on attempt keeps reconnecting when the
    /// voice server refuses it. The live server closes a session started
    /// too soon after the last one ended, so a failed connect is not the
    /// end of the attempt. The default suits the live server; tests
    /// inject shorter times.
    fn voice_retry(&self) -> VoiceRetry {
        VoiceRetry::default()
    }

    /// The service clock, used for the window in which a correction still
    /// belongs to the run that just ended. The default is the real clock;
    /// tests inject a controllable one.
    fn now(&self) -> std::time::Instant {
        std::time::Instant::now()
    }
}

/// A voice session whose delivered calls the service must receipt.
///
/// The native voice server keeps every delivered call pending until the
/// caller reports the end of its task, and `agent_types::VoiceSession`
/// has no such method, so the service extends the session with one here.
pub trait VoiceTaskSession: agent_types::VoiceSession {
    /// The next delivered intent with the call id that carried it. `None`
    /// means the session ended. Calls the safety rules dropped never
    /// arrive: the client receipts them at once.
    fn next_call(&mut self) -> BoxFuture<'_, Result<Option<VoiceCall>, ModelError>>;

    /// Reports how the task behind `call_id` ended: `done`, `failed` or
    /// `stopped`, with one short factual sentence as `detail`.
    fn report_task_end(
        &mut self,
        call_id: &str,
        end: TaskEnd,
        detail: &str,
    ) -> BoxFuture<'_, Result<(), ModelError>>;
}

/// An open voice session plus the microphone that feeds it.
pub struct VoiceParts {
    pub session: Box<dyn VoiceTaskSession>,
    pub mic: Box<dyn voice::MicSource>,
}

impl std::fmt::Debug for VoiceParts {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The session and the microphone hide their internals on purpose.
        formatter.debug_struct("VoiceParts").finish_non_exhaustive()
    }
}

/// Where the socket lives: `$HELLO_COMPUTER_SOCKET` when set, otherwise
/// `$XDG_RUNTIME_DIR/hello-computer.sock`.
///
/// A socket in `/tmp` would be world-readable and outlive the login session,
/// so the service never falls back to it.
pub fn socket_path() -> Result<PathBuf> {
    if let Ok(path) = std::env::var("HELLO_COMPUTER_SOCKET") {
        let path = path.trim();
        if path.is_empty() {
            anyhow::bail!("HELLO_COMPUTER_SOCKET is set but empty; unset it or give it a path.");
        }
        return Ok(PathBuf::from(path));
    }
    match std::env::var_os("XDG_RUNTIME_DIR") {
        Some(dir) if !dir.is_empty() => Ok(PathBuf::from(dir).join(SOCKET_NAME)),
        _ => anyhow::bail!(
            "XDG_RUNTIME_DIR is not set, so there is no private place for the socket. \
             The service never falls back to /tmp. Log in to a desktop session, or set \
             XDG_RUNTIME_DIR (or HELLO_COMPUTER_SOCKET), then try again."
        ),
    }
}

/// Binds the socket, or explains why not.
///
/// - A live service answers a connect: "already running".
/// - A stale socket file is removed, but only when it is a socket.
/// - Anything else at the path, such as a regular file, is left alone.
pub fn bind_listener(path: &Path) -> Result<UnixListener> {
    if std::os::unix::net::UnixStream::connect(path).is_ok() {
        anyhow::bail!(
            "already running: a service answers on {}. Stop it first, or point \
             HELLO_COMPUTER_SOCKET at a different path.",
            path.display()
        );
    }
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            if meta.file_type().is_socket() {
                fs::remove_file(path).with_context(|| {
                    format!("could not remove the stale socket {}", path.display())
                })?;
            } else {
                anyhow::bail!(
                    "{} is not a socket, so the service will not replace it. \
                     Move it aside and try again.",
                    path.display()
                );
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(anyhow!(error).context(format!("could not inspect {}", path.display())));
        }
    }
    let listener = std::os::unix::net::UnixListener::bind(path)
        .with_context(|| format!("could not listen on {}", path.display()))?;
    // Mode 0600: only the owner can connect. Without this the umask would
    // leave the socket readable by other users on the machine.
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))
        .with_context(|| format!("could not set permissions on {}", path.display()))?;
    // Tokio refuses to register blocking file descriptors; std sockets bind
    // blocking, so switch this one before handing it over.
    listener.set_nonblocking(true).with_context(|| {
        format!(
            "could not make the listener on {} nonblocking",
            path.display()
        )
    })?;
    let listener = UnixListener::from_std(listener)
        .with_context(|| format!("could not adopt the listener on {}", path.display()))?;
    Ok(listener)
}

/// Runs the service until SIGTERM or Ctrl-C, then removes the socket and
/// exits. Returns the exit code.
// Not used by the test target, which calls serve_inner directly.
#[allow(dead_code)]
pub async fn serve(display: Option<&str>, config: &Config) -> Result<u8> {
    let path = socket_path()?;
    let listener = bind_listener(&path)?;
    let (stop_tx, stop_rx) = mpsc::channel(1);
    watch_for_stop(stop_tx);
    serve_inner(
        path,
        listener,
        config.clone(),
        display.map(str::to_owned),
        Arc::new(factory::RealFactory::new()),
        stop_rx,
    )
    .await
}

/// SIGTERM and Ctrl-C both end the service cleanly. The first signal starts
/// an orderly shutdown; a second one ends the service at once.
// Not used by the test target, which stops through its own channel.
#[allow(dead_code)]
fn watch_for_stop(stop: mpsc::Sender<()>) {
    tokio::spawn(async move {
        let mut terminate =
            match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
                Ok(terminate) => terminate,
                Err(error) => {
                    tracing::warn!("could not watch for SIGTERM: {error}");
                    return;
                }
            };
        for _ in 0..2 {
            tokio::select! {
                _ = terminate.recv() => {}
                _ = tokio::signal::ctrl_c() => {}
            }
            if stop.send(()).await.is_err() {
                return;
            }
        }
    });
}

/// The whole service: socket, client hub, run supervisor and microphone.
///
/// `stop` ends the service; the real one is fed by SIGTERM and Ctrl-C, tests
/// send on it directly. The socket file is removed on a clean exit.
pub async fn serve_inner(
    path: PathBuf,
    listener: UnixListener,
    config: Config,
    display: Option<String>,
    factory: Arc<impl ServiceFactory>,
    mut stop: mpsc::Receiver<()>,
) -> Result<u8> {
    println!("listening on {}", path.display());
    println!(
        "This service moves the real mouse and keyboard on this desktop. \
         Stop it with Ctrl-C here or with SIGTERM."
    );

    let events = broadcast::channel(EVENT_CHANNEL).0;
    let (command_tx, command_rx) = mpsc::channel::<ClientMessage>(COMMAND_QUEUE);
    let (state_tx, state_rx) = mpsc::channel::<ServerMessage>(STATE_QUEUE);
    let (supervisor_stop_tx, supervisor_stop_rx) = mpsc::channel::<()>(1);
    let running = Arc::new(AtomicBool::new(false));
    let recorders: Arc<Mutex<Option<Arc<dyn Recorder>>>> = Arc::new(Mutex::new(None));
    let initial_microphone = ServiceState::Microphone {
        on: false,
        available: config.voice.enabled,
        connecting: false,
    };

    let hub = tokio::spawn(hub::run(
        listener,
        events.subscribe(),
        state_rx,
        command_tx.clone(),
        initial_microphone,
    ));
    // The microphone starts off and only turns on because a client asked.
    let voice_tx = if config.voice.enabled {
        let (tx, rx) = mpsc::channel::<MicCommand>(8);
        // The task ends with the runtime; nothing has to stop it by hand.
        tokio::spawn(voice::run(
            config.voice.clone(),
            Arc::clone(&factory),
            rx,
            events.clone(),
            state_tx.clone(),
            command_tx.clone(),
            Arc::clone(&running),
            Arc::clone(&recorders),
        ));
        Some(tx)
    } else {
        None
    };
    let mut supervisor = tokio::spawn(supervisor::run(
        config,
        display,
        factory,
        command_rx,
        events,
        voice_tx,
        running,
        recorders,
        supervisor_stop_rx,
    ));

    // The service lives until asked to stop; a task that dies ends it too.
    // The first stop signal asks the supervisor for an orderly end: the live
    // run is cancelled and the microphone stopped. A second signal exits at
    // once, even while that waits.
    let outcome = tokio::select! {
        _ = stop.recv() => {
            let _ = supervisor_stop_tx.send(()).await;
            tokio::select! {
                result = &mut supervisor => {
                    result.map_err(|error| anyhow!("the run supervisor stopped: {error}"))
                }
                _ = stop.recv() => Ok(()),
            }
        }
        result = hub => result.map_err(|error| anyhow!("the client hub stopped: {error}")),
        result = &mut supervisor => {
            result.map_err(|error| anyhow!("the run supervisor stopped: {error}"))
        }
    };
    // A clean exit removes the socket. A crash leaves it behind, and the next
    // start treats it as stale.
    remove_socket(&path);
    outcome?;
    Ok(0)
}

/// Removes the socket file on a clean exit, when it is still a socket.
fn remove_socket(path: &Path) {
    let ours = fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_socket());
    if ours && let Err(error) = fs::remove_file(path) {
        tracing::warn!("could not remove {}: {error}", path.display());
    }
}

/// Recovers a poisoned mutex instead of failing: one panicked task must not
/// silence the rest of the service.
pub(super) fn recover_lock<'a, T>(
    result: LockResult<MutexGuard<'a, T>>,
    name: &str,
) -> MutexGuard<'a, T> {
    match result {
        Ok(guard) => guard,
        Err(poisoned) => {
            tracing::warn!("{name} was poisoned; recovering its contents");
            poisoned.into_inner()
        }
    }
}
