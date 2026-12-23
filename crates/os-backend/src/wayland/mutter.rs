//! Direct GNOME Mutter D-Bus source for the sandbox's headless compositor.
//!
//! This path deliberately has no consent dialog. It is enabled only by the
//! backend after both sandbox environment variables have been checked.

use std::{
    collections::HashMap,
    fmt,
    os::fd::OwnedFd,
    sync::{Arc, Mutex},
    time::Duration,
};

use agent_types::BackendError;
use futures_util::StreamExt as _;
use tokio::sync::mpsc;
use zbus::{
    Connection, Proxy,
    proxy::SignalStream,
    wire::{OwnedObjectPath, OwnedVariant},
};

use super::{
    clipboard::{ClipboardRoute, SETTLE, SelectionContent},
    coords::StreamGeometry,
    input::{Input, RemoteControl, ScrollAxis},
    source::{SessionSource, geometry_handle},
};

pub struct MutterSource {
    node_id: u32,
    geometry: super::source::GeometryHandle,
    input: Input,
    _connection: Connection,
    _control: Arc<MutterControl>,
    _screen_session: Proxy<'static>,
    _stream: Proxy<'static>,
}

impl fmt::Debug for MutterSource {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("MutterSource")
            .field("node_id", &self.node_id)
            .field("geometry", &self.geometry())
            .finish_non_exhaustive()
    }
}

struct MutterControl {
    session: Proxy<'static>,
    stream_path: String,
}

#[async_trait::async_trait]
impl RemoteControl for MutterControl {
    async fn absolute(&self, _stream: u32, x: f64, y: f64) -> Result<(), BackendError> {
        self.session
            .call::<_, _, ()>(
                "NotifyPointerMotionAbsolute",
                &(self.stream_path.as_str(), x, y),
            )
            .await
            .map_err(|error| input_error("Mutter absolute pointer motion", error))
    }

    async fn pointer_button(&self, button: i32, pressed: bool) -> Result<(), BackendError> {
        self.session
            .call::<_, _, ()>("NotifyPointerButton", &(button, pressed))
            .await
            .map_err(|error| input_error("Mutter pointer button", error))
    }

    async fn scroll(&self, axis: ScrollAxis, steps: i32) -> Result<(), BackendError> {
        let axis = match axis {
            ScrollAxis::Vertical => 0_u32,
            ScrollAxis::Horizontal => 1_u32,
        };
        self.session
            .call::<_, _, ()>("NotifyPointerAxisDiscrete", &(axis, steps))
            .await
            .map_err(|error| input_error("Mutter pointer scroll", error))
    }

    async fn keycode(&self, keycode: u32, pressed: bool) -> Result<(), BackendError> {
        self.session
            .call::<_, _, ()>("NotifyKeyboardKeycode", &(keycode, pressed))
            .await
            .map_err(|error| input_error("Mutter keyboard keycode", error))
    }

    async fn keysym(&self, keysym: u32, pressed: bool) -> Result<(), BackendError> {
        self.session
            .call::<_, _, ()>("NotifyKeyboardKeysym", &(keysym, pressed))
            .await
            .map_err(|error| input_error("Mutter keyboard keysym", error))
    }
}

impl MutterSource {
    pub async fn connect() -> Result<Self, BackendError> {
        tracing::debug!("wayland: connecting directly to Mutter ScreenCast and RemoteDesktop");
        let connection = Connection::session()
            .await
            .map_err(|error| connect_error("could not connect to the session bus", error))?;
        let remote_root = proxy(
            &connection,
            "org.gnome.Mutter.RemoteDesktop",
            "/org/gnome/Mutter/RemoteDesktop",
            "org.gnome.Mutter.RemoteDesktop",
        )
        .await?;
        let remote_path: OwnedObjectPath = remote_root
            .call("CreateSession", &())
            .await
            .map_err(|error| connect_error("Mutter RemoteDesktop CreateSession", error))?;
        let remote_session = proxy_at(
            &connection,
            "org.gnome.Mutter.RemoteDesktop",
            remote_path.as_str(),
            "org.gnome.Mutter.RemoteDesktop.Session",
        )
        .await?;
        let session_id: String = remote_session
            .get_property("SessionId")
            .await
            .map_err(|error| connect_error("could not read Mutter SessionId", error))?;

        let mut screen_options = HashMap::new();
        screen_options.insert(
            "remote-desktop-session-id".to_owned(),
            string_variant(session_id)
                .map_err(|error| connect_error("could not encode Mutter session id", error))?,
        );
        let screen_root = proxy(
            &connection,
            "org.gnome.Mutter.ScreenCast",
            "/org/gnome/Mutter/ScreenCast",
            "org.gnome.Mutter.ScreenCast",
        )
        .await?;
        let screen_path: OwnedObjectPath = screen_root
            .call("CreateSession", &screen_options)
            .await
            .map_err(|error| connect_error("Mutter ScreenCast CreateSession", error))?;
        let screen_session = proxy_at(
            &connection,
            "org.gnome.Mutter.ScreenCast",
            screen_path.as_str(),
            "org.gnome.Mutter.ScreenCast.Session",
        )
        .await?;
        let connector =
            std::env::var("HELLO_MUTTER_CONNECTOR").unwrap_or_else(|_| "Meta-0".to_owned());
        let stream_path: OwnedObjectPath = screen_session
            .call(
                "RecordMonitor",
                &(connector.as_str(), HashMap::<String, OwnedVariant>::new()),
            )
            .await
            .map_err(|error| {
                connect_error(
                    format!("Mutter RecordMonitor for connector {connector}"),
                    error,
                )
            })?;
        let stream = proxy_at(
            &connection,
            "org.gnome.Mutter.ScreenCast",
            stream_path.as_str(),
            "org.gnome.Mutter.ScreenCast.Stream",
        )
        .await?;
        let parameters: HashMap<String, OwnedVariant> = stream
            .get_property("Parameters")
            .await
            .map_err(|error| connect_error("could not read Mutter stream Parameters", error))?;
        let logical_size = tuple_parameter(&parameters, "size").unwrap_or((0, 0));
        let logical_position = tuple_parameter(&parameters, "position").unwrap_or((0, 0));
        let mut added = stream
            .receive_signal("PipeWireStreamAdded")
            .await
            .map_err(|error| connect_error("could not subscribe to Mutter stream signal", error))?;

        tracing::debug!("wayland: starting direct Mutter remote session");
        remote_session
            .call::<_, _, ()>("Start", &())
            .await
            .map_err(|error| connect_error("Mutter RemoteDesktop Start", error))?;
        let node_id = wait_for_node(&mut added).await?;
        let frame_px = positive_size(logical_size);
        let geometry = geometry_handle(StreamGeometry::new(
            frame_px,
            logical_size,
            logical_position,
        ));
        let eis_fd = remote_session
            .call::<_, _, zbus::wire::OwnedFd>(
                "ConnectToEIS",
                &HashMap::<String, OwnedVariant>::new(),
            )
            .await
            .map_err(|error| {
                tracing::debug!(%error, "Mutter EIS is unavailable; direct input calls will be used");
                error
            })
            .ok()
            .map(OwnedFd::from);
        let stream_path_string = stream_path.to_string();
        let control = Arc::new(MutterControl {
            session: remote_session,
            stream_path: stream_path_string,
        });
        let clipboard: Option<Arc<dyn ClipboardRoute>> =
            match MutterClipboard::connect(&connection, remote_path.as_str()).await {
                Ok(route) => Some(Arc::new(route)),
                Err(error) => {
                    tracing::debug!(
                        %error,
                        "Mutter clipboard is unavailable; untypeable text will be refused"
                    );
                    None
                }
            };
        let remote_control: Arc<dyn RemoteControl> = control.clone();
        let input = Input::new(
            remote_control,
            node_id,
            Arc::clone(&geometry),
            eis_fd,
            clipboard,
        );
        Ok(Self {
            node_id,
            geometry,
            input,
            _connection: connection,
            _control: control,
            _screen_session: screen_session,
            _stream: stream,
        })
    }
}

impl SessionSource for MutterSource {
    fn node_id(&self) -> u32 {
        self.node_id
    }

    fn geometry_handle(&self) -> super::source::GeometryHandle {
        Arc::clone(&self.geometry)
    }

    fn pipewire_fd(&self) -> Result<Option<OwnedFd>, BackendError> {
        Ok(None)
    }

    fn input(&self) -> Input {
        self.input.clone()
    }
}

/// The clipboard of a direct Mutter remote session: it owns the selection
/// through `org.gnome.Mutter.RemoteDesktop.Session` and answers every
/// selection transfer for as long as it owns it, so a pasted text lands in
/// the target and a restored selection stays readable.
///
/// The session interface is used on every Mutter version: the newer
/// `org.gnome.Mutter.Clipboard` interface only exists from Mutter 51 on, and
/// both interfaces emit the same signals (the session one with the mime
/// types wrapped for older clients), so one interface keeps a single code
/// path. Clipboard content is never logged or traced.
pub(super) struct MutterClipboard {
    session: Proxy<'static>,
    shared: Arc<Mutex<MutterClipboardShared>>,
    served: tokio::sync::Mutex<mpsc::Receiver<(String, u32, u64)>>,
}

#[derive(Default)]
struct MutterClipboardShared {
    /// The selection this session currently offers; empty while it offers
    /// nothing.
    content: Vec<SelectionContent>,
    /// Whether this session currently owns the selection.
    owns: bool,
    /// The mime types of the current clipboard owner, as last reported by
    /// the SelectionOwnerChanged signal.
    owner_mime_types: Vec<String>,
    /// Counts the SelectionOwnerChanged signals. Mutter's clipboard manager
    /// copies every new owner (meta-clipboard-manager.c keeps a saved copy
    /// so it can take over when the owner dies): that read is served right
    /// before the owner signal of the same change, so it carries an older
    /// epoch than the target app's read, which happens afterwards. The
    /// paste wait only counts transfers stamped with the epoch that is
    /// current when it looks at them.
    owner_epoch: u64,
}

impl MutterClipboard {
    /// Enable the clipboard on a Mutter remote session and start answering
    /// its selection transfers. Returns `None` when clipboard access is
    /// switched off through the environment or Mutter refuses it; the rest
    /// of the session keeps working either way and untypeable text is then
    /// refused as before.
    async fn connect(connection: &Connection, session_path: &str) -> Result<Self, BackendError> {
        if std::env::var("HELLO_WAYLAND_NO_CLIPBOARD").ok().as_deref() == Some("1") {
            tracing::debug!("wayland: clipboard paste is disabled by HELLO_WAYLAND_NO_CLIPBOARD");
            return Err(BackendError::Connect("clipboard paste is disabled".into()));
        }
        let session = proxy_at(
            connection,
            "org.gnome.Mutter.RemoteDesktop",
            session_path,
            "org.gnome.Mutter.RemoteDesktop.Session",
        )
        .await?;
        // Subscribe before enabling: Mutter reports the current owner right
        // away when it enables the clipboard, and the worker buffers those
        // mime types for the first save.
        let transfers = session
            .receive_signal("SelectionTransfer")
            .await
            .map_err(|error| clipboard_error("could not subscribe to SelectionTransfer", error))?;
        let owners = session
            .receive_signal("SelectionOwnerChanged")
            .await
            .map_err(|error| {
                clipboard_error("could not subscribe to SelectionOwnerChanged", error)
            })?;
        let shared = Arc::new(Mutex::new(MutterClipboardShared::default()));
        let (served_sender, served_receiver) = mpsc::channel(32);
        let no_options = (HashMap::<String, OwnedVariant>::new(),);
        session
            .call::<_, _, ()>("EnableClipboard", &no_options)
            .await
            .map_err(|error| clipboard_error("Mutter EnableClipboard", error))?;
        tokio::spawn(mutter_clipboard_worker(
            session.clone(),
            transfers,
            owners,
            Arc::clone(&shared),
            served_sender,
        ));
        Ok(Self {
            session,
            shared,
            served: tokio::sync::Mutex::new(served_receiver),
        })
    }
}

#[async_trait::async_trait]
impl ClipboardRoute for MutterClipboard {
    async fn owner_mime_types(&self) -> Result<Vec<String>, BackendError> {
        Ok(clipboard_shared(&self.shared).owner_mime_types.clone())
    }

    async fn read_selection(&self, mime_type: &str) -> Result<Vec<u8>, BackendError> {
        let body = (mime_type,);
        let fd = self
            .session
            .call::<_, _, zbus::wire::OwnedFd>("SelectionRead", &body)
            .await
            .map_err(|error| {
                clipboard_error("Mutter SelectionRead could not open the transfer", error)
            })?;
        tokio::task::spawn_blocking(move || read_selection_fd(fd))
            .await
            .map_err(|error| BackendError::Input(format!("clipboard read task ended: {error}")))?
    }

    async fn set_selection(&self, content: Vec<SelectionContent>) -> Result<(), BackendError> {
        if content.is_empty() {
            return self.clear_selection().await;
        }
        let mime_types: Vec<String> = content
            .iter()
            .map(|entry| entry.mime_type.clone())
            .collect();
        let mut dict = HashMap::new();
        dict.insert("mime-types".to_owned(), owned_variant_array(&mime_types)?);
        let options = (dict,);
        // Mutter can deliver the first transfer for the new ownership while
        // the SetSelection call is still running, so the offering must be in
        // place before the call. If the call fails the previous offering is
        // put back; a failed call never made this session the owner, so no
        // transfer could have read the new one either way.
        let previous = {
            let mut shared = clipboard_shared(&self.shared);
            std::mem::replace(&mut shared.content, content)
        };
        if let Err(error) = self
            .session
            .call::<_, _, ()>("SetSelection", &options)
            .await
        {
            clipboard_shared(&self.shared).content = previous;
            return Err(clipboard_error("Mutter SetSelection", error));
        }
        clipboard_shared(&self.shared).owns = true;
        Ok(())
    }

    async fn clear_selection(&self) -> Result<(), BackendError> {
        let no_options = (HashMap::<String, OwnedVariant>::new(),);
        self.session
            .call::<_, _, ()>("SetSelection", &no_options)
            .await
            .map_err(|error| clipboard_error("Mutter SetSelection (clear)", error))?;
        {
            let mut shared = clipboard_shared(&self.shared);
            shared.content = Vec::new();
            shared.owns = false;
        }
        Ok(())
    }

    fn owns_selection(&self) -> bool {
        clipboard_shared(&self.shared).owns
    }

    async fn wait_transfer_settled(&self, mime_type: &str, timeout: Duration) -> bool {
        let deadline = tokio::time::Instant::now() + timeout;
        let mut served_paste = false;
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            // Before the paste's own transfer was served the wait runs to
            // the deadline; afterwards every transfer resets a SETTLE window,
            // so it only ends once the selection has been quiet for SETTLE
            // (see the SETTLE docs for why an early restore races the paste).
            let wait = if served_paste {
                SETTLE.min(remaining)
            } else {
                remaining
            };
            let received = {
                let mut served = self.served.lock().await;
                tokio::time::timeout(wait, served.recv()).await
            };
            match received {
                Ok(Some((served_mime, _, stamp))) => {
                    // Only the target's read counts: Mutter's clipboard
                    // manager copies this session on every ownership change
                    // and its read is served before the owner signal of that
                    // change, so it carries an older stamp (see
                    // MutterClipboardShared::owner_epoch).
                    if served_mime == mime_type
                        && stamp == clipboard_shared(&self.shared).owner_epoch
                    {
                        served_paste = true;
                    }
                }
                // The worker ended (session gone) or the wait ran out:
                // quiet for SETTLE, or the overall deadline passed.
                Ok(None) | Err(_) => return served_paste,
            }
        }
    }
}

/// Consumes the clipboard signals of one Mutter session: it answers every
/// incoming selection transfer from the current offering and tracks whether
/// the session still owns the selection.
async fn mutter_clipboard_worker(
    session: Proxy<'static>,
    mut transfers: SignalStream<'static>,
    mut owners: SignalStream<'static>,
    shared: Arc<Mutex<MutterClipboardShared>>,
    served: mpsc::Sender<(String, u32, u64)>,
) {
    loop {
        // Biased towards transfers: when a transfer and an owner signal are
        // both pending, the transfer must be stamped first, because the
        // manager's read of a new owner is always served before the owner
        // signal of that same change.
        tokio::select! {
            biased;
            transfer = transfers.next() => {
                let Some(message) = transfer else {
                    break;
                };
                let Ok((mime_type, serial)) = message.body().deserialize::<(String, u32)>()
                else {
                    tracing::debug!("clipboard transfer signal had an unexpected shape");
                    continue;
                };
                let stamp = clipboard_shared(&shared).owner_epoch;
                serve_mutter_transfer(&session, &shared, &mime_type, serial).await;
                if served.send((mime_type, serial, stamp)).await.is_err() {
                    break;
                }
            }
            owner = owners.next() => {
                let Some(message) = owner else { break };
                let Ok((options,)) = message
                    .body()
                    .deserialize::<(HashMap<String, OwnedVariant>,)>()
                else {
                    tracing::debug!("clipboard owner signal had an unexpected shape");
                    continue;
                };
                let is_owner = options
                    .get("session-is-owner")
                    .and_then(|value| bool::try_from(value).ok());
                let mime_types = mime_types_from_options(&options);
                let mut shared = clipboard_shared(&shared);
                shared.owns = is_owner.unwrap_or(false);
                shared.owner_mime_types = mime_types;
                shared.owner_epoch += 1;
            }
        }
    }
}

/// Answers one selection transfer: writes the offered content of the mime
/// type through the fd Mutter hands out, or reports the transfer failed
/// when this session offers nothing for it.
async fn serve_mutter_transfer(
    session: &Proxy<'static>,
    shared: &Mutex<MutterClipboardShared>,
    mime_type: &str,
    serial: u32,
) {
    let data = clipboard_shared(shared)
        .content
        .iter()
        .find(|entry| entry.mime_type == mime_type)
        .map(|entry| entry.data.clone());
    let Some(data) = data else {
        tracing::debug!(
            mime_type,
            "clipboard transfer for a mime type this session does not offer"
        );
        let _ = session
            .call::<_, _, ()>("SelectionWriteDone", &(serial, false))
            .await;
        return;
    };
    let write_body = (serial,);
    let fd = match session
        .call::<_, _, zbus::wire::OwnedFd>("SelectionWrite", &write_body)
        .await
    {
        Ok(fd) => fd,
        Err(error) => {
            tracing::debug!(%error, serial, "Mutter SelectionWrite could not open the transfer");
            let _ = session
                .call::<_, _, ()>("SelectionWriteDone", &(serial, false))
                .await;
            return;
        }
    };
    // The pipe may hold more than its buffer, so the write runs off the
    // runtime; closing the fd ends the transfer either way.
    let success = tokio::task::spawn_blocking(move || {
        use std::io::Write as _;
        let mut file = std::fs::File::from(OwnedFd::from(fd));
        file.write_all(&data).and_then(|()| file.flush()).is_ok()
    })
    .await
    .unwrap_or(false);
    let _ = session
        .call::<_, _, ()>("SelectionWriteDone", &(serial, success))
        .await;
}

/// How long a clipboard read waits for the transfer to deliver the content
/// before giving up. A saved selection of up to `SAVE_LIMIT` arrives in
/// milliseconds; far more than that means the transfer is stuck.
const READ_TIMEOUT: Duration = Duration::from_secs(10);

fn read_selection_fd(fd: zbus::wire::OwnedFd) -> Result<Vec<u8>, BackendError> {
    use std::{
        io::{ErrorKind, Read as _},
        time::Instant,
    };
    let mut file = std::fs::File::from(OwnedFd::from(fd));
    // Mutter hands out a non-blocking pipe and fills it from an asynchronous
    // selection transfer, so a read can hit EAGAIN before the data arrives.
    // Wait for the pipe instead of switching its flags: the read then ends
    // when the transfer delivers the content and closes the write end, and
    // it also works when the fd arrives blocking.
    let deadline = Instant::now() + READ_TIMEOUT;
    let mut data = Vec::new();
    let mut buffer = [0u8; 8192];
    loop {
        match file.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => data.extend_from_slice(&buffer[..count]),
            Err(error) if error.kind() == ErrorKind::WouldBlock => {
                if Instant::now() >= deadline {
                    return Err(BackendError::Input(
                        "the clipboard transfer did not deliver its content in time".into(),
                    ));
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(error) => {
                return Err(BackendError::Input(format!(
                    "could not read the clipboard content: {error}"
                )));
            }
        }
    }
    Ok(data)
}

fn clipboard_shared(
    shared: &Mutex<MutterClipboardShared>,
) -> std::sync::MutexGuard<'_, MutterClipboardShared> {
    shared.lock().unwrap_or_else(|error| error.into_inner())
}

fn owned_variant_array(values: &[String]) -> Result<OwnedVariant, BackendError> {
    OwnedVariant::try_from(zbus::wire::Variant::from(values.to_vec())).map_err(|error| {
        BackendError::Input(format!("could not encode clipboard mime types: {error}"))
    })
}

/// The mime types of a SelectionOwnerChanged options dict. Mutter 50 wraps
/// them in a `(as)` tuple for older clients and Mutter 51 emits the plain
/// `as` on its newer interface while the session interface keeps the wrapped
/// form, so both shapes are accepted.
fn mime_types_from_options(options: &HashMap<String, OwnedVariant>) -> Vec<String> {
    let Some(value) = options.get("mime-types") else {
        return Vec::new();
    };
    let Ok(cloned) = value.try_clone() else {
        return Vec::new();
    };
    strings_from_variant(&zbus::wire::Variant::from(cloned))
}

fn strings_from_variant(variant: &zbus::wire::Variant) -> Vec<String> {
    match variant {
        zbus::wire::Variant::Array(array) => array
            .inner()
            .iter()
            .filter_map(string_from_variant)
            .collect(),
        zbus::wire::Variant::Structure(structure) => structure
            .fields()
            .first()
            .map(strings_from_variant)
            .unwrap_or_default(),
        zbus::wire::Variant::Variant(inner) => strings_from_variant(inner),
        _ => Vec::new(),
    }
}

fn string_from_variant(variant: &zbus::wire::Variant) -> Option<String> {
    match variant {
        zbus::wire::Variant::Str(string) => Some(string.to_string()),
        _ => None,
    }
}

fn clipboard_error(step: &str, error: impl std::fmt::Display) -> BackendError {
    BackendError::Connect(format!("{step}: {error}"))
}

async fn proxy(
    connection: &Connection,
    destination: &'static str,
    path: &'static str,
    interface: &'static str,
) -> Result<Proxy<'static>, BackendError> {
    Proxy::new_owned(connection.clone(), destination, path, interface)
        .await
        .map_err(|error| connect_error("could not create Mutter D-Bus proxy", error))
}

async fn proxy_at(
    connection: &Connection,
    destination: &'static str,
    path: &str,
    interface: &'static str,
) -> Result<Proxy<'static>, BackendError> {
    let path = zbus::wire::ObjectPath::try_from(path.to_owned())
        .map_err(|error| connect_error("Mutter returned an invalid object path", error))?;
    Proxy::new_owned(connection.clone(), destination, path, interface)
        .await
        .map_err(|error| connect_error("could not create Mutter session proxy", error))
}

async fn wait_for_node(stream: &mut zbus::proxy::SignalStream<'_>) -> Result<u32, BackendError> {
    let message = tokio::time::timeout(Duration::from_secs(5), stream.next())
        .await
        .map_err(|_| {
            BackendError::Connect(
                "timed out waiting for Mutter PipeWireStreamAdded after Start".into(),
            )
        })?
        .ok_or_else(|| {
            BackendError::Connect(
                "Mutter stream signal stream ended before a node was announced".into(),
            )
        })?;
    let (node_id,): (u32,) = message
        .body()
        .deserialize()
        .map_err(|error| connect_error("could not decode Mutter PipeWireStreamAdded", error))?;
    Ok(node_id)
}

fn tuple_parameter(parameters: &HashMap<String, OwnedVariant>, name: &str) -> Option<(i32, i32)> {
    parameters.get(name).and_then(|value| {
        let value = value.try_clone().ok()?;
        <(i32, i32)>::try_from(value).ok()
    })
}

fn string_variant(value: String) -> Result<OwnedVariant, String> {
    OwnedVariant::try_from(zbus::Variant::from(value)).map_err(|error| error.to_string())
}

fn positive_size(size: (i32, i32)) -> (u32, u32) {
    (
        u32::try_from(size.0).unwrap_or(0),
        u32::try_from(size.1).unwrap_or(0),
    )
}

fn connect_error(step: impl std::fmt::Display, error: impl std::fmt::Display) -> BackendError {
    BackendError::Connect(format!("{step}: {error}"))
}

fn input_error(step: &str, error: impl std::fmt::Display) -> BackendError {
    BackendError::Input(format!("{step}: {error}"))
}

#[cfg(test)]
mod tests {
    use super::{OwnedVariant, mime_types_from_options, strings_from_variant};
    use std::collections::HashMap;
    use zbus::wire::{StructureBuilder, Variant};

    fn options_with_mime_types(value: OwnedVariant) -> HashMap<String, OwnedVariant> {
        let mut options = HashMap::new();
        options.insert("mime-types".to_owned(), value);
        options
    }

    #[test]
    fn plain_string_array_mime_types_are_read() {
        // The shape of the newer org.gnome.Mutter.Clipboard interface.
        let variant = Variant::from(vec!["text/plain;charset=utf-8".to_string()]);
        let value = OwnedVariant::try_from(variant).unwrap();
        let options = options_with_mime_types(value);
        assert_eq!(
            mime_types_from_options(&options),
            vec!["text/plain;charset=utf-8"]
        );
    }

    #[test]
    fn wrapped_string_array_mime_types_are_unwrapped() {
        // The shape the session interface keeps for older clients: the
        // array wrapped in a (as) tuple.
        let structure = StructureBuilder::new()
            .add_field(vec!["text/plain".to_string(), "text/html".to_string()])
            .build()
            .unwrap();
        let value = OwnedVariant::try_from(Variant::Structure(structure)).unwrap();
        let options = options_with_mime_types(value);
        assert_eq!(
            mime_types_from_options(&options),
            vec!["text/plain", "text/html"]
        );
    }

    #[test]
    fn missing_or_odd_mime_types_yield_nothing() {
        assert!(mime_types_from_options(&HashMap::new()).is_empty());
        let variant = Variant::from(42u32);
        let value = OwnedVariant::try_from(variant).unwrap();
        let options = options_with_mime_types(value);
        assert!(mime_types_from_options(&options).is_empty());
        assert!(strings_from_variant(&Variant::Bool(true)).is_empty());
    }
}
