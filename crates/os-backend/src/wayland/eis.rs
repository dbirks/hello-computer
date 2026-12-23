//! libei sender setup and device negotiation.

use std::{
    collections::HashMap,
    fs::File,
    io::Read as _,
    os::{fd::OwnedFd, unix::net::UnixStream},
    time::{Duration, Instant},
};

use agent_types::BackendError;
use futures_util::StreamExt as _;
use reis::{
    Interface as _, PendingRequestResult, ei,
    tokio::{EiEventStream, ei_handshake},
};
use tokio::time::timeout;

use super::keymap::Keymap;

pub struct EisSession {
    _context: ei::Context,
    events: EiEventStream,
    pub(super) devices: Vec<DeviceEntry>,
    pending_seats: HashMap<ei::Seat, SeatData>,
    pending_devices: HashMap<ei::Device, DeviceData>,
    last_serial: u32,
    sequence: u32,
}

#[derive(Default)]
struct SeatData {
    capabilities: u64,
}

#[derive(Default)]
struct DeviceData {
    interfaces: HashMap<String, reis::Object>,
    keymap: Option<Keymap>,
}

pub(super) struct DeviceEntry {
    pub(super) device: ei::Device,
    interfaces: HashMap<String, reis::Object>,
    pub(super) keymap: Option<Keymap>,
    resumed: bool,
    emulating: bool,
}

impl DeviceEntry {
    pub(super) fn interface<T: reis::Interface>(&self) -> Option<T> {
        self.interfaces.get(T::NAME)?.clone().downcast()
    }

    fn has_input(&self) -> bool {
        self.interface::<ei::PointerAbsolute>().is_some()
            || self.interface::<ei::Keyboard>().is_some()
            || self.interface::<ei::Scroll>().is_some()
            || self.interface::<ei::Button>().is_some()
            || self.interface::<ei::Text>().is_some()
    }
}

impl EisSession {
    pub async fn connect(fd: OwnedFd) -> Result<Self, BackendError> {
        let socket = UnixStream::from(fd);
        let context =
            ei::Context::new(socket).map_err(|error| input_error("EIS context creation", error))?;
        let mut events = EiEventStream::new(context.clone())
            .map_err(|error| input_error("EIS event stream creation", error))?;
        let response = ei_handshake(
            &mut events,
            "hello-computer",
            ei::handshake::ContextType::Sender,
        )
        .await
        .map_err(|error| input_error("EIS handshake", error))?;
        let mut session = Self {
            _context: context,
            events,
            devices: Vec::new(),
            pending_seats: HashMap::new(),
            pending_devices: HashMap::new(),
            last_serial: response.serial,
            sequence: 0,
        };
        session.negotiate().await?;
        Ok(session)
    }

    async fn negotiate(&mut self) -> Result<(), BackendError> {
        let mut quiet = false;
        while !quiet {
            let ready = self
                .devices
                .iter()
                .any(|entry| entry.resumed && entry.emulating && entry.has_input());
            let wait = if ready {
                Duration::from_millis(250)
            } else {
                Duration::from_secs(3)
            };
            match timeout(wait, self.events.next()).await {
                Ok(Some(result)) => {
                    if let Some(event) = decode_event(result)? {
                        self.handle_event(event)?;
                    }
                }
                Ok(None) => {
                    return Err(BackendError::Input(
                        "EIS negotiation ended before an input device was resumed".into(),
                    ));
                }
                Err(_) if !ready => {
                    return Err(BackendError::Input(
                        "EIS negotiation timed out waiting for a resumed input device".into(),
                    ));
                }
                Err(_) => quiet = true,
            }
        }
        if !self
            .devices
            .iter()
            .any(|entry| entry.resumed && entry.emulating && entry.has_input())
        {
            return Err(BackendError::Input(
                "EIS negotiation did not provide a usable input device".into(),
            ));
        }
        Ok(())
    }

    fn handle_event(&mut self, event: ei::Event) -> Result<(), BackendError> {
        match event {
            ei::Event::Connection(_, event) => match event {
                ei::connection::Event::Seat { seat } => {
                    self.pending_seats.insert(seat, SeatData::default());
                }
                ei::connection::Event::Ping { ping } => {
                    ping.done(0);
                    self.flush()?;
                }
                ei::connection::Event::Disconnected {
                    last_serial,
                    reason,
                    explanation,
                } => {
                    self.last_serial = last_serial;
                    return Err(BackendError::Input(format!(
                        "EIS disconnected: {reason:?}: {explanation:?}"
                    )));
                }
                ei::connection::Event::InvalidObject { last_serial, .. } => {
                    self.last_serial = last_serial;
                }
                _ => {}
            },
            ei::Event::Seat(seat, event) => self.handle_seat(seat, event)?,
            ei::Event::Device(device, event) => self.handle_device(device, event)?,
            ei::Event::Keyboard(keyboard, ei::keyboard::Event::Keymap { size, keymap, .. }) => {
                self.handle_keymap(keyboard, keymap, size);
            }
            _ => {}
        }
        Ok(())
    }

    fn handle_seat(&mut self, seat: ei::Seat, event: ei::seat::Event) -> Result<(), BackendError> {
        match event {
            ei::seat::Event::Destroyed { serial } => {
                self.last_serial = serial;
                self.pending_seats.remove(&seat);
            }
            ei::seat::Event::Capability { mask, interface } => {
                if wanted_interface(&interface) {
                    self.pending_seats.entry(seat).or_default().capabilities |= mask;
                }
            }
            ei::seat::Event::Done => {
                if let Some(data) = self.pending_seats.get(&seat)
                    && data.capabilities != 0
                {
                    seat.bind(data.capabilities);
                    self.flush()?;
                }
            }
            ei::seat::Event::Device { device } => {
                self.pending_devices.insert(device, DeviceData::default());
            }
            _ => {}
        }
        Ok(())
    }

    fn handle_device(
        &mut self,
        device: ei::Device,
        event: ei::device::Event,
    ) -> Result<(), BackendError> {
        match event {
            ei::device::Event::Destroyed { serial } => {
                self.last_serial = serial;
                self.pending_devices.remove(&device);
                self.devices.retain(|entry| entry.device != device);
            }
            ei::device::Event::Interface { object } => {
                if let Some(data) = self.pending_devices.get_mut(&device) {
                    data.interfaces
                        .insert(object.interface().to_owned(), object);
                }
            }
            ei::device::Event::Done => {
                if let Some(data) = self.pending_devices.remove(&device) {
                    if device.version() >= 3 {
                        device.ready();
                    }
                    self.devices.push(DeviceEntry {
                        device,
                        interfaces: data.interfaces,
                        keymap: data.keymap,
                        resumed: false,
                        emulating: false,
                    });
                    self.flush()?;
                }
            }
            ei::device::Event::Resumed { serial } => {
                self.last_serial = serial;
                let sequence = self.sequence;
                if let Some(entry) = self.devices.iter_mut().find(|entry| entry.device == device) {
                    entry.resumed = true;
                    if !entry.emulating {
                        entry.device.start_emulating(serial, sequence);
                        entry.emulating = true;
                        self.sequence = self.sequence.wrapping_add(1);
                    }
                }
                self.flush()?;
            }
            ei::device::Event::Paused { serial } => {
                self.last_serial = serial;
                if let Some(entry) = self.devices.iter_mut().find(|entry| entry.device == device) {
                    entry.resumed = false;
                    entry.emulating = false;
                }
            }
            ei::device::Event::StartEmulating { serial, .. }
            | ei::device::Event::StopEmulating { serial }
            | ei::device::Event::Frame { serial, .. } => {
                self.last_serial = serial;
            }
            _ => {}
        }
        Ok(())
    }

    fn handle_keymap(&mut self, keyboard: ei::Keyboard, fd: OwnedFd, size: u32) {
        let keyboard = keyboard.as_object();
        let keymap = read_keymap(fd, size);
        if let Some(data) = self
            .pending_devices
            .values_mut()
            .find(|data| data.interfaces.values().any(|object| object == keyboard))
        {
            data.keymap = keymap;
        }
    }

    pub(super) async fn pump(&mut self) -> Result<(), BackendError> {
        match timeout(Duration::from_millis(1), self.events.next()).await {
            Ok(Some(result)) => {
                if let Some(event) = decode_event(result)? {
                    self.handle_event(event)?;
                }
            }
            Ok(None) => return Err(BackendError::Input("EIS event stream ended".into())),
            Err(_) => {}
        }
        Ok(())
    }

    fn flush(&self) -> Result<(), BackendError> {
        self._context
            .flush()
            .map_err(|error| input_error("EIS flush", error))
    }

    pub(super) fn frame(&self, index: usize) -> Result<(), BackendError> {
        let entry = self
            .devices
            .get(index)
            .ok_or_else(|| BackendError::Input("EIS device index is invalid".into()))?;
        if !entry.emulating {
            return Err(BackendError::Input("EIS device is not emulating".into()));
        }
        let timestamp = monotonic_micros()?;
        entry.device.frame(self.last_serial, timestamp);
        self.flush()
    }

    pub(super) fn send_key(
        &self,
        index: usize,
        keycode: u32,
        pressed: bool,
    ) -> Result<(), BackendError> {
        let entry = self
            .devices
            .get(index)
            .ok_or_else(|| BackendError::Input("EIS device index is invalid".into()))?;
        let keyboard = entry
            .interface::<ei::Keyboard>()
            .ok_or_else(|| BackendError::Input("EIS keyboard interface disappeared".into()))?;
        let state = if pressed {
            ei::keyboard::KeyState::Press
        } else {
            ei::keyboard::KeyState::Released
        };
        keyboard.key(keycode, state);
        self.frame(index)
    }
}

fn wanted_interface(interface: &str) -> bool {
    interface == ei::PointerAbsolute::NAME
        || interface == ei::Keyboard::NAME
        || interface == ei::Scroll::NAME
        || interface == ei::Button::NAME
        || interface == ei::Text::NAME
}

fn decode_event(
    result: std::io::Result<PendingRequestResult<ei::Event>>,
) -> Result<Option<ei::Event>, BackendError> {
    match result {
        Ok(PendingRequestResult::Request(event)) => Ok(Some(event)),
        Ok(PendingRequestResult::InvalidObject(_)) => Ok(None),
        Ok(PendingRequestResult::ParseError(error)) => Err(BackendError::Input(format!(
            "could not decode EIS event: {error:?}"
        ))),
        Err(error) => Err(input_error("EIS event read", error)),
    }
}

fn read_keymap(fd: OwnedFd, size: u32) -> Option<Keymap> {
    let file = File::from(fd);
    let mut bytes = Vec::new();
    file.take(u64::from(size)).read_to_end(&mut bytes).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    let map = Keymap::parse(text.trim_end_matches('\0'));
    if map.is_empty() {
        tracing::debug!("EIS keymap contained no readable key symbols");
        None
    } else {
        Some(map)
    }
}

static MONOTONIC_BASELINE: std::sync::OnceLock<(i64, Instant)> = std::sync::OnceLock::new();

/// Publish the first PipeWire monotonic reading. `Instant` uses the same
/// monotonic clock on Linux, so later readings need no platform FFI.
pub(super) fn publish_monotonic(nanoseconds: i64) {
    let _ = MONOTONIC_BASELINE.set((nanoseconds, Instant::now()));
}

fn monotonic_micros() -> Result<u64, BackendError> {
    let Some((nanoseconds, started)) = MONOTONIC_BASELINE.get() else {
        return Err(BackendError::Input(
            "EIS monotonic clock has not been initialized by PipeWire".into(),
        ));
    };
    let nanoseconds = u64::try_from(*nanoseconds).map_err(|_| {
        BackendError::Input("PipeWire returned a negative monotonic timestamp".into())
    })?;
    let elapsed = u64::try_from(started.elapsed().as_nanos()).unwrap_or(u64::MAX);
    Ok(nanoseconds.saturating_add(elapsed) / 1_000)
}

fn input_error(step: &str, error: impl std::fmt::Display) -> BackendError {
    BackendError::Input(format!("{step}: {error}"))
}
