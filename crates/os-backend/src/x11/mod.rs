use std::{
    fmt,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::JoinHandle,
    time::Instant,
};

use agent_types::{
    BackendError, DesktopBackend, Frame, KeyCombo, MouseButton, NormPoint, ScreenSize,
    TakeoverEvent, WindowInfo,
};
use async_trait::async_trait;
use tokio::sync::broadcast;
use x11rb::{
    connection::{Connection as _, RequestConnection as _},
    protocol::xtest,
    rust_connection::RustConnection,
};

mod capture;
mod events;
mod input;
mod keys;
mod typing;
mod window;

use capture::Capture;

pub(crate) struct State {
    pub conn: RustConnection,
    pub screen: x11rb::protocol::xproto::Screen,
    pub capture: Capture,
}

impl Drop for State {
    fn drop(&mut self) {
        self.capture.detach(&self.conn);
    }
}

/// An X11 desktop controlled without a C X11 library.
pub struct X11Backend {
    state: Arc<Mutex<State>>,
    size: ScreenSize,
    events: broadcast::Sender<TakeoverEvent>,
    event_stop: Arc<AtomicBool>,
    event_thread: Option<JoinHandle<()>>,
}

impl fmt::Debug for X11Backend {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("X11Backend")
            .field("size", &self.size)
            .finish_non_exhaustive()
    }
}

impl X11Backend {
    pub fn connect(display: Option<&str>) -> Result<Self, BackendError> {
        let (conn, screen_index) = RustConnection::connect(display)
            .map_err(|error| BackendError::Connect(error.to_string()))?;
        let screen = conn
            .setup()
            .roots
            .get(screen_index)
            .cloned()
            .ok_or_else(|| BackendError::Connect("X11 screen index is missing".into()))?;
        let size = ScreenSize {
            width: u32::from(screen.width_in_pixels),
            height: u32::from(screen.height_in_pixels),
        };
        if conn
            .extension_information(xtest::X11_EXTENSION_NAME)
            .map_err(|error| BackendError::Connect(error.to_string()))?
            .is_none()
        {
            return Err(BackendError::Unsupported("XTEST"));
        }
        let capture = Capture::new(&conn, &screen)?;
        let (events, _) = broadcast::channel(32);
        let event_stop = Arc::new(AtomicBool::new(false));
        let event_thread = events::start(display, events.clone(), Arc::clone(&event_stop))?;
        let state = State {
            conn,
            screen,
            capture,
        };
        Ok(Self {
            state: Arc::new(Mutex::new(state)),
            size,
            events,
            event_stop,
            event_thread: Some(event_thread),
        })
    }

    fn blocking<T, F>(
        &self,
        operation: Operation,
        f: F,
    ) -> impl std::future::Future<Output = Result<T, BackendError>>
    where
        T: Send + 'static,
        F: FnOnce(&mut State) -> Result<T, BackendError> + Send + 'static,
    {
        let state = Arc::clone(&self.state);
        async move {
            tokio::task::spawn_blocking(move || {
                let mut state = state
                    .lock()
                    .map_err(|_| operation.error("X11 action lock was poisoned".into()))?;
                f(&mut state)
            })
            .await
            .map_err(|error| operation.error(format!("X11 blocking task failed: {error}")))?
        }
    }
}

impl Drop for X11Backend {
    fn drop(&mut self) {
        self.event_stop.store(true, Ordering::Release);
        if let Some(thread) = self.event_thread.take() {
            let _ = thread.join();
        }
    }
}

#[derive(Clone, Copy)]
enum Operation {
    Capture,
    Input,
}

impl Operation {
    fn error(self, message: String) -> BackendError {
        match self {
            Self::Capture => BackendError::Capture(message),
            Self::Input => BackendError::Input(message),
        }
    }
}

#[async_trait]
impl DesktopBackend for X11Backend {
    async fn capture(&self) -> Result<Frame, BackendError> {
        self.blocking(Operation::Capture, |state| {
            let started = Instant::now();
            let image = state.capture.capture(&state.conn, state.screen.root)?;
            Ok(Frame {
                image: Arc::new(image),
                capture_time: started.elapsed(),
            })
        })
        .await
    }

    async fn screen_size(&self) -> Result<ScreenSize, BackendError> {
        Ok(self.size)
    }

    async fn active_window(&self) -> Result<Option<WindowInfo>, BackendError> {
        self.blocking(Operation::Input, |state| {
            window::active_window(&state.conn, state.screen.root)
        })
        .await
    }

    async fn move_pointer(&self, to: NormPoint) -> Result<(), BackendError> {
        let size = self.size;
        self.blocking(Operation::Input, move |state| {
            input::move_pointer(&state.conn, state.screen.root, size, to)
        })
        .await
    }

    async fn click(
        &self,
        at: NormPoint,
        button: MouseButton,
        count: u8,
    ) -> Result<(), BackendError> {
        let size = self.size;
        self.blocking(Operation::Input, move |state| {
            input::click(&state.conn, state.screen.root, size, at, button, count)
        })
        .await
    }

    async fn type_text(&self, text: &str) -> Result<(), BackendError> {
        let text = text.to_owned();
        self.blocking(Operation::Input, move |state| {
            input::type_text(&state.conn, state.screen.root, &text)
        })
        .await
    }

    async fn press(&self, combo: &KeyCombo) -> Result<(), BackendError> {
        let combo = combo.clone();
        self.blocking(Operation::Input, move |state| {
            input::press(&state.conn, state.screen.root, &combo)
        })
        .await
    }

    async fn scroll(&self, at: NormPoint, dx: i32, dy: i32) -> Result<(), BackendError> {
        let size = self.size;
        self.blocking(Operation::Input, move |state| {
            input::scroll(&state.conn, state.screen.root, size, at, dx, dy)
        })
        .await
    }

    fn takeover_events(&self) -> broadcast::Receiver<TakeoverEvent> {
        self.events.subscribe()
    }
}
