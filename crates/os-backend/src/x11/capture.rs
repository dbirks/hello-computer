use std::{fs::File, os::unix::fs::FileExt};

use agent_types::BackendError;
use image::RgbImage;
use x11rb::{
    connection::{Connection as _, RequestConnection as _},
    protocol::{
        shm::{self, ConnectionExt as _},
        xproto::{self, ConnectionExt as _, ImageFormat, ImageOrder, Screen},
    },
    rust_connection::RustConnection,
};

pub(crate) struct Capture {
    shm: Option<ShmSegment>,
    buffer: Vec<u8>,
    width: u32,
    height: u32,
    stride: usize,
    msb_first: bool,
}

struct ShmSegment {
    id: shm::Seg,
    file: File,
}

impl Capture {
    pub(crate) fn new(conn: &RustConnection, screen: &Screen) -> Result<Self, BackendError> {
        let format = conn
            .setup()
            .pixmap_formats
            .iter()
            .find(|format| format.depth == screen.root_depth)
            .ok_or_else(|| {
                BackendError::Capture(format!("no pixmap format for depth {}", screen.root_depth))
            })?;
        if !matches!(screen.root_depth, 24 | 32) || format.bits_per_pixel != 32 {
            return Err(BackendError::Capture(format!(
                "unsupported root depth {} with {} bits per pixel",
                screen.root_depth, format.bits_per_pixel
            )));
        }
        if screen.width_in_pixels == 0 || screen.height_in_pixels == 0 {
            return Err(BackendError::Capture("root window has zero size".into()));
        }
        let width = u32::from(screen.width_in_pixels);
        let height = u32::from(screen.height_in_pixels);
        let stride = row_stride(width, format.scanline_pad)?;
        let length = stride
            .checked_mul(height as usize)
            .ok_or_else(|| BackendError::Capture("capture size overflow".into()))?;
        let shm = match create_segment(conn, length) {
            Ok(segment) => segment,
            Err(error) => {
                tracing::debug!(%error, "MIT-SHM unavailable; using GetImage");
                None
            }
        };
        Ok(Self {
            shm,
            buffer: Vec::new(),
            width,
            height,
            stride,
            msb_first: conn.setup().image_byte_order == ImageOrder::MSB_FIRST,
        })
    }

    pub(crate) fn capture(
        &mut self,
        conn: &RustConnection,
        root: xproto::Window,
    ) -> Result<RgbImage, BackendError> {
        if let Some(segment) = &self.shm {
            let cookie = conn
                .shm_get_image(
                    root,
                    0,
                    0,
                    self.width as u16,
                    self.height as u16,
                    !0,
                    u8::from(ImageFormat::Z_PIXMAP),
                    segment.id,
                    0,
                )
                .map_err(|error| BackendError::Capture(error.to_string()))?;
            cookie
                .reply()
                .map_err(|error| BackendError::Capture(error.to_string()))?;
            self.buffer.resize(self.stride * self.height as usize, 0);
            segment
                .file
                .read_exact_at(&mut self.buffer, 0)
                .map_err(|error| BackendError::Capture(error.to_string()))?;
            return pixels_to_rgb(
                &self.buffer,
                self.width,
                self.height,
                self.stride,
                self.msb_first,
            );
        }
        let reply = conn
            .get_image(
                ImageFormat::Z_PIXMAP,
                root,
                0,
                0,
                self.width as u16,
                self.height as u16,
                !0,
            )
            .map_err(|error| BackendError::Capture(error.to_string()))?
            .reply()
            .map_err(|error| BackendError::Capture(error.to_string()))?;
        pixels_to_rgb(
            &reply.data,
            self.width,
            self.height,
            self.stride,
            self.msb_first,
        )
    }

    pub(crate) fn detach(&mut self, conn: &RustConnection) {
        if let Some(segment) = self.shm.take() {
            let _ = conn.shm_detach(segment.id);
            let _ = conn.flush();
        }
    }
}

fn row_stride(width: u32, scanline_pad: u8) -> Result<usize, BackendError> {
    let pad = usize::from(scanline_pad);
    if pad == 0 || pad % 8 != 0 {
        return Err(BackendError::Capture("invalid X11 scanline padding".into()));
    }
    let row_bits = (width as usize)
        .checked_mul(32)
        .ok_or_else(|| BackendError::Capture("capture row size overflow".into()))?;
    let padded = row_bits
        .checked_add(pad - 1)
        .ok_or_else(|| BackendError::Capture("capture row size overflow".into()))?
        / pad
        * pad;
    Ok(padded / 8)
}

fn create_segment(
    conn: &RustConnection,
    length: usize,
) -> Result<Option<ShmSegment>, BackendError> {
    if conn
        .extension_information(shm::X11_EXTENSION_NAME)
        .map_err(|error| BackendError::Capture(error.to_string()))?
        .is_none()
    {
        return Ok(None);
    }
    let version = conn
        .shm_query_version()
        .map_err(|error| BackendError::Capture(error.to_string()))?
        .reply()
        .map_err(|error| BackendError::Capture(error.to_string()))?;
    if version.major_version < 1 || (version.major_version == 1 && version.minor_version < 2) {
        return Ok(None);
    }
    let size = u32::try_from(length)
        .map_err(|_| BackendError::Capture("shared memory segment is too large".into()))?;
    let id = conn
        .generate_id()
        .map_err(|error| BackendError::Capture(error.to_string()))?;
    let reply = conn
        .shm_create_segment(id, size, false)
        .map_err(|error| BackendError::Capture(error.to_string()))?
        .reply()
        .map_err(|error| BackendError::Capture(error.to_string()))?;
    Ok(Some(ShmSegment {
        id,
        file: File::from(reply.shm_fd),
    }))
}

fn pixels_to_rgb(
    data: &[u8],
    width: u32,
    height: u32,
    stride: usize,
    msb_first: bool,
) -> Result<RgbImage, BackendError> {
    let row_bytes = (width as usize)
        .checked_mul(4)
        .ok_or_else(|| BackendError::Capture("capture row size overflow".into()))?;
    let expected = stride
        .checked_mul(height as usize)
        .ok_or_else(|| BackendError::Capture("capture size overflow".into()))?;
    if stride < row_bytes || data.len() < expected {
        return Err(BackendError::Capture("short X11 image data".into()));
    }
    let pixel_count = (width as usize)
        .checked_mul(height as usize)
        .ok_or_else(|| BackendError::Capture("capture size overflow".into()))?;
    let mut rgb = Vec::with_capacity(pixel_count.saturating_mul(3));
    for row in 0..height as usize {
        let start = row * stride;
        for pixel in data[start..start + row_bytes].as_chunks::<4>().0 {
            if msb_first {
                rgb.extend_from_slice(&[pixel[1], pixel[2], pixel[3]]);
            } else {
                rgb.extend_from_slice(&[pixel[2], pixel[1], pixel[0]]);
            }
        }
    }
    RgbImage::from_raw(width, height, rgb)
        .ok_or_else(|| BackendError::Capture("could not construct RGB image".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bgrx_becomes_rgb() {
        let data = [0x30, 0x20, 0x10, 0xff, 0x03, 0x02, 0x01, 0x00];
        let image = pixels_to_rgb(&data, 2, 1, 8, false).unwrap();
        assert_eq!(image.get_pixel(0, 0).0, [0x10, 0x20, 0x30]);
        assert_eq!(image.get_pixel(1, 0).0, [0x01, 0x02, 0x03]);
    }

    #[test]
    fn msb_pixels_become_rgb() {
        let data = [0xff, 0x10, 0x20, 0x30];
        let image = pixels_to_rgb(&data, 1, 1, 4, true).unwrap();
        assert_eq!(image.get_pixel(0, 0).0, [0x10, 0x20, 0x30]);
    }
}
