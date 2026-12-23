use agent_types::{BackendError, Key, Modifier};
use x11rb::{
    connection::Connection as _, protocol::xproto::ConnectionExt as _,
    rust_connection::RustConnection,
};

pub(crate) const RETURN: u32 = 0xff0d;
pub(crate) const TAB: u32 = 0xff09;
pub(crate) const ESCAPE: u32 = 0xff1b;
pub(crate) const BACKSPACE: u32 = 0xff08;
pub(crate) const DELETE: u32 = 0xffff;
pub(crate) const UP: u32 = 0xff52;
pub(crate) const DOWN: u32 = 0xff54;
pub(crate) const LEFT: u32 = 0xff51;
pub(crate) const RIGHT: u32 = 0xff53;
pub(crate) const HOME: u32 = 0xff50;
pub(crate) const END: u32 = 0xff57;
pub(crate) const PAGE_UP: u32 = 0xff55;
pub(crate) const PAGE_DOWN: u32 = 0xff56;
pub(crate) const SHIFT_L: u32 = 0xffe1;
pub(crate) const CONTROL_L: u32 = 0xffe3;
pub(crate) const ALT_L: u32 = 0xffe9;
pub(crate) const SUPER_L: u32 = 0xffeb;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct KeyChoice {
    pub keycode: u8,
    pub shift: bool,
}

pub(crate) struct KeyboardMap {
    min_keycode: u8,
    keysyms_per_keycode: u8,
    keysyms: Vec<u32>,
}

impl KeyboardMap {
    pub(crate) fn load(conn: &RustConnection) -> Result<Self, BackendError> {
        let setup = conn.setup();
        let first = setup.min_keycode;
        let count = u16::from(setup.max_keycode) - u16::from(first) + 1;
        let count = u8::try_from(count)
            .map_err(|_| BackendError::Input("X11 keyboard mapping is too large".into()))?;
        let reply = conn
            .get_keyboard_mapping(first, count)
            .map_err(|error| BackendError::Input(error.to_string()))?
            .reply()
            .map_err(|error| BackendError::Input(error.to_string()))?;
        if reply.keysyms_per_keycode == 0 {
            return Err(BackendError::Input("X11 keyboard has no keysyms".into()));
        }
        let expected = usize::from(count) * usize::from(reply.keysyms_per_keycode);
        if reply.keysyms.len() != expected {
            return Err(BackendError::Input("short X11 keyboard mapping".into()));
        }
        Ok(Self {
            min_keycode: first,
            keysyms_per_keycode: reply.keysyms_per_keycode,
            keysyms: reply.keysyms,
        })
    }

    pub(crate) fn keysyms_per_keycode(&self) -> u8 {
        self.keysyms_per_keycode
    }

    pub(crate) fn find(&self, keysym: u32) -> Option<KeyChoice> {
        let mut shifted = None;
        for (index, chunk) in self
            .keysyms
            .chunks(usize::from(self.keysyms_per_keycode))
            .enumerate()
        {
            let keycode = u8::try_from(usize::from(self.min_keycode) + index).ok()?;
            for (position, candidate) in chunk.iter().enumerate() {
                if *candidate != keysym {
                    continue;
                }
                if position % 2 == 0 {
                    return Some(KeyChoice {
                        keycode,
                        shift: false,
                    });
                }
                if shifted.is_none() {
                    shifted = Some(KeyChoice {
                        keycode,
                        shift: true,
                    });
                }
            }
        }
        shifted
    }

    pub(crate) fn keycode_for(&self, keysym: u32) -> Option<u8> {
        self.find(keysym).map(|choice| choice.keycode)
    }

    pub(crate) fn spare_keycode(&self) -> Option<u8> {
        self.keysyms
            .chunks(usize::from(self.keysyms_per_keycode))
            .enumerate()
            .rev()
            .find(|(_, chunk)| chunk.iter().all(|keysym| *keysym == 0))
            .and_then(|(index, _)| u8::try_from(usize::from(self.min_keycode) + index).ok())
    }

    pub(crate) fn mapping(&self, keycode: u8) -> Option<Vec<u32>> {
        let index = usize::from(keycode.checked_sub(self.min_keycode)?)
            .checked_mul(usize::from(self.keysyms_per_keycode))?;
        let end = index.checked_add(usize::from(self.keysyms_per_keycode))?;
        self.keysyms.get(index..end).map(<[u32]>::to_vec)
    }
}

pub(crate) fn keysym_for_char(character: char) -> u32 {
    match character {
        '\n' => RETURN,
        '\t' => TAB,
        other => {
            let codepoint = other as u32;
            if codepoint <= 0xff {
                codepoint
            } else {
                0x0100_0000 | codepoint
            }
        }
    }
}

pub(crate) fn key_keysym(key: &Key) -> Result<u32, BackendError> {
    Ok(match key {
        Key::Char(character) => keysym_for_char(*character),
        Key::Enter => RETURN,
        Key::Escape => ESCAPE,
        Key::Tab => TAB,
        Key::Backspace => BACKSPACE,
        Key::Delete => DELETE,
        Key::Space => 0x20,
        Key::Up => UP,
        Key::Down => DOWN,
        Key::Left => LEFT,
        Key::Right => RIGHT,
        Key::Home => HOME,
        Key::End => END,
        Key::PageUp => PAGE_UP,
        Key::PageDown => PAGE_DOWN,
        Key::Function(number @ 1..=12) => 0xffbe + u32::from(*number) - 1,
        Key::Function(number) => {
            return Err(BackendError::Input(format!(
                "invalid function key {number}"
            )));
        }
    })
}

pub(crate) fn modifier_keysym(modifier: Modifier) -> u32 {
    match modifier {
        Modifier::Ctrl => CONTROL_L,
        Modifier::Alt => ALT_L,
        Modifier::Shift => SHIFT_L,
        Modifier::Super => SUPER_L,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unicode_keysyms_follow_x11_rules() {
        assert_eq!(keysym_for_char('A'), 0x41);
        assert_eq!(keysym_for_char('é'), 0xe9);
        assert_eq!(keysym_for_char('✓'), 0x0100_2713);
        assert_eq!(keysym_for_char('\n'), RETURN);
        assert_eq!(keysym_for_char('\t'), TAB);
    }

    #[test]
    fn function_keys_are_validated() {
        assert_eq!(key_keysym(&Key::Function(1)).unwrap(), 0xffbe);
        assert_eq!(key_keysym(&Key::Function(12)).unwrap(), 0xffc9);
        assert!(key_keysym(&Key::Function(0)).is_err());
        assert!(key_keysym(&Key::Function(13)).is_err());
    }
}
