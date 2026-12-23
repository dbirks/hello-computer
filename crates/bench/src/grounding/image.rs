use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

use agent_types::{NormBox, NormPoint, ScreenSize};

const BANNER_HEIGHT: i32 = 28;

#[derive(Debug)]
pub(crate) struct ImageSource {
    path: PathBuf,
    width: u32,
    height: u32,
    png_data_url: String,
    jpeg_data_url: OnceLock<Result<String, String>>,
}

impl ImageSource {
    pub fn load(path: &Path) -> Result<Self, String> {
        let bytes = std::fs::read(path)
            .map_err(|error| format!("could not read {}: {error}", path.display()))?;
        let (width, height) = png_size(&bytes)?;
        let png_data_url = format!("data:image/png;base64,{}", base64(&bytes));
        Ok(Self {
            path: path.to_path_buf(),
            width,
            height,
            png_data_url,
            jpeg_data_url: OnceLock::new(),
        })
    }

    pub fn size(&self) -> ScreenSize {
        ScreenSize {
            width: self.width,
            height: self.height,
        }
    }

    pub fn png_data_url(&self) -> &str {
        &self.png_data_url
    }

    pub fn jpeg_data_url(&self) -> Result<&str, String> {
        match self.jpeg_data_url.get_or_init(|| self.make_jpeg()) {
            Ok(value) => Ok(value.as_str()),
            Err(error) => Err(error.clone()),
        }
    }

    fn make_jpeg(&self) -> Result<String, String> {
        let output = run_image(&[
            self.path.as_os_str().to_owned(),
            OsString::from("-quality"),
            OsString::from("90"),
            OsString::from("jpg:-"),
        ])?;
        Ok(format!("data:image/jpeg;base64,{}", base64(&output)))
    }
}

fn png_size(bytes: &[u8]) -> Result<(u32, u32), String> {
    if bytes.len() < 24 || bytes[..8] != [137, 80, 78, 71, 13, 10, 26, 10] {
        return Err("grounding images must be PNG files".into());
    }
    let width = u32::from_be_bytes(
        bytes[16..20]
            .try_into()
            .map_err(|_| "invalid PNG width".to_string())?,
    );
    let height = u32::from_be_bytes(
        bytes[20..24]
            .try_into()
            .map_err(|_| "invalid PNG height".to_string())?,
    );
    if width == 0 || height == 0 {
        return Err("grounding image has zero dimensions".into());
    }
    Ok((width, height))
}

/// Writes a green truth box and a red prediction crosshair with a recorder-style banner.
pub fn annotate(
    source: &ImageSource,
    bbox: NormBox,
    point: NormPoint,
    label: &str,
    output: &Path,
) -> Result<(), String> {
    let size = source.size();
    let first = NormPoint::new(bbox.x1, bbox.y1).to_pixels(size);
    let second = NormPoint::new(bbox.x2, bbox.y2).to_pixels(size);
    let (x1, x2) = (first.0.min(second.0), first.0.max(second.0));
    let (y1, y2) = (first.1.min(second.1), first.1.max(second.1));
    let (cx, cy) = point.to_pixels(size);
    let cy = cy as i32 + BANNER_HEIGHT;
    let cx = cx as i32;
    let left = (cx - 24).max(0);
    let right = (cx + 24).min(source.width as i32 - 1);
    let top = (cy - 24).max(BANNER_HEIGHT);
    let bottom = (cy + 24).min(source.height as i32 + BANNER_HEIGHT - 1);
    let rectangle = format!(
        "rectangle {},{} {},{}",
        x1,
        y1 as i32 + BANNER_HEIGHT,
        x2,
        y2 as i32 + BANNER_HEIGHT
    );
    let crosshair = format!(
        "line {},{} {},{} line {},{} {},{} line {},{} {},{} line {},{} {},{}",
        left,
        cy,
        (cx - 3).max(0),
        cy,
        (cx + 2).min(source.width as i32 - 1),
        cy,
        right,
        cy,
        cx,
        top,
        cx,
        (cy - 3).max(BANNER_HEIGHT),
        cx,
        (cy + 2).min(source.height as i32 + BANNER_HEIGHT - 1),
        cx,
        bottom
    );
    let args = vec![
        source.path.as_os_str().to_owned(),
        OsString::from("-background"),
        OsString::from("white"),
        OsString::from("-gravity"),
        OsString::from("NorthWest"),
        OsString::from("-splice"),
        OsString::from(format!("0x{BANNER_HEIGHT}")),
        OsString::from("-fill"),
        OsString::from("#333333"),
        OsString::from("-stroke"),
        OsString::from("none"),
        OsString::from("-draw"),
        OsString::from(format!("rectangle 0,0 {},{}", source.width, BANNER_HEIGHT)),
        OsString::from("-fill"),
        OsString::from("white"),
        OsString::from("-pointsize"),
        OsString::from("16"),
        OsString::from("-annotate"),
        OsString::from("+6+20"),
        OsString::from(label),
        OsString::from("-fill"),
        OsString::from("none"),
        OsString::from("-stroke"),
        OsString::from("green"),
        OsString::from("-strokewidth"),
        OsString::from("3"),
        OsString::from("-draw"),
        OsString::from(rectangle),
        OsString::from("-stroke"),
        OsString::from("red"),
        OsString::from("-strokewidth"),
        OsString::from("2"),
        OsString::from("-draw"),
        OsString::from(crosshair),
        output.as_os_str().to_owned(),
    ];
    run_image(&args).map(|_| ())
}

fn run_image(args: &[OsString]) -> Result<Vec<u8>, String> {
    let program = image_program()?;
    let output = Command::new(program)
        .args(args)
        .output()
        .map_err(|error| format!("could not run image tool: {error}"))?;
    if !output.status.success() {
        let detail = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "image tool failed: {}",
            detail.trim().chars().take(300).collect::<String>()
        ));
    }
    Ok(output.stdout)
}

fn image_program() -> Result<&'static str, String> {
    if Command::new("convert")
        .arg("-version")
        .output()
        .is_ok_and(|output| output.status.success())
    {
        return Ok("convert");
    }
    if Command::new("magick")
        .arg("-version")
        .output()
        .is_ok_and(|output| output.status.success())
    {
        return Ok("magick");
    }
    Err("ImageMagick (convert or magick) is required for grounding images".into())
}

pub fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut output = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let value = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        output.push(ALPHABET[((value >> 18) & 63) as usize] as char);
        output.push(ALPHABET[((value >> 12) & 63) as usize] as char);
        output.push(if chunk.len() > 1 {
            ALPHABET[((value >> 6) & 63) as usize] as char
        } else {
            '='
        });
        output.push(if chunk.len() > 2 {
            ALPHABET[(value & 63) as usize] as char
        } else {
            '='
        });
    }
    output
}
