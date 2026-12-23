//! What the agent needs from a desktop: see the screen, move the mouse, press keys.

use std::{fmt, str::FromStr, sync::Arc, time::Duration};

use async_trait::async_trait;
use image::RgbImage;
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;

use crate::geometry::{NormPoint, ScreenSize};

#[derive(Debug, thiserror::Error)]
pub enum BackendError {
    #[error("could not connect to the desktop: {0}")]
    Connect(String),
    #[error("screen capture failed: {0}")]
    Capture(String),
    #[error("input failed: {0}")]
    Input(String),
    #[error("not supported on this desktop: {0}")]
    Unsupported(&'static str),
}

/// One screenshot. Cheap to clone because the pixels are shared.
#[derive(Debug, Clone)]
pub struct Frame {
    pub image: Arc<RgbImage>,
    /// How long the capture took.
    pub capture_time: Duration,
}

impl Frame {
    #[must_use]
    pub fn size(&self) -> ScreenSize {
        ScreenSize {
            width: self.image.width(),
            height: self.image.height(),
        }
    }
}

/// The focused window. Wayland often can't tell us this, so callers must cope without it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowInfo {
    pub title: String,
    pub class: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MouseButton {
    Left,
    Middle,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Modifier {
    Ctrl,
    Alt,
    Shift,
    Super,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Char(char),
    Enter,
    Escape,
    Tab,
    Backspace,
    Delete,
    Space,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    /// F1 to F12.
    Function(u8),
}

/// A key press with modifiers, written like `ctrl+shift+t`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct KeyCombo {
    pub modifiers: Vec<Modifier>,
    pub key: Key,
}

impl FromStr for KeyCombo {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let mut parts: Vec<&str> = s.split('+').map(str::trim).collect();
        let last = parts.pop().unwrap_or_default();
        let modifiers = parts
            .into_iter()
            .map(parse_modifier)
            .collect::<Result<_, _>>()?;
        Ok(Self {
            modifiers,
            key: parse_key(last)?,
        })
    }
}

fn parse_modifier(s: &str) -> Result<Modifier, String> {
    match s.to_ascii_lowercase().as_str() {
        "ctrl" | "control" => Ok(Modifier::Ctrl),
        "alt" | "option" => Ok(Modifier::Alt),
        "shift" => Ok(Modifier::Shift),
        "super" | "meta" | "cmd" | "win" => Ok(Modifier::Super),
        _ => Err(format!("unknown modifier {s:?}")),
    }
}

fn parse_key(s: &str) -> Result<Key, String> {
    let lower = s.to_ascii_lowercase();
    Ok(match lower.as_str() {
        "enter" | "return" => Key::Enter,
        "esc" | "escape" => Key::Escape,
        "tab" => Key::Tab,
        "backspace" => Key::Backspace,
        "delete" | "del" => Key::Delete,
        "space" => Key::Space,
        "up" | "arrowup" => Key::Up,
        "down" | "arrowdown" => Key::Down,
        "left" | "arrowleft" => Key::Left,
        "right" | "arrowright" => Key::Right,
        "home" => Key::Home,
        "end" => Key::End,
        "pageup" | "page_up" => Key::PageUp,
        "pagedown" | "page_down" => Key::PageDown,
        _ => {
            let mut chars = lower.chars();
            match (chars.next(), chars.as_str()) {
                (Some(c), "") => Key::Char(c),
                (Some('f'), n) => match n.parse() {
                    Ok(n @ 1..=12) => Key::Function(n),
                    _ => return Err(format!("unknown key {s:?}")),
                },
                _ => return Err(format!("unknown key {s:?}")),
            }
        }
    })
}

impl fmt::Display for KeyCombo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for m in &self.modifiers {
            write!(f, "{}+", format!("{m:?}").to_lowercase())?;
        }
        match self.key {
            Key::Char(c) => write!(f, "{c}"),
            Key::Function(n) => write!(f, "f{n}"),
            other => write!(f, "{}", format!("{other:?}").to_lowercase()),
        }
    }
}

impl TryFrom<String> for KeyCombo {
    type Error = String;
    fn try_from(s: String) -> Result<Self, Self::Error> {
        s.parse()
    }
}

impl From<KeyCombo> for String {
    fn from(k: KeyCombo) -> Self {
        k.to_string()
    }
}

/// The person at the keyboard wants control back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TakeoverEvent {
    /// Escape pressed twice quickly. Stop the run.
    DoubleEscape,
    /// The physical mouse moved. Pause the run.
    PointerMoved,
}

/// A desktop the agent can see and control.
#[async_trait]
pub trait DesktopBackend: Send + Sync {
    async fn capture(&self) -> Result<Frame, BackendError>;
    async fn screen_size(&self) -> Result<ScreenSize, BackendError>;
    /// `None` when the desktop doesn't say which window is focused.
    async fn active_window(&self) -> Result<Option<WindowInfo>, BackendError>;
    async fn move_pointer(&self, to: NormPoint) -> Result<(), BackendError>;
    /// Moves to `at` and clicks `count` times.
    async fn click(
        &self,
        at: NormPoint,
        button: MouseButton,
        count: u8,
    ) -> Result<(), BackendError>;
    async fn type_text(&self, text: &str) -> Result<(), BackendError>;
    async fn press(&self, combo: &KeyCombo) -> Result<(), BackendError>;
    /// Scrolls by wheel notches with the pointer at `at`. Positive `dy` scrolls down.
    async fn scroll(&self, at: NormPoint, dx: i32, dy: i32) -> Result<(), BackendError>;
    /// Physical input from the user. Input sent by this backend must not appear here.
    fn takeover_events(&self) -> broadcast::Receiver<TakeoverEvent>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_combos_round_trip() {
        for s in ["ctrl+shift+t", "enter", "alt+f4", "pageup", "a"] {
            assert_eq!(s.parse::<KeyCombo>().unwrap().to_string(), s);
        }
    }

    #[test]
    fn unknown_keys_are_rejected() {
        for s in ["", "hyper+a", "f13", "ctrl+banana"] {
            assert!(s.parse::<KeyCombo>().is_err(), "{s:?} should not parse");
        }
    }
}
