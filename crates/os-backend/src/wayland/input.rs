//! Input abstraction with libei and portal/D-Bus fallbacks.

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

use super::{coords::StreamGeometry, eis::EisSession, source::GeometryHandle};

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
    ) -> Self {
        Self {
            inner: Arc::new(InputInner {
                remote,
                stream,
                geometry,
                eis_fd: Mutex::new(eis_fd),
                eis: Mutex::new(None),
                eis_attempted: AtomicBool::new(false),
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
                        tracing::debug!(%error, "EIS unavailable; using portal input fallback");
                    }
                }
            }
        }
        Ok(self.inner.eis.lock().await)
    }

    pub(super) fn logical_point(&self, point: NormPoint) -> (f64, f64) {
        self.geometry().to_logical(point)
    }
}
