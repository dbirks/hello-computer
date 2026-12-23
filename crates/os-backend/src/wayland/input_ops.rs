//! High-level pointer, scrolling, and keyboard operations.

use std::time::Duration;

use agent_types::{BackendError, Key, KeyCombo, Modifier, MouseButton, NormPoint};

use super::{
    clipboard::paste_text,
    input::{Input, RemoteControl, ScrollAxis},
    keys::{button_code, key_symbol, modifier_symbol},
    keysym::keysym_for_char,
};

const MOVE_SETTLE: Duration = Duration::from_millis(30);
const CLICK_HOLD: Duration = Duration::from_millis(20);
const DOUBLE_CLICK_GAP: Duration = Duration::from_millis(60);
const SCROLL_GAP: Duration = Duration::from_millis(15);
const KEY_DELAY: Duration = Duration::from_millis(8);

impl Input {
    pub async fn move_pointer(&self, to: NormPoint) -> Result<(), BackendError> {
        let (x, y) = self.logical_point(to);
        let mut eis = self.eis().await?;
        if let Some(session) = eis.as_mut() {
            return session.move_absolute(x, y).await;
        }
        self.ensure_notify_allowed()?;
        drop(eis);
        self.inner.remote.absolute(self.inner.stream, x, y).await
    }

    pub async fn click(
        &self,
        at: NormPoint,
        button: MouseButton,
        count: u8,
    ) -> Result<(), BackendError> {
        self.move_pointer(at).await?;
        if count == 0 {
            return Ok(());
        }
        tokio::time::sleep(MOVE_SETTLE).await;
        let button = button_code(button);
        for index in 0..count {
            self.pointer_button(button, true).await?;
            tokio::time::sleep(CLICK_HOLD).await;
            self.pointer_button(button, false).await?;
            if index + 1 < count {
                tokio::time::sleep(DOUBLE_CLICK_GAP).await;
            }
        }
        Ok(())
    }

    async fn pointer_button(&self, button: i32, pressed: bool) -> Result<(), BackendError> {
        let mut eis = self.eis().await?;
        if let Some(session) = eis.as_mut() {
            return session.button(button, pressed).await;
        }
        self.ensure_notify_allowed()?;
        drop(eis);
        self.inner.remote.pointer_button(button, pressed).await
    }

    pub async fn scroll(&self, at: NormPoint, dx: i32, dy: i32) -> Result<(), BackendError> {
        self.move_pointer(at).await?;
        tokio::time::sleep(SCROLL_GAP).await;
        let mut eis = self.eis().await?;
        if let Some(session) = eis.as_mut() {
            return session.scroll(dx, dy).await;
        }
        self.ensure_notify_allowed()?;
        drop(eis);
        for (axis, amount) in [(ScrollAxis::Vertical, dy), (ScrollAxis::Horizontal, dx)] {
            let step = if amount >= 0 { 1 } else { -1 };
            for _ in 0..amount.unsigned_abs() {
                self.inner.remote.scroll(axis, step).await?;
                tokio::time::sleep(SCROLL_GAP).await;
            }
        }
        Ok(())
    }

    /// Types `text` into the focused window.
    ///
    /// Every character is resolved to a route before the first keystroke.
    /// When every character has a keyboard route, the string is typed
    /// character by character, exactly as before. When a character no
    /// supported route can produce, the whole string goes through the
    /// clipboard instead: the current selection is saved, the text is
    /// offered, the paste combo is pressed, and the selection is restored
    /// afterwards. Without a clipboard route the call fails with
    /// `cannot type "<char>" with this keyboard layout` instead of claiming
    /// text was typed.
    pub async fn type_text(&self, text: &str) -> Result<(), BackendError> {
        let decision = {
            let mut eis = self.eis().await?;
            if let Some(session) = eis.as_mut() {
                plan_decision(text, |character| session.plan_char(character))
            } else {
                // Without EIS the remote keysym call is the only route; it
                // accepts any keysym, so whether the server delivers one is
                // its problem. A forbidden Notify path is a session-setup
                // failure with its own message rather than an unavailable
                // character.
                self.ensure_notify_allowed()?;
                TypeDecision::Keyboard(vec![TextStep::Notify; text.chars().count()])
            }
        };
        match decision {
            TypeDecision::Keyboard(plan) => self.type_planned(text, plan).await,
            TypeDecision::Untypeable(character) => {
                let Some(clipboard) = self.inner.clipboard.clone() else {
                    return Err(untypeable_error(character));
                };
                let combo = KeyCombo {
                    modifiers: vec![Modifier::Ctrl],
                    key: Key::Char('v'),
                };
                paste_text(clipboard.as_ref(), text, || self.press(&combo)).await
            }
        }
    }

    /// Sends the planned keystrokes of `text`, one character at a time.
    async fn type_planned(&self, text: &str, plan: Vec<TextStep>) -> Result<(), BackendError> {
        for (character, step) in text.chars().zip(plan) {
            match step {
                TextStep::Keymap => {
                    let mut eis = self.eis().await?;
                    let Some(session) = eis.as_mut() else {
                        return Err(BackendError::Input(
                            "EIS session disappeared while typing".into(),
                        ));
                    };
                    match session.tap_char(character).await {
                        Ok(true) => {}
                        Ok(false) => {
                            if !session.tap_text_keysym(character).await? {
                                return Err(untypeable_error(character));
                            }
                        }
                        Err(error) => return Err(error),
                    }
                }
                TextStep::TextKeysym => {
                    let mut eis = self.eis().await?;
                    let Some(session) = eis.as_mut() else {
                        return Err(BackendError::Input(
                            "EIS session disappeared while typing".into(),
                        ));
                    };
                    if !session.tap_text_keysym(character).await? {
                        return Err(untypeable_error(character));
                    }
                }
                TextStep::Notify => {
                    self.ensure_notify_allowed()?;
                    self.tap_keysym(keysym_for_char(character)).await?;
                }
            }
            tokio::time::sleep(KEY_DELAY).await;
        }
        Ok(())
    }

    async fn tap_keysym(&self, keysym: u32) -> Result<(), BackendError> {
        let pressed = self.inner.remote.keysym(keysym, true).await;
        let released = self.inner.remote.keysym(keysym, false).await;
        merge(pressed, released)
    }

    pub async fn press(&self, combo: &KeyCombo) -> Result<(), BackendError> {
        let mut eis = self.eis().await?;
        if let Some(session) = eis.as_mut() {
            return match session.press_combo(combo).await {
                Ok(true) => Ok(()),
                Ok(false) => Err(BackendError::Input(
                    "key combo is unavailable in the EIS keymap".into(),
                )),
                Err(error) => Err(error),
            };
        }
        self.ensure_notify_allowed()?;
        drop(eis);
        self.press_fallback(combo).await
    }

    async fn press_fallback(&self, combo: &KeyCombo) -> Result<(), BackendError> {
        let mut pressed = Vec::new();
        let result = async {
            for modifier in &combo.modifiers {
                let key = RemoteKey::Keycode(modifier_symbol(*modifier).evdev);
                self.send_key(&key, true).await?;
                pressed.push(key);
            }
            let key = match &combo.key {
                Key::Char(character) => RemoteKey::Keysym(keysym_for_char(*character)),
                key => {
                    let symbol = key_symbol(key).ok_or_else(|| {
                        BackendError::Input("key has no remote keysym or keycode".into())
                    })?;
                    RemoteKey::Keycode(symbol.evdev)
                }
            };
            self.send_key(&key, true).await?;
            pressed.push(key);
            tokio::time::sleep(CLICK_HOLD).await;
            Ok(())
        }
        .await;
        let cleanup = release_keys(self.inner.remote.as_ref(), &pressed).await;
        merge(result, cleanup)
    }

    async fn send_key(&self, key: &RemoteKey, pressed: bool) -> Result<(), BackendError> {
        match key {
            RemoteKey::Keycode(keycode) => self.inner.remote.keycode(*keycode, pressed).await,
            RemoteKey::Keysym(keysym) => self.inner.remote.keysym(*keysym, pressed).await,
        }
    }
}

#[derive(Clone, Copy)]
enum RemoteKey {
    Keycode(u32),
    Keysym(u32),
}

/// The route one character of a `type_text` string will take.
#[derive(Clone, Debug)]
pub(super) enum TextStep {
    /// Present in the server keymap; `tap_char` resolves the choice.
    Keymap,
    /// Outside the layout, sent as a keysym through the EIS text interface.
    TextKeysym,
    /// No EIS session: the remote keysym call is the only route.
    Notify,
}

/// The error for a character no supported route can type. It names the
/// character because a caller cannot tell from a route which layout
/// lacked it.
fn untypeable_error(character: char) -> BackendError {
    BackendError::Input(format!(
        "cannot type \"{character}\" with this keyboard layout"
    ))
}

/// What `type_text` will do with a string: type it character by character,
/// or paste the whole string through the clipboard because at least one of
/// its characters has no keyboard route.
#[derive(Debug)]
pub(super) enum TypeDecision {
    /// Every character has a keyboard route; the plan types them in order.
    Keyboard(Vec<TextStep>),
    /// The first character no keyboard route can produce; with a clipboard
    /// route the whole string is pasted, without one the call refuses it.
    Untypeable(char),
}

/// Resolves every character of `text` through `route` before any keystroke:
/// a string whose characters all have a route is typed, and the first
/// character without one marks the string for the clipboard paste.
fn plan_decision(text: &str, mut route: impl FnMut(char) -> Option<TextStep>) -> TypeDecision {
    let mut plan = Vec::new();
    for character in text.chars() {
        match route(character) {
            Some(step) => plan.push(step),
            None => return TypeDecision::Untypeable(character),
        }
    }
    TypeDecision::Keyboard(plan)
}

async fn release_keys(remote: &dyn RemoteControl, keys: &[RemoteKey]) -> Result<(), BackendError> {
    let mut result = Ok(());
    for key in keys.iter().rev() {
        let released = match key {
            RemoteKey::Keycode(keycode) => remote.keycode(*keycode, false).await,
            RemoteKey::Keysym(keysym) => remote.keysym(*keysym, false).await,
        };
        result = merge(result, released);
    }
    result
}

fn merge(
    primary: Result<(), BackendError>,
    cleanup: Result<(), BackendError>,
) -> Result<(), BackendError> {
    match (primary, cleanup) {
        (Ok(()), Ok(())) => Ok(()),
        (Err(error), Ok(())) | (Ok(()), Err(error)) => Err(error),
        (Err(primary), Err(cleanup)) => Err(BackendError::Input(format!(
            "{primary}; input cleanup also failed: {cleanup}"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::{TextStep, TypeDecision, plan_decision, untypeable_error};

    #[test]
    fn plan_covers_the_whole_string_when_every_route_exists() {
        let decision = plan_decision("hello parity", |_| Some(TextStep::Keymap));
        match decision {
            TypeDecision::Keyboard(plan) => assert_eq!(plan.len(), "hello parity".chars().count()),
            TypeDecision::Untypeable(_) => panic!("every character has a route"),
        }
    }

    #[test]
    fn decision_stops_at_the_first_character_no_route_supports() {
        let decision = plan_decision("abücd", |character| {
            (character != 'ü').then_some(TextStep::Keymap)
        });
        assert!(matches!(decision, TypeDecision::Untypeable('ü')));
    }

    #[test]
    fn untypeable_error_names_the_character() {
        assert_eq!(
            untypeable_error('€').to_string(),
            "input failed: cannot type \"€\" with this keyboard layout"
        );
    }
}
