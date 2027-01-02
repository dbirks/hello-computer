//! Linux platform backends and headless window-control fallback.

pub mod wayland;
pub mod x11;

pub use wayland::*;
pub use x11::*;

use crate::platform::WindowControl;

/// No-op window control for headless CLI runs and tests without a desktop shell.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoopWindowControl;

impl NoopWindowControl {
    pub fn new() -> Self {
        Self
    }
}

impl WindowControl for NoopWindowControl {
    fn hide_for_capture(&self) -> anyhow::Result<()> {
        Ok(())
    }

    fn restore_after_capture(&self) -> anyhow::Result<()> {
        Ok(())
    }
}
