//! Live screen capture backends and their latest-frame caches.
//!
//! The stream JPEG and the optional full-resolution PNG are deliberately
//! separate: the stream may be downscaled without losing the desktop
//! coordinate space used by the input router.

use std::{
    io::Cursor,
    path::Path,
    sync::{Arc, RwLock},
    time::{SystemTime, UNIX_EPOCH},
};

use base64::{engine::general_purpose::STANDARD, Engine as _};
use image::{
    codecs::jpeg::JpegEncoder, imageops::FilterType, ImageEncoder, ImageFormat, RgbImage, RgbaImage,
};
use serde_json::{json, Value};
use tokio::{process::Command, sync::watch};
use x11rb::{
    connection::Connection as _,
    protocol::xproto::{ConnectionExt as _, ImageFormat as X11ImageFormat, ImageOrder},
};

use crate::{
    capture::{CaptureError, CapturedFrame, FrameSource, StaticFrameSource},
    config::{CaptureConfig, ScreenBackend},
    cua::mcp_client::{McpError, McpToolResult, McpTransport},
};

type FrameCache = Arc<RwLock<Option<CapturedFrame>>>;

fn new_cache() -> FrameCache {
    Arc::new(RwLock::new(None))
}

fn read_cache(cache: &FrameCache) -> Option<CapturedFrame> {
    match cache.read() {
        Ok(guard) => guard.clone(),
        Err(poisoned) => poisoned.into_inner().clone(),
    }
}

fn write_cache(cache: &FrameCache, frame: CapturedFrame) {
    match cache.write() {
        Ok(mut guard) => *guard = Some(frame),
        Err(poisoned) => *poisoned.into_inner() = Some(frame),
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| u64::try_from(duration.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

fn image_error(context: &str, error: image::ImageError) -> CaptureError {
    CaptureError::Screen(format!("{context}: {error}"))
}

/// Encode an RGB/RGBA buffer into the two representations used by capture.
///
/// `width` and `height` always describe the original desktop image. Only the
/// JPEG representation is resized when it exceeds `max_width`.
pub fn encode_rgb_to_captured_frame(
    width: u32,
    height: u32,
    rgb_or_rgba: &[u8],
    is_rgba: bool,
    max_width: u32,
    jpeg_quality: u8,
) -> Result<CapturedFrame, CaptureError> {
    if width == 0 || height == 0 {
        return Err(CaptureError::Screen(
            "cannot encode a frame with zero dimensions".to_owned(),
        ));
    }

    let rgb = if is_rgba {
        let rgba = RgbaImage::from_raw(width, height, rgb_or_rgba.to_vec()).ok_or_else(|| {
            CaptureError::Screen(format!(
                "RGBA buffer length does not match {width}x{height} dimensions"
            ))
        })?;
        image::DynamicImage::ImageRgba8(rgba).to_rgb8()
    } else {
        RgbImage::from_raw(width, height, rgb_or_rgba.to_vec()).ok_or_else(|| {
            CaptureError::Screen(format!(
                "RGB buffer length does not match {width}x{height} dimensions"
            ))
        })?
    };

    let mut png = Cursor::new(Vec::new());
    rgb.write_to(&mut png, ImageFormat::Png)
        .map_err(|error| image_error("failed to encode full-resolution PNG", error))?;

    let stream_width = max_width.max(1).min(width);
    let stream_height = if stream_width == width {
        height
    } else {
        let scaled = u64::from(height) * u64::from(stream_width) / u64::from(width);
        u32::try_from(scaled.max(1)).unwrap_or(height).min(height)
    };
    let stream = if stream_width == width && stream_height == height {
        rgb
    } else {
        image::imageops::resize(&rgb, stream_width, stream_height, FilterType::Triangle)
    };

    let mut jpeg = Cursor::new(Vec::new());
    JpegEncoder::new_with_quality(&mut jpeg, jpeg_quality.clamp(1, 100))
        .write_image(
            stream.as_raw(),
            stream_width,
            stream_height,
            image::ExtendedColorType::Rgb8,
        )
        .map_err(|error| image_error("failed to encode stream JPEG", error))?;

    Ok(CapturedFrame {
        jpeg_bytes: jpeg.into_inner(),
        full_res_png: Some(png.into_inner()),
        width,
        height,
        captured_at_ms: now_ms(),
    })
}

/// Load a PNG or JPEG once and convert it to stream/full-resolution frames.
pub fn load_frame_from_file(
    path: &Path,
    max_width: u32,
    jpeg_quality: u8,
) -> Result<CapturedFrame, CaptureError> {
    let image = image::open(path).map_err(|error| {
        CaptureError::Screen(format!("failed to load frame {}: {error}", path.display()))
    })?;
    let width = image.width();
    let height = image.height();
    if image.color().has_alpha() {
        let rgba = image.to_rgba8();
        encode_rgb_to_captured_frame(width, height, rgba.as_raw(), true, max_width, jpeg_quality)
    } else {
        let rgb = image.to_rgb8();
        encode_rgb_to_captured_frame(width, height, rgb.as_raw(), false, max_width, jpeg_quality)
    }
}

/// A frame source for deterministic `--frame` replay.
#[derive(Debug, Clone)]
pub struct StaticImageFrameSource {
    frame: CapturedFrame,
}

impl StaticImageFrameSource {
    pub fn new(path: &Path, max_width: u32, jpeg_quality: u8) -> Result<Self, CaptureError> {
        Ok(Self {
            frame: load_frame_from_file(path, max_width, jpeg_quality)?,
        })
    }

    pub fn from_frame(frame: CapturedFrame) -> Self {
        Self { frame }
    }

    pub fn frame(&self) -> &CapturedFrame {
        &self.frame
    }
}

#[async_trait::async_trait]
impl FrameSource for StaticImageFrameSource {
    async fn next_frame(&self) -> Result<CapturedFrame, CaptureError> {
        Ok(self.frame.clone())
    }

    async fn latest_full_res(&self) -> Option<CapturedFrame> {
        Some(self.frame.clone())
    }
}

/// X11 root-window capture using x11rb's safe Rust connection API.
#[derive(Clone)]
struct RawRgbFrame {
    rgb: Vec<u8>,
    jpeg_bytes: Vec<u8>,
    width: u32,
    height: u32,
    captured_at_ms: u64,
}

pub struct X11FrameSource {
    max_width: u32,
    jpeg_quality: u8,
    raw_cache: Arc<RwLock<Option<RawRgbFrame>>>,
}

impl X11FrameSource {
    pub fn new(max_width: u32, jpeg_quality: u8) -> Self {
        Self {
            max_width,
            jpeg_quality,
            raw_cache: Arc::new(RwLock::new(None)),
        }
    }
}

#[derive(Clone, Copy)]
struct X11PixelLayout {
    bytes_per_pixel: usize,
    row_stride: usize,
    little_endian: bool,
    red_mask: u32,
    green_mask: u32,
    blue_mask: u32,
}

fn x11_pixel_layout(
    setup: &x11rb::protocol::xproto::Setup,
    screen: &x11rb::protocol::xproto::Screen,
    depth: u8,
    width: u32,
) -> Result<X11PixelLayout, CaptureError> {
    let format = setup
        .pixmap_formats
        .iter()
        .find(|format| format.depth == depth)
        .ok_or_else(|| {
            CaptureError::Screen(format!("X11 has no pixmap format for depth {depth}"))
        })?;
    let bytes_per_pixel = match format.bits_per_pixel {
        24 => 3_usize,
        32 => 4_usize,
        bits => {
            return Err(CaptureError::Screen(format!(
                "unsupported X11 bits-per-pixel value: {bits}"
            )))
        }
    };
    let row_bytes = usize::try_from(width)
        .ok()
        .and_then(|width| width.checked_mul(bytes_per_pixel))
        .ok_or_else(|| CaptureError::Screen("X11 row size overflow".to_owned()))?;
    let pad_bytes = usize::from(format.scanline_pad / 8);
    let row_stride = if pad_bytes == 0 {
        row_bytes
    } else {
        row_bytes
            .checked_add(pad_bytes - 1)
            .and_then(|value| value.checked_div(pad_bytes))
            .and_then(|value| value.checked_mul(pad_bytes))
            .ok_or_else(|| CaptureError::Screen("X11 row stride overflow".to_owned()))?
    };
    let (red_mask, green_mask, blue_mask) = screen
        .allowed_depths
        .iter()
        .flat_map(|depth| depth.visuals.iter())
        .find(|visual| visual.visual_id == screen.root_visual)
        .map(|visual| (visual.red_mask, visual.green_mask, visual.blue_mask))
        .unwrap_or((0x00ff_0000, 0x0000_ff00, 0x0000_00ff));

    Ok(X11PixelLayout {
        bytes_per_pixel,
        row_stride,
        little_endian: setup.image_byte_order == ImageOrder::LSB_FIRST,
        red_mask,
        green_mask,
        blue_mask,
    })
}

fn x11_channel(pixel: u32, mask: u32) -> u8 {
    if mask == 0 {
        return 0;
    }
    let shift = mask.trailing_zeros();
    let maximum = mask >> shift;
    let value = (pixel & mask) >> shift;
    if maximum == 0 {
        return 0;
    }
    let scaled = (u64::from(value) * 255 + u64::from(maximum) / 2) / u64::from(maximum);
    u8::try_from(scaled).unwrap_or(255)
}

fn x11_pixels_to_rgb(
    data: &[u8],
    width: u32,
    height: u32,
    layout: &X11PixelLayout,
) -> Result<Vec<u8>, CaptureError> {
    if layout.red_mask == 0 || layout.green_mask == 0 || layout.blue_mask == 0 {
        return Err(CaptureError::Screen(
            "X11 root visual does not provide RGB masks".to_owned(),
        ));
    }
    let width_usize = usize::try_from(width)
        .map_err(|_| CaptureError::Screen("X11 width is too large".to_owned()))?;
    let height_usize = usize::try_from(height)
        .map_err(|_| CaptureError::Screen("X11 height is too large".to_owned()))?;
    let required = layout
        .row_stride
        .checked_mul(height_usize)
        .ok_or_else(|| CaptureError::Screen("X11 image size overflow".to_owned()))?;
    if data.len() < required {
        return Err(CaptureError::Screen(format!(
            "X11 image data is truncated: expected at least {required} bytes, got {}",
            data.len()
        )));
    }
    let output_len = width_usize
        .checked_mul(height_usize)
        .and_then(|pixels| pixels.checked_mul(3))
        .ok_or_else(|| CaptureError::Screen("X11 RGB buffer size overflow".to_owned()))?;
    let mut rgb = Vec::with_capacity(output_len);

    // Fast path for standard 32-bit little-endian BGRX (Xvfb / Xorg default).
    if layout.bytes_per_pixel == 4
        && layout.little_endian
        && layout.red_mask == 0x00ff_0000
        && layout.green_mask == 0x0000_ff00
        && layout.blue_mask == 0x0000_00ff
    {
        for y in 0..height_usize {
            let row = y * layout.row_stride;
            let row_slice = &data[row..row + width_usize * 4];
            for px in row_slice.as_chunks::<4>().0 {
                rgb.push(px[2]);
                rgb.push(px[1]);
                rgb.push(px[0]);
            }
        }
        return Ok(rgb);
    }

    for y in 0..height_usize {
        let row = y * layout.row_stride;
        for x in 0..width_usize {
            let offset = row + x * layout.bytes_per_pixel;
            let pixel_bytes = data
                .get(offset..offset + layout.bytes_per_pixel)
                .ok_or_else(|| CaptureError::Screen("X11 pixel data is truncated".to_owned()))?;
            let pixel = if layout.little_endian {
                pixel_bytes
                    .iter()
                    .enumerate()
                    .fold(0_u32, |value, (index, byte)| {
                        value | (u32::from(*byte) << (index * 8))
                    })
            } else {
                pixel_bytes
                    .iter()
                    .fold(0_u32, |value, byte| (value << 8) | u32::from(*byte))
            };
            rgb.extend_from_slice(&[
                x11_channel(pixel, layout.red_mask),
                x11_channel(pixel, layout.green_mask),
                x11_channel(pixel, layout.blue_mask),
            ]);
        }
    }
    Ok(rgb)
}

fn encode_rgb_stream_jpeg(
    width: u32,
    height: u32,
    rgb_bytes: &[u8],
    max_width: u32,
    jpeg_quality: u8,
) -> Result<Vec<u8>, CaptureError> {
    if width == 0 || height == 0 {
        return Err(CaptureError::Screen(
            "cannot encode a frame with zero dimensions".to_owned(),
        ));
    }
    let stream_width = max_width.max(1).min(width);
    let stream_height = if stream_width == width {
        height
    } else {
        let scaled = u64::from(height) * u64::from(stream_width) / u64::from(width);
        u32::try_from(scaled.max(1)).unwrap_or(height).min(height)
    };
    let mut jpeg = Cursor::new(Vec::new());
    if stream_width == width && stream_height == height {
        JpegEncoder::new_with_quality(&mut jpeg, jpeg_quality.clamp(1, 100))
            .write_image(rgb_bytes, width, height, image::ExtendedColorType::Rgb8)
            .map_err(|error| image_error("failed to encode stream JPEG", error))?;
    } else {
        let rgb = RgbImage::from_raw(width, height, rgb_bytes.to_vec()).ok_or_else(|| {
            CaptureError::Screen(format!(
                "RGB buffer length does not match {width}x{height} dimensions"
            ))
        })?;
        let stream =
            image::imageops::resize(&rgb, stream_width, stream_height, FilterType::Triangle);
        JpegEncoder::new_with_quality(&mut jpeg, jpeg_quality.clamp(1, 100))
            .write_image(
                stream.as_raw(),
                stream_width,
                stream_height,
                image::ExtendedColorType::Rgb8,
            )
            .map_err(|error| image_error("failed to encode stream JPEG", error))?;
    }
    Ok(jpeg.into_inner())
}

fn capture_x11_raw_frame(max_width: u32, jpeg_quality: u8) -> Result<RawRgbFrame, CaptureError> {
    let (connection, screen_index) = x11rb::connect(None)
        .map_err(|error| CaptureError::Screen(format!("failed to connect to X11: {error}")))?;
    let setup = connection.setup();
    let screen = setup.roots.get(screen_index).ok_or_else(|| {
        CaptureError::Screen(format!("X11 screen index {screen_index} is unavailable"))
    })?;
    let width = u32::from(screen.width_in_pixels);
    let height = u32::from(screen.height_in_pixels);
    let reply = connection
        .get_image(
            X11ImageFormat::Z_PIXMAP,
            screen.root,
            0,
            0,
            screen.width_in_pixels,
            screen.height_in_pixels,
            u32::MAX,
        )
        .map_err(|error| CaptureError::Screen(format!("X11 get_image failed: {error}")))?
        .reply()
        .map_err(|error| CaptureError::Screen(format!("X11 get_image reply failed: {error}")))?;
    let layout = x11_pixel_layout(setup, screen, reply.depth, width)?;
    let rgb = x11_pixels_to_rgb(&reply.data, width, height, &layout)?;
    let jpeg_bytes = encode_rgb_stream_jpeg(width, height, &rgb, max_width, jpeg_quality)?;
    Ok(RawRgbFrame {
        rgb,
        jpeg_bytes,
        width,
        height,
        captured_at_ms: now_ms(),
    })
}

#[async_trait::async_trait]
impl FrameSource for X11FrameSource {
    async fn next_frame(&self) -> Result<CapturedFrame, CaptureError> {
        let raw_cache = Arc::clone(&self.raw_cache);
        let max_width = self.max_width;
        let jpeg_quality = self.jpeg_quality;
        let frame = tokio::task::spawn_blocking(move || -> Result<CapturedFrame, CaptureError> {
            let raw = capture_x11_raw_frame(max_width, jpeg_quality)?;
            let stream_frame = CapturedFrame {
                jpeg_bytes: raw.jpeg_bytes.clone(),
                full_res_png: None,
                width: raw.width,
                height: raw.height,
                captured_at_ms: raw.captured_at_ms,
            };
            let mut guard = match raw_cache.write() {
                Ok(guard) => guard,
                Err(poisoned) => poisoned.into_inner(),
            };
            *guard = Some(raw);
            Ok(stream_frame)
        })
        .await
        .map_err(|error| CaptureError::Screen(format!("X11 capture task failed: {error}")))??;
        Ok(frame)
    }

    async fn latest_full_res(&self) -> Option<CapturedFrame> {
        let raw = {
            let guard = match self.raw_cache.read() {
                Ok(guard) => guard,
                Err(poisoned) => poisoned.into_inner(),
            };
            guard.clone()
        }?;
        tokio::task::spawn_blocking(move || {
            let rgb = RgbImage::from_raw(raw.width, raw.height, raw.rgb)?;
            let mut png = Cursor::new(Vec::new());
            rgb.write_to(&mut png, ImageFormat::Png).ok()?;
            Some(CapturedFrame {
                jpeg_bytes: raw.jpeg_bytes,
                full_res_png: Some(png.into_inner()),
                width: raw.width,
                height: raw.height,
                captured_at_ms: raw.captured_at_ms,
            })
        })
        .await
        .ok()
        .flatten()
    }
}

/// Wayland capture through the wlroots `grim` utility.
pub struct GrimFrameSource {
    max_width: u32,
    jpeg_quality: u8,
    cache: FrameCache,
}

impl GrimFrameSource {
    pub fn new(max_width: u32, jpeg_quality: u8) -> Self {
        Self {
            max_width,
            jpeg_quality,
            cache: new_cache(),
        }
    }
}

#[async_trait::async_trait]
impl FrameSource for GrimFrameSource {
    async fn next_frame(&self) -> Result<CapturedFrame, CaptureError> {
        let output = Command::new("grim")
            .args(["-t", "png", "-"])
            .output()
            .await
            .map_err(|error| CaptureError::Screen(format!("failed to spawn grim: {error}")))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let detail = stderr.trim();
            let message = if detail.is_empty() {
                format!("grim exited with {}", output.status)
            } else {
                format!("grim failed: {detail}")
            };
            return Err(CaptureError::Screen(message));
        }

        let cache = Arc::clone(&self.cache);
        let max_width = self.max_width;
        let jpeg_quality = self.jpeg_quality;
        let frame = tokio::task::spawn_blocking(move || -> Result<CapturedFrame, CaptureError> {
            let image = image::load_from_memory(&output.stdout)
                .map_err(|error| image_error("failed to decode grim PNG", error))?;
            let width = image.width();
            let height = image.height();
            let rgb = image.to_rgb8();
            let frame = encode_rgb_to_captured_frame(
                width,
                height,
                rgb.as_raw(),
                false,
                max_width,
                jpeg_quality,
            )?;
            write_cache(&cache, frame.clone());
            Ok(frame)
        })
        .await
        .map_err(|error| CaptureError::Screen(format!("grim decode task failed: {error}")))??;
        Ok(frame)
    }

    async fn latest_full_res(&self) -> Option<CapturedFrame> {
        read_cache(&self.cache)
    }
}

/// GNOME/KDE Wayland capture through the existing MCP portal session.
///
/// A busy transport is expected while an `act()` call owns stdio. In that
/// case the watch cache is returned immediately instead of waiting for the
/// high-priority operation to finish.
pub struct McpScreenshotFrameSource {
    mcp: Arc<dyn McpTransport>,
    max_width: u32,
    jpeg_quality: u8,
    latest: watch::Sender<Option<CapturedFrame>>,
}

impl McpScreenshotFrameSource {
    pub fn new(mcp: Arc<dyn McpTransport>, max_width: u32, jpeg_quality: u8) -> Self {
        let (latest, _receiver) = watch::channel(None);
        Self {
            mcp,
            max_width,
            jpeg_quality,
            latest,
        }
    }

    fn latest_frame(&self) -> Option<CapturedFrame> {
        let guard = self.latest.borrow();
        (*guard).clone()
    }

    fn cached_or_blank(&self) -> CapturedFrame {
        self.latest_frame().unwrap_or_else(|| {
            // Keep the no-cache case non-failing and non-blocking. Encoding a
            // 1x1 image is cheap and gives callers a valid JPEG even before
            // the first portal screenshot succeeds.
            encode_rgb_to_captured_frame(1, 1, &[0, 0, 0], false, self.max_width, self.jpeg_quality)
                .unwrap_or_else(|_| CapturedFrame {
                    jpeg_bytes: vec![0xFF, 0xD8, 0xFF, 0xD9],
                    full_res_png: None,
                    width: 0,
                    height: 0,
                    captured_at_ms: now_ms(),
                })
        })
    }
}

fn positive_dimension(value: Option<&Value>) -> Option<u32> {
    value
        .and_then(Value::as_u64)
        .and_then(|value| u32::try_from(value).ok())
        .filter(|value| *value > 0)
}

fn coordinate_dimensions(value: &Value) -> Option<(u32, u32)> {
    let width = positive_dimension(value.get("coordinate_width"))?;
    let height = positive_dimension(value.get("coordinate_height"))?;
    Some((width, height))
}

fn metadata_dimensions(result: &McpToolResult) -> Option<(u32, u32)> {
    for text in &result.text_blocks {
        let parsed = serde_json::from_str::<Value>(text).ok().or_else(|| {
            let start = text.find('{')?;
            let end = text.rfind('}')?;
            serde_json::from_str::<Value>(&text[start..=end]).ok()
        });
        let Some(value) = parsed else {
            continue;
        };
        if let Some(dimensions) = coordinate_dimensions(&value) {
            return Some(dimensions);
        }
        for key in ["metadata", "screenshot", "caption"] {
            if let Some(dimensions) = value.get(key).and_then(coordinate_dimensions) {
                return Some(dimensions);
            }
        }
    }
    None
}

#[async_trait::async_trait]
impl FrameSource for McpScreenshotFrameSource {
    async fn next_frame(&self) -> Result<CapturedFrame, CaptureError> {
        let result = match self
            .mcp
            .try_call_background_tool(
                "screenshot",
                json!({
                    "format": "jpeg",
                    "quality": self.jpeg_quality,
                    "max_width": self.max_width,
                    "full_screen": true,
                }),
            )
            .await
        {
            Ok(result) => result,
            Err(McpError::Busy) => return Ok(self.cached_or_blank()),
            Err(error) => {
                return Err(CaptureError::Screen(format!(
                    "MCP screenshot failed: {error}"
                )))
            }
        };
        if result.is_error {
            return Err(CaptureError::Screen(
                "MCP screenshot returned an error result".to_owned(),
            ));
        }
        let image_block = result.images.first().ok_or_else(|| {
            CaptureError::Screen("MCP screenshot returned no image block".to_owned())
        })?;
        let bytes = STANDARD.decode(&image_block.data_base64).map_err(|error| {
            CaptureError::Screen(format!("MCP screenshot image is not valid base64: {error}"))
        })?;
        let decoded = image::load_from_memory(&bytes)
            .map_err(|error| image_error("failed to decode MCP screenshot", error))?;
        let jpeg_dimensions = (decoded.width(), decoded.height());
        let (width, height) = metadata_dimensions(&result).unwrap_or(jpeg_dimensions);
        // The MCP tool returns JPEG, not a full-resolution PNG. Do not
        // mislabel a resized JPEG as a full-resolution grounding frame.
        let frame = CapturedFrame {
            jpeg_bytes: bytes,
            full_res_png: None,
            width,
            height,
            captured_at_ms: now_ms(),
        };
        let _ = self.latest.send_replace(Some(frame.clone()));
        Ok(frame)
    }

    async fn latest_full_res(&self) -> Option<CapturedFrame> {
        self.latest_frame()
    }
}

/// Pure backend selection for `auto`, separated from environment access so
/// it can be tested without a display server.
pub fn detect_auto_backend(
    display: Option<&str>,
    wayland_display: Option<&str>,
    desktop: Option<&str>,
    has_grim: bool,
) -> ScreenBackend {
    let has_display = display.is_some_and(|value| !value.trim().is_empty());
    let has_wayland = wayland_display.is_some_and(|value| !value.trim().is_empty());
    if has_display && !has_wayland {
        return ScreenBackend::X11;
    }
    if has_wayland {
        let desktop = desktop.unwrap_or_default().to_ascii_lowercase();
        let uses_portal =
            desktop.contains("gnome") || desktop.contains("kde") || desktop.contains("plasma");
        if uses_portal {
            return ScreenBackend::Mcp;
        }
        if has_grim {
            return ScreenBackend::Grim;
        }
    }
    ScreenBackend::Mock
}

fn command_on_path(command: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|paths| {
        std::env::split_paths(&paths).any(|directory| directory.join(command).is_file())
    })
}

/// Resolve a configured backend, including ADR 0003's `auto` environment
/// detection. Explicit backends are never overridden.
pub fn resolve_screen_backend(configured: ScreenBackend) -> ScreenBackend {
    if configured != ScreenBackend::Auto {
        return configured;
    }
    let display = std::env::var("DISPLAY").ok();
    let wayland_display = std::env::var("WAYLAND_DISPLAY").ok();
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").ok();
    detect_auto_backend(
        display.as_deref(),
        wayland_display.as_deref(),
        desktop.as_deref(),
        command_on_path("grim"),
    )
}

/// Construct the configured live source. The MCP transport is only needed by
/// the portal-backed backend; other backends simply ignore it.
pub fn build_frame_source(
    config: &CaptureConfig,
    mcp: Arc<dyn McpTransport>,
) -> Result<Arc<dyn FrameSource>, CaptureError> {
    let backend = resolve_screen_backend(config.screen_backend);
    let source: Arc<dyn FrameSource> = match backend {
        ScreenBackend::X11 => Arc::new(X11FrameSource::new(
            config.stream_max_width,
            config.stream_jpeg_quality,
        )),
        ScreenBackend::Grim => Arc::new(GrimFrameSource::new(
            config.stream_max_width,
            config.stream_jpeg_quality,
        )),
        ScreenBackend::Mcp => Arc::new(McpScreenshotFrameSource::new(
            mcp,
            config.stream_max_width,
            config.stream_jpeg_quality,
        )),
        ScreenBackend::Mock | ScreenBackend::Auto => Arc::new(StaticFrameSource::blank(1280, 800)),
    };
    Ok(source)
}

#[cfg(test)]
mod tests {
    use std::{sync::Arc, time::Duration};

    use super::*;
    use crate::cua::mcp_client::{McpImageBlock, MockMcpClient};

    #[test]
    fn encode_rgb_produces_full_res_png_and_downscaled_jpeg() {
        let width = 2560;
        let height = 1440;
        let pixels = [0x12, 0x34, 0x56].repeat(width as usize * height as usize);
        let frame = encode_rgb_to_captured_frame(width, height, &pixels, false, 1280, 75).unwrap();

        assert_eq!((frame.width, frame.height), (width, height));
        assert!(frame.jpeg_bytes.starts_with(&[0xFF, 0xD8]));
        let png = frame.full_res_png.as_deref().unwrap();
        assert!(png.starts_with(&[0x89, b'P', b'N', b'G']));
        let jpeg = image::load_from_memory(&frame.jpeg_bytes).unwrap();
        assert_eq!((jpeg.width(), jpeg.height()), (1280, 720));
        let full_res = image::load_from_memory(png).unwrap();
        assert_eq!((full_res.width(), full_res.height()), (width, height));
    }

    #[test]
    fn rgba_input_drops_alpha_and_clamps_quality() {
        let pixels = [10, 20, 30, 0, 40, 50, 60, 255];
        let frame = encode_rgb_to_captured_frame(2, 1, &pixels, true, 0, 0).unwrap();
        let jpeg = image::load_from_memory(&frame.jpeg_bytes).unwrap();
        assert_eq!((jpeg.width(), jpeg.height()), (1, 1));
        assert!(frame.full_res_png.is_some());
    }

    #[test]
    fn load_frame_from_file_reads_generated_png() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("frame.png");
        image::RgbImage::from_pixel(17, 11, image::Rgb([1, 2, 3]))
            .save(&path)
            .unwrap();
        let frame = load_frame_from_file(&path, 1280, 75).unwrap();
        assert_eq!((frame.width, frame.height), (17, 11));
        assert!(frame.full_res_png.is_some());
        assert!(frame.jpeg_bytes.starts_with(&[0xFF, 0xD8]));
    }

    #[tokio::test]
    async fn mcp_busy_returns_cached_frame_without_waiting() {
        let mock = Arc::new(MockMcpClient::new());
        let jpeg = encode_rgb_to_captured_frame(32, 20, &[7, 8, 9].repeat(32 * 20), false, 32, 75)
            .unwrap()
            .jpeg_bytes;
        mock.push_result(
            "screenshot",
            Ok(McpToolResult {
                text_blocks: vec![json!({
                    "width": 32,
                    "height": 20,
                    "coordinate_width": 64,
                    "coordinate_height": 40,
                })
                .to_string()],
                images: vec![McpImageBlock {
                    data_base64: STANDARD.encode(&jpeg),
                    mime_type: "image/jpeg".to_owned(),
                }],
                is_error: false,
            }),
        );
        let source = McpScreenshotFrameSource::new(mock.clone(), 1280, 75);
        let first = source.next_frame().await.unwrap();
        assert_eq!((first.width, first.height), (64, 40));
        assert_eq!(first.jpeg_bytes, jpeg);
        assert_eq!(mock.calls()[0].1["format"], "jpeg");
        assert_eq!(mock.calls()[0].1["full_screen"], true);

        mock.set_busy(true);
        let cached = tokio::time::timeout(Duration::from_millis(100), source.next_frame())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(cached.jpeg_bytes, first.jpeg_bytes);
        assert_eq!((cached.width, cached.height), (64, 40));
        let latest = source.latest_full_res().await.unwrap();
        assert_eq!(latest.jpeg_bytes, first.jpeg_bytes);
    }

    #[tokio::test]
    async fn mcp_busy_before_first_frame_returns_blank_frame() {
        let mock = Arc::new(MockMcpClient::new());
        mock.set_busy(true);
        let source = McpScreenshotFrameSource::new(mock, 1280, 75);
        let frame = source.next_frame().await.unwrap();
        assert!(frame.jpeg_bytes.starts_with(&[0xFF, 0xD8]));
        assert!(source.latest_full_res().await.is_none());
    }

    #[test]
    fn x11_bgrx_and_bgr_conversion_preserves_rgb() {
        let layout = X11PixelLayout {
            bytes_per_pixel: 4,
            row_stride: 8,
            little_endian: true,
            red_mask: 0x00ff_0000,
            green_mask: 0x0000_ff00,
            blue_mask: 0x0000_00ff,
        };
        let data = [30, 20, 10, 0, 60, 50, 40, 0];
        let rgb = x11_pixels_to_rgb(&data, 2, 1, &layout).unwrap();
        assert_eq!(rgb, [10, 20, 30, 40, 50, 60]);

        let layout = X11PixelLayout {
            bytes_per_pixel: 3,
            row_stride: 6,
            little_endian: true,
            ..layout
        };
        let data = [30, 20, 10, 60, 50, 40];
        let rgb = x11_pixels_to_rgb(&data, 2, 1, &layout).unwrap();
        assert_eq!(rgb, [10, 20, 30, 40, 50, 60]);
    }

    #[test]
    fn detect_auto_backend_covers_desktop_sessions() {
        assert_eq!(
            detect_auto_backend(Some(":0"), None, None, false),
            ScreenBackend::X11
        );
        assert_eq!(
            detect_auto_backend(None, Some("wayland-0"), Some("sway"), true),
            ScreenBackend::Grim
        );
        assert_eq!(
            detect_auto_backend(None, Some("wayland-0"), Some("ubuntu:GNOME"), false),
            ScreenBackend::Mcp
        );
        assert_eq!(
            detect_auto_backend(None, Some("wayland-0"), Some("KDE"), true),
            ScreenBackend::Mcp
        );
        assert_eq!(
            detect_auto_backend(None, None, None, false),
            ScreenBackend::Mock
        );
    }
}
