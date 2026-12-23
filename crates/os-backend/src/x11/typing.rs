use std::thread;

use agent_types::{BackendError, KeyCombo};
use x11rb::{
    protocol::xproto::{self, ConnectionExt as _},
    rust_connection::RustConnection,
};

use super::{
    input,
    keys::{self, KeyChoice, KeyboardMap, modifier_keysym},
};

const KEY_DELAY: std::time::Duration = std::time::Duration::from_millis(8);
const REMAP_DELAY: std::time::Duration = std::time::Duration::from_millis(30);

struct Remap {
    keycode: u8,
    original: Vec<u32>,
    keysym: u32,
}

pub(crate) fn type_text(
    conn: &RustConnection,
    root: xproto::Window,
    text: &str,
) -> Result<(), BackendError> {
    let map = KeyboardMap::load(conn)?;
    let mut remap = None;
    let result = (|| {
        for character in text.chars() {
            let choice =
                choice_for_keysym(conn, &map, keys::keysym_for_char(character), &mut remap)?;
            tap_choice(conn, root, &map, choice)?;
            thread::sleep(KEY_DELAY);
        }
        Ok(())
    })();
    let restored = restore_mapping(conn, &map, &mut remap);
    input::merge(result, restored)
}

pub(crate) fn press(
    conn: &RustConnection,
    root: xproto::Window,
    combo: &KeyCombo,
) -> Result<(), BackendError> {
    let map = KeyboardMap::load(conn)?;
    let mut remap = None;
    let mut pressed_modifiers = Vec::new();
    let result = (|| {
        for modifier in &combo.modifiers {
            let keysym = modifier_keysym(*modifier);
            let keycode = map.keycode_for(keysym).ok_or_else(|| {
                BackendError::Input(format!("modifier keysym {keysym:#x} is not mapped"))
            })?;
            pressed_modifiers.push(keycode);
            input::fake_key(conn, root, xproto::KEY_PRESS_EVENT, keycode)?;
        }
        let keysym = keys::key_keysym(&combo.key)?;
        let choice = choice_for_keysym(conn, &map, keysym, &mut remap)?;
        tap_choice(conn, root, &map, choice)
    })();
    let mut cleanup = Ok(());
    for keycode in pressed_modifiers.iter().rev() {
        cleanup = input::merge(
            cleanup,
            input::fake_key(conn, root, xproto::KEY_RELEASE_EVENT, *keycode),
        );
    }
    cleanup = input::merge(cleanup, restore_mapping(conn, &map, &mut remap));
    input::merge(result, cleanup)
}

fn choice_for_keysym(
    conn: &RustConnection,
    map: &KeyboardMap,
    keysym: u32,
    remap: &mut Option<Remap>,
) -> Result<KeyChoice, BackendError> {
    if let Some(choice) = map.find(keysym) {
        return Ok(choice);
    }
    let keycode = map
        .spare_keycode()
        .ok_or_else(|| BackendError::Input(format!("no spare keycode for keysym {keysym:#x}")))?;
    if remap.is_none() {
        let original = map
            .mapping(keycode)
            .ok_or_else(|| BackendError::Input("could not read spare keycode mapping".into()))?;
        *remap = Some(Remap {
            keycode,
            original,
            keysym: u32::MAX,
        });
    }
    let needs_change = remap.as_ref().is_some_and(|remap| remap.keysym != keysym);
    if needs_change {
        let mut symbols = vec![0; usize::from(map.keysyms_per_keycode())];
        let first = symbols
            .first_mut()
            .ok_or_else(|| BackendError::Input("keyboard mapping has no keysym slots".into()))?;
        *first = keysym;
        set_mapping(conn, map, keycode, &symbols)?;
        if let Some(remap) = remap.as_mut() {
            remap.keysym = keysym;
        }
        thread::sleep(REMAP_DELAY);
    }
    Ok(KeyChoice {
        keycode,
        shift: false,
    })
}

fn tap_choice(
    conn: &RustConnection,
    root: xproto::Window,
    map: &KeyboardMap,
    choice: KeyChoice,
) -> Result<(), BackendError> {
    if !choice.shift {
        return input::tap_keycode(conn, root, choice.keycode);
    }
    let shift = map
        .keycode_for(keys::SHIFT_L)
        .ok_or_else(|| BackendError::Input("Shift key is not mapped".into()))?;
    let mut shift_attempted = false;
    let result = (|| {
        shift_attempted = true;
        input::fake_key(conn, root, xproto::KEY_PRESS_EVENT, shift)?;
        input::tap_keycode(conn, root, choice.keycode)
    })();
    let released = if shift_attempted {
        input::fake_key(conn, root, xproto::KEY_RELEASE_EVENT, shift)
    } else {
        Ok(())
    };
    input::merge(result, released)
}

fn set_mapping(
    conn: &RustConnection,
    map: &KeyboardMap,
    keycode: u8,
    symbols: &[u32],
) -> Result<(), BackendError> {
    conn.change_keyboard_mapping(1, keycode, map.keysyms_per_keycode(), symbols)
        .map_err(|error| BackendError::Input(error.to_string()))?
        .check()
        .map_err(|error| BackendError::Input(error.to_string()))
}

fn restore_mapping(
    conn: &RustConnection,
    map: &KeyboardMap,
    remap: &mut Option<Remap>,
) -> Result<(), BackendError> {
    let Some(remap) = remap.take() else {
        return Ok(());
    };
    set_mapping(conn, map, remap.keycode, &remap.original)
}
