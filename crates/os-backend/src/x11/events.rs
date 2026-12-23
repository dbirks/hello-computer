use std::{
    collections::HashSet,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use agent_types::{BackendError, TakeoverEvent};
use tokio::sync::broadcast;
use x11rb::{
    connection::Connection as _,
    protocol::{
        Event,
        xinput::{ConnectionExt as _, Device, EventMask, XIEventMask},
    },
    rust_connection::RustConnection,
};

use super::keys::{self, KeyboardMap};

const DOUBLE_ESCAPE_WINDOW: Duration = Duration::from_millis(400);
const POINTER_INTERVAL: Duration = Duration::from_millis(500);

pub(crate) fn start(
    display: Option<&str>,
    sender: broadcast::Sender<TakeoverEvent>,
    stop: Arc<AtomicBool>,
) -> Result<JoinHandle<()>, BackendError> {
    let (conn, screen_index) = RustConnection::connect(display)
        .map_err(|error| BackendError::Connect(error.to_string()))?;
    let root = *conn
        .setup()
        .roots
        .get(screen_index)
        .map(|screen| &screen.root)
        .ok_or_else(|| BackendError::Connect("X11 screen index is missing".into()))?;
    conn.xinput_xi_query_version(2, 0)
        .map_err(|error| BackendError::Connect(error.to_string()))?
        .reply()
        .map_err(|error| BackendError::Connect(error.to_string()))?;
    let ignored = xtest_devices(&conn)?;
    let escape = KeyboardMap::load(&conn)?
        .keycode_for(keys::ESCAPE)
        .ok_or_else(|| BackendError::Connect("Escape key is not mapped".into()))?;
    let masks = [EventMask {
        deviceid: u16::from(Device::ALL_MASTER),
        // Each vector element is one 32-bit mask word, not one event flag.
        mask: vec![
            XIEventMask::RAW_KEY_PRESS | XIEventMask::RAW_BUTTON_PRESS | XIEventMask::RAW_MOTION,
        ],
    }];
    conn.xinput_xi_select_events(root, &masks)
        .map_err(|error| BackendError::Connect(error.to_string()))?
        .check()
        .map_err(|error| BackendError::Connect(error.to_string()))?;
    thread::Builder::new()
        .name("x11-takeover".into())
        .spawn(move || event_loop(conn, root, escape, ignored, sender, stop))
        .map_err(|error| BackendError::Connect(error.to_string()))
}

fn xtest_devices(conn: &RustConnection) -> Result<HashSet<u16>, BackendError> {
    let reply = conn
        .xinput_xi_query_device(Device::ALL)
        .map_err(|error| BackendError::Connect(error.to_string()))?
        .reply()
        .map_err(|error| BackendError::Connect(error.to_string()))?;
    let mut ignored = HashSet::new();
    for device in reply.infos {
        let name = String::from_utf8_lossy(&device.name);
        if name == "Virtual core XTEST pointer"
            || name == "XTEST keyboard"
            || name == "Virtual core XTEST keyboard"
        {
            ignored.insert(device.deviceid);
        }
    }
    Ok(ignored)
}

fn event_loop(
    conn: RustConnection,
    _root: x11rb::protocol::xproto::Window,
    escape: u8,
    ignored: HashSet<u16>,
    sender: broadcast::Sender<TakeoverEvent>,
    stop: Arc<AtomicBool>,
) {
    let mut escapes = EscapeTiming::new(DOUBLE_ESCAPE_WINDOW);
    let mut pointer = PointerTiming::default();
    let started = Instant::now();
    while !stop.load(Ordering::Acquire) {
        match conn.poll_for_event() {
            Ok(Some(event)) => handle_event(
                event,
                escape,
                &ignored,
                &sender,
                &mut escapes,
                &mut pointer,
                started.elapsed(),
            ),
            Ok(None) => thread::sleep(Duration::from_millis(5)),
            Err(error) => {
                tracing::warn!(%error, "X11 takeover connection ended");
                break;
            }
        }
    }
}

fn handle_event(
    event: Event,
    escape: u8,
    ignored: &HashSet<u16>,
    sender: &broadcast::Sender<TakeoverEvent>,
    escapes: &mut EscapeTiming,
    pointer: &mut PointerTiming,
    now: Duration,
) {
    match event {
        Event::XinputRawKeyPress(event) if !ignored.contains(&event.sourceid) => {
            if event.detail == u32::from(escape) && escapes.press(now) {
                let _ = sender.send(TakeoverEvent::DoubleEscape);
            }
        }
        Event::XinputRawButtonPress(event) if !ignored.contains(&event.sourceid) => {
            pointer.pointer_moved(now, sender);
        }
        Event::XinputRawMotion(event) if !ignored.contains(&event.sourceid) => {
            pointer.pointer_moved(now, sender);
        }
        _ => {}
    }
}

struct EscapeTiming {
    last: Option<Duration>,
    window: Duration,
}

impl EscapeTiming {
    fn new(window: Duration) -> Self {
        Self { last: None, window }
    }

    fn press(&mut self, now: Duration) -> bool {
        let double = self.last.is_some_and(|last| {
            now.checked_sub(last)
                .is_some_and(|elapsed| elapsed <= self.window)
        });
        self.last = if double { None } else { Some(now) };
        double
    }
}

#[derive(Default)]
struct PointerTiming {
    last: Option<Duration>,
}

impl PointerTiming {
    fn pointer_moved(&mut self, now: Duration, sender: &broadcast::Sender<TakeoverEvent>) {
        let should_send = self.last.is_none_or(|last| {
            now.checked_sub(last)
                .is_none_or(|elapsed| elapsed >= POINTER_INTERVAL)
        });
        if should_send {
            self.last = Some(now);
            let _ = sender.send(TakeoverEvent::PointerMoved);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn double_escape_uses_a_400ms_window() {
        let mut timing = EscapeTiming::new(Duration::from_millis(400));
        assert!(!timing.press(Duration::from_millis(1_000)));
        assert!(timing.press(Duration::from_millis(1_400)));
        assert!(!timing.press(Duration::from_millis(1_500)));
    }

    #[test]
    fn escaped_escape_does_not_accumulate() {
        let mut timing = EscapeTiming::new(Duration::from_millis(400));
        assert!(!timing.press(Duration::from_millis(0)));
        assert!(!timing.press(Duration::from_millis(401)));
        assert!(timing.press(Duration::from_millis(500)));
        assert!(!timing.press(Duration::from_millis(600)));
    }
}
