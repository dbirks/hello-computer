//! Coarse visual differences used by settling and progress detection.

use agent_types::{NormPoint, ScreenSize};
use image::RgbImage;

const BLOCK: u32 = 8;
// Luma is kept as a Rec. 601 numerator (weights sum to 1000), so the
// threshold is scaled by the same factor and no per-pixel division is needed.
const CHANGE_THRESHOLD: u64 = 6_000;

/// Box-averages an image down by `divisor` in each direction, one byte per
/// colour channel. The result keeps the same block-comparison behaviour as
/// the full frame (a block of the thumbnail is a `divisor * BLOCK` square of
/// the original), which lets a small stored copy stand in for a whole frame.
#[must_use]
pub fn thumbnail(image: &RgbImage, divisor: u32) -> RgbImage {
    let divisor = divisor.max(1);
    let width = image.width() / divisor;
    let height = image.height() / divisor;
    let mut out = RgbImage::new(width, height);
    for (x, y, pixel) in out.enumerate_pixels_mut() {
        let mut red = 0u64;
        let mut green = 0u64;
        let mut blue = 0u64;
        let mut pixels = 0u64;
        for sy in y * divisor..((y + 1) * divisor).min(image.height()) {
            for sx in x * divisor..((x + 1) * divisor).min(image.width()) {
                let raw = image.as_raw();
                let index = (sy as usize * image.width() as usize + sx as usize) * 3;
                red += u64::from(raw[index]);
                green += u64::from(raw[index + 1]);
                blue += u64::from(raw[index + 2]);
                pixels += 1;
            }
        }
        *pixel = image::Rgb([
            (red / pixels) as u8,
            (green / pixels) as u8,
            (blue / pixels) as u8,
        ]);
    }
    out
}

/// Fraction of 8x8 luma blocks whose mean absolute difference exceeds six.
#[must_use]
pub fn changed_fraction(a: &RgbImage, b: &RgbImage) -> f64 {
    if a.dimensions() != b.dimensions() {
        return 1.0;
    }
    changed_region(a, b, 0, 0, a.width(), a.height())
}

/// Compares the rectangle around a normalized point. `radius` is a fraction of
/// each screen dimension, so it has the same meaning at any resolution.
#[must_use]
pub fn changed_near(a: &RgbImage, b: &RgbImage, at: NormPoint, radius: f64) -> f64 {
    if a.dimensions() != b.dimensions() {
        return 1.0;
    }
    if a.width() == 0 || a.height() == 0 {
        return 0.0;
    }

    let (x1, y1, x2, y2) = near_region(a, at, radius);
    changed_region(a, b, x1, y1, x2, y2)
}

/// Number of 8x8 blocks in the region used by [`changed_near`].
#[must_use]
pub fn near_block_count(image: &RgbImage, at: NormPoint, radius: f64) -> u64 {
    if image.width() == 0 || image.height() == 0 {
        return 1;
    }
    let (x1, y1, x2, y2) = near_region(image, at, radius);
    region_block_count(x2 - x1, y2 - y1)
}

fn near_region(image: &RgbImage, at: NormPoint, radius: f64) -> (u32, u32, u32, u32) {
    let size = ScreenSize {
        width: image.width(),
        height: image.height(),
    };
    let (center_x, center_y) = at.to_pixels(size);
    let radius_x = pixel_radius(radius, image.width());
    let radius_y = pixel_radius(radius, image.height());
    let x1 = center_x.saturating_sub(radius_x);
    let y1 = center_y.saturating_sub(radius_y);
    let x2 = center_x
        .saturating_add(radius_x)
        .saturating_add(1)
        .min(image.width());
    let y2 = center_y
        .saturating_add(radius_y)
        .saturating_add(1)
        .min(image.height());
    (x1, y1, x2, y2)
}

fn region_block_count(width: u32, height: u32) -> u64 {
    let blocks_x = u64::from(width.div_ceil(BLOCK));
    let blocks_y = u64::from(height.div_ceil(BLOCK));
    (blocks_x * blocks_y).max(1)
}

fn pixel_radius(radius: f64, length: u32) -> u32 {
    if length == 0 || radius.is_nan() || radius <= 0.0 {
        return 0;
    }
    if radius.is_infinite() {
        return length;
    }
    let pixels = (radius * f64::from(length)).round();
    if pixels >= f64::from(length) {
        length
    } else {
        pixels as u32
    }
}

fn changed_region(a: &RgbImage, b: &RgbImage, x1: u32, y1: u32, x2: u32, y2: u32) -> f64 {
    let width = x2.saturating_sub(x1);
    let height = y2.saturating_sub(y1);
    if width == 0 || height == 0 {
        return 0.0;
    }
    let total = region_block_count(width, height);
    let mut changed = 0u64;

    let mut block_y = y1;
    while block_y < y2 {
        let block_height = (y2 - block_y).min(BLOCK);
        let mut block_x = x1;
        while block_x < x2 {
            let block_width = (x2 - block_x).min(BLOCK);
            let mut difference = 0u64;
            let mut pixels = 0u64;
            for y in block_y..block_y + block_height {
                for x in block_x..block_x + block_width {
                    let left = luma_at(a, x, y);
                    let right = luma_at(b, x, y);
                    difference += u64::from(left.abs_diff(right));
                    pixels += 1;
                }
            }
            // Integer arithmetic keeps the strict "above 6" boundary exact.
            if difference > CHANGE_THRESHOLD * pixels {
                changed += 1;
            }
            block_x += block_width;
        }
        block_y += block_height;
    }
    changed as f64 / total as f64
}

#[inline]
fn luma_at(image: &RgbImage, x: u32, y: u32) -> u32 {
    let raw = image.as_raw();
    let index = (y as usize * image.width() as usize + x as usize) * 3;
    let red = u32::from(raw[index]);
    let green = u32::from(raw[index + 1]);
    let blue = u32::from(raw[index + 2]);
    // Rec. 601 luma numerator, with integer arithmetic to avoid floating-point
    // noise. The caller compares it against a threshold scaled by 1000.
    299 * red + 587 * green + 114 * blue
}

#[cfg(test)]
mod tests {
    use image::{Rgb, RgbImage};

    use super::*;

    #[test]
    fn different_sizes_are_completely_different() {
        let a = RgbImage::new(8, 8);
        let b = RgbImage::new(16, 8);
        assert_eq!(changed_fraction(&a, &b), 1.0);
    }

    #[test]
    fn changed_blocks_use_mean_luma() {
        let mut a = RgbImage::new(8, 8);
        let mut b = a.clone();
        for pixel in b.pixels_mut() {
            *pixel = Rgb([255, 255, 255]);
        }
        a.put_pixel(0, 0, Rgb([0, 0, 0]));
        assert_eq!(changed_fraction(&a, &b), 1.0);
        assert_eq!(changed_fraction(&a, &a), 0.0);
    }

    #[test]
    fn thumbnail_averages_each_cell() {
        // A checkerboard: every 4x4 cell of the source is half black and
        // half white, so every thumbnail cell averages to 127 (255 * 8 / 16,
        // integer division).
        let mut a = RgbImage::new(8, 8);
        for (x, y, pixel) in a.enumerate_pixels_mut() {
            let value = if (x + y) % 2 == 0 { 0 } else { 255 };
            *pixel = Rgb([value, value, value]);
        }
        let small = thumbnail(&a, 4);
        assert_eq!(small.dimensions(), (2, 2));
        for pixel in small.pixels() {
            assert_eq!(pixel.0, [127, 127, 127]);
        }
        let black = RgbImage::new(8, 8);
        assert_eq!(thumbnail(&black, 4).get_pixel(0, 0).0, [0, 0, 0]);
        let mut white = RgbImage::new(8, 8);
        for pixel in white.pixels_mut() {
            *pixel = Rgb([255, 255, 255]);
        }
        assert_eq!(thumbnail(&white, 4).get_pixel(0, 0).0, [255, 255, 255]);
    }

    #[test]
    fn thumbnail_of_the_same_image_compares_as_identical() {
        let a = RgbImage::new(64, 64);
        let b = RgbImage::new(64, 64);
        assert_eq!(changed_fraction(&thumbnail(&a, 4), &thumbnail(&b, 4)), 0.0);
    }

    #[test]
    fn nearby_change_is_isolated() {
        let a = RgbImage::new(32, 32);
        let mut b = a.clone();
        for pixel in b.pixels_mut() {
            *pixel = Rgb([255, 255, 255]);
        }
        let near = changed_near(&a, &b, NormPoint::new(0.5, 0.5), 0.2);
        assert!(near > 0.0);
    }
}
