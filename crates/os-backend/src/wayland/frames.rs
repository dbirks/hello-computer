//! PipeWire capture thread and the latest-frame watch channel.

use std::{
    fmt,
    io::Cursor,
    os::fd::OwnedFd,
    sync::{
        Arc, Mutex, Once,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

use agent_types::{BackendError, Frame};
use image::RgbImage;
use pipewire as pw;
use pw::{properties::properties, spa};
use spa::{
    buffer::DataType,
    param::{
        ParamType,
        format::{FormatProperties, MediaSubtype, MediaType},
        video::{VideoFormat, VideoInfoRaw},
    },
    pod::{ChoiceValue, Object, Pod, Property, Value},
    utils::{Choice, ChoiceEnum, ChoiceFlags, Rectangle, SpaTypes},
};
use tokio::sync::watch;

use super::{
    pixels::{PixelLayout, copy_frame},
    source::{GeometryHandle, update_frame_size},
};

const FIRST_FRAME_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Clone)]
pub struct Frames {
    inner: Arc<FramesInner>,
}

struct FramesInner {
    receiver: watch::Receiver<Option<Arc<RgbImage>>>,
    stop: pw::channel::Sender<()>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl fmt::Debug for Frames {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("Frames").finish_non_exhaustive()
    }
}

impl Frames {
    pub fn start(
        node_id: u32,
        fd: Option<OwnedFd>,
        geometry: GeometryHandle,
    ) -> Result<Self, BackendError> {
        static INIT: Once = Once::new();
        INIT.call_once(pw::init);
        let (sender, receiver) = watch::channel(None);
        let (stop_sender, stop_receiver) = pw::channel::channel();
        let (startup_sender, startup_receiver) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("wayland-pipewire".into())
            .spawn(move || {
                let result = pipewire_main(
                    node_id,
                    fd,
                    geometry,
                    sender,
                    stop_receiver,
                    startup_sender.clone(),
                );
                if let Err(error) = result {
                    let _ = startup_sender.send(Err(error));
                }
            })
            .map_err(|error| {
                BackendError::Capture(format!("could not start PipeWire thread: {error}"))
            })?;
        match startup_receiver.recv_timeout(Duration::from_secs(3)) {
            Ok(Ok(())) => Ok(Self {
                inner: Arc::new(FramesInner {
                    receiver,
                    stop: stop_sender,
                    thread: Mutex::new(Some(thread)),
                }),
            }),
            Ok(Err(error)) => {
                let _ = thread.join();
                Err(BackendError::Capture(format!(
                    "PipeWire capture setup failed: {error}"
                )))
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                let _ = stop_sender.send(());
                let _ = thread.join();
                Err(BackendError::Capture(
                    "timed out waiting for PipeWire's monotonic clock during setup".into(),
                ))
            }
            Err(error) => {
                let _ = thread.join();
                Err(BackendError::Capture(format!(
                    "PipeWire thread ended during setup: {error}"
                )))
            }
        }
    }

    pub async fn capture(&self) -> Result<Frame, BackendError> {
        let started = Instant::now();
        let mut receiver = self.inner.receiver.clone();
        loop {
            if let Some(image) = receiver.borrow().clone() {
                return Ok(Frame {
                    image,
                    capture_time: started.elapsed(),
                });
            }
            let remaining = FIRST_FRAME_TIMEOUT.saturating_sub(started.elapsed());
            if remaining.is_zero() {
                return Err(BackendError::Capture(
                    "timed out after 3 seconds waiting for the first PipeWire frame".into(),
                ));
            }
            match tokio::time::timeout(remaining, receiver.changed()).await {
                Ok(Ok(())) => {}
                Ok(Err(_)) => {
                    return Err(BackendError::Capture(
                        "PipeWire capture thread stopped before delivering a frame".into(),
                    ));
                }
                Err(_) => {
                    return Err(BackendError::Capture(
                        "timed out after 3 seconds waiting for the first PipeWire frame".into(),
                    ));
                }
            }
        }
    }
}

impl Drop for FramesInner {
    fn drop(&mut self) {
        let _ = self.stop.send(());
        if let Some(thread) = self
            .thread
            .get_mut()
            .unwrap_or_else(|error| error.into_inner())
            .take()
        {
            let _ = thread.join();
        }
    }
}

struct CaptureState {
    format: VideoInfoRaw,
    sender: watch::Sender<Option<Arc<RgbImage>>>,
    geometry: GeometryHandle,
}

fn pipewire_main(
    node_id: u32,
    fd: Option<OwnedFd>,
    geometry: GeometryHandle,
    sender: watch::Sender<Option<Arc<RgbImage>>>,
    stop_receiver: pw::channel::Receiver<()>,
    startup: mpsc::Sender<Result<(), String>>,
) -> Result<(), String> {
    let mainloop = pw::main_loop::MainLoopRc::new(None).map_err(|error| error.to_string())?;
    let context =
        pw::context::ContextRc::new(&mainloop, None).map_err(|error| error.to_string())?;
    let core = match fd {
        Some(fd) => context.connect_fd_rc(fd, None),
        None => context.connect_rc(None),
    }
    .map_err(|error| format!("could not connect to PipeWire: {error}"))?;
    let stream = pw::stream::StreamRc::new(
        core,
        "hello-computer-wayland-capture",
        properties! {
            *pw::keys::MEDIA_TYPE => "Video",
            *pw::keys::MEDIA_CATEGORY => "Capture",
            *pw::keys::MEDIA_ROLE => "Screen",
        },
    )
    .map_err(|error| format!("could not create PipeWire stream: {error}"))?;
    let initial_size = geometry
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .frame_px;
    let state = CaptureState {
        format: VideoInfoRaw::new(),
        sender,
        geometry,
    };
    let format_geometry = Arc::clone(&state.geometry);
    let _listener = stream
        .add_local_listener_with_user_data(state)
        .param_changed(move |_, state, id, param| {
            if id != ParamType::Format.as_raw() {
                return;
            }
            let Some(param) = param else { return };
            let Ok((media_type, media_subtype)) = spa::param::format_utils::parse_format(param) else {
                return;
            };
            if media_type != MediaType::Video || media_subtype != MediaSubtype::Raw {
                return;
            }
            if let Err(error) = state.format.parse(param) {
                tracing::debug!(%error, "could not parse negotiated PipeWire video format");
                return;
            }
            let size = state.format.size();
            if let Err(error) = update_frame_size(&format_geometry, (size.width, size.height)) {
                tracing::debug!(%error, "could not update captured stream geometry");
            }
            tracing::debug!(format = ?state.format.format(), size = ?size, "negotiated PipeWire video format");
        })
        .process(|stream, state| {
            let Some(mut buffer) = stream.dequeue_buffer() else { return };
            let Some(data) = buffer.datas_mut().first_mut() else { return };
            if data.type_() != DataType::MemFd && data.type_() != DataType::MemPtr {
                tracing::debug!(type_ = ?data.type_(), "ignoring non-SHM PipeWire buffer");
                return;
            }
            let chunk = data.chunk();
            let stride = chunk.stride();
            let offset = chunk.offset() as usize;
            let chunk_size = chunk.size() as usize;
            let Some(bytes) = data.data() else { return };
            let size = state.format.size();
            let Some(layout) = PixelLayout::from_format(state.format.format()) else {
                tracing::debug!(format = ?state.format.format(), "ignoring unsupported PipeWire pixel format");
                return;
            };
            match copy_frame(bytes, size.width, size.height, stride, offset, chunk_size, layout) {
                Ok(image) => {
                    let _ = state.sender.send(Some(Arc::new(image)));
                }
                Err(error) => tracing::debug!(%error, "could not copy PipeWire frame"),
            }
        })
        .register()
        .map_err(|error| format!("could not register PipeWire stream callbacks: {error}"))?;
    let format_bytes = format_params(initial_size)?;
    let buffers_bytes = buffers_params()?;
    let format_pod = Pod::from_bytes(&format_bytes)
        .ok_or_else(|| "could not parse serialized PipeWire format pod".to_owned())?;
    let buffers_pod = Pod::from_bytes(&buffers_bytes)
        .ok_or_else(|| "could not parse serialized PipeWire buffers pod".to_owned())?;
    let mut params = [format_pod, buffers_pod];
    stream
        .connect(
            spa::utils::Direction::Input,
            Some(node_id),
            pw::stream::StreamFlags::AUTOCONNECT | pw::stream::StreamFlags::MAP_BUFFERS,
            &mut params,
        )
        .map_err(|error| format!("could not connect PipeWire stream to node {node_id}: {error}"))?;
    let _attached = stop_receiver.attach(mainloop.loop_(), {
        let mainloop = mainloop.clone();
        move |_| mainloop.quit()
    });
    let clock_stream = stream.clone();
    let startup_timer = startup.clone();
    let announced = Arc::new(AtomicBool::new(false));
    let timer_announced = Arc::clone(&announced);
    let _timer = mainloop.loop_().add_timer(move |_| {
        if timer_announced.load(Ordering::Acquire) {
            return;
        }
        if let Ok(time) = clock_stream.time() {
            super::eis::publish_monotonic(time.now());
            timer_announced.store(true, Ordering::Release);
            let _ = startup_timer.send(Ok(()));
        }
    });
    _timer
        .update_timer(
            Some(Duration::from_millis(10)),
            Some(Duration::from_millis(10)),
        )
        .into_result()
        .map(|_| ())
        .map_err(|error| format!("could not arm PipeWire clock timer: {error}"))?;
    tracing::debug!(node_id, "PipeWire capture stream connected");
    mainloop.run();
    Ok(())
}

fn format_params(initial_size: (u32, u32)) -> Result<Vec<u8>, String> {
    let default_width = if initial_size.0 == 0 {
        1920
    } else {
        initial_size.0
    };
    let default_height = if initial_size.1 == 0 {
        1080
    } else {
        initial_size.1
    };
    let object = spa::pod::object!(
        SpaTypes::ObjectParamFormat,
        ParamType::EnumFormat,
        spa::pod::property!(FormatProperties::MediaType, Id, MediaType::Video),
        spa::pod::property!(FormatProperties::MediaSubtype, Id, MediaSubtype::Raw),
        spa::pod::property!(
            FormatProperties::VideoFormat,
            Choice,
            Enum,
            Id,
            VideoFormat::BGRx,
            VideoFormat::BGRx,
            VideoFormat::RGBx,
            VideoFormat::BGRA,
            VideoFormat::RGBA
        ),
        spa::pod::property!(
            FormatProperties::VideoSize,
            Choice,
            Range,
            Rectangle,
            Rectangle {
                width: default_width,
                height: default_height
            },
            Rectangle {
                width: 1,
                height: 1
            },
            Rectangle {
                width: 8192,
                height: 8192
            }
        )
    );
    serialize_pod(&Value::Object(object))
}

fn buffers_params() -> Result<Vec<u8>, String> {
    let mem_fd_mask = 1_i32 << DataType::MemFd.as_raw();
    let choice = Choice(
        ChoiceFlags::empty(),
        ChoiceEnum::Flags {
            default: mem_fd_mask,
            flags: Vec::new(),
        },
    );
    // SPA_PARAM_BUFFERS_dataType is property six. Its value is a bitmask of
    // spa_data_type values; allowing only MemFd rules out DMA-BUF buffers.
    let object = Object {
        type_: SpaTypes::ObjectParamBuffers.as_raw(),
        id: ParamType::Buffers.as_raw(),
        properties: vec![Property::new(6, Value::Choice(ChoiceValue::Int(choice)))],
    };
    serialize_pod(&Value::Object(object))
}

fn serialize_pod(value: &Value) -> Result<Vec<u8>, String> {
    spa::pod::serialize::PodSerializer::serialize(Cursor::new(Vec::new()), value)
        .map(|(output, _)| output.into_inner())
        .map_err(|error| error.to_string())
}
