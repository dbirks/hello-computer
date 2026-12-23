//! XDG Desktop Portal screen capture and remote input.

use std::{
    collections::HashMap,
    fmt,
    fs::{self, OpenOptions},
    os::fd::OwnedFd,
    os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _},
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};

use agent_types::BackendError;
use ashpd::{
    desktop::{
        PersistMode, ResponseError, Session,
        clipboard::{Clipboard, RequestClipboardOptions, SetSelectionOptions},
        remote_desktop::{
            Axis, DeviceType, KeyState, NotifyKeyboardKeycodeOptions, NotifyKeyboardKeysymOptions,
            NotifyPointerAxisDiscreteOptions, NotifyPointerButtonOptions,
            NotifyPointerMotionAbsoluteOptions, RemoteDesktop, SelectDevicesOptions,
        },
        screencast::{CursorMode, Screencast, SelectSourcesOptions, SourceType},
    },
    wire::OwnedFd as ZbusOwnedFd,
};
use futures_util::StreamExt as _;
use tokio::sync::mpsc;
use zbus::{
    Proxy,
    proxy::SignalStream,
    wire::{OwnedObjectPath, OwnedVariant, Variant},
};

use super::{
    clipboard::{ClipboardRoute, SelectionContent, SETTLE},
    coords::StreamGeometry,
    input::{Input, RemoteControl, ScrollAxis},
    source::{SessionSource, geometry_handle},
};

pub struct PortalSource {
    node_id: u32,
    geometry: super::source::GeometryHandle,
    input: Input,
    pipewire_fd: OwnedFd,
    // These objects keep the combined portal session alive for as long as the
    // capture and input handles are in use.
    _control: Arc<PortalControl>,
    _screencast: Screencast,
}

impl fmt::Debug for PortalSource {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PortalSource")
            .field("node_id", &self.node_id)
            .field("geometry", &self.geometry())
            .finish_non_exhaustive()
    }
}

struct PortalControl {
    remote: RemoteDesktop,
    session: Arc<Session<RemoteDesktop>>,
}

#[async_trait::async_trait]
impl RemoteControl for PortalControl {
    async fn absolute(&self, stream: u32, x: f64, y: f64) -> Result<(), BackendError> {
        self.remote
            .notify_pointer_motion_absolute(
                &self.session,
                stream,
                x,
                y,
                NotifyPointerMotionAbsoluteOptions::default(),
            )
            .await
            .map_err(|error| input_error("portal absolute pointer motion", error))
    }

    async fn pointer_button(&self, button: i32, pressed: bool) -> Result<(), BackendError> {
        self.remote
            .notify_pointer_button(
                &self.session,
                button,
                key_state(pressed),
                NotifyPointerButtonOptions::default(),
            )
            .await
            .map_err(|error| input_error("portal pointer button", error))
    }

    async fn scroll(&self, axis: ScrollAxis, steps: i32) -> Result<(), BackendError> {
        let axis = match axis {
            ScrollAxis::Vertical => Axis::Vertical,
            ScrollAxis::Horizontal => Axis::Horizontal,
        };
        self.remote
            .notify_pointer_axis_discrete(
                &self.session,
                axis,
                steps,
                NotifyPointerAxisDiscreteOptions::default(),
            )
            .await
            .map_err(|error| input_error("portal pointer scroll", error))
    }

    async fn keycode(&self, keycode: u32, pressed: bool) -> Result<(), BackendError> {
        let keycode = i32::try_from(keycode)
            .map_err(|_| BackendError::Input("portal keycode is out of range".into()))?;
        self.remote
            .notify_keyboard_keycode(
                &self.session,
                keycode,
                key_state(pressed),
                NotifyKeyboardKeycodeOptions::default(),
            )
            .await
            .map_err(|error| input_error("portal keyboard keycode", error))
    }

    async fn keysym(&self, keysym: u32, pressed: bool) -> Result<(), BackendError> {
        let keysym = i32::try_from(keysym)
            .map_err(|_| BackendError::Input("portal keysym is out of range".into()))?;
        self.remote
            .notify_keyboard_keysym(
                &self.session,
                keysym,
                key_state(pressed),
                NotifyKeyboardKeysymOptions::default(),
            )
            .await
            .map_err(|error| input_error("portal keyboard keysym", error))
    }
}

impl PortalSource {
    pub async fn connect() -> Result<Self, BackendError> {
        tracing::debug!("wayland: creating combined RemoteDesktop and ScreenCast session");
        let remote = RemoteDesktop::new()
            .await
            .map_err(|error| connect_error("RemoteDesktop portal is unavailable", error))?;
        let screencast = Screencast::new()
            .await
            .map_err(|error| connect_error("ScreenCast portal is unavailable", error))?;
        let session = Arc::new(
            remote
                .create_session(Default::default())
                .await
                .map_err(|error| connect_error("could not create RemoteDesktop session", error))?,
        );
        // The clipboard must be requested on this session before it starts,
        // or the portal will never offer a clipboard toggle for it. The
        // request is fire-and-forget: a portal without the Clipboard
        // interface, or one that declines, simply leaves us without a route
        // and untypeable text is refused as before.
        let clipboard_proxy = if std::env::var("HELLO_WAYLAND_NO_CLIPBOARD").ok().as_deref()
            == Some("1")
        {
            tracing::debug!("wayland: portal clipboard is disabled by HELLO_WAYLAND_NO_CLIPBOARD");
            None
        } else {
            Clipboard::new().await.ok()
        };
        if let Some(proxy) = &clipboard_proxy
            && let Err(error) = proxy
                .request::<RemoteDesktop>(&session, RequestClipboardOptions {})
                .await
        {
            tracing::debug!(%error, "portal clipboard request was declined; untypeable text will be refused");
        }
        let token_path = token_path();
        let saved_token = if remote.version() >= 2 {
            read_token(&token_path).unwrap_or_else(|error| {
                tracing::debug!(%error, "could not read previous portal restore token");
                None
            })
        } else {
            None
        };
        let mut device_options =
            SelectDevicesOptions::default().set_devices(DeviceType::KEYBOARD | DeviceType::POINTER);
        if remote.version() >= 2 {
            device_options = device_options.set_persist_mode(PersistMode::ExplicitlyRevoked);
            if let Some(token) = saved_token.as_deref() {
                device_options = device_options.set_restore_token(token);
            }
        }

        remote
            .select_devices(&session, device_options)
            .await
            .and_then(|request| request.response())
            .map_err(|error| connect_error("could not select remote input devices", error))?;
        // For a combined session persistence belongs to RemoteDesktop, not
        // ScreenCast. ScreenCast only selects the monitor on this session.
        let mut source_options = SelectSourcesOptions::default()
            .set_sources(SourceType::MONITOR)
            .set_multiple(false);
        if screencast.version() >= 2 {
            source_options = source_options.set_cursor_mode(CursorMode::HIDDEN);
        }
        screencast
            .select_sources(&session, source_options)
            .await
            .and_then(|request| request.response())
            .map_err(|error| connect_error("could not select a screen to share", error))?;

        tracing::debug!("wayland: waiting for portal permission to start the combined session");
        let selected = remote
            .start(&session, None, Default::default())
            .await
            .and_then(|request| request.response())
            .map_err(start_error)?;
        let stream = selected
            .streams()
            .iter()
            .find(|stream| stream.source_type() != Some(SourceType::WINDOW))
            .or_else(|| selected.streams().first())
            .ok_or_else(|| {
                BackendError::Connect(
                    "portal started without returning a screen capture stream".into(),
                )
            })?;
        let node_id = stream.pipe_wire_node_id();
        let logical_size = stream.size().unwrap_or((0, 0));
        let logical_position = stream.position().unwrap_or((0, 0));
        let frame_px = positive_size(logical_size);
        let geometry = geometry_handle(StreamGeometry::new(
            frame_px,
            logical_size,
            logical_position,
        ));
        if let Some(token) = selected.restore_token()
            && let Err(error) = write_token(&token_path, token)
        {
            tracing::warn!(
                %error,
                "could not save portal restore token; continuing without persisted restoration"
            );
        }
        let pipewire_fd = screencast
            .open_pipe_wire_remote(&session, Default::default())
            .await
            .map_err(|error| connect_error("could not open the portal PipeWire remote", error))?;
        let eis_fd = remote
            .connect_to_eis(&session, Default::default())
            .await
            .map_err(|error| {
                tracing::debug!(%error, "portal EIS is unavailable; notify calls will be used");
                error
            })
            .ok();
        let control = Arc::new(PortalControl {
            remote,
            session: Arc::clone(&session),
        });
        let remote_control: Arc<dyn RemoteControl> = control.clone();
        let clipboard: Option<Arc<dyn ClipboardRoute>> = match clipboard_proxy {
            Some(proxy) if selected.is_clipboard_enabled() => {
                match PortalClipboard::new(proxy, Arc::clone(&session)).await {
                    Ok(route) => Some(Arc::new(route)),
                    Err(error) => {
                        tracing::debug!(
                            %error,
                            "portal clipboard is unavailable; untypeable text will be refused"
                        );
                        None
                    }
                }
            }
            Some(_) => {
                tracing::debug!(
                    "portal clipboard was not enabled; untypeable text will be refused"
                );
                None
            }
            None => None,
        };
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
            pipewire_fd,
            _control: control,
            _screencast: screencast,
        })
    }
}

impl SessionSource for PortalSource {
    fn node_id(&self) -> u32 {
        self.node_id
    }

    fn geometry_handle(&self) -> super::source::GeometryHandle {
        Arc::clone(&self.geometry)
    }

    fn pipewire_fd(&self) -> Result<Option<OwnedFd>, BackendError> {
        self.pipewire_fd.try_clone().map(Some).map_err(|error| {
            BackendError::Capture(format!("could not clone portal PipeWire fd: {error}"))
        })
    }

    fn input(&self) -> Input {
        self.input.clone()
    }
}

/// The clipboard of a combined portal RemoteDesktop session: it owns the
/// selection through `org.freedesktop.portal.Clipboard` and answers every
/// selection transfer for as long as it owns it. The route only exists when
/// the portal exported the Clipboard interface and the user allowed the
/// clipboard for this session; otherwise untypeable text is refused.
///
/// Clipboard content is never logged or traced.
///
/// NOT TESTED ON A REAL DESKTOP: the container sandbox has no portal
/// Clipboard interface (the portal there exports no RemoteDesktop clipboard
/// support), so only the signal-shape parsing below has unit tests; the
/// method calls and signal subscriptions follow the portal documentation
/// and ashpd 0.14's clipboard module, which agree on the shapes.
pub(super) struct PortalClipboard {
    clipboard: Arc<Clipboard>,
    session: Arc<Session<RemoteDesktop>>,
    shared: Arc<Mutex<PortalClipboardShared>>,
    served: tokio::sync::Mutex<mpsc::Receiver<(String, u32)>>,
}

#[derive(Default)]
struct PortalClipboardShared {
    /// The selection this session currently offers; empty while it offers
    /// nothing.
    content: Vec<SelectionContent>,
    /// Whether this session currently owns the selection.
    owns: bool,
    /// The mime types of the current clipboard owner, as last reported by
    /// the SelectionOwnerChanged signal.
    owner_mime_types: Vec<String>,
}

impl PortalClipboard {
    async fn new(
        clipboard: Clipboard,
        session: Arc<Session<RemoteDesktop>>,
    ) -> Result<Self, BackendError> {
        let clipboard = Arc::new(clipboard);
        // ashpd's own signal streams borrow the Clipboard and so cannot be
        // moved into a worker. A raw proxy on the same connection yields the
        // two clipboard signals as independent 'static streams instead. The
        // portal emits them on the Desktop path with the Clipboard interface.
        let connection = clipboard.connection().clone();
        let path = zbus::wire::ObjectPath::try_from("/org/freedesktop/portal/desktop".to_owned())
            .map_err(|error| connect_error("portal clipboard object path", error))?;
        let signals = Proxy::new_owned(
            connection,
            "org.freedesktop.portal.Desktop",
            path,
            "org.freedesktop.portal.Clipboard",
        )
        .await
        .map_err(|error| connect_error("could not create the portal clipboard proxy", error))?;
        let transfers = signals
            .receive_signal("SelectionTransfer")
            .await
            .map_err(|error| {
                connect_error("could not subscribe to portal clipboard transfers", error)
            })?;
        let owners = signals
            .receive_signal("SelectionOwnerChanged")
            .await
            .map_err(|error| {
                connect_error(
                    "could not subscribe to portal clipboard owner changes",
                    error,
                )
            })?;
        let shared = Arc::new(Mutex::new(PortalClipboardShared::default()));
        let (served_sender, served_receiver) = mpsc::channel(32);
        tokio::spawn(portal_clipboard_worker(
            Arc::clone(&clipboard),
            Arc::clone(&session),
            transfers,
            owners,
            Arc::clone(&shared),
            served_sender,
        ));
        Ok(Self {
            clipboard,
            session,
            shared,
            served: tokio::sync::Mutex::new(served_receiver),
        })
    }
}

#[async_trait::async_trait]
impl ClipboardRoute for PortalClipboard {
    async fn owner_mime_types(&self) -> Result<Vec<String>, BackendError> {
        Ok(portal_shared(&self.shared).owner_mime_types.clone())
    }

    async fn read_selection(&self, mime_type: &str) -> Result<Vec<u8>, BackendError> {
        let fd = self
            .clipboard
            .selection_read::<RemoteDesktop>(&self.session, mime_type)
            .await
            .map_err(|error| {
                connect_error("portal SelectionRead could not open the transfer", error)
            })?;
        tokio::task::spawn_blocking(move || read_portal_selection_fd(fd))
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
        let mime_refs: Vec<&str> = mime_types.iter().map(String::as_str).collect();
        let options = SetSelectionOptions::default().set_mime_types(&mime_refs);
        // See MutterClipboard::set_selection: the offering must be in place
        // before the call, because the portal can deliver the first transfer
        // for the new ownership while the call is still running.
        let previous = {
            let mut shared = portal_shared(&self.shared);
            std::mem::replace(&mut shared.content, content)
        };
        if let Err(error) = self
            .clipboard
            .set_selection::<RemoteDesktop>(&self.session, options)
            .await
        {
            portal_shared(&self.shared).content = previous;
            return Err(connect_error("portal SetSelection", error));
        }
        portal_shared(&self.shared).owns = true;
        Ok(())
    }

    async fn clear_selection(&self) -> Result<(), BackendError> {
        self.clipboard
            .set_selection::<RemoteDesktop>(&self.session, SetSelectionOptions::default())
            .await
            .map_err(|error| connect_error("portal SetSelection (clear)", error))?;
        {
            let mut shared = portal_shared(&self.shared);
            shared.content = Vec::new();
            shared.owns = false;
        }
        Ok(())
    }

    fn owns_selection(&self) -> bool {
        portal_shared(&self.shared).owns
    }

    async fn wait_transfer_settled(&self, mime_type: &str, timeout: Duration) -> bool {
        let deadline = tokio::time::Instant::now() + timeout;
        let mut served_paste = false;
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            // See MutterClipboard::wait_transfer_settled: after the paste's
            // transfer was served, every transfer resets a SETTLE window so
            // the restore never races a late read.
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
                Ok(Some((served_mime, _))) => {
                    if !served_paste && served_mime == mime_type {
                        served_paste = true;
                    }
                }
                Ok(None) | Err(_) => return served_paste,
            }
        }
    }
}

/// Consumes the clipboard signals of one portal session: it answers every
/// incoming selection transfer from the current offering and tracks whether
/// the session still owns the selection.
async fn portal_clipboard_worker(
    clipboard: Arc<Clipboard>,
    session: Arc<Session<RemoteDesktop>>,
    mut transfers: SignalStream<'static>,
    mut owners: SignalStream<'static>,
    shared: Arc<Mutex<PortalClipboardShared>>,
    served: mpsc::Sender<(String, u32)>,
) {
    loop {
        tokio::select! {
            transfer = transfers.next() => {
                let Some(message) = transfer else { break };
                let Ok((_handle, mime_type, serial)) = message
                    .body()
                    .deserialize::<(OwnedObjectPath, String, u32)>()
                else {
                    tracing::debug!("portal clipboard transfer signal had an unexpected shape");
                    continue;
                };
                serve_portal_transfer(&clipboard, &shared, &session, &mime_type, serial).await;
                if served.send((mime_type, serial)).await.is_err() {
                    break;
                }
            }
            owner = owners.next() => {
                let Some(message) = owner else { break };
                let Ok((_handle, options)) = message
                    .body()
                    .deserialize::<(OwnedObjectPath, HashMap<String, OwnedVariant>)>()
                else {
                    tracing::debug!("portal clipboard owner signal had an unexpected shape");
                    continue;
                };
                let is_owner = options
                    .get("session_is_owner")
                    .and_then(|value| bool::try_from(value).ok());
                let mime_types = portal_mime_types(&options);
                let mut shared = portal_shared(&shared);
                shared.owns = is_owner.unwrap_or(false);
                shared.owner_mime_types = mime_types;
            }
        }
    }
}

/// Answers one selection transfer: writes the offered content of the mime
/// type through the fd the portal hands out, or reports the transfer failed
/// when this session offers nothing for it.
async fn serve_portal_transfer(
    clipboard: &Clipboard,
    shared: &Mutex<PortalClipboardShared>,
    session: &Session<RemoteDesktop>,
    mime_type: &str,
    serial: u32,
) {
    let data = portal_shared(shared)
        .content
        .iter()
        .find(|entry| entry.mime_type == mime_type)
        .map(|entry| entry.data.clone());
    let Some(data) = data else {
        tracing::debug!(
            mime_type,
            "portal clipboard transfer for a mime type this session does not offer"
        );
        let _ = clipboard
            .selection_write_done::<RemoteDesktop>(session, serial, false)
            .await;
        return;
    };
    let fd = match clipboard
        .selection_write::<RemoteDesktop>(session, serial)
        .await
    {
        Ok(fd) => fd,
        Err(error) => {
            tracing::debug!(
                %error,
                serial,
                "portal SelectionWrite could not open the transfer"
            );
            let _ = clipboard
                .selection_write_done::<RemoteDesktop>(session, serial, false)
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
    let _ = clipboard
        .selection_write_done::<RemoteDesktop>(session, serial, success)
        .await;
}

fn read_portal_selection_fd(fd: ZbusOwnedFd) -> Result<Vec<u8>, BackendError> {
    use std::io::Read as _;
    let mut file = std::fs::File::from(OwnedFd::from(fd));
    let mut data = Vec::new();
    file.read_to_end(&mut data).map_err(|error| {
        BackendError::Input(format!("could not read the clipboard content: {error}"))
    })?;
    Ok(data)
}

fn portal_shared(
    shared: &Mutex<PortalClipboardShared>,
) -> std::sync::MutexGuard<'_, PortalClipboardShared> {
    shared.lock().unwrap_or_else(|error| error.into_inner())
}

/// The mime types of a portal SelectionOwnerChanged options dict. The portal
/// spells its keys in snake_case and may wrap the array for older clients,
/// so both shapes are accepted.
fn portal_mime_types(options: &HashMap<String, OwnedVariant>) -> Vec<String> {
    let Some(value) = options.get("mime_types") else {
        return Vec::new();
    };
    let Ok(cloned) = value.try_clone() else {
        return Vec::new();
    };
    portal_strings_from_variant(&Variant::from(cloned))
}

fn portal_strings_from_variant(variant: &Variant) -> Vec<String> {
    match variant {
        Variant::Array(array) => array
            .inner()
            .iter()
            .filter_map(portal_string_from_variant)
            .collect(),
        Variant::Structure(structure) => structure
            .fields()
            .first()
            .map(portal_strings_from_variant)
            .unwrap_or_default(),
        Variant::Variant(inner) => portal_strings_from_variant(inner),
        _ => Vec::new(),
    }
}

fn portal_string_from_variant(variant: &Variant) -> Option<String> {
    match variant {
        Variant::Str(string) => Some(string.to_string()),
        _ => None,
    }
}

fn key_state(pressed: bool) -> KeyState {
    if pressed {
        KeyState::Pressed
    } else {
        KeyState::Released
    }
}

fn positive_size(size: (i32, i32)) -> (u32, u32) {
    (
        u32::try_from(size.0).unwrap_or(0),
        u32::try_from(size.1).unwrap_or(0),
    )
}

fn token_path() -> PathBuf {
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/state")))
        .unwrap_or_else(|| PathBuf::from(".local/state"));
    base.join("hello-computer").join("portal_token")
}

fn read_token(path: &std::path::Path) -> std::io::Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(token) => {
            let token = token.trim();
            if token.is_empty() {
                Ok(None)
            } else {
                Ok(Some(token.to_owned()))
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn write_token(path: &std::path::Path, token: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    use std::io::Write as _;
    file.write_all(token.as_bytes())?;
    file.set_permissions(fs::Permissions::from_mode(0o600))?;
    file.sync_all()
}

fn connect_error(step: &str, error: impl std::fmt::Display) -> BackendError {
    BackendError::Connect(format!("{step}: {error}"))
}

fn input_error(step: &str, error: impl std::fmt::Display) -> BackendError {
    BackendError::Input(format!("{step}: {error}"))
}

fn start_error(error: ashpd::Error) -> BackendError {
    match error {
        ashpd::Error::Response(ResponseError::Cancelled) => BackendError::Connect(
            "the user declined the screen sharing or remote input permission prompt".into(),
        ),
        other => BackendError::Connect(format!("portal Start was not granted: {other}")),
    }
}

#[cfg(test)]
mod tests {
    use super::{OwnedVariant, portal_mime_types, portal_strings_from_variant};
    use std::collections::HashMap;
    use zbus::wire::{StructureBuilder, Variant};

    fn options_with_mime_types(value: OwnedVariant) -> HashMap<String, OwnedVariant> {
        let mut options = HashMap::new();
        options.insert("mime_types".to_owned(), value);
        options
    }

    #[test]
    fn plain_string_array_mime_types_are_read() {
        // The portal spells its option keys in snake_case and may send the
        // array unwrapped.
        let variant = Variant::from(vec!["text/plain;charset=utf-8".to_string()]);
        let value = OwnedVariant::try_from(variant).unwrap();
        let options = options_with_mime_types(value);
        assert_eq!(
            portal_mime_types(&options),
            vec!["text/plain;charset=utf-8"]
        );
    }

    #[test]
    fn wrapped_string_array_mime_types_are_unwrapped() {
        // Older portals wrap the array in a (as) tuple; the parser must
        // unwrap it instead of dropping the list.
        let structure = StructureBuilder::new()
            .add_field(vec!["text/plain".to_string(), "text/html".to_string()])
            .build()
            .unwrap();
        let value = OwnedVariant::try_from(Variant::Structure(structure)).unwrap();
        let options = options_with_mime_types(value);
        assert_eq!(
            portal_mime_types(&options),
            vec!["text/plain", "text/html"]
        );
    }

    #[test]
    fn missing_or_odd_mime_types_yield_nothing() {
        assert!(portal_mime_types(&HashMap::new()).is_empty());
        let variant = Variant::from(42u32);
        let value = OwnedVariant::try_from(variant).unwrap();
        let options = options_with_mime_types(value);
        assert!(portal_mime_types(&options).is_empty());
        assert!(portal_strings_from_variant(&Variant::Bool(true)).is_empty());
    }
}
