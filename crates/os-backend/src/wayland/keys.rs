//! Keysym and evdev mappings for the public key types.

use agent_types::{Key, Modifier};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeySymbol {
    pub name: Option<&'static str>,
    pub keysym: u32,
    pub evdev: u32,
}

#[must_use]
pub fn modifier_symbol(modifier: Modifier) -> KeySymbol {
    match modifier {
        Modifier::Ctrl => KeySymbol {
            name: Some("Control_L"),
            keysym: 0xffe3,
            evdev: 29,
        },
        Modifier::Alt => KeySymbol {
            name: Some("Alt_L"),
            keysym: 0xffe9,
            evdev: 56,
        },
        Modifier::Shift => KeySymbol {
            name: Some("Shift_L"),
            keysym: 0xffe1,
            evdev: 42,
        },
        Modifier::Super => KeySymbol {
            name: Some("Super_L"),
            keysym: 0xffeb,
            evdev: 125,
        },
    }
}

#[must_use]
pub fn key_symbol(key: &Key) -> Option<KeySymbol> {
    if let Key::Char(_) = key {
        return None;
    }
    let (name, keysym, evdev) = match key {
        Key::Enter => (Some("Return"), 0xff0d, 28),
        Key::Escape => (Some("Escape"), 0xff1b, 1),
        Key::Tab => (Some("Tab"), 0xff09, 15),
        Key::Backspace => (Some("BackSpace"), 0xff08, 14),
        Key::Delete => (Some("Delete"), 0xffff, 111),
        Key::Space => (Some("space"), 0x20, 57),
        Key::Up => (Some("Up"), 0xff52, 103),
        Key::Down => (Some("Down"), 0xff54, 108),
        Key::Left => (Some("Left"), 0xff51, 105),
        Key::Right => (Some("Right"), 0xff53, 106),
        Key::Home => (Some("Home"), 0xff50, 102),
        Key::End => (Some("End"), 0xff57, 107),
        Key::PageUp => (Some("Page_Up"), 0xff55, 104),
        Key::PageDown => (Some("Page_Down"), 0xff56, 109),
        Key::Function(number) => {
            let keysym = 0xffbe + u32::from(number.saturating_sub(1));
            let evdev = 59 + u32::from(number.saturating_sub(1));
            (None, keysym, evdev)
        }
        Key::Char(_) => return None,
    };
    Some(KeySymbol {
        name,
        keysym,
        evdev,
    })
}

#[must_use]
pub fn button_code(button: agent_types::MouseButton) -> i32 {
    match button {
        agent_types::MouseButton::Left => 0x110,
        agent_types::MouseButton::Middle => 0x111,
        agent_types::MouseButton::Right => 0x112,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn special_keys_have_evdev_codes() {
        assert_eq!(key_symbol(&Key::Enter).map(|symbol| symbol.evdev), Some(28));
        assert_eq!(
            key_symbol(&Key::Function(12)).map(|symbol| symbol.evdev),
            Some(70)
        );
        assert_eq!(button_code(agent_types::MouseButton::Right), 0x112);
    }
}
