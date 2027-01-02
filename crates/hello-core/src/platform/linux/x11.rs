//! X11 screen capture, synthetic input, and physical-takeover detection.
//!
//! The image and pointer-filter helpers in this module are deliberately pure:
//! their unit tests do not need an X server. OS access is confined to the
//! capture, actuator, and watcher types below.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Result};
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::{ExtendedColorType, ImageEncoder};
use x11rb::connection::Connection;
use x11rb::protocol::shape;
use x11rb::protocol::xproto;
use x11rb::protocol::xtest;
use x11rb::rust_connection::RustConnection;

use crate::core::bus::{AppEvent, EventBus};
use crate::core::skycua::AtomicAction;
use crate::platform::{
    CapturedFrame, InputActuator, MonitorGeometry, ScreenCapture, TakeoverWatcher,
};

pub const LUMA_THUMB_WIDTH: u32 = 160;
pub const LUMA_THUMB_HEIGHT: u32 = 90;
pub const SYNTHETIC_POINTER_TTL: Duration = Duration::from_millis(400);
pub const SYNTHETIC_POINTER_TOLERANCE_PX: f32 = 6.0;
pub const SYNTHETIC_DRAG_TOLERANCE_PX: f32 = 12.0;
pub const DOUBLE_ESCAPE_WINDOW: Duration = Duration::from_millis(450);

const WATCH_POLL_INTERVAL: Duration = Duration::from_millis(15);
const DRAG_STEP_DELAY: Duration = Duration::from_millis(12);
const DOUBLE_CLICK_DELAY: Duration = Duration::from_millis(40);
const XK_ESCAPE: u32 = 0xff1b;

/// Convert little-endian X11 BGRX/BGRA pixels to packed RGB pixels.
///
/// The input is expected to contain `width * height` four-byte pixels. Incomplete
/// trailing pixels are ignored rather than causing a panic.
pub fn bgrx_to_rgb(bgrx: &[u8], width: usize, height: usize) -> Vec<u8> {
    let pixel_count = width.saturating_mul(height).min(bgrx.len() / 4);
    let mut rgb = Vec::with_capacity(pixel_count.saturating_mul(3));
    for pixel in bgrx.as_chunks::<4>().0.iter().take(pixel_count) {
        rgb.extend_from_slice(&[pixel[2], pixel[1], pixel[0]]);
    }
    rgb
}

/// Encode an RGB image as a fast PNG and make a fixed-size grayscale thumbnail.
pub fn rgb_to_png_and_luma(rgb: &[u8], width: u32, height: u32) -> Result<(Vec<u8>, Vec<u8>)> {
    if width == 0 || height == 0 {
        bail!("cannot encode an empty image");
    }
    let pixel_count = (width as usize)
        .checked_mul(height as usize)
        .ok_or_else(|| anyhow!("image dimensions overflow address space"))?;
    let expected_len = pixel_count
        .checked_mul(3)
        .ok_or_else(|| anyhow!("RGB buffer length overflow"))?;
    if rgb.len() != expected_len {
        bail!(
            "RGB buffer has {} bytes, expected {expected_len} for {width}x{height}",
            rgb.len()
        );
    }

    let mut png_bytes = Vec::new();
    {
        let encoder = PngEncoder::new_with_quality(
            &mut png_bytes,
            CompressionType::Fast,
            FilterType::NoFilter,
        );
        encoder
            .write_image(rgb, width, height, ExtendedColorType::Rgb8)
            .map_err(|error| anyhow!("failed to encode RGB PNG: {error}"))?;
    }

    let mut luma_thumb = vec![0_u8; (LUMA_THUMB_WIDTH * LUMA_THUMB_HEIGHT) as usize];
    for thumb_y in 0..LUMA_THUMB_HEIGHT {
        let source_y = nearest_source(thumb_y, LUMA_THUMB_HEIGHT, height);
        for thumb_x in 0..LUMA_THUMB_WIDTH {
            let source_x = nearest_source(thumb_x, LUMA_THUMB_WIDTH, width);
            let offset = (source_y as usize * width as usize + source_x as usize) * 3;
            let red = f64::from(rgb[offset]);
            let green = f64::from(rgb[offset + 1]);
            let blue = f64::from(rgb[offset + 2]);
            let luma = (0.299 * red + 0.587 * green + 0.114 * blue).round();
            luma_thumb[(thumb_y * LUMA_THUMB_WIDTH + thumb_x) as usize] = luma as u8;
        }
    }

    Ok((png_bytes, luma_thumb))
}

/// Sample the nearest source pixel to the center of a thumbnail cell.
fn nearest_source(thumb: u32, thumb_size: u32, source_size: u32) -> u32 {
    let numerator = (u64::from(thumb) * 2 + 1) * u64::from(source_size);
    let denominator = u64::from(thumb_size) * 2;
    (numerator / denominator).min(u64::from(source_size - 1)) as u32
}

/// Suppresses actuator-originated pointer motion and recognizes double Escape.
#[derive(Debug, Default)]
pub struct SyntheticPointerFilter {
    synthetic: VecDeque<(i32, i32, Instant)>,
    synthetic_segments: VecDeque<(i32, i32, i32, i32, Instant)>,
    last_observed: Option<(i32, i32)>,
    last_escape: Option<Instant>,
}

impl SyntheticPointerFilter {
    pub fn new() -> Self {
        Self::default()
    }

    /// Record a pointer target immediately before the actuator sends it.
    pub fn record_synthetic(&mut self, x: i32, y: i32, now: Instant) {
        self.prune_synthetic(now);
        self.synthetic.push_back((x, y, now));
    }

    /// Record one interpolated drag step before the actuator sends it.
    pub fn record_synthetic_segment(
        &mut self,
        from_x: i32,
        from_y: i32,
        to_x: i32,
        to_y: i32,
        now: Instant,
    ) {
        self.prune_synthetic(now);
        self.synthetic_segments
            .push_back((from_x, from_y, to_x, to_y, now));
    }

    /// Observe a pointer position and return a takeover delta when appropriate.
    pub fn observe_pointer(
        &mut self,
        x: i32,
        y: i32,
        now: Instant,
        threshold_px: u32,
    ) -> Option<f32> {
        self.prune_synthetic(now);
        let nearest_segment_distance = self
            .synthetic_segments
            .iter()
            .map(|(from_x, from_y, to_x, to_y, _)| {
                point_to_segment_distance(x, y, *from_x, *from_y, *to_x, *to_y)
            })
            .fold(f32::INFINITY, f32::min);
        let explained_by_synthetic = self.synthetic.iter().any(|(sx, sy, recorded)| {
            now.saturating_duration_since(*recorded) <= SYNTHETIC_POINTER_TTL
                && pointer_distance(x, y, *sx, *sy) <= SYNTHETIC_POINTER_TOLERANCE_PX
        }) || nearest_segment_distance <= SYNTHETIC_DRAG_TOLERANCE_PX;

        let previous = self.last_observed.replace((x, y));
        let delta = previous.map(|(px, py)| pointer_distance(x, y, px, py));
        if explained_by_synthetic {
            return None;
        }
        if let Some(delta) = delta {
            if delta > threshold_px as f32 {
                return Some(delta);
            }
        }
        let off_corridor =
            nearest_segment_distance.is_finite() && nearest_segment_distance > threshold_px as f32;
        off_corridor.then_some(nearest_segment_distance)
    }

    /// Return true for the second Escape press in the double-tap window.
    pub fn observe_escape_press(&mut self, now: Instant) -> bool {
        let is_double = self
            .last_escape
            .and_then(|previous| now.checked_duration_since(previous))
            .is_some_and(|elapsed| elapsed <= DOUBLE_ESCAPE_WINDOW);
        self.last_escape = Some(now);
        is_double
    }

    fn prune_synthetic(&mut self, now: Instant) {
        self.synthetic.retain(|(_, _, recorded)| {
            now.saturating_duration_since(*recorded) <= SYNTHETIC_POINTER_TTL
        });
        self.synthetic_segments.retain(|(_, _, _, _, recorded)| {
            now.saturating_duration_since(*recorded) <= SYNTHETIC_POINTER_TTL
        });
    }
}

fn pointer_distance(x: i32, y: i32, other_x: i32, other_y: i32) -> f32 {
    let dx = f64::from(x) - f64::from(other_x);
    let dy = f64::from(y) - f64::from(other_y);
    (dx * dx + dy * dy).sqrt() as f32
}

/// Distance from a point to the closest point on a finite line segment.
fn point_to_segment_distance(
    x: i32,
    y: i32,
    from_x: i32,
    from_y: i32,
    to_x: i32,
    to_y: i32,
) -> f32 {
    let px = f64::from(x);
    let py = f64::from(y);
    let ax = f64::from(from_x);
    let ay = f64::from(from_y);
    let bx = f64::from(to_x);
    let by = f64::from(to_y);
    let dx = bx - ax;
    let dy = by - ay;
    let length_squared = dx * dx + dy * dy;
    if length_squared == 0.0 {
        return pointer_distance(x, y, from_x, from_y);
    }
    let t = (((px - ax) * dx + (py - ay) * dy) / length_squared).clamp(0.0, 1.0);
    let closest_x = ax + t * dx;
    let closest_y = ay + t * dy;
    let distance_x = px - closest_x;
    let distance_y = py - closest_y;
    (distance_x * distance_x + distance_y * distance_y).sqrt() as f32
}

/// Root-window X11 screen capture using core `GetImage`.
pub struct X11ScreenCapture {
    connection: RustConnection,
    root: xproto::Window,
    geometry: MonitorGeometry,
}

impl std::fmt::Debug for X11ScreenCapture {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("X11ScreenCapture")
            .field("root", &self.root)
            .field("geometry", &self.geometry)
            .finish()
    }
}

impl X11ScreenCapture {
    pub fn new() -> Result<Self> {
        let (connection, root) = connect_x11()?;
        let reply = xproto::get_geometry(&connection, root)?.reply()?;
        let geometry = MonitorGeometry {
            origin_x: 0,
            origin_y: 0,
            width: u32::from(reply.width),
            height: u32::from(reply.height),
            scale_factor: 1.0,
        };
        Ok(Self {
            connection,
            root,
            geometry,
        })
    }

    pub fn geometry(&self) -> MonitorGeometry {
        self.geometry
    }
}

impl ScreenCapture for X11ScreenCapture {
    fn capture_active_monitor(&mut self) -> Result<CapturedFrame> {
        let width = u16::try_from(self.geometry.width)
            .map_err(|_| anyhow!("X11 capture width exceeds the protocol limit"))?;
        let height = u16::try_from(self.geometry.height)
            .map_err(|_| anyhow!("X11 capture height exceeds the protocol limit"))?;
        let reply = xproto::get_image(
            &self.connection,
            xproto::ImageFormat::Z_PIXMAP,
            self.root,
            0,
            0,
            width,
            height,
            !0,
        )?
        .reply()?;

        let pixel_count = (self.geometry.width as usize)
            .checked_mul(self.geometry.height as usize)
            .ok_or_else(|| anyhow!("X11 capture dimensions overflow"))?;
        let expected_bytes = pixel_count
            .checked_mul(4)
            .ok_or_else(|| anyhow!("X11 capture buffer length overflow"))?;
        if reply.data.len() != expected_bytes {
            bail!(
                "unsupported X11 pixel format: got {} bytes, expected {expected_bytes}",
                reply.data.len()
            );
        }
        let rgb = bgrx_to_rgb(
            &reply.data,
            self.geometry.width as usize,
            self.geometry.height as usize,
        );
        let (png_bytes, luma_thumb) =
            rgb_to_png_and_luma(&rgb, self.geometry.width, self.geometry.height)?;
        Ok(CapturedFrame {
            png_bytes,
            luma_thumb,
            geometry: self.geometry,
        })
    }
}

/// Polls X11 for physical pointer movement and double-Escape takeover.
pub struct X11TakeoverWatcher {
    filter: Arc<Mutex<SyntheticPointerFilter>>,
    takeover_flag: Arc<AtomicBool>,
    bus: EventBus,
    threshold_px: u32,
    double_esc_abort: bool,
    stop_flag: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl X11TakeoverWatcher {
    pub fn new(bus: EventBus, threshold_px: u32, double_esc_abort: bool) -> Self {
        Self::with_shared_state(
            Arc::new(Mutex::new(SyntheticPointerFilter::new())),
            Arc::new(AtomicBool::new(false)),
            bus,
            threshold_px,
            double_esc_abort,
        )
    }

    /// Build a watcher around shared state so an actuator and owner can observe it.
    pub fn with_shared_state(
        filter: Arc<Mutex<SyntheticPointerFilter>>,
        takeover_flag: Arc<AtomicBool>,
        bus: EventBus,
        threshold_px: u32,
        double_esc_abort: bool,
    ) -> Self {
        Self {
            filter,
            takeover_flag,
            bus,
            threshold_px,
            double_esc_abort,
            stop_flag: Arc::new(AtomicBool::new(false)),
            worker: None,
        }
    }

    pub fn takeover_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.takeover_flag)
    }

    pub fn synthetic_filter(&self) -> Arc<Mutex<SyntheticPointerFilter>> {
        Arc::clone(&self.filter)
    }

    pub fn is_takeover(&self) -> bool {
        self.takeover_flag.load(Ordering::Acquire)
    }

    pub fn record_synthetic(&self, x: i32, y: i32) {
        lock_filter(&self.filter).record_synthetic(x, y, Instant::now());
    }

    pub fn record_synthetic_segment(&self, from_x: i32, from_y: i32, to_x: i32, to_y: i32) {
        lock_filter(&self.filter).record_synthetic_segment(
            from_x,
            from_y,
            to_x,
            to_y,
            Instant::now(),
        );
    }

    /// Start the polling thread. A connection is made before spawning so a bad
    /// DISPLAY is reported synchronously instead of disappearing in the thread.
    pub fn start(&mut self) -> Result<()> {
        if self
            .worker
            .as_ref()
            .is_some_and(|handle| !handle.is_finished())
        {
            return Ok(());
        }
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }

        self.stop_flag.store(false, Ordering::Release);
        let (connection, root) = connect_x11()?;
        let escape_keycode = find_escape_keycode(&connection);
        let context = WatcherContext {
            connection,
            root,
            filter: Arc::clone(&self.filter),
            takeover_flag: Arc::clone(&self.takeover_flag),
            bus: self.bus.clone(),
            threshold_px: self.threshold_px,
            double_esc_abort: self.double_esc_abort,
            stop_flag: Arc::clone(&self.stop_flag),
            escape_keycode,
        };
        let handle = std::thread::Builder::new()
            .name("hello-x11-takeover".to_string())
            .spawn(move || watch_loop(context))
            .map_err(|error| anyhow!("failed to start X11 takeover watcher: {error}"))?;
        self.worker = Some(handle);
        Ok(())
    }

    /// Signal the worker and wait for it to finish. Joining errors are logged
    /// because the trait's stop method cannot return an error.
    pub fn stop(&mut self) {
        self.stop_flag.store(true, Ordering::Release);
        if let Some(handle) = self.worker.take() {
            if handle.thread().id() != std::thread::current().id() && handle.join().is_err() {
                tracing::warn!("X11 takeover watcher thread panicked");
            }
        }
    }
}

impl TakeoverWatcher for X11TakeoverWatcher {
    fn record_synthetic_pointer(&self, x: i32, y: i32) {
        self.record_synthetic(x, y);
    }

    fn start(&mut self) -> Result<()> {
        X11TakeoverWatcher::start(self)
    }

    fn stop(&mut self) {
        X11TakeoverWatcher::stop(self);
    }
}

impl Drop for X11TakeoverWatcher {
    fn drop(&mut self) {
        self.stop();
    }
}

struct WatcherContext {
    connection: RustConnection,
    root: xproto::Window,
    filter: Arc<Mutex<SyntheticPointerFilter>>,
    takeover_flag: Arc<AtomicBool>,
    bus: EventBus,
    threshold_px: u32,
    double_esc_abort: bool,
    stop_flag: Arc<AtomicBool>,
    escape_keycode: Option<u8>,
}

fn watch_loop(context: WatcherContext) {
    let mut previous_keys = None;
    while !context.stop_flag.load(Ordering::Acquire) {
        let now = Instant::now();
        poll_pointer(&context, now);
        poll_escape(&context, now, &mut previous_keys);
        std::thread::sleep(WATCH_POLL_INTERVAL);
    }
}

fn poll_pointer(context: &WatcherContext, now: Instant) {
    let cookie = match xproto::query_pointer(&context.connection, context.root) {
        Ok(cookie) => cookie,
        Err(error) => {
            tracing::warn!(%error, "X11 pointer query failed");
            return;
        }
    };
    let reply = match cookie.reply() {
        Ok(reply) => reply,
        Err(error) => {
            tracing::warn!(%error, "X11 pointer reply failed");
            return;
        }
    };
    let mut filter = lock_filter(&context.filter);
    if let Some(delta) = filter.observe_pointer(
        i32::from(reply.root_x),
        i32::from(reply.root_y),
        now,
        context.threshold_px,
    ) {
        drop(filter);
        signal_takeover(context, "physical_pointer_movement", delta);
    }
}

fn poll_escape(context: &WatcherContext, now: Instant, previous_keys: &mut Option<[u8; 32]>) {
    let cookie = match xproto::query_keymap(&context.connection) {
        Ok(cookie) => cookie,
        Err(error) => {
            tracing::warn!(%error, "X11 keymap query failed");
            return;
        }
    };
    let reply = match cookie.reply() {
        Ok(reply) => reply,
        Err(error) => {
            tracing::warn!(%error, "X11 keymap reply failed");
            return;
        }
    };
    let keys = reply.keys;
    let escape_down = context
        .escape_keycode
        .is_some_and(|keycode| key_is_down(&keys, keycode));
    let was_down = previous_keys
        .as_ref()
        .map(|previous| {
            context
                .escape_keycode
                .is_some_and(|keycode| key_is_down(previous, keycode))
        })
        .unwrap_or(escape_down);

    if context.double_esc_abort && escape_down && !was_down {
        let mut filter = lock_filter(&context.filter);
        if filter.observe_escape_press(now) {
            drop(filter);
            signal_takeover(context, "double_escape", 0.0);
        }
    }
    *previous_keys = Some(keys);
}

fn key_is_down(keys: &[u8; 32], keycode: u8) -> bool {
    let byte = usize::from(keycode / 8);
    let bit = keycode % 8;
    keys.get(byte)
        .is_some_and(|value| value & (1_u8 << bit) != 0)
}

fn signal_takeover(context: &WatcherContext, reason: &str, delta_px: f32) {
    if !context.takeover_flag.swap(true, Ordering::AcqRel) {
        context.bus.emit(AppEvent::TakeoverDetected {
            reason: reason.to_string(),
            delta_px,
        });
    }
}

fn lock_filter(
    filter: &Arc<Mutex<SyntheticPointerFilter>>,
) -> MutexGuard<'_, SyntheticPointerFilter> {
    match filter.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

fn find_escape_keycode(connection: &RustConnection) -> Option<u8> {
    let setup = connection.setup();
    let first = setup.min_keycode;
    let count = setup.max_keycode.checked_sub(first)?.checked_add(1)?;
    let reply = xproto::get_keyboard_mapping(connection, first, count)
        .ok()?
        .reply()
        .ok()?;
    let stride = usize::from(reply.keysyms_per_keycode);
    if stride == 0 {
        return None;
    }
    reply
        .keysyms
        .chunks(stride)
        .enumerate()
        .find_map(|(index, keysyms)| {
            if keysyms.contains(&XK_ESCAPE) {
                let offset = u8::try_from(index).ok()?;
                first.checked_add(offset)
            } else {
                None
            }
        })
}

fn connect_x11() -> Result<(RustConnection, xproto::Window)> {
    let (connection, screen_index) = x11rb::connect(None)
        .map_err(|error| anyhow!("failed to connect to X11 display: {error}"))?;
    let root = connection
        .setup()
        .roots
        .get(screen_index)
        .map(|screen| screen.root)
        .ok_or_else(|| anyhow!("X11 screen index {screen_index} is unavailable"))?;
    Ok((connection, root))
}

/// Apply an empty XShape `INPUT` region to every X11 window matching one of
/// `titles` (via `WM_NAME` or `_NET_WM_NAME`) and to all of its descendant
/// windows. This guarantees WebKit2GTK child X11 subwindows cannot intercept
/// synthetic or physical pointer events over a transparent click-through overlay.
pub fn set_overlay_tree_click_through(titles: &[&str]) -> Result<usize> {
    set_window_tree_input_rects(titles, &[])
}

/// Restrict the XShape `INPUT` region of every X11 window matching `titles`
/// (and its descendants) to `(0, 0, width, height)`. Prevents WebKit2GTK's
/// 200px minimum window height from leaving an invisible click-swallowing
/// region below a shorter floating pill.
pub fn set_window_tree_input_rect(titles: &[&str], width: u16, height: u16) -> Result<usize> {
    let rect = xproto::Rectangle {
        x: 0,
        y: 0,
        width,
        height,
    };
    set_window_tree_input_rects(titles, &[rect])
}

fn set_window_tree_input_rects(titles: &[&str], rects: &[xproto::Rectangle]) -> Result<usize> {
    if titles.is_empty() {
        return Ok(0);
    }
    let (connection, root) = connect_x11()?;
    let net_wm_name = xproto::intern_atom(&connection, false, b"_NET_WM_NAME")?
        .reply()?
        .atom;
    let utf8_string = xproto::intern_atom(&connection, false, b"UTF8_STRING")?
        .reply()?
        .atom;

    // Inspect each direct child of root (either an un-reparented client window
    // or a reparenting WM frame like Openbox's). If any window in that subtree
    // matches `titles`, apply the XShape INPUT region to the entire subtree
    // (including the WM frame and its sibling backing windows) so no frame
    // layer can swallow pointer events outside `rects`.
    let root_children = xproto::query_tree(&connection, root)?.reply()?.children;
    let mut shaped = 0usize;
    for top in root_children {
        let subtree = collect_window_subtree(&connection, top);
        let matches = subtree.iter().any(|&win| {
            window_title(&connection, win, net_wm_name, utf8_string)
                .is_some_and(|name| titles.iter().any(|target| *target == name))
        });
        if !matches {
            continue;
        }
        for win in subtree {
            if let Ok(cookie) = shape::rectangles(
                &connection,
                shape::SO::SET,
                shape::SK::INPUT,
                xproto::ClipOrdering::UNSORTED,
                win,
                0,
                0,
                rects,
            ) {
                if cookie.check().is_ok() {
                    shaped += 1;
                }
            }
        }
    }
    connection.flush()?;
    Ok(shaped)
}

fn collect_window_subtree(
    connection: &RustConnection,
    start: xproto::Window,
) -> Vec<xproto::Window> {
    let mut out = Vec::new();
    let mut stack = vec![start];
    while let Some(win) = stack.pop() {
        out.push(win);
        if let Ok(cookie) = xproto::query_tree(connection, win) {
            if let Ok(tree) = cookie.reply() {
                stack.extend(tree.children);
            }
        }
    }
    out
}

fn window_title(
    connection: &RustConnection,
    window: xproto::Window,
    net_wm_name: xproto::Atom,
    utf8_string: xproto::Atom,
) -> Option<String> {
    for (atom, prop_type) in [
        (net_wm_name, utf8_string),
        (
            xproto::AtomEnum::WM_NAME.into(),
            xproto::AtomEnum::STRING.into(),
        ),
    ] {
        let Ok(cookie) = xproto::get_property(connection, false, window, atom, prop_type, 0, 256)
        else {
            continue;
        };
        let Ok(reply) = cookie.reply() else {
            continue;
        };
        if !reply.value.is_empty() {
            if let Ok(text) = String::from_utf8(reply.value) {
                let trimmed = text.trim_end_matches('\0');
                if !trimmed.is_empty() {
                    return Some(trimmed.to_string());
                }
            }
        }
    }
    None
}

/// Releases button 1 if a drag exits before its normal release completes.
struct DragButtonGuard<'a> {
    connection: &'a RustConnection,
    armed: bool,
}

impl<'a> DragButtonGuard<'a> {
    fn new(connection: &'a RustConnection) -> Self {
        Self {
            connection,
            armed: true,
        }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for DragButtonGuard<'_> {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let release = xtest::fake_input(
            self.connection,
            xproto::BUTTON_RELEASE_EVENT,
            1,
            x11rb::CURRENT_TIME,
            x11rb::NONE,
            0,
            0,
            0,
        );
        match release {
            Ok(cookie) => {
                if let Err(error) = cookie.check() {
                    tracing::warn!(%error, "X11 drag button release failed during cleanup");
                }
            }
            Err(error) => {
                tracing::warn!(%error, "failed to queue X11 drag button release during cleanup");
            }
        }
        if let Err(error) = self.connection.flush() {
            tracing::warn!(%error, "failed to flush X11 drag button release during cleanup");
        }
    }
}

/// XTest-backed implementation of the platform input trait.
pub struct X11InputActuator {
    connection: RustConnection,
    root: xproto::Window,
    watcher: Option<Arc<X11TakeoverWatcher>>,
}

impl std::fmt::Debug for X11InputActuator {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("X11InputActuator")
            .field("root", &self.root)
            .field("has_watcher", &self.watcher.is_some())
            .finish()
    }
}

impl X11InputActuator {
    pub fn new(watcher: Option<Arc<X11TakeoverWatcher>>) -> Result<Self> {
        let (connection, root) = connect_x11()?;
        Ok(Self {
            connection,
            root,
            watcher,
        })
    }

    /// Construct an actuator around an existing connection and root window.
    pub fn from_connection(
        connection: RustConnection,
        root: xproto::Window,
        watcher: Option<Arc<X11TakeoverWatcher>>,
    ) -> Self {
        Self {
            connection,
            root,
            watcher,
        }
    }

    fn record(&self, x: i32, y: i32) {
        if let Some(watcher) = &self.watcher {
            watcher.record_synthetic(x, y);
        }
    }

    fn record_synthetic_segment(&self, from_x: i32, from_y: i32, to_x: i32, to_y: i32) {
        if let Some(watcher) = &self.watcher {
            watcher.record_synthetic_segment(from_x, from_y, to_x, to_y);
        }
    }

    fn current_pointer(&self) -> Result<(i32, i32)> {
        let reply = xproto::query_pointer(&self.connection, self.root)?.reply()?;
        Ok((i32::from(reply.root_x), i32::from(reply.root_y)))
    }

    fn move_to(&self, x: i32, y: i32) -> Result<()> {
        let root_x = i16::try_from(x)
            .map_err(|_| anyhow!("X11 pointer x coordinate {x} is out of range"))?;
        let root_y = i16::try_from(y)
            .map_err(|_| anyhow!("X11 pointer y coordinate {y} is out of range"))?;
        // Record before sending XTest input so the watcher cannot mistake our
        // own warp for a physical takeover.
        self.record(x, y);
        xtest::fake_input(
            &self.connection,
            xproto::MOTION_NOTIFY_EVENT,
            0,
            x11rb::CURRENT_TIME,
            self.root,
            root_x,
            root_y,
            0,
        )?
        .check()?;
        Ok(())
    }

    fn fake_button(&self, button: u8, pressed: bool) -> Result<()> {
        let event = if pressed {
            xproto::BUTTON_PRESS_EVENT
        } else {
            xproto::BUTTON_RELEASE_EVENT
        };
        xtest::fake_input(
            &self.connection,
            event,
            button,
            x11rb::CURRENT_TIME,
            x11rb::NONE,
            0,
            0,
            0,
        )?
        .check()?;
        Ok(())
    }

    fn click_at(
        &self,
        point: Option<[f32; 2]>,
        geom: MonitorGeometry,
        button: u8,
        repeat: u32,
    ) -> Result<()> {
        let (x, y) = if point.is_some() {
            let (x, y) = required_point(point, geom, "click")?;
            self.move_to(x, y)?;
            (x, y)
        } else {
            let (x, y) = self.current_pointer()?;
            self.record(x, y);
            (x, y)
        };

        for _ in 0..repeat.max(1) {
            self.record(x, y);
            self.fake_button(button, true)?;
            self.record(x, y);
            self.fake_button(button, false)?;
        }
        Ok(())
    }

    fn double_click(&self, action: &AtomicAction, geom: MonitorGeometry) -> Result<()> {
        self.click_at(action.point, geom, 1, 1)?;
        std::thread::sleep(DOUBLE_CLICK_DELAY);
        self.click_at(action.point, geom, 1, 1)
    }

    fn mouse_button(
        &self,
        action: &AtomicAction,
        geom: MonitorGeometry,
        pressed: bool,
    ) -> Result<()> {
        let button = parse_button(action.button.as_deref())?;
        let (x, y) = if action.point.is_some() {
            let (x, y) = required_point(action.point, geom, "mouse button")?;
            self.move_to(x, y)?;
            (x, y)
        } else {
            let (x, y) = self.current_pointer()?;
            self.record(x, y);
            (x, y)
        };
        self.record(x, y);
        self.fake_button(button, pressed)
    }

    fn drag(&self, action: &AtomicAction, geom: MonitorGeometry) -> Result<()> {
        let (start_x, start_y) = required_point(action.point, geom, "drag start")?;
        let (end_x, end_y) = required_point(action.end_point, geom, "drag end")?;
        self.move_to(start_x, start_y)?;
        let mut button_guard = DragButtonGuard::new(&self.connection);
        self.record(start_x, start_y);
        self.fake_button(1, true)?;

        let (mut from_x, mut from_y) = (start_x, start_y);
        for step in 1..=8_u32 {
            let fraction = f64::from(step) / 8.0;
            let x = (f64::from(start_x) + (f64::from(end_x) - f64::from(start_x)) * fraction)
                .round() as i32;
            let y = (f64::from(start_y) + (f64::from(end_y) - f64::from(start_y)) * fraction)
                .round() as i32;
            self.record_synthetic_segment(from_x, from_y, x, y);
            self.move_to(x, y)?;
            self.connection.flush()?;
            from_x = x;
            from_y = y;
            std::thread::sleep(DRAG_STEP_DELAY);
        }

        self.record(end_x, end_y);
        self.fake_button(1, false)?;
        button_guard.disarm();
        Ok(())
    }

    fn scroll(&self, action: &AtomicAction, geom: MonitorGeometry) -> Result<()> {
        let (x, y) = if action.point.is_some() {
            let (x, y) = required_point(action.point, geom, "scroll")?;
            self.move_to(x, y)?;
            (x, y)
        } else {
            let (x, y) = self.current_pointer()?;
            self.record(x, y);
            (x, y)
        };
        let button = parse_scroll_button(action.direction.as_deref())?;
        for _ in 0..action.amount.unwrap_or(3).unsigned_abs() {
            self.record(x, y);
            self.fake_button(button, true)?;
            self.fake_button(button, false)?;
        }
        Ok(())
    }

    fn wait(&self, action: &AtomicAction) {
        let milliseconds = action.duration_ms.unwrap_or(500).min(10_000);
        std::thread::sleep(Duration::from_millis(milliseconds));
    }
}

fn required_point(
    point: Option<[f32; 2]>,
    geom: MonitorGeometry,
    action_name: &str,
) -> Result<(i32, i32)> {
    let [nx, ny] = point.ok_or_else(|| anyhow!("{action_name} action requires a point"))?;
    Ok(geom.normalized_to_physical(nx, ny))
}

fn parse_button(button: Option<&str>) -> Result<u8> {
    match button.unwrap_or("left").to_ascii_lowercase().as_str() {
        "left" | "button1" | "button_1" | "1" => Ok(1),
        "middle" | "button2" | "button_2" | "2" => Ok(2),
        "right" | "button3" | "button_3" | "3" => Ok(3),
        other => bail!("unsupported X11 mouse button: {other}"),
    }
}

fn parse_scroll_button(direction: Option<&str>) -> Result<u8> {
    match direction.unwrap_or("down").to_ascii_lowercase().as_str() {
        "up" | "scroll_up" => Ok(4),
        "down" | "scroll_down" => Ok(5),
        "left" | "scroll_left" => Ok(6),
        "right" | "scroll_right" => Ok(7),
        other => bail!("unsupported X11 scroll direction: {other}"),
    }
}

impl InputActuator for X11InputActuator {
    fn execute(&mut self, action: &AtomicAction, geom: MonitorGeometry) -> Result<()> {
        match action.kind.as_str() {
            "click" | "left_click" => self.click_at(action.point, geom, 1, action.repeat),
            "double_click" => self.double_click(action, geom),
            "right_click" => self.click_at(action.point, geom, 3, action.repeat),
            "middle_click" => self.click_at(action.point, geom, 2, action.repeat),
            "hover" | "move" => {
                let (x, y) = required_point(action.point, geom, "pointer move")?;
                self.move_to(x, y)
            }
            "mouse_down" => self.mouse_button(action, geom, true),
            "mouse_up" => self.mouse_button(action, geom, false),
            "drag" => self.drag(action, geom),
            "scroll" => self.scroll(action, geom),
            "type" => self.type_text(action),
            "key" | "hotkey" => self.key_combo(action),
            "wait" => {
                self.wait(action);
                Ok(())
            }
            "open_app" => {
                tracing::warn!("open_app is not implemented by the X11 actuator");
                bail!("open_app is not implemented by the X11 actuator")
            }
            other => {
                tracing::warn!(kind = %other, "unsupported X11 action");
                bail!("unsupported X11 action kind: {other}")
            }
        }
    }
}

impl X11InputActuator {
    fn type_text(&self, action: &AtomicAction) -> Result<()> {
        let text = action
            .text
            .as_deref()
            .ok_or_else(|| anyhow!("type action requires text"))?;
        if action.clear {
            run_xdotool_key("ctrl+a")?;
            run_xdotool_key("BackSpace")?;
        }
        if action.select {
            run_xdotool_key("ctrl+a")?;
        }

        let status = std::process::Command::new("xdotool")
            .arg("type")
            .arg("--clearmodifiers")
            .arg("--delay")
            .arg("12")
            .arg("--")
            .arg(text)
            .status()
            .map_err(|error| anyhow!("failed to invoke xdotool type: {error}"))?;
        if !status.success() {
            bail!("xdotool type exited with {status}");
        }
        if action.enter {
            run_xdotool_key("Return")?;
        }
        Ok(())
    }

    fn key_combo(&self, action: &AtomicAction) -> Result<()> {
        let mut parts = Vec::new();
        if let Some(key) = action.key.as_deref().filter(|key| !key.trim().is_empty()) {
            parts.push(key.to_string());
        }
        parts.extend(
            action
                .keys
                .iter()
                .filter(|key| !key.trim().is_empty())
                .cloned(),
        );
        if parts.is_empty() {
            bail!("key/hotkey action requires a key or keys");
        }
        run_xdotool_key(&parts.join("+"))
    }
}

fn run_xdotool_key(combo: &str) -> Result<()> {
    let combo = normalize_key_combo(combo);
    if combo.is_empty() {
        bail!("cannot send an empty X11 key combination");
    }
    let status = std::process::Command::new("xdotool")
        .arg("key")
        .arg("--clearmodifiers")
        .arg(combo)
        .status()
        .map_err(|error| anyhow!("failed to invoke xdotool key: {error}"))?;
    if !status.success() {
        bail!("xdotool key exited with {status}");
    }
    Ok(())
}

/// Normalize one xdotool key name to the canonical spelling used by SkyCUA.
pub fn normalize_key_name(key: &str) -> String {
    let trimmed = key.trim();
    let lower = trimmed.to_ascii_lowercase();
    if let Some(number) = lower
        .strip_prefix('f')
        .and_then(|digits| digits.parse::<u8>().ok())
    {
        if (1..=35).contains(&number) {
            return format!("F{number}");
        }
    }
    match lower.as_str() {
        "ctrl" | "control" | "ctrl_l" | "ctrl_r" | "control_l" | "control_r" => "ctrl".to_string(),
        "alt" | "alt_l" | "alt_r" => "alt".to_string(),
        "shift" | "shift_l" | "shift_r" => "shift".to_string(),
        "super" | "meta" | "win" | "windows" | "super_l" | "super_r" | "meta_l" | "meta_r" => {
            "super".to_string()
        }
        "enter" | "return" | "kp_enter" => "Return".to_string(),
        "esc" | "escape" => "Escape".to_string(),
        "backspace" | "back_space" => "BackSpace".to_string(),
        "delete" | "del" => "Delete".to_string(),
        "tab" => "Tab".to_string(),
        "space" | "spacebar" => "Space".to_string(),
        "home" => "Home".to_string(),
        "end" => "End".to_string(),
        "pageup" | "page_up" | "pgup" => "Page_Up".to_string(),
        "pagedown" | "page_down" | "pgdown" => "Page_Down".to_string(),
        "insert" | "ins" => "Insert".to_string(),
        "capslock" | "caps_lock" => "Caps_Lock".to_string(),
        "numlock" | "num_lock" => "Num_Lock".to_string(),
        "scrolllock" | "scroll_lock" => "Scroll_Lock".to_string(),
        "print" | "printscreen" | "print_screen" => "Print".to_string(),
        "pause" => "Pause".to_string(),
        "menu" => "Menu".to_string(),
        "up" | "arrow_up" => "Up".to_string(),
        "down" | "arrow_down" => "Down".to_string(),
        "left" | "arrow_left" => "Left".to_string(),
        "right" | "arrow_right" => "Right".to_string(),
        "plus" => "plus".to_string(),
        _ => lower,
    }
}

/// Normalize a `+`-separated xdotool combination without invoking a shell.
pub fn normalize_key_combo(combo: &str) -> String {
    combo
        .split('+')
        .map(normalize_key_name)
        .collect::<Vec<_>>()
        .join("+")
}

/// Alias useful to callers that normalize a single key before building a combo.
pub fn normalize_key(key: &str) -> String {
    normalize_key_name(key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::GenericImageView;

    #[test]
    fn converts_bgrx_and_encodes_png_with_luma_thumbnail() {
        let bgrx = [0, 0, 255, 255, 255, 0, 0, 0];
        let rgb = bgrx_to_rgb(&bgrx, 2, 1);
        assert_eq!(rgb, vec![255, 0, 0, 0, 0, 255]);

        let (png, luma) = rgb_to_png_and_luma(&rgb, 2, 1).unwrap();
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
        let decoded = image::load_from_memory(&png).unwrap();
        assert_eq!(decoded.dimensions(), (2, 1));
        assert_eq!(luma.len(), 160 * 90);

        let (red_png, red_luma) = rgb_to_png_and_luma(&[255, 0, 0], 1, 1).unwrap();
        let (_, blue_luma) = rgb_to_png_and_luma(&[0, 0, 255], 1, 1).unwrap();
        assert!(!red_png.is_empty());
        assert_ne!(red_luma[0], blue_luma[0]);
    }

    #[test]
    fn rejects_mismatched_rgb_buffer() {
        assert!(rgb_to_png_and_luma(&[0; 3], 2, 2).is_err());
    }

    #[test]
    fn synthetic_motion_is_not_a_takeover() {
        let start = Instant::now();
        let mut filter = SyntheticPointerFilter::new();
        assert_eq!(filter.observe_pointer(0, 0, start, 40), None);
        filter.record_synthetic(500, 0, start + Duration::from_millis(1));
        assert_eq!(
            filter.observe_pointer(500, 0, start + Duration::from_millis(2), 40),
            None
        );
        let delta = filter.observe_pointer(580, 0, start + Duration::from_millis(3), 40);
        assert_eq!(delta, Some(80.0));
    }

    #[test]
    fn synthetic_drag_segment_suppresses_midpoint_motion() {
        let start = Instant::now();
        let mut filter = SyntheticPointerFilter::new();
        assert_eq!(filter.observe_pointer(0, 0, start, 40), None);
        filter.record_synthetic_segment(0, 0, 100, 0, start + Duration::from_millis(1));
        assert_eq!(
            filter.observe_pointer(50, 0, start + Duration::from_millis(2), 40),
            None
        );
    }

    #[test]
    fn physical_jump_perpendicular_to_drag_segment_is_a_takeover() {
        let start = Instant::now();
        let mut filter = SyntheticPointerFilter::new();
        assert_eq!(filter.observe_pointer(50, 0, start, 40), None);
        filter.record_synthetic_segment(0, 0, 100, 0, start + Duration::from_millis(1));
        assert_eq!(
            filter.observe_pointer(50, 60, start + Duration::from_millis(2), 40),
            Some(60.0)
        );
    }

    #[test]
    fn expired_drag_segment_does_not_suppress_takeover() {
        let start = Instant::now();
        let mut filter = SyntheticPointerFilter::new();
        assert_eq!(filter.observe_pointer(0, 0, start, 40), None);
        filter.record_synthetic_segment(0, 0, 100, 0, start);
        assert_eq!(
            filter.observe_pointer(50, 0, start + Duration::from_millis(401), 40),
            Some(50.0)
        );
    }

    #[test]
    fn physical_jump_and_small_jitter_have_distinct_results() {
        let start = Instant::now();
        let mut filter = SyntheticPointerFilter::new();
        assert_eq!(filter.observe_pointer(0, 0, start, 40), None);
        assert_eq!(
            filter.observe_pointer(80, 0, start + Duration::from_millis(1), 40),
            Some(80.0)
        );

        let mut jitter = SyntheticPointerFilter::new();
        assert_eq!(jitter.observe_pointer(0, 0, start, 40), None);
        assert_eq!(
            jitter.observe_pointer(10, 0, start + Duration::from_millis(1), 40),
            None
        );
    }

    #[test]
    fn escape_double_tap_window_is_enforced() {
        let start = Instant::now();
        let mut filter = SyntheticPointerFilter::new();
        assert!(!filter.observe_escape_press(start));
        assert!(filter.observe_escape_press(start + Duration::from_millis(300)));

        let mut slow = SyntheticPointerFilter::new();
        assert!(!slow.observe_escape_press(start));
        assert!(!slow.observe_escape_press(start + Duration::from_millis(800)));
    }

    #[test]
    fn normalizes_key_names_and_combinations() {
        assert_eq!(normalize_key_combo("Ctrl+Shift+I"), "ctrl+shift+i");
        assert_eq!(normalize_key_name("Enter"), "Return");
        assert_eq!(normalize_key_name("Esc"), "Escape");
        assert_eq!(normalize_key_name("Control"), "ctrl");
    }
}
