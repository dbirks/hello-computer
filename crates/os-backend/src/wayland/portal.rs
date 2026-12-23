//! XDG Desktop Portal screen capture and remote input.

use std::{
    fmt,
    fs::{self, OpenOptions},
    os::fd::OwnedFd,
    os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _},
    path::PathBuf,
    sync::Arc,
};

use agent_types::BackendError;
use ashpd::desktop::{
    PersistMode, ResponseError, Session,
    remote_desktop::{
        Axis, DeviceType, KeyState, NotifyKeyboardKeycodeOptions, NotifyKeyboardKeysymOptions,
        NotifyPointerAxisDiscreteOptions, NotifyPointerButtonOptions,
        NotifyPointerMotionAbsoluteOptions, RemoteDesktop, SelectDevicesOptions,
    },
    screencast::{CursorMode, Screencast, SelectSourcesOptions, SourceType},
};

use super::{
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
    session: Session<RemoteDesktop>,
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
        let session = remote
            .create_session(Default::default())
            .await
            .map_err(|error| connect_error("could not create RemoteDesktop session", error))?;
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
        let control = Arc::new(PortalControl { remote, session });
        let remote_control: Arc<dyn RemoteControl> = control.clone();
        let input = Input::new(remote_control, node_id, Arc::clone(&geometry), eis_fd);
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
