//! Image encodings used by multimodal model requests.

use base64::{Engine as _, engine::general_purpose::STANDARD};
use image::{
    ExtendedColorType, ImageEncoder as _, RgbImage,
    codecs::{jpeg::JpegEncoder, png::PngEncoder},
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
