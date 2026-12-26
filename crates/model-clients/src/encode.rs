//! Image encodings used by multimodal model requests.

use base64::{Engine as _, engine::general_purpose::STANDARD};
use image::{
    ExtendedColorType, ImageEncoder as _, RgbImage,
    codecs::{jpeg::JpegEncoder, png::PngEncoder},
    imageops::{self, FilterType},
};

use agent_types::ModelError;

/// Encode an RGB image as a JPEG data URL.
///
/// # Errors
/// Returns [`ModelError::Unsupported`] when the image cannot be encoded.
pub fn jpeg_data_url(image: &RgbImage, quality: u8) -> Result<String, ModelError> {
    let mut bytes = Vec::new();
    JpegEncoder::new_with_quality(&mut bytes, quality)
        .encode_image(image)
        .map_err(|error| ModelError::Unsupported(format!("JPEG encoding failed: {error}")))?;
    Ok(format!("data:image/jpeg;base64,{}", STANDARD.encode(bytes)))
}

/// Encode an RGB image as a JPEG data URL, shrunk to `scale` of its width
/// and height first. A scale of 1.0 gives exactly what [`jpeg_data_url`]
/// gives.
///
/// # Errors
/// Returns [`ModelError::Unsupported`] when the image cannot be encoded.
pub fn scaled_jpeg_data_url(
    image: &RgbImage,
    scale: f64,
    quality: u8,
) -> Result<String, ModelError> {
    if scale >= 1.0 {
        return jpeg_data_url(image, quality);
    }
    let side = |length: u32| ((f64::from(length) * scale).round() as u32).max(1);
    let small = imageops::resize(
        image,
        side(image.width()),
        side(image.height()),
        FilterType::Lanczos3,
    );
    jpeg_data_url(&small, quality)
}

/// Encode an RGB image as bare base64-encoded PNG data.
///
/// # Errors
/// Returns [`ModelError::Unsupported`] when the image cannot be encoded.
pub fn png_base64(image: &RgbImage) -> Result<String, ModelError> {
    let mut bytes = Vec::new();
    PngEncoder::new(&mut bytes)
        .write_image(
            image.as_raw(),
            image.width(),
            image.height(),
            ExtendedColorType::Rgb8,
        )
        .map_err(|error| ModelError::Unsupported(format!("PNG encoding failed: {error}")))?;
    Ok(STANDARD.encode(bytes))
}
