//! High-level pointer, scrolling, and keyboard operations.

use std::time::Duration;

use agent_types::{BackendError, Key, KeyCombo, MouseButton, NormPoint};

use super::{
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
        {
            let mut eis = self.eis().await?;
            if let Some(session) = eis.as_mut() {
                match session.move_absolute(x, y).await {
                    Ok(()) => return Ok(()),
                    Err(error) => {
                        tracing::debug!(%error, "EIS absolute motion failed; using remote input fallback");
                    }
                }
            }
        }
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
        {
            let mut eis = self.eis().await?;
            if let Some(session) = eis.as_mut() {
                match session.button(button, pressed).await {
                    Ok(()) => return Ok(()),
                    Err(error) => {
                        tracing::debug!(%error, "EIS button failed; using remote input fallback");
                    }
                }
            }
        }
        self.inner.remote.pointer_button(button, pressed).await
    }

    pub async fn scroll(&self, at: NormPoint, dx: i32, dy: i32) -> Result<(), BackendError> {
        self.move_pointer(at).await?;
        tokio::time::sleep(SCROLL_GAP).await;
        {
            let mut eis = self.eis().await?;
            if let Some(session) = eis.as_mut() {
                match session.scroll(dx, dy).await {
                    Ok(()) => return Ok(()),
                    Err(error) => {
                        tracing::debug!(%error, "EIS scroll failed; using remote input fallback");
                    }
                }
            }
        }
        for (axis, amount) in [(ScrollAxis::Vertical, dy), (ScrollAxis::Horizontal, dx)] {
            let step = if amount >= 0 { 1 } else { -1 };
            for _ in 0..amount.unsigned_abs() {
                self.inner.remote.scroll(axis, step).await?;
                tokio::time::sleep(SCROLL_GAP).await;
            }
        }
        Ok(())
    }

    pub async fn type_text(&self, text: &str) -> Result<(), BackendError> {
        for character in text.chars() {
            let mut mapped = false;
            {
                let mut eis = self.eis().await?;
                if let Some(session) = eis.as_mut() {
                    match session.tap_char(character).await {
                        Ok(true) => mapped = true,
                        Ok(false) => {}
                        Err(error) => {
                            tracing::debug!(%error, "EIS character mapping failed; using keysym fallback");
                        }
                    }
                }
            }
            if !mapped {
                self.tap_keysym(keysym_for_char(character)).await?;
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
        {
            let mut eis = self.eis().await?;
            if let Some(session) = eis.as_mut() {
                match session.press_combo(combo).await {
                    Ok(true) => return Ok(()),
                    Ok(false) => {}
                    Err(error) => {
                        tracing::debug!(%error, "EIS key combo failed; using remote input fallback");
                    }
                }
            }
        }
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
