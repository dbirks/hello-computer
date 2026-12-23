//! Screen positions.
//!
//! Positions are always fractions of the screen, from 0 to 1, with the origin at the top left.
//! Model clients convert into this form and `os-backend` converts out of it. No other crate
//! should ever see a pixel or a 0-1000 coordinate.

use serde::{Deserialize, Serialize};

/// Size of the screen in physical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScreenSize {
    pub width: u32,
    pub height: u32,
}

/// A point as a fraction of the screen.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NormPoint {
    pub x: f64,
    pub y: f64,
}

impl NormPoint {
    /// Creates a point, clamping both values into `0.0..=1.0`. NaN becomes 0.
    #[must_use]
    pub fn new(x: f64, y: f64) -> Self {
        Self {
            x: clamp_unit(x),
            y: clamp_unit(y),
        }
    }

    /// Converts from the 0-1000 scale that vision models commonly use.
    #[must_use]
    pub fn from_thousandths(x: f64, y: f64) -> Self {
        Self::new(x / 1000.0, y / 1000.0)
    }

    /// The pixel this point falls on. Always inside the screen.
    #[must_use]
    pub fn to_pixels(self, size: ScreenSize) -> (u32, u32) {
        (to_pixel(self.x, size.width), to_pixel(self.y, size.height))
    }
}

/// A box as fractions of the screen, with `x1 <= x2` and `y1 <= y2`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NormBox {
    pub x1: f64,
    pub y1: f64,
    pub x2: f64,
    pub y2: f64,
}

impl NormBox {
    /// Creates a box from any two opposite corners.
    #[must_use]
    pub fn new(x1: f64, y1: f64, x2: f64, y2: f64) -> Self {
        let a = NormPoint::new(x1, y1);
        let b = NormPoint::new(x2, y2);
        Self {
            x1: a.x.min(b.x),
            y1: a.y.min(b.y),
            x2: a.x.max(b.x),
            y2: a.y.max(b.y),
        }
    }

    #[must_use]
    pub fn center(self) -> NormPoint {
        NormPoint::new((self.x1 + self.x2) / 2.0, (self.y1 + self.y2) / 2.0)
    }

    #[must_use]
    pub fn contains(self, p: NormPoint) -> bool {
        (self.x1..=self.x2).contains(&p.x) && (self.y1..=self.y2).contains(&p.y)
    }
}

fn clamp_unit(v: f64) -> f64 {
    if v.is_nan() { 0.0 } else { v.clamp(0.0, 1.0) }
}

fn to_pixel(fraction: f64, length: u32) -> u32 {
    let last = length.saturating_sub(1);
    // The value is in range because `fraction` is within 0..=1, so the cast cannot truncate.
    ((fraction * f64::from(length)) as u32).min(last)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: ScreenSize = ScreenSize {
        width: 1280,
        height: 800,
    };

    #[test]
    fn corners_stay_on_screen() {
        assert_eq!(NormPoint::new(0.0, 0.0).to_pixels(SCREEN), (0, 0));
        assert_eq!(NormPoint::new(1.0, 1.0).to_pixels(SCREEN), (1279, 799));
        assert_eq!(NormPoint::new(7.0, f64::NAN).to_pixels(SCREEN), (1279, 0));
    }

    #[test]
    fn thousandths_scale() {
        assert_eq!(
            NormPoint::from_thousandths(500.0, 250.0).to_pixels(SCREEN),
            (640, 200)
        );
    }

    #[test]
    fn box_corners_can_be_given_in_any_order() {
        let b = NormBox::new(0.5, 0.6, 0.1, 0.2);
        assert_eq!((b.x1, b.y1, b.x2, b.y2), (0.1, 0.2, 0.5, 0.6));
        assert!(b.contains(b.center()));
        assert!(!b.contains(NormPoint::new(0.9, 0.3)));
    }
}
