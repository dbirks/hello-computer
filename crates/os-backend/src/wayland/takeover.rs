//! Optional physical-input takeover and global stop shortcut.
//!
//! Input monitoring never logs key codes or key events, at any log level.
//! Device paths and I/O errors are the only input-related values logged.

use std::{
    fmt,
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

use agent_types::TakeoverEvent;
use evdev::{AbsoluteAxisCode, Device, EventSummary, KeyCode, RelativeAxisCode};
use futures_util::StreamExt as _;
use tokio::sync::{Notify, broadcast};

use ashpd::desktop::global_shortcuts::{GlobalShortcuts, NewShortcut};

use super::touch::{Timing, TouchState};

#[derive(Clone)]
pub struct Takeover {
    inner: Arc<TakeoverInner>,
}

/// State shared with tasks without giving those tasks ownership of their
/// join handles. This lets `TakeoverInner::drop` abort every task cleanly.
struct TakeoverControl {
    sender: broadcast::Sender<TakeoverEvent>,
    stop: AtomicBool,
    stop_notify: Notify,
    shortcut_ready: AtomicBool,
    shortcut_finished: AtomicBool,
    evdev_count: AtomicUsize,
    logged_unavailable: AtomicBool,
    timing: Mutex<Timing>,
}

struct TakeoverInner {
    control: Arc<TakeoverControl>,
    started: AtomicBool,
    tasks: Mutex<Vec<tokio::task::JoinHandle<()>>>,
    shortcut: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

impl fmt::Debug for Takeover {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Takeover")
            .field(
                "evdev_devices",
                &self.inner.control.evdev_count.load(Ordering::Relaxed),
            )
            .finish_non_exhaustive()
    }
}

impl Takeover {
    #[must_use]
    pub fn new(sender: broadcast::Sender<TakeoverEvent>) -> Self {
        let control = Arc::new(TakeoverControl {
            sender,
            stop: AtomicBool::new(false),
            stop_notify: Notify::new(),
            shortcut_ready: AtomicBool::new(false),
            shortcut_finished: AtomicBool::new(false),
            evdev_count: AtomicUsize::new(0),
            logged_unavailable: AtomicBool::new(false),
            timing: Mutex::new(Timing::default()),
        });
        Self {
            inner: Arc::new(TakeoverInner {
                control,
                started: AtomicBool::new(false),
                tasks: Mutex::new(Vec::new()),
                shortcut: Mutex::new(None),
            }),
        }
    }

    /// Start monitoring on the backend runtime. Shortcut registration is
    /// spawned as another task, so a consent dialog cannot delay `connect`.
    pub fn start(&self) {
        if self.inner.started.swap(true, Ordering::AcqRel) {
            return;
        }
        self.start_evdev();
        self.start_global_shortcuts();
    }

    fn start_evdev(&self) {
        let entries = match std::fs::read_dir("/dev/input") {
            Ok(entries) => entries,
            Err(error) => {
                tracing::debug!(%error, "no /dev/input directory; evdev takeover is unavailable");
                return;
            }
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !is_event_path(&path) {
                continue;
            }
            let device = match Device::open(&path) {
                Ok(device) => device,
                Err(error) => {
                    tracing::debug!(path = %path.display(), %error, "could not read evdev device");
                    continue;
                }
            };
            if is_virtual_device(device.name()) {
                tracing::debug!(path = %path.display(), "ignoring virtual evdev device");
                continue;
            }
            let events = match device.into_event_stream() {
                Ok(events) => events,
                Err(error) => {
                    tracing::debug!(path = %path.display(), %error, "could not create evdev event stream");
                    continue;
                }
            };
            let control = Arc::clone(&self.inner.control);
            let task = tokio::spawn(evdev_loop(events, control));
            self.inner
                .control
                .evdev_count
                .fetch_add(1, Ordering::Relaxed);
            self.inner
                .tasks
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .push(task);
        }
    }

    fn start_global_shortcuts(&self) {
        let control = Arc::clone(&self.inner.control);
        let task = tokio::spawn(async move { run_global_shortcuts(control).await });
        *self
            .inner
            .shortcut
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = Some(task);
    }
}

impl TakeoverControl {
    fn log_if_unavailable(&self) {
        let no_evdev = self.evdev_count.load(Ordering::Relaxed) == 0;
        let no_shortcut = self.shortcut_finished.load(Ordering::Acquire)
            && !self.shortcut_ready.load(Ordering::Acquire);
        if no_evdev && no_shortcut && !self.logged_unavailable.swap(true, Ordering::AcqRel) {
            tracing::info!(
                "no Wayland takeover source is available; continuing without global input monitoring"
            );
        }
    }
}

async fn run_global_shortcuts(control: Arc<TakeoverControl>) {
    let result = async {
        let shortcuts = GlobalShortcuts::new()
            .await
            .map_err(|error| format!("GlobalShortcuts portal unavailable: {error}"))?;
        let session = shortcuts
            .create_session(Default::default())
            .await
            .map_err(|error| format!("could not create GlobalShortcuts session: {error}"))?;
        let shortcut = NewShortcut::new("stop", "Stop the running agent")
            .preferred_trigger("<Primary><Shift>Escape");
        shortcuts
            .bind_shortcuts(&session, &[shortcut], None, Default::default())
            .await
            .and_then(|request| request.response())
            .map_err(|error| format!("could not bind global stop shortcut: {error}"))?;
        let mut activated = shortcuts
            .receive_activated()
            .await
            .map_err(|error| format!("could not subscribe to global shortcuts: {error}"))?;
        control.shortcut_ready.store(true, Ordering::Release);
        tracing::debug!("registered global stop shortcut");
        while let Some(event) = activated.next().await {
            if event.shortcut_id() == "stop" {
                let _ = control.sender.send(TakeoverEvent::DoubleEscape);
            }
        }
        Ok::<(), String>(())
    }
    .await;
    control.shortcut_ready.store(false, Ordering::Release);
    control.shortcut_finished.store(true, Ordering::Release);
    if let Err(error) = result {
        tracing::debug!(%error, "global stop shortcut is unavailable");
    }
    control.log_if_unavailable();
}

impl Drop for TakeoverInner {
    fn drop(&mut self) {
        self.control.stop.store(true, Ordering::Release);
        self.control.stop_notify.notify_waiters();
        if let Some(task) = self
            .shortcut
            .get_mut()
            .unwrap_or_else(|error| error.into_inner())
            .take()
        {
            task.abort();
        }
        for task in self
            .tasks
            .get_mut()
            .unwrap_or_else(|error| error.into_inner())
            .drain(..)
        {
            task.abort();
        }
    }
}

fn is_event_path(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.starts_with("event"))
}

fn is_virtual_device(name: Option<&str>) -> bool {
    name.is_some_and(|name| {
        let name = name.to_ascii_lowercase();
        name.contains("virtual")
            || name.contains("uinput")
            || name.contains("hello-computer")
            || name.contains("libei")
            || name.contains("eis")
    })
}

async fn evdev_loop(mut events: evdev::EventStream, control: Arc<TakeoverControl>) {
    let touch_capable = is_touch_device(events.device());
    let mut touch = TouchState::new(touch_capable);
    let started = std::time::Instant::now();
    loop {
        if control.stop.load(Ordering::Acquire) {
            break;
        }
        let event = tokio::select! {
            event = events.next_event() => event,
            _ = control.stop_notify.notified() => break,
        };
        match event {
            Ok(event) => handle_event(event, &control, started.elapsed(), &mut touch),
            Err(error) => {
                tracing::debug!(%error, "evdev takeover event stream stopped");
                break;
            }
        }
    }
}

fn handle_event(
    event: evdev::InputEvent,
    control: &TakeoverControl,
    now: std::time::Duration,
    touch: &mut TouchState,
) {
    match event.destructure() {
        EventSummary::Key(_, KeyCode::KEY_ESC, 1) => {
            let double = control
                .timing
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .escape(now);
            if double {
                let _ = control.sender.send(TakeoverEvent::DoubleEscape);
            }
        }
        EventSummary::Key(_, KeyCode::BTN_TOOL_FINGER, pressed) => {
            touch.contact(pressed != 0);
        }
        EventSummary::RelativeAxis(_, RelativeAxisCode::REL_X | RelativeAxisCode::REL_Y, value)
            if value != 0 =>
        {
            pointer_event(control, now);
        }
        EventSummary::AbsoluteAxis(_, code, value) if touch.absolute(code, value) => {
            pointer_event(control, now);
        }
        _ => {}
    }
}

fn is_touch_device(device: &Device) -> bool {
    device
        .supported_keys()
        .is_some_and(|keys| keys.contains(KeyCode::BTN_TOOL_FINGER))
        || device.supported_absolute_axes().is_some_and(|axes| {
            axes.contains(AbsoluteAxisCode::ABS_MT_POSITION_X)
                || axes.contains(AbsoluteAxisCode::ABS_MT_POSITION_Y)
                || axes.contains(AbsoluteAxisCode::ABS_MT_TRACKING_ID)
        })
}

fn pointer_event(control: &TakeoverControl, now: std::time::Duration) {
    let moved = control
        .timing
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .pointer(now);
    if moved {
        let _ = control.sender.send(TakeoverEvent::PointerMoved);
    }
}
