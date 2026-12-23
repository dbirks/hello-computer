//! Coarse visual differences used by settling and progress detection.

use agent_types::{NormPoint, ScreenSize};
use image::RgbImage;

const BLOCK: u32 = 8;
// Luma is kept as a Rec. 601 numerator (weights sum to 1000), so the
// threshold is scaled by the same factor and no per-pixel division is needed.
const CHANGE_THRESHOLD: u64 = 6_000;
// A change covering five percent of the screen or more is hard to miss and
// reads "large"; below that a small result can hide in plain sight.
const LARGE_CHANGE_PERCENT: usize = 5;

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

/// Number of 8x8 blocks in the whole image.
#[must_use]
pub fn block_count(image: &RgbImage) -> u64 {
    region_block_count(image.width(), image.height())
}

/// How large a change is, in the plain words the ledger uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeSize {
    Small,
    Large,
}

impl ChangeSize {
    #[must_use]
    pub fn word(self) -> &'static str {
        match self {
            Self::Small => "small",
            Self::Large => "large",
        }
    }
}

/// Where the change between two frames happened and how large it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChangeSpot {
    /// The area in plain words: one of the nine coarse screen areas, or
    /// "most of the screen" when the change covers at least half of it.
    pub area: &'static str,
    /// How much of the screen changed.
    pub size: ChangeSize,
}

impl ChangeSpot {
    /// The short tail the ledger adds to a changed wording, for example
    /// "(small, bottom right)".
    #[must_use]
    pub fn tail(self) -> String {
        format!("({}, {})", self.size.word(), self.area)
    }

    /// The wording for a change that appeared and disappeared again while
    /// the screen settled.
    #[must_use]
    pub fn brief_wording(self) -> String {
        if self.area == "most of the screen" {
            "Something appeared briefly across most of the screen.".to_owned()
        } else {
            format!("Something appeared briefly at the {}.", self.area)
        }
    }
}

/// Describes where two frames differ and how large the difference is.
///
/// The area names the coarse region holding the largest connected part of
/// the change, so two separate changes report the larger one; a change that
/// covers at least half the screen is "most of the screen". The size counts
/// every changed block. Returns `None` when no 8x8 block differs above
/// [`CHANGE_THRESHOLD`], the same criterion as [`changed_fraction`], so a
/// blinking caret or the pointer is treated exactly as the fractions treat
/// it: blocks that do not cross the threshold do not exist.
#[must_use]
pub fn change_spot(before: &RgbImage, after: &RgbImage) -> Option<ChangeSpot> {
    if before.dimensions() != after.dimensions() {
        return Some(ChangeSpot {
            area: "most of the screen",
            size: ChangeSize::Large,
        });
    }
    if before.width() == 0 || before.height() == 0 {
        return None;
    }
    let blocks_x = before.width().div_ceil(BLOCK) as usize;
    let blocks_y = before.height().div_ceil(BLOCK) as usize;
    let total = blocks_x * blocks_y;
    let mut changed = vec![false; total];
    let mut changed_count = 0usize;
    let mut block_y = 0u32;
    while block_y < before.height() {
        let block_height = (before.height() - block_y).min(BLOCK);
        let mut block_x = 0u32;
        while block_x < before.width() {
            let block_width = (before.width() - block_x).min(BLOCK);
            let index = (block_y / BLOCK) as usize * blocks_x + (block_x / BLOCK) as usize;
            if block_changed(before, after, block_x, block_y, block_width, block_height) {
                changed[index] = true;
                changed_count += 1;
            }
            block_x += block_width;
        }
        block_y += block_height;
    }
    if changed_count == 0 {
        return None;
    }
    if changed_count * 2 >= total {
        return Some(ChangeSpot {
            area: "most of the screen",
            size: ChangeSize::Large,
        });
    }
    let (_, x1, y1, x2, y2) = largest_area(&mut changed, blocks_x, blocks_y);
    let size = if changed_count * 100 >= total * LARGE_CHANGE_PERCENT {
        ChangeSize::Large
    } else {
        ChangeSize::Small
    };
    Some(ChangeSpot {
        area: area_word(x1, y1, x2, y2, blocks_x, blocks_y),
        size,
    })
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
            if block_changed(a, b, block_x, block_y, block_width, block_height) {
                changed += 1;
            }
            block_x += block_width;
        }
        block_y += block_height;
    }
    changed as f64 / total as f64
}

/// True when the block's mean luma difference exceeds the change threshold.
/// Integer arithmetic keeps the strict "above 6" boundary exact.
fn block_changed(a: &RgbImage, b: &RgbImage, x: u32, y: u32, width: u32, height: u32) -> bool {
    let mut difference = 0u64;
    let mut pixels = 0u64;
    for row in y..y + height {
        for column in x..x + width {
            let left = luma_at(a, column, row);
            let right = luma_at(b, column, row);
            difference += u64::from(left.abs_diff(right));
            pixels += 1;
        }
    }
    difference > CHANGE_THRESHOLD * pixels
}

/// The number of blocks and the bounding box (inclusive, in block
/// coordinates) of the largest connected part of the change. Scan order is
/// top to bottom, left to right, and a later area only wins when it is
/// strictly larger, so ties resolve to the area nearest the top left.
fn largest_area(
    changed: &mut [bool],
    blocks_x: usize,
    blocks_y: usize,
) -> (usize, usize, usize, usize, usize) {
    let mut best = (0usize, 0usize, 0usize, 0usize, 0usize);
    let mut stack = Vec::new();
    for start in 0..changed.len() {
        if !changed[start] {
            continue;
        }
        // Flood fill one connected area with an explicit stack, clearing
        // blocks as they are seen so each area is visited once.
        changed[start] = false;
        stack.push(start);
        let mut count = 0usize;
        let mut x1 = blocks_x;
        let mut y1 = blocks_y;
        let mut x2 = 0usize;
        let mut y2 = 0usize;
        while let Some(index) = stack.pop() {
            let bx = index % blocks_x;
            let by = index / blocks_x;
            count += 1;
            x1 = x1.min(bx);
            y1 = y1.min(by);
            x2 = x2.max(bx);
            y2 = y2.max(by);
            let neighbours = [
                if by > 0 { Some(index - blocks_x) } else { None },
                if by + 1 < blocks_y {
                    Some(index + blocks_x)
                } else {
                    None
                },
                if bx > 0 { Some(index - 1) } else { None },
                if bx + 1 < blocks_x {
                    Some(index + 1)
                } else {
                    None
                },
            ];
            for neighbour in neighbours.into_iter().flatten() {
                if changed[neighbour] {
                    changed[neighbour] = false;
                    stack.push(neighbour);
                }
            }
        }
        if count > best.0 {
            best = (count, x1, y1, x2, y2);
        }
    }
    best
}

/// The coarse area holding a block box, named by the box's centre so a wide
/// change is named where it sits.
fn area_word(
    x1: usize,
    y1: usize,
    x2: usize,
    y2: usize,
    blocks_x: usize,
    blocks_y: usize,
) -> &'static str {
    let centre_x = (x1 + x2) / 2;
    let centre_y = (y1 + y2) / 2;
    let row = if centre_y * 3 < blocks_y {
        0
    } else if centre_y * 3 < 2 * blocks_y {
        1
    } else {
        2
    };
    let column = if centre_x * 3 < blocks_x {
        0
    } else if centre_x * 3 < 2 * blocks_x {
        1
    } else {
        2
    };
    match (row, column) {
        (0, 0) => "top left",
        (0, 1) => "top centre",
        (0, 2) => "top right",
        (1, 0) => "middle left",
        (1, 1) => "middle centre",
        (1, 2) => "middle right",
        (2, 0) => "bottom left",
        (2, 1) => "bottom centre",
        _ => "bottom right",
    }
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
    fn nearby_change_is_isolated() {
        let a = RgbImage::new(32, 32);
        let mut b = a.clone();
        for pixel in b.pixels_mut() {
            *pixel = Rgb([255, 255, 255]);
        }
        let near = changed_near(&a, &b, NormPoint::new(0.5, 0.5), 0.2);
        assert!(near > 0.0);
    }

    fn black() -> RgbImage {
        RgbImage::from_pixel(320, 240, Rgb([0, 0, 0]))
    }

    /// Paints a rectangle of whole 8x8 blocks, so a test can say exactly
    /// which blocks changed.
    fn paint_blocks(image: &mut RgbImage, bx: usize, by: usize, bw: usize, bh: usize) {
        for y in (by * 8)..((by + bh) * 8) {
            for x in (bx * 8)..((bx + bw) * 8) {
                image.put_pixel(x as u32, y as u32, Rgb([255, 255, 255]));
            }
        }
    }

    #[test]
    fn each_area_is_named() {
        // A 7x5 block box inside each of the nine coarse areas of a 320x240
        // screen (40x30 blocks). The area is named by the box's centre.
        let cases = [
            (3, 2, "top left"),
            (17, 2, "top centre"),
            (30, 2, "top right"),
            (3, 13, "middle left"),
            (17, 13, "middle centre"),
            (30, 13, "middle right"),
            (3, 23, "bottom left"),
            (17, 23, "bottom centre"),
            (30, 23, "bottom right"),
        ];
        for (bx, by, expected) in cases {
            let before = black();
            let mut after = before.clone();
            paint_blocks(&mut after, bx, by, 7, 5);
            let spot = change_spot(&before, &after).expect("a change");
            assert_eq!(spot.area, expected, "box at block ({bx}, {by})");
            // 35 blocks of 1200 stay under five percent.
            assert_eq!(spot.size, ChangeSize::Small);
        }
    }

    #[test]
    fn a_change_short_of_half_still_names_its_area() {
        let before = black();
        let mut after = before.clone();
        // 560 of 1200 blocks: just under half the screen.
        paint_blocks(&mut after, 2, 7, 35, 16);
        let spot = change_spot(&before, &after).expect("a change");
        assert_eq!(spot.area, "middle centre");
        assert_eq!(spot.size, ChangeSize::Large);
    }

    #[test]
    fn most_of_the_screen_is_named_when_at_least_half_changed() {
        let before = black();
        let mut after = before.clone();
        for pixel in after.pixels_mut() {
            *pixel = Rgb([255, 255, 255]);
        }
        let spot = change_spot(&before, &after).expect("a change");
        assert_eq!(spot.area, "most of the screen");
        assert_eq!(spot.size, ChangeSize::Large);
    }

    #[test]
    fn two_separate_areas_name_the_larger() {
        let before = black();
        let mut after = before.clone();
        paint_blocks(&mut after, 2, 2, 3, 3);
        paint_blocks(&mut after, 30, 23, 7, 5);
        let spot = change_spot(&before, &after).expect("a change");
        assert_eq!(spot.area, "bottom right");
        // Both areas together stay under five percent.
        assert_eq!(spot.size, ChangeSize::Small);
    }

    #[test]
    fn a_change_of_five_percent_or_more_reads_large() {
        let before = black();
        let mut after = before.clone();
        // 60 of 1200 blocks: exactly the five percent boundary.
        paint_blocks(&mut after, 15, 12, 12, 5);
        let spot = change_spot(&before, &after).expect("a change");
        assert_eq!(spot.area, "middle centre");
        assert_eq!(spot.size, ChangeSize::Large);
    }

    #[test]
    fn no_change_has_no_spot() {
        let frame = RgbImage::from_pixel(64, 64, Rgb([7, 7, 7]));
        assert_eq!(change_spot(&frame, &frame), None);
    }

    #[test]
    fn different_sizes_are_most_of_the_screen() {
        let a = RgbImage::new(8, 8);
        let b = RgbImage::new(16, 8);
        let spot = change_spot(&a, &b).expect("a change");
        assert_eq!(spot.area, "most of the screen");
        assert_eq!(spot.size, ChangeSize::Large);
    }

    /// Measured, not asserted strictly: the budget is 5 ms per 1280x800
    /// frame in release mode. Run with:
    /// `cargo test --release -p core-engine --lib -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn change_spot_cost_at_1280x800() {
        let before = RgbImage::from_pixel(1280, 800, Rgb([30, 60, 90]));
        let mut after = before.clone();
        // A message-sized change in the bottom right, like a toast.
        for y in 700..760 {
            for x in 1000..1240 {
                after.put_pixel(x, y, Rgb([240, 240, 240]));
            }
        }
        let iterations = 50;
        let started = std::time::Instant::now();
        let mut spot = None;
        for _ in 0..iterations {
            spot = change_spot(&before, &after);
        }
        let elapsed = started.elapsed();
        assert!(spot.is_some());
        println!(
            "change_spot 1280x800: {:.3} ms per frame over {iterations} iterations",
            elapsed.as_secs_f64() * 1000.0 / f64::from(iterations)
        );
        // Generous bound so a loaded machine cannot fail an ignored test;
        // the printed number is the one the budget is checked against.
        assert!(elapsed.as_millis() < 500);
    }
}
