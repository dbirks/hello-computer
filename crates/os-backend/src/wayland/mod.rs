//! GNOME Wayland backend using portals, PipeWire, and libei.

use std::{
    fmt,
    future::Future,
    sync::{Arc, Mutex, RwLock, mpsc},
    thread::JoinHandle,
};

use agent_types::{
    BackendError, DesktopBackend, Frame, KeyCombo, MouseButton, NormPoint, ScreenSize,
    TakeoverEvent, WindowInfo,
};
use async_trait::async_trait;
use tokio::sync::{broadcast, oneshot};

mod clipboard;
mod coords;
pub use coords::StreamGeometry;
mod eis;
mod eis_ops;
mod frames;
mod input;
mod input_ops;
mod keymap;
mod keys;
mod keysym;
mod mutter;
mod pixels;
mod portal;
mod source;
mod takeover;
mod touch;

use frames::Frames;
use mutter::MutterSource;
use portal::PortalSource;
use source::SessionSource;
use takeover::Takeover;

/// A synchronous constructor for the asynchronous portal backend.
///
/// Portal and zbus connections live on a dedicated Tokio runtime. This keeps
/// `connect()` usable from both synchronous setup code and an async application
/// without blocking a runtime worker thread.
pub struct WaylandBackend {
    source: Arc<dyn SessionSource>,
    frames: Frames,
    events: broadcast::Sender<TakeoverEvent>,
    _takeover: Takeover,
    window_source: Arc<RwLock<Option<WindowSource>>>,
    runtime: RuntimeHandle,
}

pub type WindowSource =
    Box<dyn Fn() -> Result<Option<WindowInfo>, BackendError> + Send + Sync + 'static>;

impl fmt::Debug for WaylandBackend {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("WaylandBackend")
            .field("geometry", &self.source.geometry())
            .finish_non_exhaustive()
    }
}

impl WaylandBackend {
    pub fn connect() -> Result<Self, BackendError> {
        let runtime = RuntimeHandle::new()?;
        let (events, _) = broadcast::channel(32);
        let takeover = Takeover::new(events.clone());
        let (source, frames) = runtime.block_on(connect_source())?;
        let shortcut_takeover = takeover.clone();
        runtime.block_on(async move {
            shortcut_takeover.start();
            Ok(())
        })?;
        Ok(Self {
            source,
            frames,
            events,
            _takeover: takeover,
            window_source: Arc::new(RwLock::new(None)),
            runtime,
        })
    }

    #[must_use]
    pub fn geometry(&self) -> StreamGeometry {
        self.source.geometry()
    }

    /// Install a GNOME-extension-provided active-window source. Wayland does
    /// not require this hook; without it `active_window` returns `Ok(None)`.
    pub fn set_window_source(&self, source: WindowSource) -> Result<(), BackendError> {
        let mut slot = self
            .window_source
            .write()
            .map_err(|_| BackendError::Connect("window source lock was poisoned".into()))?;
        *slot = Some(source);
        Ok(())
    }

    pub fn clear_window_source(&self) -> Result<(), BackendError> {
        let mut slot = self
            .window_source
            .write()
            .map_err(|_| BackendError::Connect("window source lock was poisoned".into()))?;
        *slot = None;
        Ok(())
    }
}

async fn connect_source() -> Result<(Arc<dyn SessionSource>, Frames), BackendError> {
    let direct = std::env::var("HELLO_WAYLAND_DIRECT").ok().as_deref() == Some("1")
        && std::env::var("HELLO_SANDBOX").ok().as_deref() == Some("1");
    let source: Arc<dyn SessionSource> = if direct {
        tracing::debug!("wayland: direct Mutter mode is enabled by sandbox environment");
        Arc::new(MutterSource::connect().await?)
    } else {
        Arc::new(PortalSource::connect().await?)
    };
    let fd = source.pipewire_fd()?;
    let frames = Frames::start(source.node_id(), fd, source.geometry_handle())?;
    Ok((source, frames))
}

#[async_trait]
impl DesktopBackend for WaylandBackend {
    async fn capture(&self) -> Result<Frame, BackendError> {
        self.frames.capture().await
    }

    async fn screen_size(&self) -> Result<ScreenSize, BackendError> {
        let geometry = self.source.geometry();
        if geometry.frame_px.0 == 0 || geometry.frame_px.1 == 0 {
            return Err(BackendError::Capture(
                "captured stream does not have a negotiated size yet".into(),
            ));
        }
        Ok(ScreenSize {
            width: geometry.frame_px.0,
            height: geometry.frame_px.1,
        })
    }

    async fn active_window(&self) -> Result<Option<WindowInfo>, BackendError> {
        let source = self
            .window_source
            .read()
            .map_err(|_| BackendError::Connect("window source lock was poisoned".into()))?;
        match source.as_ref() {
            Some(source) => source(),
            None => Ok(None),
        }
    }

    async fn move_pointer(&self, to: NormPoint) -> Result<(), BackendError> {
        let input = self.source.input();
        self.runtime
            .run(async move { input.move_pointer(to).await })
            .await
    }

    async fn click(
        &self,
        at: NormPoint,
        button: MouseButton,
        count: u8,
    ) -> Result<(), BackendError> {
        let input = self.source.input();
        tracing::debug!(
            ?at,
            geometry = ?self.source.geometry(),
            "wayland: click through the input dispatcher"
        );
        // Move first, in its own dispatcher call, the way the reference
        // smoke binary does: Mutter can drop the first absolute motion of
        // an EIS session, and a press that follows it in the same batch
        // would then land at the stale pointer position. One settled move
        // before the click makes the press land where the click means it.
        let move_input = input.clone();
        self.runtime
            .run(async move { move_input.move_pointer(at).await })
            .await?;
        self.runtime
            .run(async move { input.click(at, button, count).await })
            .await
    }

    async fn type_text(&self, text: &str) -> Result<(), BackendError> {
        let input = self.source.input();
        let text = text.to_owned();
        self.runtime
            .run(async move { input.type_text(&text).await })
            .await
    }

    async fn press(&self, combo: &KeyCombo) -> Result<(), BackendError> {
        let input = self.source.input();
        let combo = combo.clone();
        self.runtime
            .run(async move { input.press(&combo).await })
            .await
    }

    async fn scroll(&self, at: NormPoint, dx: i32, dy: i32) -> Result<(), BackendError> {
        let input = self.source.input();
        self.runtime
            .run(async move { input.scroll(at, dx, dy).await })
            .await
    }

    fn takeover_events(&self) -> broadcast::Receiver<TakeoverEvent> {
        self.events.subscribe()
    }
}

struct RuntimeHandle {
    handle: tokio::runtime::Handle,
    stop: mpsc::Sender<()>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl fmt::Debug for RuntimeHandle {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RuntimeHandle")
            .finish_non_exhaustive()
    }
}

impl RuntimeHandle {
    fn new() -> Result<Self, BackendError> {
        let (handle_sender, handle_receiver) = mpsc::channel();
        let (stop_sender, stop_receiver) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("wayland-runtime".into())
            .spawn(move || {
                let runtime = match tokio::runtime::Builder::new_multi_thread()
                    .enable_all()
                    .build()
                {
                    Ok(runtime) => runtime,
                    Err(error) => {
                        let _ = handle_sender.send(Err(error.to_string()));
                        return;
                    }
                };
                let handle = runtime.handle().clone();
                if handle_sender.send(Ok(handle)).is_err() {
                    return;
                }
                let _ = stop_receiver.recv();
                drop(runtime);
            })
            .map_err(|error| {
                BackendError::Connect(format!("could not start Wayland runtime: {error}"))
            })?;
        let handle = match handle_receiver.recv() {
            Ok(Ok(handle)) => handle,
            Ok(Err(error)) => {
                let _ = thread.join();
                return Err(BackendError::Connect(format!(
                    "could not create Wayland runtime: {error}"
                )));
            }
            Err(error) => {
                let _ = thread.join();
                return Err(BackendError::Connect(format!(
                    "Wayland runtime ended during startup: {error}"
                )));
            }
        };
        Ok(Self {
            handle,
            stop: stop_sender,
            thread: Mutex::new(Some(thread)),
        })
    }

    fn block_on<T, F>(&self, future: F) -> Result<T, BackendError>
    where
        F: Future<Output = Result<T, BackendError>> + Send + 'static,
        T: Send + 'static,
    {
        let (sender, receiver) = mpsc::channel();
        self.handle.spawn(async move {
            let _ = sender.send(future.await);
        });
        receiver
            .recv()
            .map_err(|error| BackendError::Connect(format!("Wayland setup task ended: {error}")))?
    }

    fn run<T, F>(&self, future: F) -> impl Future<Output = Result<T, BackendError>>
    where
        F: Future<Output = Result<T, BackendError>> + Send + 'static,
        T: Send + 'static,
    {
        let handle = self.handle.clone();
        async move {
            let (sender, receiver) = oneshot::channel();
            handle.spawn(async move {
                let _ = sender.send(future.await);
            });
            receiver.await.map_err(|error| {
                BackendError::Input(format!("Wayland input task ended: {error}"))
            })?
        }
    }
}

impl Drop for RuntimeHandle {
    fn drop(&mut self) {
        let _ = self.stop.send(());
        if let Some(thread) = self
            .thread
            .get_mut()
            .unwrap_or_else(|error| error.into_inner())
            .take()
        {
            let _ = thread.join();
        }
    }
}
