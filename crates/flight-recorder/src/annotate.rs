use ab_glyph::{Font, FontRef, PxScale, ScaleFont, point};
use agent_types::{Annotation, Frame, NormBox, NormPoint, ScreenSize};
use image::{Rgb, RgbImage, imageops};
use imageproc::drawing::draw_line_segment_mut;
use tracing::warn;

const BANNER_HEIGHT: u32 = 28;
const FONT_SIZE: f32 = 16.0;
const GREEN: Rgb<u8> = Rgb([0, 255, 0]);
const RED: Rgb<u8> = Rgb([255, 0, 0]);
const WHITE: Rgb<u8> = Rgb([255, 255, 255]);
// Black at 80% opacity over the white canvas used for the added banner.
const BANNER_BACKGROUND: Rgb<u8> = Rgb([51, 51, 51]);
const FONT_BYTES: &[u8] = include_bytes!("../assets/LiberationMono-Regular.ttf");

/// Adds a banner above a screenshot and draws the requested box and point.
/// The original pixels are copied unchanged before annotations are applied.
#[must_use]
pub fn annotate(frame: &Frame, note: &Annotation) -> RgbImage {
    let width = frame.image.width();
    let screenshot_height = frame.image.height();
    let output_height = screenshot_height.saturating_add(BANNER_HEIGHT);
    let mut output = RgbImage::from_pixel(width, output_height, WHITE);
    imageops::overlay(
        &mut output,
        frame.image.as_ref(),
        0,
        i64::from(BANNER_HEIGHT),
    );
    for y in 0..BANNER_HEIGHT.min(output_height) {
        for x in 0..width {
            output.put_pixel(x, y, BANNER_BACKGROUND);
        }
    }
    draw_banner(&mut output, &note.banner);
    if let Some(bbox) = note.bbox {
        draw_box(&mut output, bbox, screenshot_height);
    }
    if let Some(point) = note.point {
        draw_crosshair(&mut output, point, screenshot_height);
    }
    output
}

fn draw_banner(image: &mut RgbImage, text: &str) {
    let font = match FontRef::try_from_slice(FONT_BYTES) {
        Ok(font) => font,
        Err(error) => {
            warn!("could not load the embedded recorder font: {error}");
            return;
        }
    };
    let scale = PxScale::from(FONT_SIZE);
    let available = image.width().saturating_sub(12);
    let fitted = fit_text(&font, scale, text, available);
    draw_text(image, &font, scale, &fitted);
}

fn text_width(font: &FontRef<'_>, scale: PxScale, text: &str) -> u32 {
    let scaled = font.as_scaled(scale);
    let width = text
        .chars()
        .map(|character| scaled.h_advance(scaled.glyph_id(character)))
        .sum::<f32>();
    if width <= 0.0 { 0 } else { width.ceil() as u32 }
}

fn fit_text(font: &FontRef<'_>, scale: PxScale, text: &str, max_width: u32) -> String {
    if text_width(font, scale, text) <= max_width {
        return text.to_owned();
    }
    let ellipsis = "...";
    if text_width(font, scale, ellipsis) > max_width {
        return String::new();
    }
    let mut prefix = String::new();
    for character in text.chars() {
        let mut candidate = prefix.clone();
        candidate.push(character);
        candidate.push_str(ellipsis);
        if text_width(font, scale, &candidate) > max_width {
            break;
        }
        prefix.push(character);
    }
    prefix.push_str(ellipsis);
    prefix
}

fn draw_text(image: &mut RgbImage, font: &FontRef<'_>, scale: PxScale, text: &str) {
    let scaled = font.as_scaled(scale);
    let baseline = 5.0 + scaled.ascent();
    let mut x = 6.0;
    for character in text.chars() {
        let id = scaled.glyph_id(character);
        let glyph = id.with_scale_and_position(scale, point(x, baseline));
        if let Some(outlined) = scaled.outline_glyph(glyph) {
            let bounds = outlined.px_bounds();
            let left = bounds.min.x.round() as i32;
            let top = bounds.min.y.round() as i32;
            outlined.draw(|glyph_x, glyph_y, coverage| {
                blend_pixel(image, left + glyph_x as i32, top + glyph_y as i32, coverage);
            });
        }
        x += scaled.h_advance(id);
    }
}

fn blend_pixel(image: &mut RgbImage, x: i32, y: i32, coverage: f32) {
    if x < 0 || y < 0 || x >= image.width() as i32 || y >= image.height() as i32 {
        return;
    }
    let coverage = coverage.clamp(0.0, 1.0);
    let old = image.get_pixel(x as u32, y as u32).0;
    let channel = |old: u8| (f32::from(old) * (1.0 - coverage) + 255.0 * coverage).round() as u8;
    image.put_pixel(
        x as u32,
        y as u32,
        Rgb([channel(old[0]), channel(old[1]), channel(old[2])]),
    );
}

fn screen_size(image: &RgbImage, screenshot_height: u32) -> Option<ScreenSize> {
    if image.width() == 0 || screenshot_height == 0 {
        None
    } else {
        Some(ScreenSize {
            width: image.width(),
            height: screenshot_height,
        })
    }
}

fn draw_box(image: &mut RgbImage, bbox: NormBox, screenshot_height: u32) {
    let Some(size) = screen_size(image, screenshot_height) else {
        return;
    };
    let first = NormPoint::new(bbox.x1, bbox.y1).to_pixels(size);
    let second = NormPoint::new(bbox.x2, bbox.y2).to_pixels(size);
    let x1 = first.0.min(second.0);
    let x2 = first.0.max(second.0);
    let y1 = first.1.min(second.1).saturating_add(BANNER_HEIGHT);
    let y2 = second.1.max(first.1).saturating_add(BANNER_HEIGHT);
    draw_outline(image, x1, y1, x2, y2, 3, GREEN);
}

fn draw_outline(
    image: &mut RgbImage,
    x1: u32,
    y1: u32,
    x2: u32,
    y2: u32,
    thickness: u32,
    color: Rgb<u8>,
) {
    for inset in 0..thickness {
        let left = x1.saturating_add(inset);
        let right = x2.saturating_sub(inset);
        let top = y1.saturating_add(inset);
        let bottom = y2.saturating_sub(inset);
        if left > right || top > bottom {
            break;
        }
        for x in left..=right {
            put(image, x, top, color);
            put(image, x, bottom, color);
        }
        for y in top..=bottom {
            put(image, left, y, color);
            put(image, right, y, color);
        }
    }
}

fn draw_crosshair(image: &mut RgbImage, point: NormPoint, screenshot_height: u32) {
    let Some(size) = screen_size(image, screenshot_height) else {
        return;
    };
    let (x, y) = point.to_pixels(size);
    let y = y.saturating_add(BANNER_HEIGHT);
    // Four central pixels are left empty on each axis. Arms extend 24 px
    // from the centre and are two pixels thick.
    let left_end = x.saturating_sub(3);
    let right_start = x.saturating_add(2);
    let top_end = y.saturating_sub(3);
    let bottom_start = y.saturating_add(2);
    for offset in 0..2 {
        let horizontal_y = y.saturating_sub(1).saturating_add(offset);
        let vertical_x = x.saturating_sub(1).saturating_add(offset);
        h_line(image, horizontal_y, x.saturating_sub(24), left_end, RED);
        h_line(image, horizontal_y, right_start, x.saturating_add(24), RED);
        v_line(image, vertical_x, y.saturating_sub(24), top_end, RED);
        v_line(image, vertical_x, bottom_start, y.saturating_add(24), RED);
    }
}

fn h_line(image: &mut RgbImage, y: u32, start: u32, end: u32, color: Rgb<u8>) {
    if image.width() == 0 || y >= image.height() || start > end || start >= image.width() {
        return;
    }
    let end = end.min(image.width() - 1);
    draw_line_segment_mut(
        image,
        (start as f32, y as f32),
        (end as f32, y as f32),
        color,
    );
}

fn v_line(image: &mut RgbImage, x: u32, start: u32, end: u32, color: Rgb<u8>) {
    if image.height() == 0 || x >= image.width() || start > end || start >= image.height() {
        return;
    }
    let end = end.min(image.height() - 1);
    draw_line_segment_mut(
        image,
        (x as f32, start as f32),
        (x as f32, end as f32),
        color,
    );
}

fn put(image: &mut RgbImage, x: u32, y: u32, color: Rgb<u8>) {
    if x < image.width() && y < image.height() {
        image.put_pixel(x, y, color);
    }
}
