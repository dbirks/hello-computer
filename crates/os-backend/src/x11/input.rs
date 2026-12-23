use std::thread;

use agent_types::{BackendError, KeyCombo, MouseButton, NormPoint, ScreenSize};
use x11rb::{
    protocol::{
        xproto::{self, Time},
        xtest::ConnectionExt as _,
    },
    rust_connection::RustConnection,
};

use super::typing;

const MOVE_SETTLE: std::time::Duration = std::time::Duration::from_millis(30);
const CLICK_HOLD: std::time::Duration = std::time::Duration::from_millis(20);
const DOUBLE_CLICK_GAP: std::time::Duration = std::time::Duration::from_millis(60);
const SCROLL_GAP: std::time::Duration = std::time::Duration::from_millis(15);

pub(crate) fn move_pointer(
    conn: &RustConnection,
    root: xproto::Window,
    size: ScreenSize,
    to: NormPoint,
) -> Result<(), BackendError> {
    move_to(conn, root, size, to)
}

pub(crate) fn click(
    conn: &RustConnection,
    root: xproto::Window,
    size: ScreenSize,
    at: NormPoint,
    button: MouseButton,
    count: u8,
) -> Result<(), BackendError> {
    move_to(conn, root, size, at)?;
    if count == 0 {
        return Ok(());
    }
    thread::sleep(MOVE_SETTLE);
    let button = button_number(button);
    for index in 0..count {
        let pressed = fake_button(conn, root, xproto::BUTTON_PRESS_EVENT, button);
        thread::sleep(CLICK_HOLD);
        let released = fake_button(conn, root, xproto::BUTTON_RELEASE_EVENT, button);
        merge(pressed, released)?;
        if index + 1 < count {
            thread::sleep(DOUBLE_CLICK_GAP);
        }
    }
    Ok(())
}

pub(crate) fn scroll(
    conn: &RustConnection,
    root: xproto::Window,
    size: ScreenSize,
    at: NormPoint,
    dx: i32,
    dy: i32,
) -> Result<(), BackendError> {
    move_to(conn, root, size, at)?;
    thread::sleep(SCROLL_GAP);
    let mut first = true;
    for button in vertical_buttons(dy)
        .into_iter()
        .chain(horizontal_buttons(dx))
    {
        if !first {
            thread::sleep(SCROLL_GAP);
        }
        first = false;
        tap_button(conn, root, button)?;
    }
    Ok(())
}

pub(crate) fn type_text(
    conn: &RustConnection,
    root: xproto::Window,
    text: &str,
) -> Result<(), BackendError> {
    typing::type_text(conn, root, text)
}

pub(crate) fn press(
    conn: &RustConnection,
    root: xproto::Window,
    combo: &KeyCombo,
) -> Result<(), BackendError> {
    typing::press(conn, root, combo)
}

pub(crate) fn root_point(size: ScreenSize, point: NormPoint) -> Result<(i16, i16), BackendError> {
    let (x, y) = point.to_pixels(size);
    let x =
        i16::try_from(x).map_err(|_| BackendError::Input("pointer X is out of range".into()))?;
    let y =
        i16::try_from(y).map_err(|_| BackendError::Input("pointer Y is out of range".into()))?;
    Ok((x, y))
}

pub(crate) fn fake_key(
    conn: &RustConnection,
    root: xproto::Window,
    event_type: u8,
    keycode: u8,
) -> Result<(), BackendError> {
    fake(conn, root, event_type, keycode, 0, 0)
}

pub(crate) fn tap_keycode(
    conn: &RustConnection,
    root: xproto::Window,
    keycode: u8,
) -> Result<(), BackendError> {
    let pressed = fake_key(conn, root, xproto::KEY_PRESS_EVENT, keycode);
    let released = fake_key(conn, root, xproto::KEY_RELEASE_EVENT, keycode);
    merge(pressed, released)
}

pub(crate) fn merge(
    primary: Result<(), BackendError>,
    cleanup: Result<(), BackendError>,
) -> Result<(), BackendError> {
    match (primary, cleanup) {
        (Ok(()), Ok(())) => Ok(()),
        (Err(error), Ok(())) | (Ok(()), Err(error)) => Err(error),
        (Err(primary), Err(cleanup)) => Err(BackendError::Input(format!(
            "{primary}; cleanup also failed: {cleanup}"
        ))),
    }
}

fn move_to(
    conn: &RustConnection,
    root: xproto::Window,
    size: ScreenSize,
    point: NormPoint,
) -> Result<(), BackendError> {
    let (x, y) = root_point(size, point)?;
    fake(conn, root, xproto::MOTION_NOTIFY_EVENT, 0, x, y)
}

fn fake(
    conn: &RustConnection,
    root: xproto::Window,
    event_type: u8,
    detail: u8,
    x: i16,
    y: i16,
) -> Result<(), BackendError> {
    conn.xtest_fake_input(
        event_type,
        detail,
        u32::from(Time::CURRENT_TIME),
        root,
        x,
        y,
        0,
    )
    .map_err(|error| BackendError::Input(error.to_string()))?
    .check()
    .map_err(|error| BackendError::Input(error.to_string()))
}

fn tap_button(conn: &RustConnection, root: xproto::Window, button: u8) -> Result<(), BackendError> {
    let pressed = fake_button(conn, root, xproto::BUTTON_PRESS_EVENT, button);
    let released = fake_button(conn, root, xproto::BUTTON_RELEASE_EVENT, button);
    merge(pressed, released)
}

fn fake_button(
    conn: &RustConnection,
    root: xproto::Window,
    event_type: u8,
    button: u8,
) -> Result<(), BackendError> {
    fake(conn, root, event_type, button, 0, 0)
}

fn button_number(button: MouseButton) -> u8 {
    match button {
        MouseButton::Left => 1,
        MouseButton::Middle => 2,
        MouseButton::Right => 3,
    }
}

fn vertical_buttons(dy: i32) -> Vec<u8> {
    let count = dy.unsigned_abs();
    let button = if dy >= 0 { 5 } else { 4 };
    vec![button; count as usize]
}

fn horizontal_buttons(dx: i32) -> Vec<u8> {
    let count = dx.unsigned_abs();
    let button = if dx >= 0 { 7 } else { 6 };
    vec![button; count as usize]
}
