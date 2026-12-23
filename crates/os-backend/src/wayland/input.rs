//! Input abstraction with libei and portal/D-Bus fallbacks.
//!
//! Once EIS is connected, every input operation uses EIS; the portal's
//! `Notify*` methods are forbidden by then. Notify calls are used only when
//! EIS could not be established. A failed EIS handshake after a successful
//! `ConnectToEIS` also forbids Notify calls. Unmapped characters use
//! `ei_text.keysym` when available; when no route can produce them, the
//! whole string is pasted through the clipboard when the session has one,
//! and the call otherwise fails instead of claiming that text was typed.
//! `ei_text.utf8` is not used because it may bypass the keyboard input path.

use std::{
    fmt,
    os::fd::OwnedFd,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use agent_types::{BackendError, NormPoint};
use async_trait::async_trait;
use tokio::sync::{Mutex, MutexGuard};

use super::{
    clipboard::ClipboardRoute, coords::StreamGeometry, eis::EisSession, source::GeometryHandle,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScrollAxis {
    Vertical,
    Horizontal,
}

/// The non-EIS operations needed by the input dispatcher.
#[async_trait]
pub trait RemoteControl: Send + Sync {
    async fn absolute(&self, stream: u32, x: f64, y: f64) -> Result<(), BackendError>;
    async fn pointer_button(&self, button: i32, pressed: bool) -> Result<(), BackendError>;
    async fn scroll(&self, axis: ScrollAxis, steps: i32) -> Result<(), BackendError>;
    async fn keycode(&self, keycode: u32, pressed: bool) -> Result<(), BackendError>;
    async fn keysym(&self, keysym: u32, pressed: bool) -> Result<(), BackendError>;
}

#[derive(Clone)]
pub struct Input {
    pub(super) inner: Arc<InputInner>,
}

pub(super) struct InputInner {
    pub(super) remote: Arc<dyn RemoteControl>,
    pub(super) stream: u32,
    pub(super) geometry: GeometryHandle,
    pub(super) eis_fd: Mutex<Option<OwnedFd>>,
    pub(super) eis: Mutex<Option<EisSession>>,
    pub(super) eis_attempted: AtomicBool,
    pub(super) notify_allowed: AtomicBool,
    /// The clipboard route for pasting text the layout cannot type; absent
    /// when the session has no clipboard access.
    pub(super) clipboard: Option<Arc<dyn ClipboardRoute>>,
}

impl fmt::Debug for Input {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Input")
            .field("stream", &self.inner.stream)
            .field("geometry", &self.geometry())
            .field(
                "eis_attempted",
                &self.inner.eis_attempted.load(Ordering::Relaxed),
            )
            .finish_non_exhaustive()
    }
}

impl Input {
    #[must_use]
    pub fn new(
        remote: Arc<dyn RemoteControl>,
        stream: u32,
        geometry: GeometryHandle,
        eis_fd: Option<OwnedFd>,
        clipboard: Option<Arc<dyn ClipboardRoute>>,
    ) -> Self {
        let notify_allowed = eis_fd.is_none();
        Self {
            inner: Arc::new(InputInner {
                remote,
                stream,
                geometry,
                eis_fd: Mutex::new(eis_fd),
                eis: Mutex::new(None),
                eis_attempted: AtomicBool::new(false),
                notify_allowed: AtomicBool::new(notify_allowed),
                clipboard,
            }),
        }
    }

    pub(super) fn geometry(&self) -> StreamGeometry {
        let geometry = self
            .inner
            .geometry
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        *geometry
    }

    pub(super) async fn eis(&self) -> Result<MutexGuard<'_, Option<EisSession>>, BackendError> {
        if !self.inner.eis_attempted.swap(true, Ordering::AcqRel) {
            let fd = self.inner.eis_fd.lock().await.take();
            if let Some(fd) = fd {
                match EisSession::connect(fd).await {
                    Ok(session) => {
                        *self.inner.eis.lock().await = Some(session);
                    }
                    Err(error) => {
                        if self.inner.notify_allowed.load(Ordering::Acquire) {
                            tracing::debug!(%error, "EIS unavailable; using remote input fallback");
                        } else {
                            tracing::debug!(%error, "EIS initialization failed; Notify input is forbidden");
                        }
                    }
                }
            }
        }
        Ok(self.inner.eis.lock().await)
    }

    pub(super) fn ensure_notify_allowed(&self) -> Result<(), BackendError> {
        if self.inner.notify_allowed.load(Ordering::Acquire) {
            Ok(())
        } else {
            Err(BackendError::Input(
                "EIS was established but could not be initialized; Notify input is forbidden"
                    .into(),
            ))
        }
    }

    pub(super) fn logical_point(&self, point: NormPoint) -> (f64, f64) {
        self.geometry().to_logical(point)
    }
}
