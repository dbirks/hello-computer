//! Compile-time Windows stubs. The real backends will implement the same traits.

use anyhow::{bail, Result};

use crate::core::skycua::AtomicAction;
use crate::platform::{
    CapturedFrame, InputActuator, MonitorGeometry, PlatformCapabilities, ScreenCapture,
    TakeoverWatcher,
};

#[derive(Debug, Default, Clone, Copy)]
pub struct UnsupportedScreenCapture;

impl UnsupportedScreenCapture {
    pub fn new() -> Self {
        Self
    }
}

impl ScreenCapture for UnsupportedScreenCapture {
    fn capture_active_monitor(&mut self) -> Result<CapturedFrame> {
        bail!("Windows screen capture is not yet implemented")
    }
}

#[derive(Debug, Default, Clone, Copy)]
pub struct UnsupportedInputActuator;

impl UnsupportedInputActuator {
    pub fn new() -> Self {
        Self
    }
}

impl InputActuator for UnsupportedInputActuator {
    fn execute(&mut self, _action: &AtomicAction, _geom: MonitorGeometry) -> Result<()> {
        bail!("Windows input actuation is not yet implemented")
    }
}

#[derive(Debug, Default, Clone, Copy)]
pub struct UnsupportedTakeoverWatcher;

impl UnsupportedTakeoverWatcher {
    pub fn new() -> Self {
        Self
    }
}

impl TakeoverWatcher for UnsupportedTakeoverWatcher {
    fn record_synthetic_pointer(&self, _x: i32, _y: i32) {}

    fn start(&mut self) -> Result<()> {
        bail!("Windows takeover watching is not yet implemented")
    }

    fn stop(&mut self) {}
}

pub fn capabilities() -> PlatformCapabilities {
    PlatformCapabilities {
        native_capture_exclusion: false,
        fullscreen_click_through_overlay: false,
        global_takeover_hook: false,
        display_server: "windows",
    }
}
