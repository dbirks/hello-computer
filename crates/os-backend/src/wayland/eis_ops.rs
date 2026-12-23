//! Input requests sent over an established libei sender.

use std::time::Duration;

use agent_types::{BackendError, Key, KeyCombo, Modifier};
use reis::ei;

use super::{
    eis::EisSession,
    keymap::KeyChoice,
    keys::{key_symbol, modifier_symbol},
    keysym::keysym_for_char,
};

impl EisSession {
    pub async fn move_absolute(&mut self, x: f64, y: f64) -> Result<(), BackendError> {
        self.pump().await?;
        let index = self
            .devices
            .iter()
            .position(|entry| entry.interface::<ei::PointerAbsolute>().is_some())
            .ok_or_else(|| BackendError::Input("EIS has no absolute pointer".into()))?;
        let pointer = self.devices[index]
            .interface::<ei::PointerAbsolute>()
            .ok_or_else(|| BackendError::Input("EIS absolute pointer disappeared".into()))?;
        pointer.motion_absolute(x as f32, y as f32);
        self.frame(index)
    }

    pub async fn button(&mut self, button: i32, pressed: bool) -> Result<(), BackendError> {
        self.pump().await?;
        let index = self
            .devices
            .iter()
            .position(|entry| entry.interface::<ei::Button>().is_some())
            .ok_or_else(|| BackendError::Input("EIS has no pointer button interface".into()))?;
        let pointer = self.devices[index]
            .interface::<ei::Button>()
            .ok_or_else(|| BackendError::Input("EIS button interface disappeared".into()))?;
        let state = if pressed {
            ei::button::ButtonState::Press
        } else {
            ei::button::ButtonState::Released
        };
        pointer.button(button as u32, state);
        self.frame(index)
    }

    pub async fn scroll(&mut self, dx: i32, dy: i32) -> Result<(), BackendError> {
        self.pump().await?;
        let index = self
            .devices
            .iter()
            .position(|entry| entry.interface::<ei::Scroll>().is_some())
            .ok_or_else(|| BackendError::Input("EIS has no scroll interface".into()))?;
        let scroll = self.devices[index]
            .interface::<ei::Scroll>()
            .ok_or_else(|| BackendError::Input("EIS scroll interface disappeared".into()))?;
        scroll.scroll_discrete(dx.saturating_mul(120), dy.saturating_mul(120));
        self.frame(index)
    }

    /// Returns `Ok(false)` when the layout cannot produce this character.
    /// The caller can then use the EIS text keysym path, or the remote
    /// keysym operation only when EIS is not connected.
    pub async fn tap_char(&mut self, character: char) -> Result<bool, BackendError> {
        self.pump().await?;
        let Some((index, choice)) = self.find_char(character) else {
            return Ok(false);
        };
        if choice.shift
            && self.devices[index]
                .keymap
                .as_ref()
                .and_then(|keymap| keymap.choice_for_name("Shift_L"))
                .is_none()
        {
            return Ok(false);
        }
        self.tap_choice(index, choice).await?;
        Ok(true)
    }

    /// Send an unmapped character through libei's text keysym interface.
    /// Success is reported only after EIS accepts and flushes both frames.
    /// `ei_text.utf8` is intentionally not used: it may bypass keyboard input.
    pub async fn tap_text_keysym(&mut self, character: char) -> Result<bool, BackendError> {
        self.pump().await?;
        let Some(index) = self
            .devices
            .iter()
            .position(|entry| entry.interface::<ei::Text>().is_some())
        else {
            return Ok(false);
        };
        let text = self.devices[index]
            .interface::<ei::Text>()
            .ok_or_else(|| BackendError::Input("EIS text interface disappeared".into()))?;
        let keysym = keysym_for_char(character);
        text.keysym(keysym, ei::keyboard::KeyState::Press);
        self.frame(index)?;
        text.keysym(keysym, ei::keyboard::KeyState::Released);
        self.frame(index)?;
        Ok(true)
    }

    /// Returns `Ok(false)` when any part of the combo is absent from the
    /// server-provided keymap.
    pub async fn press_combo(&mut self, combo: &KeyCombo) -> Result<bool, BackendError> {
        self.pump().await?;
        let Some(index) = self.keyboard_index() else {
            return Ok(false);
        };
        let Some(keymap) = self.devices[index].keymap.as_ref() else {
            return Ok(false);
        };
        let mut modifiers = Vec::new();
        for modifier in &combo.modifiers {
            let symbol = modifier_symbol(*modifier);
            let choice = symbol
                .name
                .and_then(|name| keymap.choice_for_name(name))
                .or_else(|| keymap.choice_for_keysym(symbol.keysym));
            let Some(choice) = choice else {
                return Ok(false);
            };
            modifiers.push(choice);
        }
        let main = match &combo.key {
            Key::Char(character) => keymap.choice_for_char(*character),
            key => {
                let symbol = key_symbol(key);
                symbol.and_then(|symbol| {
                    symbol
                        .name
                        .and_then(|name| keymap.choice_for_name(name))
                        .or_else(|| keymap.choice_for_keysym(symbol.keysym))
                })
            }
        };
        let Some(main) = main else {
            return Ok(false);
        };
        let extra_shift = main.shift && !combo.modifiers.contains(&Modifier::Shift);
        let shift = if extra_shift {
            keymap.choice_for_name("Shift_L")
        } else {
            None
        };
        if extra_shift && shift.is_none() {
            return Ok(false);
        }

        let mut pressed = Vec::new();
        let result = async {
            for choice in &modifiers {
                pressed.push(choice.keycode);
                self.send_key(index, choice.keycode, true)?;
            }
            if let Some(choice) = shift {
                pressed.push(choice.keycode);
                self.send_key(index, choice.keycode, true)?;
            }
            pressed.push(main.keycode);
            self.send_key(index, main.keycode, true)?;
            tokio::time::sleep(Duration::from_millis(20)).await;
            Ok(())
        }
        .await;
        let mut cleanup = Ok(());
        for keycode in pressed.iter().rev() {
            cleanup = merge(cleanup, self.send_key(index, *keycode, false));
        }
        merge(result, cleanup)?;
        Ok(true)
    }

    async fn tap_choice(&mut self, index: usize, choice: KeyChoice) -> Result<(), BackendError> {
        let shift = if choice.shift {
            self.devices[index]
                .keymap
                .as_ref()
                .and_then(|keymap| keymap.choice_for_name("Shift_L"))
        } else {
            None
        };
        if let Some(choice) = shift {
            self.send_key(index, choice.keycode, true)?;
        }
        let result = self
            .send_key(index, choice.keycode, true)
            .and_then(|()| self.send_key(index, choice.keycode, false));
        let released = if let Some(choice) = shift {
            self.send_key(index, choice.keycode, false)
        } else {
            Ok(())
        };
        merge(result, released)
    }

    fn find_char(&self, character: char) -> Option<(usize, KeyChoice)> {
        self.devices.iter().enumerate().find_map(|(index, entry)| {
            entry
                .keymap
                .as_ref()
                .and_then(|keymap| keymap.choice_for_char(character))
                .map(|choice| (index, choice))
        })
    }

    fn keyboard_index(&self) -> Option<usize> {
        self.devices
            .iter()
            .position(|entry| entry.keymap.is_some() && entry.interface::<ei::Keyboard>().is_some())
    }
}

fn merge(
    primary: Result<(), BackendError>,
    cleanup: Result<(), BackendError>,
) -> Result<(), BackendError> {
    match (primary, cleanup) {
        (Ok(()), Ok(())) => Ok(()),
        (Err(error), Ok(())) | (Ok(()), Err(error)) => Err(error),
        (Err(primary), Err(cleanup)) => Err(BackendError::Input(format!(
            "{primary}; EIS cleanup also failed: {cleanup}"
        ))),
    }
}
