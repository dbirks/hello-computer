use crate::capture::CapturedFrame;
use crate::config::GrounderConfig;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::Arc;
use std::time::Duration;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum GrounderError {
    #[error("grounder is disabled")]
    Disabled,
    #[error("grounder request failed: {0}")]
    Request(String),
    #[error("failed to parse grounder coordinates: {0}")]
    Parse(String),
    #[error("image processing failed: {0}")]
    Image(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroundedPoint {
    pub x: i32,
    pub y: i32,
}

#[async_trait::async_trait]
pub trait Grounder: Send + Sync {
    async fn locate(
        &self,
        frame: &CapturedFrame,
        target: &str,
    ) -> Result<Option<GroundedPoint>, GrounderError>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum CoordSpace {
    #[default]
    ImagePixels,
    Normalized01,
    Normalized1000,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CropRegion {
    pub origin_x: u32,
    pub origin_y: u32,
    pub width: u32,
    pub height: u32,
}

fn parse_error(message: impl Into<String>) -> GrounderError {
    GrounderError::Parse(message.into())
}

fn strip_code_fence(raw: &str) -> &str {
    let text = raw.trim();
    if !text.starts_with("```") {
        return text;
    }
    let Some(first_newline) = text.find('\n') else {
        return text;
    };
    if !text[..first_newline].trim().starts_with("```") {
        return text;
    }
    let remainder = &text[first_newline + 1..];
    let Some(closing) = remainder.rfind("```") else {
        return text;
    };
    if remainder[closing..].trim() != "```" {
        return text;
    }
    remainder[..closing].trim()
}

fn validate_coordinate(value: f64, dimension: u32, space: CoordSpace) -> Result<(), GrounderError> {
    if !value.is_finite() {
        return Err(parse_error("coordinate must be finite"));
    }
    if value < 0.0 {
        return Err(parse_error("coordinate must not be negative"));
    }
    let maximum = match space {
        CoordSpace::ImagePixels => dimension as f64,
        CoordSpace::Normalized01 => 1.0,
        CoordSpace::Normalized1000 => 1000.0,
    };
    if value > maximum {
        return Err(parse_error("coordinate is outside the configured space"));
    }
    Ok(())
}

fn coordinate_to_pixel(value: f64, dimension: u32, space: CoordSpace) -> i32 {
    let scaled = match space {
        CoordSpace::ImagePixels => value,
        CoordSpace::Normalized01 => value * dimension as f64,
        CoordSpace::Normalized1000 => (value / 1000.0) * dimension as f64,
    };
    let maximum = dimension.saturating_sub(1) as f64;
    scaled.floor().clamp(0.0, maximum) as i32
}

fn point_from_pair(
    x: f64,
    y: f64,
    img_width: u32,
    img_height: u32,
    space: CoordSpace,
) -> Result<GroundedPoint, GrounderError> {
    if img_width == 0 || img_height == 0 {
        return Err(parse_error("image dimensions must be non-zero"));
    }
    validate_coordinate(x, img_width, space)?;
    validate_coordinate(y, img_height, space)?;
    Ok(GroundedPoint {
        x: coordinate_to_pixel(x, img_width, space),
        y: coordinate_to_pixel(y, img_height, space),
    })
}

fn parse_pair_text(inner: &str) -> Result<(f64, f64), GrounderError> {
    let (x, y) = if inner.contains(',') {
        let mut parts = inner.split(',');
        let x = parts
            .next()
            .ok_or_else(|| parse_error("missing x coordinate"))?
            .trim();
        let y = parts
            .next()
            .ok_or_else(|| parse_error("missing y coordinate"))?
            .trim();
        if parts.next().is_some() {
            return Err(parse_error("expected exactly two coordinates"));
        }
        (x, y)
    } else {
        let mut parts = inner.split_whitespace();
        let x = parts
            .next()
            .ok_or_else(|| parse_error("missing x coordinate"))?;
        let y = parts
            .next()
            .ok_or_else(|| parse_error("missing y coordinate"))?;
        if parts.next().is_some() {
            return Err(parse_error("expected exactly two coordinates"));
        }
        (x, y)
    };
    if x.is_empty() || y.is_empty() {
        return Err(parse_error("coordinate is empty"));
    }
    let x = x
        .parse::<f64>()
        .map_err(|_| parse_error("x coordinate is not a number"))?;
    let y = y
        .parse::<f64>()
        .map_err(|_| parse_error("y coordinate is not a number"))?;
    Ok((x, y))
}

fn json_number(value: &Value) -> Result<f64, GrounderError> {
    match value {
        Value::Number(number) => number
            .as_f64()
            .ok_or_else(|| parse_error("coordinate is not a finite number")),
        Value::String(text) => text
            .trim()
            .parse::<f64>()
            .map_err(|_| parse_error("coordinate is not a number")),
        _ => Err(parse_error("coordinate must be numeric")),
    }
}

fn parse_json_pair(
    value: &Value,
    img_width: u32,
    img_height: u32,
    space: CoordSpace,
) -> Result<GroundedPoint, GrounderError> {
    let values = value
        .as_array()
        .ok_or_else(|| parse_error("point must be a two-element array"))?;
    if values.len() != 2 {
        return Err(parse_error("point must contain exactly two coordinates"));
    }
    let x = json_number(&values[0])?;
    let y = json_number(&values[1])?;
    point_from_pair(x, y, img_width, img_height, space)
}

fn parse_json_box(
    values: &[Value],
    img_width: u32,
    img_height: u32,
    space: CoordSpace,
) -> Result<GroundedPoint, GrounderError> {
    if values.len() != 4 {
        return Err(parse_error("box must contain exactly four coordinates"));
    }
    let x1 = json_number(&values[0])?;
    let y1 = json_number(&values[1])?;
    let x2 = json_number(&values[2])?;
    let y2 = json_number(&values[3])?;
    for (value, dimension) in [
        (x1, img_width),
        (x2, img_width),
        (y1, img_height),
        (y2, img_height),
    ] {
        validate_coordinate(value, dimension, space)?;
    }
    let center_x = (x1 + x2) / 2.0;
    let center_y = (y1 + y2) / 2.0;
    point_from_pair(center_x, center_y, img_width, img_height, space)
}

fn parse_json_point(
    value: &Value,
    img_width: u32,
    img_height: u32,
    space: CoordSpace,
) -> Result<Option<GroundedPoint>, GrounderError> {
    if value.is_null() {
        return Ok(None);
    }
    if let Value::String(text) = value {
        let normalized = text.trim().to_ascii_lowercase();
        if matches!(normalized.as_str(), "none" | "not_found" | "null") {
            return Ok(None);
        }
        return Err(parse_error("unrecognized coordinate response"));
    }
    if let Value::Array(values) = value {
        return match values.len() {
            2 => parse_json_pair(value, img_width, img_height, space).map(Some),
            4 => parse_json_box(values, img_width, img_height, space).map(Some),
            _ => Err(parse_error("expected a point or box array")),
        };
    }
    let object = value
        .as_object()
        .ok_or_else(|| parse_error("expected a coordinate object"))?;
    if let Some(found) = object.get("found") {
        match found {
            Value::Bool(false) => return Ok(None),
            Value::Bool(true) => {}
            _ => return Err(parse_error("found must be a boolean")),
        }
    }
    if let (Some(x), Some(y)) = (object.get("x"), object.get("y")) {
        let x = json_number(x)?;
        let y = json_number(y)?;
        return point_from_pair(x, y, img_width, img_height, space).map(Some);
    }
    if object.contains_key("x") || object.contains_key("y") {
        return Err(parse_error("both x and y are required"));
    }
    if let Some(point) = object.get("point") {
        return parse_json_pair(point, img_width, img_height, space).map(Some);
    }
    if let Some(box_value) = object.get("box") {
        let values = box_value
            .as_array()
            .ok_or_else(|| parse_error("box must be an array"))?;
        return parse_json_box(values, img_width, img_height, space).map(Some);
    }
    Err(parse_error("unrecognized coordinate object"))
}

pub fn parse_grounded_point(
    raw: &str,
    img_width: u32,
    img_height: u32,
    space: CoordSpace,
) -> Result<Option<GroundedPoint>, GrounderError> {
    let text = strip_code_fence(raw);
    let normalized = text.to_ascii_lowercase();
    if matches!(
        normalized.as_str(),
        "none" | "not_found" | "null" | "\"none\"" | "\"not_found\"" | "\"null\""
    ) {
        return Ok(None);
    }
    if let Ok(value) = serde_json::from_str::<Value>(text) {
        return parse_json_point(&value, img_width, img_height, space);
    }
    if let Some(inner) = text
        .strip_prefix("<point>")
        .and_then(|value| value.strip_suffix("</point>"))
    {
        let (x, y) = parse_pair_text(inner)?;
        return point_from_pair(x, y, img_width, img_height, space).map(Some);
    }
    if text.len() >= 2 && text.starts_with('(') && text.ends_with(')') {
        let (x, y) = parse_pair_text(&text[1..text.len() - 1])?;
        return point_from_pair(x, y, img_width, img_height, space).map(Some);
    }
    if text.len() >= 2 && text.starts_with('[') && text.ends_with(']') {
        let (x, y) = parse_pair_text(&text[1..text.len() - 1])?;
        return point_from_pair(x, y, img_width, img_height, space).map(Some);
    }
    Err(parse_error("unrecognized coordinate response"))
}

fn crop_origin(center: i32, dimension: u32, crop_size: u32) -> u32 {
    let size = crop_size.min(dimension);
    if size == 0 {
        return 0;
    }
    let maximum_origin = dimension - size;
    let desired = center as i64 - (size as i64 / 2);
    desired.clamp(0, maximum_origin as i64) as u32
}

pub fn compute_crop_region(
    center: GroundedPoint,
    img_width: u32,
    img_height: u32,
    crop_size: u32,
) -> CropRegion {
    CropRegion {
        origin_x: crop_origin(center.x, img_width, crop_size),
        origin_y: crop_origin(center.y, img_height, crop_size),
        width: crop_size.min(img_width),
        height: crop_size.min(img_height),
    }
}

fn clamped_coordinate(value: i64, dimension: u32) -> i32 {
    if dimension == 0 {
        return 0;
    }
    let maximum = (dimension - 1) as i64;
    value.clamp(0, maximum).min(i32::MAX as i64) as i32
}

pub fn unproject_crop_point(
    crop: &CropRegion,
    local_pt: GroundedPoint,
    img_width: u32,
    img_height: u32,
) -> GroundedPoint {
    let x = crop.origin_x as i64 + local_pt.x as i64;
    let y = crop.origin_y as i64 + local_pt.y as i64;
    GroundedPoint {
        x: clamped_coordinate(x, img_width),
        y: clamped_coordinate(y, img_height),
    }
}

pub fn crop_png_region(png_bytes: &[u8], crop: &CropRegion) -> Result<Vec<u8>, GrounderError> {
    let decoded = image::load_from_memory(png_bytes)
        .map_err(|error| GrounderError::Image(error.to_string()))?;
    if crop.width == 0 || crop.height == 0 {
        return Err(GrounderError::Image("crop region is empty".to_string()));
    }
    let right = crop
        .origin_x
        .checked_add(crop.width)
        .ok_or_else(|| GrounderError::Image("crop region exceeds image bounds".to_string()))?;
    let bottom = crop
        .origin_y
        .checked_add(crop.height)
        .ok_or_else(|| GrounderError::Image("crop region exceeds image bounds".to_string()))?;
    if right > decoded.width() || bottom > decoded.height() {
        return Err(GrounderError::Image(
            "crop region exceeds image bounds".to_string(),
        ));
    }
    let cropped = image::imageops::crop_imm(
        &decoded,
        crop.origin_x,
        crop.origin_y,
        crop.width,
        crop.height,
    )
    .to_image();
    let mut encoded = std::io::Cursor::new(Vec::new());
    cropped
        .write_to(&mut encoded, image::ImageFormat::Png)
        .map_err(|error| GrounderError::Image(error.to_string()))?;
    Ok(encoded.into_inner())
}

pub struct OpenAiVisionGrounder {
    cfg: GrounderConfig,
    client: reqwest::Client,
}

impl OpenAiVisionGrounder {
    pub fn new(cfg: GrounderConfig) -> Result<Self, GrounderError> {
        // The ring provider is required by reqwest's rustls-no-provider build.
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
        let client = reqwest::Client::builder()
            .timeout(Duration::from_millis(cfg.timeout_ms))
            .build()
            .map_err(|error| GrounderError::Request(error.to_string()))?;
        Ok(Self { cfg, client })
    }

    pub fn from_config_if_enabled(
        cfg: &GrounderConfig,
    ) -> Result<Option<Arc<dyn Grounder>>, GrounderError> {
        if !cfg.enabled {
            return Ok(None);
        }
        let grounder: Arc<dyn Grounder> = Arc::new(Self::new(cfg.clone())?);
        Ok(Some(grounder))
    }

    async fn request_point(
        &self,
        image: &[u8],
        image_mime: &str,
        target: &str,
        dimensions: (u32, u32),
        space: CoordSpace,
    ) -> Result<Option<GroundedPoint>, GrounderError> {
        let data_url = format!("data:{image_mime};base64,{}", STANDARD.encode(image));
        let prompt = format!(
            "Locate the target: {target}\nReturn only JSON {{\"x\": int, \"y\": int}} in this image's pixel coordinates, or null if not found."
        );
        let body = serde_json::json!({
            "model": self.cfg.model,
            "messages": [{
                "role": "user",
                "content": [
                    {"type": "text", "text": prompt},
                    {"type": "image_url", "image_url": {"url": data_url}}
                ]
            }]
        });
        let url = format!(
            "{}/chat/completions",
            self.cfg.base_url.trim_end_matches('/')
        );
        let mut request = self.client.post(url).json(&body);
        if let Some(api_key) = self.cfg.api_key() {
            request = request.bearer_auth(api_key);
        }
        let response = request
            .send()
            .await
            .map_err(|error| GrounderError::Request(error.to_string()))?;
        let status = response.status();
        if !status.is_success() {
            return Err(GrounderError::Request(format!(
                "grounder returned HTTP status {status}"
            )));
        }
        let body = response
            .json::<Value>()
            .await
            .map_err(|error| GrounderError::Request(error.to_string()))?;
        let content = body
            .get("choices")
            .and_then(Value::as_array)
            .and_then(|choices| choices.first())
            .and_then(|choice| choice.get("message"))
            .and_then(|choice| choice.get("content"))
            .ok_or_else(|| parse_error("grounder response has no message content"))?;
        let raw = match content {
            Value::String(text) => text.clone(),
            Value::Null => "null".to_string(),
            _ => content.to_string(),
        };
        parse_grounded_point(&raw, dimensions.0, dimensions.1, space)
    }
}

#[async_trait::async_trait]
impl Grounder for OpenAiVisionGrounder {
    async fn locate(
        &self,
        frame: &CapturedFrame,
        target: &str,
    ) -> Result<Option<GroundedPoint>, GrounderError> {
        if !self.cfg.enabled {
            return Err(GrounderError::Disabled);
        }
        let full_res_png = frame.full_res_png.as_ref();
        let (image, image_mime) = match full_res_png {
            Some(png) => (png.as_slice(), "image/png"),
            None => (frame.jpeg_bytes.as_slice(), "image/jpeg"),
        };
        let first_point = self
            .request_point(
                image,
                image_mime,
                target,
                (frame.width, frame.height),
                CoordSpace::ImagePixels,
            )
            .await?;
        let Some(first_point) = first_point else {
            return Ok(None);
        };
        let Some(png) = full_res_png else {
            return Ok(Some(first_point));
        };
        let should_refine = self.cfg.crop_refine
            && self.cfg.crop_size > 0
            && (frame.width > self.cfg.crop_size || frame.height > self.cfg.crop_size);
        if !should_refine {
            return Ok(Some(first_point));
        }
        let crop = compute_crop_region(first_point, frame.width, frame.height, self.cfg.crop_size);
        let cropped = crop_png_region(png, &crop)?;
        let local_point = match self
            .request_point(
                &cropped,
                "image/png",
                target,
                (crop.width, crop.height),
                CoordSpace::ImagePixels,
            )
            .await
        {
            Ok(point) => point,
            Err(GrounderError::Request(_)) => {
                tracing::warn!("grounder crop refinement request failed; using full-frame point");
                return Ok(Some(first_point));
            }
            Err(error) => return Err(error),
        };
        match local_point {
            Some(local_point) => Ok(Some(unproject_crop_point(
                &crop,
                local_point,
                frame.width,
                frame.height,
            ))),
            None => {
                tracing::warn!("grounder crop refinement found no point; using full-frame point");
                Ok(Some(first_point))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};

    fn point(x: i32, y: i32) -> GroundedPoint {
        GroundedPoint { x, y }
    }

    fn test_png(width: u32, height: u32) -> Vec<u8> {
        let image = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
            width,
            height,
            image::Rgb([0, 0, 0]),
        ));
        let mut encoded = std::io::Cursor::new(Vec::new());
        image
            .write_to(&mut encoded, image::ImageFormat::Png)
            .unwrap();
        encoded.into_inner()
    }

    #[test]
    fn disabled_config_returns_no_grounder() {
        let result = OpenAiVisionGrounder::from_config_if_enabled(&GrounderConfig::default());
        assert!(matches!(result, Ok(None)));
    }

    #[test]
    fn parses_supported_coordinate_formats() {
        assert_eq!(
            parse_grounded_point(
                r#"{"x": 120, "y": 340}"#,
                1000,
                800,
                CoordSpace::ImagePixels,
            )
            .unwrap(),
            Some(point(120, 340))
        );
        assert_eq!(
            parse_grounded_point(r#"{"point": [50, 75]}"#, 1000, 800, CoordSpace::ImagePixels,)
                .unwrap(),
            Some(point(50, 75))
        );
        assert_eq!(
            parse_grounded_point("(100, 200)", 1000, 800, CoordSpace::ImagePixels).unwrap(),
            Some(point(100, 200))
        );
        assert_eq!(
            parse_grounded_point("[100, 200]", 1000, 800, CoordSpace::ImagePixels).unwrap(),
            Some(point(100, 200))
        );
        assert_eq!(
            parse_grounded_point("(0.5, 0.25)", 1000, 800, CoordSpace::Normalized01,).unwrap(),
            Some(point(500, 200))
        );
        assert_eq!(
            parse_grounded_point("(500, 250)", 1000, 800, CoordSpace::Normalized1000,).unwrap(),
            Some(point(500, 200))
        );
        assert_eq!(
            parse_grounded_point(
                r#"{"box": [100, 200, 300, 400]}"#,
                1000,
                800,
                CoordSpace::ImagePixels,
            )
            .unwrap(),
            Some(point(200, 300))
        );
        assert_eq!(
            parse_grounded_point("<point>50 75</point>", 1000, 800, CoordSpace::ImagePixels,)
                .unwrap(),
            Some(point(50, 75))
        );
        assert_eq!(
            parse_grounded_point(
                "```json\n{\"x\": 120, \"y\": 340}\n```",
                1000,
                800,
                CoordSpace::ImagePixels,
            )
            .unwrap(),
            Some(point(120, 340))
        );
    }

    #[test]
    fn parses_not_found_and_clamps_boundary_coordinates() {
        for raw in ["null", "none", "not_found", r#"{"found": false}"#] {
            assert_eq!(
                parse_grounded_point(raw, 1000, 800, CoordSpace::ImagePixels).unwrap(),
                None
            );
        }
        assert_eq!(
            parse_grounded_point("(1.0, 1.0)", 1000, 800, CoordSpace::Normalized01,).unwrap(),
            Some(point(999, 799))
        );
        assert_eq!(
            parse_grounded_point("(1000, 800)", 1000, 800, CoordSpace::ImagePixels).unwrap(),
            Some(point(999, 799))
        );
    }

    #[test]
    fn rejects_invalid_or_out_of_space_coordinates() {
        for raw in [
            "(-1, 20)",
            "(NaN, 20)",
            "(inf, 20)",
            "(1001, 20)",
            r#"{"x": -1, "y": 20}"#,
        ] {
            assert!(matches!(
                parse_grounded_point(raw, 1000, 800, CoordSpace::ImagePixels),
                Err(GrounderError::Parse(_))
            ));
        }
        assert!(matches!(
            parse_grounded_point("(1.01, 0.5)", 1000, 800, CoordSpace::Normalized01),
            Err(GrounderError::Parse(_))
        ));
        assert!(matches!(
            parse_grounded_point("(1000.1, 0)", 1000, 800, CoordSpace::Normalized1000),
            Err(GrounderError::Parse(_))
        ));
        assert!(matches!(
            parse_grounded_point(
                r#"{"box": [0, 0, 2000, 100]}"#,
                1000,
                800,
                CoordSpace::ImagePixels,
            ),
            Err(GrounderError::Parse(_))
        ));
    }

    #[test]
    fn crop_region_handles_centers_edges_and_small_images() {
        let center_crop = compute_crop_region(point(960, 540), 1920, 1080, 512);
        assert_eq!(
            center_crop,
            CropRegion {
                origin_x: 704,
                origin_y: 284,
                width: 512,
                height: 512,
            }
        );
        assert_eq!(
            compute_crop_region(point(10, 15), 1920, 1080, 512),
            CropRegion {
                origin_x: 0,
                origin_y: 0,
                width: 512,
                height: 512,
            }
        );
        assert_eq!(
            compute_crop_region(point(1910, 1070), 1920, 1080, 512),
            CropRegion {
                origin_x: 1408,
                origin_y: 568,
                width: 512,
                height: 512,
            }
        );
        let small = compute_crop_region(point(50, 40), 100, 80, 512);
        assert_eq!(small.origin_x, 0);
        assert_eq!(small.origin_y, 0);
        assert_eq!((small.width, small.height), (100, 80));

        let crop = compute_crop_region(point(600, 400), 1024, 768, 512);
        assert_eq!(
            unproject_crop_point(&crop, point(260, 250), 1024, 768),
            point(604, 394)
        );
        assert_eq!(
            unproject_crop_point(&center_crop, point(256, 256), 1920, 1080),
            point(960, 540)
        );
        assert_eq!(
            unproject_crop_point(
                &CropRegion {
                    origin_x: 0,
                    origin_y: 0,
                    width: 512,
                    height: 512,
                },
                point(-100, 10_000),
                1920,
                1080,
            ),
            point(0, 1079)
        );
    }

    #[test]
    fn crops_and_reencodes_png_regions() {
        let png = test_png(1024, 768);
        let cropped = crop_png_region(
            &png,
            &CropRegion {
                origin_x: 10,
                origin_y: 20,
                width: 512,
                height: 512,
            },
        )
        .unwrap();
        let decoded = image::load_from_memory(&cropped).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (512, 512));
        assert!(crop_png_region(
            &png,
            &CropRegion {
                origin_x: 1000,
                origin_y: 20,
                width: 512,
                height: 512,
            },
        )
        .is_err());
    }

    async fn read_http_request(socket: &mut TcpStream) -> Vec<u8> {
        let mut data = Vec::new();
        let mut buffer = [0_u8; 4096];
        let header_end = loop {
            let count = socket.read(&mut buffer).await.unwrap();
            assert!(count > 0, "connection closed before HTTP headers");
            data.extend_from_slice(&buffer[..count]);
            if let Some(position) = data.windows(4).position(|window| window == b"\r\n\r\n") {
                break position + 4;
            }
        };
        let headers = String::from_utf8(data[..header_end].to_vec()).unwrap();
        let content_length = headers
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                if name.eq_ignore_ascii_case("content-length") {
                    value.trim().parse::<usize>().ok()
                } else {
                    None
                }
            })
            .unwrap();
        while data.len() < header_end + content_length {
            let count = socket.read(&mut buffer).await.unwrap();
            assert!(count > 0, "connection closed before HTTP body");
            data.extend_from_slice(&buffer[..count]);
        }
        data[header_end..header_end + content_length].to_vec()
    }

    fn request_image_dimensions(request: &[u8]) -> (u32, u32) {
        let body: Value = serde_json::from_slice(request).unwrap();
        let content = body["messages"][0]["content"].as_array().unwrap();
        let image_url = content
            .iter()
            .find_map(|part| part.get("image_url")?.get("url")?.as_str())
            .unwrap();
        let encoded = image_url.strip_prefix("data:image/png;base64,").unwrap();
        let bytes = STANDARD.decode(encoded).unwrap();
        let image = image::load_from_memory(&bytes).unwrap();
        (image.width(), image.height())
    }

    #[tokio::test]
    async fn crop_and_zoom_uses_two_requests_and_unprojects_exactly() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let responses = [
                r#"{"choices":[{"message":{"content":"{\"x\": 600, \"y\": 400}"}}]}"#,
                r#"{"choices":[{"message":{"content":"{\"x\": 260, \"y\": 250}"}}]}"#,
            ];
            let mut requests = Vec::new();
            for response_body in responses {
                let (mut socket, _) = listener.accept().await.unwrap();
                requests.push(read_http_request(&mut socket).await);
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    response_body.len(),
                    response_body
                );
                socket.write_all(response.as_bytes()).await.unwrap();
                socket.shutdown().await.unwrap();
            }
            requests
        });

        let frame = CapturedFrame {
            jpeg_bytes: Vec::new(),
            full_res_png: Some(test_png(1024, 768)),
            width: 1024,
            height: 768,
            captured_at_ms: 0,
        };
        let cfg = GrounderConfig {
            enabled: true,
            base_url: format!("http://{address}/v1"),
            api_key_env: String::new(),
            crop_refine: true,
            crop_size: 512,
            timeout_ms: 5000,
            ..GrounderConfig::default()
        };
        let grounder = OpenAiVisionGrounder::new(cfg).unwrap();
        let result = grounder.locate(&frame, "save button").await.unwrap();
        assert_eq!(result, Some(point(604, 394)));

        let requests = tokio::time::timeout(std::time::Duration::from_secs(5), server)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(requests.len(), 2);
        assert_eq!(request_image_dimensions(&requests[0]), (1024, 768));
        assert_eq!(request_image_dimensions(&requests[1]), (512, 512));
    }
}
