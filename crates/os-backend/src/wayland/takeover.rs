//! Optional physical-input takeover and global stop shortcut.

use std::{
    fmt,
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread::JoinHandle,
    time::Duration,
};

use agent_types::TakeoverEvent;
use evdev::{Device, EventSummary, KeyCode, RelativeAxisCode};
use futures_util::StreamExt as _;
use tokio::sync::broadcast;

use ashpd::desktop::global_shortcuts::{GlobalShortcuts, NewShortcut};

const DOUBLE_ESCAPE_WINDOW: Duration = Duration::from_millis(400);
const POINTER_INTERVAL: Duration = Duration::from_millis(500);

#[derive(Clone)]
pub struct Takeover {
    inner: Arc<TakeoverInner>,
}

struct TakeoverInner {
    sender: broadcast::Sender<TakeoverEvent>,
    stop: AtomicBool,
    threads: Mutex<Vec<JoinHandle<()>>>,
    shortcut: Mutex<Option<tokio::task::JoinHandle<()>>>,
    evdev_count: AtomicUsize,
    logged_unavailable: AtomicBool,
    timing: Mutex<Timing>,
}

impl fmt::Debug for Takeover {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Takeover")
            .field(
                "evdev_devices",
                &self.inner.evdev_count.load(Ordering::Relaxed),
            )
            .finish_non_exhaustive()
    }
}

impl Takeover {
    #[must_use]
    pub fn new(sender: broadcast::Sender<TakeoverEvent>) -> Self {
        let takeover = Self {
            inner: Arc::new(TakeoverInner {
                sender,
                stop: AtomicBool::new(false),
                threads: Mutex::new(Vec::new()),
                shortcut: Mutex::new(None),
                evdev_count: AtomicUsize::new(0),
                logged_unavailable: AtomicBool::new(false),
                timing: Mutex::new(Timing::default()),
            }),
        };
        takeover.start_evdev();
        takeover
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
            if let Err(error) = device.set_nonblocking(true) {
                tracing::debug!(path = %path.display(), %error, "could not make evdev device nonblocking");
                continue;
            }
            if is_virtual_device(device.name()) {
                tracing::debug!(path = %path.display(), "ignoring virtual evdev device");
                continue;
            }
            let inner = Arc::clone(&self.inner);
            match std::thread::Builder::new()
                .name(format!("wayland-takeover-{}", path.display()))
                .spawn(move || evdev_loop(device, inner))
            {
                Ok(thread) => {
                    self.inner.evdev_count.fetch_add(1, Ordering::Relaxed);
                    self.inner
                        .threads
                        .lock()
                        .unwrap_or_else(|error| error.into_inner())
                        .push(thread);
                }
                Err(error) => {
                    tracing::debug!(path = %path.display(), %error, "could not start evdev reader");
                }
            }
        }
    }

    /// Register a global stop shortcut when the portal implements it. Failure
    /// is intentionally non-fatal: evdev may still provide takeover events.
    pub async fn start_global_shortcuts(&self) {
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
            let sender = self.inner.sender.clone();
            Ok::<_, String>(tokio::spawn(async move {
                let _session = session;
                let _shortcuts = shortcuts;
                while let Some(event) = activated.next().await {
                    if event.shortcut_id() == "stop" {
                        let _ = sender.send(TakeoverEvent::DoubleEscape);
                    }
                }
            }))
        }
        .await;
        match result {
            Ok(task) => {
                *self
                    .inner
                    .shortcut
                    .lock()
                    .unwrap_or_else(|error| error.into_inner()) = Some(task);
                tracing::debug!("registered global stop shortcut");
            }
            Err(error) => {
                tracing::debug!(%error, "global stop shortcut is unavailable");
            }
        }
        self.log_if_unavailable();
    }

    fn log_if_unavailable(&self) {
        let no_evdev = self.inner.evdev_count.load(Ordering::Relaxed) == 0;
        let no_shortcut = self
            .inner
            .shortcut
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .is_none();
        if no_evdev && no_shortcut && !self.inner.logged_unavailable.swap(true, Ordering::AcqRel) {
            tracing::info!(
                "no Wayland takeover source is available; continuing without global input monitoring"
            );
        }
    }
}

impl Drop for TakeoverInner {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(task) = self
            .shortcut
            .get_mut()
            .unwrap_or_else(|error| error.into_inner())
            .take()
        {
            task.abort();
        }
        for thread in self
            .threads
            .get_mut()
            .unwrap_or_else(|error| error.into_inner())
            .drain(..)
        {
            let _ = thread.join();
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

fn evdev_loop(mut device: Device, inner: Arc<TakeoverInner>) {
    let started = std::time::Instant::now();
    while !inner.stop.load(Ordering::Acquire) {
        match device.fetch_events() {
            Ok(events) => {
                for event in events {
                    handle_event(event, &inner, started.elapsed());
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(error) => {
                tracing::debug!(%error, "evdev takeover reader stopped");
                break;
            }
        }
    }
}

fn handle_event(event: evdev::InputEvent, inner: &TakeoverInner, now: Duration) {
    match event.destructure() {
        EventSummary::Key(_, KeyCode::KEY_ESC, 1) => {
            let double = inner
                .timing
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .escape(now);
            if double {
                let _ = inner.sender.send(TakeoverEvent::DoubleEscape);
            }
        }
        EventSummary::RelativeAxis(_, RelativeAxisCode::REL_X | RelativeAxisCode::REL_Y, value)
            if value != 0 =>
        {
            let moved = inner
                .timing
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .pointer(now);
            if moved {
                let _ = inner.sender.send(TakeoverEvent::PointerMoved);
            }
        }
        _ => {}
    }
}

#[derive(Default)]
struct Timing {
    last_escape: Option<Duration>,
    last_pointer: Option<Duration>,
}

impl Timing {
    fn escape(&mut self, now: Duration) -> bool {
        let double = self.last_escape.is_some_and(|last| {
            now.checked_sub(last)
                .is_some_and(|elapsed| elapsed <= DOUBLE_ESCAPE_WINDOW)
        });
        self.last_escape = if double { None } else { Some(now) };
        double
    }

    fn pointer(&mut self, now: Duration) -> bool {
        let send = self.last_pointer.is_none_or(|last| {
            now.checked_sub(last)
                .is_none_or(|elapsed| elapsed >= POINTER_INTERVAL)
        });
        if send {
            self.last_pointer = Some(now);
        }
        send
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn double_escape_uses_400ms_window() {
        let mut timing = Timing::default();
        assert!(!timing.escape(Duration::from_millis(1_000)));
        assert!(timing.escape(Duration::from_millis(1_400)));
        assert!(!timing.escape(Duration::from_millis(1_500)));
    }

    #[test]
    fn pointer_is_rate_limited() {
        let mut timing = Timing::default();
        assert!(timing.pointer(Duration::from_millis(0)));
        assert!(!timing.pointer(Duration::from_millis(499)));
        assert!(timing.pointer(Duration::from_millis(500)));
    }
}
