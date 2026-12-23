//! The factory the real service uses: the desktop, the planner policy, the
//! file recorder and the native voice client.

use std::{
    future::Future,
    path::Path,
    sync::{Arc, Mutex},
};

use agent_types::{
    Annotation, Config, DesktopBackend, Frame, Recorder, TraceEvent, config::VoiceConfig,
};
use anyhow::{Result, anyhow};
use core_engine::{DirectPolicy, Policy};
use flight_recorder::FileRecorder;
use model_clients::{planner::ChatClient, voice::VoiceClient};
use tokio::sync::watch;

// The backend choice is shared with the rest of the CLI; from here that is
// two levels up, in both the binary and the test target.
use super::super::connect_backend;
use super::{BoxFuture, ServiceFactory, VoiceParts, voice::PwRecordMic};

/// Builds the real pieces. Every method turns a problem into a sentence with
/// a next step, the way the rest of the CLI does.
pub struct RealFactory {
    /// The connected backend, kept so later runs reuse it instead of asking
    /// the portal for consent again.
    backend: BackendCache,
}

impl RealFactory {
    #[must_use]
    pub fn new() -> Self {
        Self {
            backend: BackendCache::new(),
        }
    }
}

impl Default for RealFactory {
    fn default() -> Self {
        Self::new()
    }
}

/// What the connect in flight resolved to. Every waiter reads the answer
/// here, so one that arrives late still sees it.
#[derive(Clone)]
enum Settled {
    Pending,
    Connected(Arc<dyn DesktopBackend>),
    Failed(String),
}

#[derive(Default)]
struct CacheState {
    connected: Option<Arc<dyn DesktopBackend>>,
    connecting: bool,
}

/// The backend from the last successful connect, kept for the next run.
///
/// A failed connect leaves the cache empty, so the next run tries again:
/// a session that was closed must not stick. [`RealFactory`] clears it when
/// a run fails, because a closed session also ends a backend that is still
/// connected.
///
/// At most one connect is in flight at a time. Callers that arrive while a
/// connect runs join it instead of opening a second consent dialog, and the
/// result is kept even when every caller gave up: a connect that finishes
/// after its run was cancelled is reused by the next run, so the portal is
/// asked once rather than twice.
pub struct BackendCache {
    state: Arc<Mutex<CacheState>>,
    watch: watch::Sender<Settled>,
}

impl Default for BackendCache {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for BackendCache {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The backend hides its internals on purpose.
        formatter
            .debug_struct("BackendCache")
            .finish_non_exhaustive()
    }
}

impl BackendCache {
    #[must_use]
    pub fn new() -> Self {
        let (watch, _) = watch::channel(Settled::Pending);
        Self {
            state: Arc::new(Mutex::new(CacheState::default())),
            watch,
        }
    }

    /// The backend from the last successful connect, if there is one.
    pub fn get(&self) -> Option<Arc<dyn DesktopBackend>> {
        let state = super::recover_lock(self.state.lock(), "backend cache");
        state.connected.as_ref().map(Arc::clone)
    }

    /// Keeps `backend` for the next run.
    pub fn put(&self, backend: Arc<dyn DesktopBackend>) {
        let mut state = super::recover_lock(self.state.lock(), "backend cache");
        state.connected = Some(backend);
    }

    /// Drops the cached backend, so the next run connects again.
    pub fn clear(&self) {
        let mut state = super::recover_lock(self.state.lock(), "backend cache");
        state.connected = None;
    }

    /// Hands out the desktop, connecting at most once: a cached backend
    /// wins, otherwise the first caller spawns `connect` and everyone else
    /// waits for its result on the watch channel.
    pub async fn acquire(
        &self,
        connect: impl Future<Output = Result<Arc<dyn DesktopBackend>>> + Send + 'static,
    ) -> Result<Arc<dyn DesktopBackend>> {
        let (mut watch, started) = {
            let mut state = super::recover_lock(self.state.lock(), "backend cache");
            if let Some(backend) = &state.connected {
                return Ok(Arc::clone(backend));
            }
            if state.connecting {
                // Someone else is asking the portal; join that ask instead
                // of opening a second consent dialog.
                (self.watch.subscribe(), false)
            } else {
                state.connecting = true;
                // Reset before subscribing: a waiter that arrives while
                // this connect runs must wait for its result, not read an
                // older one.
                let _ = self.watch.send_replace(Settled::Pending);
                (self.watch.subscribe(), true)
            }
        };
        if started {
            // The connect runs in its own task: a caller that gives up --
            // because its run was cancelled -- must not lose the result,
            // or the next run would ask the portal a second time.
            let state = Arc::clone(&self.state);
            let watch = self.watch.clone();
            tokio::spawn(async move {
                let result = connect.await;
                let mut guard = super::recover_lock(state.lock(), "backend cache");
                guard.connecting = false;
                match result {
                    Ok(backend) => {
                        guard.connected = Some(Arc::clone(&backend));
                        let _ = watch.send_replace(Settled::Connected(backend));
                    }
                    Err(error) => {
                        let _ = watch.send_replace(Settled::Failed(format!("{error:#}")));
                    }
                }
            });
        }
        loop {
            match watch.borrow_and_update().clone() {
                Settled::Pending => {}
                Settled::Connected(backend) => return Ok(backend),
                Settled::Failed(reason) => return Err(anyhow!(reason)),
            }
            if watch.changed().await.is_err() {
                return Err(anyhow!("the backend connect ended without a result"));
            }
        }
    }
}

impl ServiceFactory for RealFactory {
    fn backend<'a>(
        &'a self,
        display: Option<&str>,
    ) -> BoxFuture<'a, Result<Arc<dyn DesktopBackend>>> {
        let display = display.map(str::to_owned);
        Box::pin(async move {
            // Reuse the connection from an earlier run, or join the connect
            // another run already started: a fresh Wayland connect would
            // ask the portal for consent again. The connect future owns the
            // display string, so it outlives this call if the caller gives
            // up while the portal dialog is open.
            self.backend
                .acquire(async move { connect_backend(display.as_deref()).await })
                .await
        })
    }

    fn forget_backend(&self) {
        self.backend.clear();
    }

    fn policy(&self, config: &Config) -> Result<Box<dyn Policy>> {
        let chat = Arc::new(ChatClient::new(&config.planner).map_err(|error| {
            anyhow!(
                "could not set up the planner client: {error}. Check the [planner] section \
                 of the config and the PLANNER_* environment variables, then try again."
            )
        })?);
        Ok(Box::new(DirectPolicy::new(chat)))
    }

    fn recorder(&self, goal: &str, config: &Config) -> Result<Arc<dyn Recorder>> {
        let recorder =
            FileRecorder::create(Path::new(&config.recorder.dir), goal).map_err(|error| {
                anyhow!(
                    "could not create a run directory under {}: {error}. Check that the \
                     directory exists and is writable, then try again.",
                    config.recorder.dir
                )
            })?;
        Ok(Arc::new(FinishingRecorder(recorder)))
    }

    fn voice<'a>(&'a self, config: &'a VoiceConfig) -> BoxFuture<'a, Result<VoiceParts>> {
        Box::pin(async move {
            let session = VoiceClient::connect(config).await.map_err(|error| {
                anyhow!(
                    "could not reach the voice server: {error}. Check the [voice] section \
                     of the config and the VOICE_WS_URL environment variable, then try \
                     again."
                )
            })?;
            let mic = PwRecordMic::spawn()?;
            Ok(VoiceParts {
                session: Box::new(session),
                mic: Box::new(mic),
            })
        })
    }
}

/// Wraps a file recorder so the run summary and the HTML report are written
/// when the run ends. The `Recorder` trait has no `finish`, and the service
/// has no other place to call it, so the last reference dropping does it.
struct FinishingRecorder(FileRecorder);

impl Recorder for FinishingRecorder {
    fn record(&self, event: &TraceEvent) {
        self.0.record(event);
    }

    fn frame(&self, tick: u32, frame: &Frame, note: Option<&Annotation>) {
        self.0.frame(tick, frame, note);
    }
}

impl Drop for FinishingRecorder {
    fn drop(&mut self) {
        // Writes summary.json; recording must never fail a run, so problems
        // are logged inside.
        self.0.finish(None);
        match flight_recorder::write_html_report(self.0.run_dir()) {
            Ok(report) => tracing::info!("run report written to {}", report.display()),
            Err(error) => tracing::warn!("could not write the run report: {error}"),
        }
    }
}
