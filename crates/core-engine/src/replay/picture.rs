//! The saved picture of a step: a patch of the screen around the click,
//! cut from the raw frame of the run that saved it, and the search that
//! finds it again on the live screen before the small model is asked.

use agent_types::{NormPoint, ScreenSize};
use image::RgbImage;
use serde::{Deserialize, Serialize};

/// The sizes of a saved patch in pixels, the smallest first. An empty field
/// is one flat colour close up; the larger patch takes in its label.
pub const PATCH_SIZES: [(u32, u32); 2] = [(96, 28), (240, 84)];

/// Standard deviation under which a patch counts as nearly blank: a flat
/// background carries nothing to find again.
const BLANK_STDDEV: f64 = 5.0;
/// The sum of differences over the whole patch at which a place still fits:
/// half a grey step a pixel. Recorded buttons come back pixel for pixel. A
/// larger limit would take a filled heart or another digit for the saved
/// button, because both change only a few pixels.
const HALF_STEPS_A_PIXEL: u64 = 1;
/// Two fitting places within this many pixels of each other are one place.
const MERGE_PIXELS: u64 = 4;

/// A patch of the screen saved with a step. The grey values are rows of
/// hex text, two characters per pixel, because core-engine has no base64
/// dependency.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StepPicture {
    pub width: u32,
    pub height: u32,
    /// Where the click falls inside the patch, in pixels from the top
    /// left. The patch moves inside the screen at the edges, so the click
    /// is not always at the middle.
    pub click_x: u32,
    pub click_y: u32,
    /// Grey values, one string per row, two hex characters per pixel.
    pub rows: Vec<String>,
    /// Size of the screen the patch was cut from. A screen of another
    /// size cannot hold the saved pixels, so the search answers Nowhere.
    pub screen_width: u32,
    pub screen_height: u32,
    /// The click in pixels on the saved screen. Recipes written before this
    /// field existed have no place to compare a later match against.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<(u32, u32)>,
}

/// What the search found at the places the patch fits.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Found {
    /// The patch fits at exactly one place: the point of the click.
    One(NormPoint),
    /// The patch fits at more than one place.
    Several,
    /// The patch fits nowhere.
    Nowhere,
}

/// Cuts the smallest patch around `click` that is not nearly blank, moved
/// inside the screen at the edges. None when even the largest one is blank
/// or the screen is too small.
#[must_use]
pub fn cut(image: &RgbImage, click: NormPoint) -> Option<StepPicture> {
    PATCH_SIZES
        .iter()
        .find_map(|(width, height)| cut_sized(image, click, *width, *height))
}

fn cut_sized(image: &RgbImage, click: NormPoint, width: u32, height: u32) -> Option<StepPicture> {
    let screen = ScreenSize {
        width: image.width(),
        height: image.height(),
    };
    // The origin can never go past the last place the patch still fits.
    let last_x = screen.width.checked_sub(width)?;
    let last_y = screen.height.checked_sub(height)?;
    let (cx, cy) = click.to_pixels(screen);
    let x1 = cx.saturating_sub(width / 2).min(last_x);
    let y1 = cy.saturating_sub(height / 2).min(last_y);
    let gray = grey_rows(image, x1, y1, width, height);
    if stddev(&gray) < BLANK_STDDEV {
        return None;
    }
    Some(StepPicture {
        width,
        height,
        click_x: cx - x1,
        click_y: cy - y1,
        rows: hex_rows(&gray, width),
        screen_width: screen.width,
        screen_height: screen.height,
        place: Some((cx, cy)),
    })
}

/// Finds the patch on `screen`: every place the grey values fit, merged
/// to one place per group within [`MERGE_PIXELS`] of each other. A screen
/// of another size than the saved one answers Nowhere.
#[must_use]
pub fn find(patch: &StepPicture, screen: &RgbImage) -> Found {
    if screen.width() != patch.screen_width || screen.height() != patch.screen_height {
        return Found::Nowhere;
    }
    let Some(gray) = patch.grey() else {
        return Found::Nowhere;
    };
    let width = patch.width as usize;
    let height = patch.height as usize;
    if width == 0
        || height == 0
        || gray.len() != width * height
        || patch.width > screen.width()
        || patch.height > screen.height()
    {
        return Found::Nowhere;
    }
    let limit = HALF_STEPS_A_PIXEL * (width * height) as u64 / 2;
    // One grey plane for the whole screen: the scan reads single bytes
    // instead of computing luma at every pixel it reads.
    let grey = grey_plane(screen);
    // Scan the rows that differ most from flat first: a wrong place dies
    // on its first row instead of walking through flat rows that match a
    // flat screen area pixel for pixel.
    let mut order: Vec<usize> = (0..height).collect();
    order.sort_by_key(|py| std::cmp::Reverse(row_spread(&gray, width, *py)));
    let stride = screen.width() as usize;
    let search = Search {
        screen_grey: &grey,
        stride,
        gray: &gray,
        width,
        order: &order,
        limit,
    };
    let mut places: Vec<(u32, u32, u64)> = Vec::new();
    for oy in 0..=screen.height() - patch.height {
        for ox in 0..=screen.width() - patch.width {
            if let Some(sum) = search.sum_at(ox, oy) {
                places.push((ox, oy, sum));
            }
        }
    }
    merge(places, patch, screen)
}

/// The lightest minus the darkest grey of one patch row.
fn row_spread(gray: &[u8], width: usize, py: usize) -> u8 {
    let row = &gray[py * width..py * width + width];
    let light = row.iter().max().copied().unwrap_or(0);
    let dark = row.iter().min().copied().unwrap_or(0);
    light - dark
}

/// What one search needs of the patch and the screen.
struct Search<'a> {
    screen_grey: &'a [u8],
    stride: usize,
    gray: &'a [u8],
    width: usize,
    order: &'a [usize],
    limit: u64,
}

impl Search<'_> {
    /// The sum of differences of the patch at `ox`, `oy`, or None when
    /// the place does not fit. The rows are visited in [`row_spread`]
    /// order and the sum stops at the first pixel past the limit, so a
    /// wrong place costs a few reads instead of the whole patch.
    #[inline]
    fn sum_at(&self, ox: u32, oy: u32) -> Option<u64> {
        let mut sum = 0u64;
        for &py in self.order {
            let base = (oy as usize + py) * self.stride + ox as usize;
            let row = &self.gray[py * self.width..py * self.width + self.width];
            for (px, want) in row.iter().enumerate() {
                sum += u64::from(self.screen_grey[base + px].abs_diff(*want));
                if sum > self.limit {
                    return None;
                }
            }
        }
        Some(sum)
    }
}

/// Turns the fitting places into [`Found`]. Places within [`MERGE_PIXELS`]
/// of each other are one place, grouped by scan order; a group acts on
/// the place with the smallest sum of differences, the place the pixels
/// really came from when the patch was cut. A place one pixel off still
/// fits on a flat button, but its sum is above zero.
fn merge(places: Vec<(u32, u32, u64)>, patch: &StepPicture, screen: &RgbImage) -> Found {
    let mut groups: Vec<Vec<(u32, u32, u64)>> = Vec::new();
    for place in places {
        let group = groups.iter().position(|members| {
            members.iter().any(|(kx, ky, _)| {
                let dx = u64::from(place.0.abs_diff(*kx));
                let dy = u64::from(place.1.abs_diff(*ky));
                dx * dx + dy * dy <= MERGE_PIXELS * MERGE_PIXELS
            })
        });
        match group {
            Some(index) => groups[index].push(place),
            None => groups.push(vec![place]),
        }
    }
    let places: Vec<(u32, u32)> = groups
        .iter()
        .map(|members| {
            let first = members[0];
            let best = members.iter().fold(
                first,
                |best, place| if place.2 < best.2 { *place } else { best },
            );
            (best.0, best.1)
        })
        .collect();
    match places.as_slice() {
        // The click sits at the saved position inside the place, so it
        // keeps its spot even when the patch moved at an edge.
        [(x, y)] => {
            let size = ScreenSize {
                width: screen.width(),
                height: screen.height(),
            };
            Found::One(NormPoint::new(
                f64::from(x + patch.click_x) / f64::from(size.width),
                f64::from(y + patch.click_y) / f64::from(size.height),
            ))
        }
        [] => Found::Nowhere,
        _ => Found::Several,
    }
}

impl StepPicture {
    /// The grey values, one byte per pixel, or None when a row is not
    /// valid hex of the right length.
    fn grey(&self) -> Option<Vec<u8>> {
        if self.rows.len() != self.height as usize || self.width == 0 {
            return None;
        }
        let width = self.width as usize;
        let mut gray = Vec::with_capacity(width * self.rows.len());
        for row in &self.rows {
            if row.len() != width * 2 {
                return None;
            }
            for pair in row.as_bytes().chunks(2) {
                let text = std::str::from_utf8(pair).ok()?;
                gray.push(u8::from_str_radix(text, 16).ok()?);
            }
        }
        Some(gray)
    }
}

/// The grey values of the whole screen, one byte per pixel.
fn grey_plane(image: &RgbImage) -> Vec<u8> {
    let raw = image.as_raw();
    (0..image.width() as usize * image.height() as usize)
        .map(|index| luma_at(raw, index * 3))
        .collect()
}

/// The grey values of the patch area at `x1`, `y1`, row by row.
fn grey_rows(image: &RgbImage, x1: u32, y1: u32, width: u32, height: u32) -> Vec<u8> {
    let raw = image.as_raw();
    let stride = image.width() as usize;
    let mut gray = Vec::with_capacity(width as usize * height as usize);
    for py in 0..height {
        for px in 0..width {
            let index = ((y1 + py) as usize * stride + (x1 + px) as usize) * 3;
            gray.push(luma_at(raw, index));
        }
    }
    gray
}

fn hex_rows(gray: &[u8], width: u32) -> Vec<String> {
    gray.chunks(width as usize)
        .map(|row| row.iter().map(|value| format!("{value:02x}")).collect())
        .collect()
}

fn stddev(gray: &[u8]) -> f64 {
    let mean = gray.iter().map(|value| f64::from(*value)).sum::<f64>() / gray.len() as f64;
    let variance = gray
        .iter()
        .map(|value| (f64::from(*value) - mean).powi(2))
        .sum::<f64>()
        / gray.len() as f64;
    variance.sqrt()
}

/// Rec. 601 luma, rounded to 0..255: the same grey the screen diff uses,
/// so a saved patch and a live screen are measured the same way.
#[inline]
fn luma_at(raw: &[u8], index: usize) -> u8 {
    let red = u32::from(raw[index]);
    let green = u32::from(raw[index + 1]);
    let blue = u32::from(raw[index + 2]);
    ((299 * red + 587 * green + 114 * blue + 500) / 1000) as u8
}
