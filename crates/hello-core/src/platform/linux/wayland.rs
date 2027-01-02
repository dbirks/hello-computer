//! Wayland capability detection and a dependency-free portal scaffold.
//!
//! Physical Wayland capture and input will use an `ashpd` ScreenCast and
//! RemoteDesktop session. A future implementation should select sources on that
//! session, start RemoteDesktop, and persist/reuse its restore token. Keeping the
//! scaffold here avoids adding a portal runtime dependency to headless builds.

use std::env;

use anyhow::{bail, Result};

use crate::core::skycua::AtomicAction;
use crate::platform::{
    CapturedFrame, InputActuator, MonitorGeometry, PlatformCapabilities, ScreenCapture,
    TakeoverWatcher,
};

/// Report the Linux display server and the safety-relevant backend capabilities.
pub fn detect_linux_capabilities() -> PlatformCapabilities {
    let session_type = env::var("XDG_SESSION_TYPE")
        .unwrap_or_default()
        .to_ascii_lowercase();
    let has_wayland_display = env::var_os("WAYLAND_DISPLAY").is_some();
    let has_x11_display = env::var_os("DISPLAY").is_some();
    let desktop = env::var("XDG_CURRENT_DESKTOP")
        .unwrap_or_default()
        .to_ascii_lowercase();

    // An explicit session type wins when XWayland also provides DISPLAY. With
    // no session hint, WAYLAND_DISPLAY is the stronger signal.
    let is_wayland = if session_type == "wayland" {
        true
    } else if session_type == "x11" {
        false
    } else {
        has_wayland_display
    };
    let is_x11 = !is_wayland && (has_x11_display || session_type == "x11");
    let display_server = if is_wayland {
        "wayland"
    } else if is_x11 {
        "x11"
    } else {
        // Headless CLI runs have no display to probe; retain the X11 fallback
        // rather than inventing a capability enum value.
        "x11"
    };
    let compositor_supports_click_through =
        desktop.contains("wlroots") || desktop.contains("sway") || desktop.contains("hyprland");

    PlatformCapabilities {
        native_capture_exclusion: false,
        fullscreen_click_through_overlay: !is_wayland || compositor_supports_click_through,
        global_takeover_hook: !is_wayland,
        display_server,
    }
}

/// Placeholder for the future ashpd ScreenCast/RemoteDesktop implementation.
#[derive(Debug, Default, Clone, Copy)]
pub struct WaylandPortalPlaceholder;

impl WaylandPortalPlaceholder {
    pub fn new() -> Self {
        Self
    }
}

impl ScreenCapture for WaylandPortalPlaceholder {
    fn capture_active_monitor(&mut self) -> Result<CapturedFrame> {
        bail!("Wayland ScreenCast portal capture is not yet implemented")
    }
}

impl InputActuator for WaylandPortalPlaceholder {
    fn execute(&mut self, _action: &AtomicAction, _geom: MonitorGeometry) -> Result<()> {
        bail!("Wayland RemoteDesktop input is not yet implemented")
    }
}

impl TakeoverWatcher for WaylandPortalPlaceholder {
    fn record_synthetic_pointer(&self, _x: i32, _y: i32) {}

    fn start(&mut self) -> Result<()> {
        bail!("Wayland global takeover watching is not yet implemented")
    }

    fn stop(&mut self) {}
}
