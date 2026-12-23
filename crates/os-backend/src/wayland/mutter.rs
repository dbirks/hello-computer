//! Direct GNOME Mutter D-Bus source for the sandbox's headless compositor.
//!
//! This path deliberately has no consent dialog. It is enabled only by the
//! backend after both sandbox environment variables have been checked.

use std::{collections::HashMap, fmt, os::fd::OwnedFd, sync::Arc, time::Duration};

use agent_types::BackendError;
use futures_util::StreamExt as _;
use zbus::{
    Connection, Proxy,
    wire::{OwnedObjectPath, OwnedVariant},
};

use super::{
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
        let remote_control: Arc<dyn RemoteControl> = control.clone();
        let input = Input::new(remote_control, node_id, Arc::clone(&geometry), eis_fd);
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
