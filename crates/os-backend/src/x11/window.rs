use agent_types::{BackendError, WindowInfo};
use x11rb::{
    properties::WmClass,
    protocol::xproto::{self, ConnectionExt as _, GetPropertyReply},
    rust_connection::RustConnection,
};

pub(crate) fn active_window(
    conn: &RustConnection,
    root: xproto::Window,
) -> Result<Option<WindowInfo>, BackendError> {
    let active_atom = intern(conn, "_NET_ACTIVE_WINDOW", true)?;
    if active_atom == 0 {
        return Ok(None);
    }
    let active = conn
        .get_property(false, root, active_atom, xproto::AtomEnum::WINDOW, 0, 1)
        .map_err(|error| BackendError::Input(error.to_string()))?
        .reply()
        .map_err(|error| BackendError::Input(error.to_string()))?;
    let Some(window) = window_id(&active) else {
        return Ok(None);
    };
    if window == 0 {
        return Ok(None);
    }
    let focus = conn
        .get_input_focus()
        .map_err(|error| BackendError::Input(error.to_string()))?
        .reply()
        .map_err(|error| BackendError::Input(error.to_string()))?
        .focus;
    if focus == 0 || focus == 1 {
        return Ok(None);
    }
    let net_name = intern(conn, "_NET_WM_NAME", true)?;
    let title = if net_name == 0 {
        None
    } else {
        property_string(conn, window, net_name, xproto::AtomEnum::ANY)?
    };
    let title = match title {
        Some(title) if !title.is_empty() => Some(title),
        _ => property_string(
            conn,
            window,
            xproto::AtomEnum::WM_NAME.into(),
            xproto::AtomEnum::STRING,
        )?,
    };
    let class = WmClass::get(conn, window)
        .map_err(|error| BackendError::Input(error.to_string()))?
        .reply()
        .map_err(|error| BackendError::Input(error.to_string()))?
        .map(|class| String::from_utf8_lossy(class.class()).into_owned())
        .unwrap_or_default();
    Ok(Some(WindowInfo {
        title: title.unwrap_or_default(),
        class,
    }))
}

fn intern(conn: &RustConnection, name: &str, only_if_exists: bool) -> Result<u32, BackendError> {
    conn.intern_atom(only_if_exists, name.as_bytes())
        .map_err(|error| BackendError::Input(error.to_string()))?
        .reply()
        .map(|reply| reply.atom)
        .map_err(|error| BackendError::Input(error.to_string()))
}

fn property_string(
    conn: &RustConnection,
    window: xproto::Window,
    property: u32,
    type_: xproto::AtomEnum,
) -> Result<Option<String>, BackendError> {
    let reply = conn
        .get_property(false, window, property, type_, 0, 4096)
        .map_err(|error| BackendError::Input(error.to_string()))?
        .reply()
        .map_err(|error| BackendError::Input(error.to_string()))?;
    if reply.type_ == 0 || reply.value.is_empty() {
        return Ok(None);
    }
    let value = reply.value.strip_suffix(&[0]).unwrap_or(&reply.value);
    Ok(Some(String::from_utf8_lossy(value).into_owned()))
}

fn window_id(reply: &GetPropertyReply) -> Option<u32> {
    if reply.format != 32 || reply.value.len() < 4 {
        return None;
    }
    Some(u32::from_ne_bytes([
        reply.value[0],
        reply.value[1],
        reply.value[2],
        reply.value[3],
    ]))
}
