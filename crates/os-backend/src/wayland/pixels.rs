//! Safe conversion of negotiated PipeWire pixels to RGB.

use image::RgbImage;
use pipewire::spa::param::video::VideoFormat;

#[derive(Debug, Clone, Copy)]
pub(super) enum PixelLayout {
    Bgr,
    Rgb,
}

impl PixelLayout {
    pub(super) fn from_format(format: VideoFormat) -> Option<Self> {
        if format == VideoFormat::BGRx || format == VideoFormat::BGRA {
            Some(Self::Bgr)
        } else if format == VideoFormat::RGBx || format == VideoFormat::RGBA {
            Some(Self::Rgb)
        } else {
            None
        }
    }
}

// PipeWire supplies the format, dimensions, stride, offset, and chunk size
// together; keeping that description in one function avoids a second type.
#[allow(clippy::too_many_arguments)]
pub(super) fn copy_frame(
    bytes: &[u8],
    width: u32,
    height: u32,
    stride: i32,
    offset: usize,
    chunk_size: usize,
    layout: PixelLayout,
) -> Result<RgbImage, String> {
    if width == 0 || height == 0 {
        return Err("PipeWire frame has zero dimensions".into());
    }
    let stride = usize::try_from(stride).map_err(|_| "negative PipeWire stride".to_owned())?;
    let row_bytes = (width as usize)
        .checked_mul(4)
        .ok_or_else(|| "PipeWire row size overflow".to_owned())?;
    if stride < row_bytes {
        return Err("PipeWire stride is shorter than one pixel row".into());
    }
    let last_row = (height as usize)
        .checked_sub(1)
        .ok_or_else(|| "PipeWire height is zero".to_owned())?;
    let needed = last_row
        .checked_mul(stride)
        .and_then(|value| value.checked_add(row_bytes))
        .ok_or_else(|| "PipeWire frame bounds overflow".to_owned())?;
    let available = bytes.len().saturating_sub(offset).min(if chunk_size == 0 {
        usize::MAX
    } else {
        chunk_size
    });
    if needed > available {
        return Err(format!(
            "short PipeWire frame: need {needed} bytes after offset {offset}, have {available}"
        ));
    }
    let pixel_count = (width as usize)
        .checked_mul(height as usize)
        .ok_or_else(|| "PipeWire pixel count overflow".to_owned())?;
    let mut rgb = Vec::with_capacity(pixel_count.saturating_mul(3));
    for row in 0..height as usize {
        let start = offset + row * stride;
        for pixel in bytes[start..start + row_bytes].as_chunks::<4>().0 {
            match layout {
                PixelLayout::Bgr => rgb.extend_from_slice(&[pixel[2], pixel[1], pixel[0]]),
                PixelLayout::Rgb => rgb.extend_from_slice(&[pixel[0], pixel[1], pixel[2]]),
            }
        }
    }
    RgbImage::from_raw(width, height, rgb).ok_or_else(|| "could not construct RGB frame".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bgr_and_stride_are_converted() {
        let bytes = [
            0x30, 0x20, 0x10, 0xff, 0x03, 0x02, 0x01, 0x00, 0xaa, 0xaa, 0xaa, 0xaa,
        ];
        let image = copy_frame(&bytes, 2, 1, 12, 0, bytes.len(), PixelLayout::Bgr).unwrap();
        assert_eq!(image.get_pixel(0, 0).0, [0x10, 0x20, 0x30]);
        assert_eq!(image.get_pixel(1, 0).0, [0x01, 0x02, 0x03]);
    }

    #[test]
    fn nonzero_chunk_offset_is_respected() {
        let bytes = [0xaa, 0xaa, 0x30, 0x20, 0x10, 0xff];
        let image = copy_frame(&bytes, 1, 1, 4, 2, 4, PixelLayout::Bgr).unwrap();
        assert_eq!(image.get_pixel(0, 0).0, [0x10, 0x20, 0x30]);
    }

    #[test]
    fn rgba_is_converted() {
        let bytes = [0x10, 0x20, 0x30, 0xff];
        let image = copy_frame(&bytes, 1, 1, 4, 0, 4, PixelLayout::Rgb).unwrap();
        assert_eq!(image.get_pixel(0, 0).0, [0x10, 0x20, 0x30]);
    }
}
