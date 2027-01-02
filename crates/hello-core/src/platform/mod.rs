//! Cross-platform OS abstraction traits.
//!
//! Linux is implemented first (`linux/`). Windows (`windows/`) and macOS (`macos/`)
//! plug directly into these traits with zero changes to `core/`.

pub mod linux;
pub mod macos;
pub mod windows;

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::core::skycua::AtomicAction;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct MonitorGeometry {
    pub origin_x: i32,
    pub origin_y: i32,
    pub width: u32,
    pub height: u32,
    pub scale_factor: f64,
}

impl MonitorGeometry {
    /// Converts normalized `[0.0, 1.0]` SkyCUA coordinates to absolute physical pixels.
    pub fn normalized_to_physical(&self, nx: f32, ny: f32) -> (i32, i32) {
        let nx = nx.clamp(0.0, 1.0);
        let ny = ny.clamp(0.0, 1.0);
        let max_x = self.width.saturating_sub(1) as f32;
        let max_y = self.height.saturating_sub(1) as f32;
        let px = self.origin_x + (nx * self.width as f32).round().min(max_x) as i32;
        let py = self.origin_y + (ny * self.height as f32).round().min(max_y) as i32;
        (px, py)
    }

    /// Converts normalized `[0.0, 1.0]` coordinates to logical pixels for HiDPI-scaled actuators.
    pub fn normalized_to_logical(&self, nx: f32, ny: f32) -> (i32, i32) {
        let (px, py) = self.normalized_to_physical(nx, ny);
        let scale = if self.scale_factor > 0.0 && self.scale_factor.is_finite() {
            self.scale_factor
        } else {
            1.0
        };
        (
            (f64::from(px) / scale).round() as i32,
            (f64::from(py) / scale).round() as i32,
        )
    }
}

#[derive(Debug, Clone)]
pub struct CapturedFrame {
    pub png_bytes: Vec<u8>,
    pub luma_thumb: Vec<u8>, // e.g., 160x90 grayscale for fast stall diffing
    pub geometry: MonitorGeometry,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct PlatformCapabilities {
    pub native_capture_exclusion: bool,
    pub fullscreen_click_through_overlay: bool,
    pub global_takeover_hook: bool,
    pub display_server: &'static str, // "x11" | "wayland" | "macos" | "windows"
}

pub trait ScreenCapture: Send + Sync {
    fn capture_active_monitor(&mut self) -> Result<CapturedFrame>;
}

pub trait InputActuator: Send + Sync {
    fn execute(&mut self, action: &AtomicAction, geom: MonitorGeometry) -> Result<()>;
}

pub trait TakeoverWatcher: Send + Sync {
    /// Inform watcher of a synthetic pointer move so it is NOT misclassified
    /// as human physical takeover.
    fn record_synthetic_pointer(&self, x: i32, y: i32);
    fn start(&mut self) -> Result<()>;
    fn stop(&mut self);
}

pub trait WindowControl: Send + Sync {
    fn hide_for_capture(&self) -> Result<()>;
    fn restore_after_capture(&self) -> Result<()>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_normalized_coords_across_hidpi_and_offset_monitors() {
        let primary = MonitorGeometry {
            origin_x: 0,
            origin_y: 0,
            width: 1920,
            height: 1080,
            scale_factor: 1.0,
        };
        assert_eq!(primary.normalized_to_physical(0.0, 0.0), (0, 0));
        assert_eq!(primary.normalized_to_physical(0.5, 0.5), (960, 540));
        assert_eq!(primary.normalized_to_physical(1.0, 1.0), (1919, 1079));

        let secondary_hidpi = MonitorGeometry {
            origin_x: 1920,
            origin_y: 0,
            width: 3840,
            height: 2160,
            scale_factor: 1.5,
        };
        assert_eq!(
            secondary_hidpi.normalized_to_physical(0.5, 0.5),
            (3840, 1080)
        );
        assert_eq!(secondary_hidpi.normalized_to_logical(0.5, 0.5), (2560, 720));
    }
}
