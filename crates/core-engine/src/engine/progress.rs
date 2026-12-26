//! How much one action changed the screen, and the wording the planner
//! sees for it: changed, a small change, or no change at all. Confirmation
//! reuses the same measurements to judge whether the screen moved while the
//! user decided; the thresholds are sandbox measurements, kept out of the
//! loop so the loop stays readable.

use agent_types::{Action, Frame};

use crate::{
    policy::action_point,
    screen_diff::{changed_fraction, changed_near, near_block_count},
};

const POINT_RADIUS: f64 = 0.05;
const TEXT_CHANGE_BLOCKS: f64 = 3.0;
const WHOLE_SCREEN_CHANGE_FRACTION: f64 = 0.01;

pub(super) fn confirmation_change(before: &Frame, after: &Frame, action: &Action) -> (f64, bool) {
    if before.image.dimensions() != after.image.dimensions() {
        return (1.0, true);
    }
    if let Some(point) = action_point(action) {
        let changed = changed_near(&before.image, &after.image, point, POINT_RADIUS);
        let blocks = near_block_count(&before.image, point, POINT_RADIUS);
        // Leave one block beyond the allowance so a whole-region change is
        // still detectable when the compared region is very small.
        let allowance = TEXT_CHANGE_BLOCKS.min(blocks.saturating_sub(1) as f64);
        let threshold = allowance / blocks as f64;
        (changed, changed > threshold)
    } else {
        let changed = changed_fraction(&before.image, &after.image);
        let threshold = whole_screen_change_threshold(before.image.width(), before.image.height());
        (changed, changed > threshold)
    }
}

pub(super) struct ActionProgress {
    pub(super) changed: f64,
    pub(super) visually_changed: bool,
}

// Step-1 sandbox measurements (20 runs at 1280x800 on the shop search
// field): an idle screen compares at exactly 0.0, a blinking caret at
// 0.000125 (2 blocks) and a ctrl+a text selection at 0.001313 (21 blocks).
// The selection is already above the 3-block progress threshold, so it
// reads "Screen changed."; the threshold below sits between the idle floor
// and the caret blink, so a caret or a sub-threshold selection reads "Small
// change." while a truly identical pair still reads "Screen unchanged.",
// which the planner interprets as "my action did nothing".
const SMALL_CHANGE_FRACTION: f64 = 0.00005;

/// Text shorter than this can appear without a visible change, for example a
/// single thin letter.
const TEXT_MUST_SHOW: usize = 4;
const TEXT_MISSING: &str = "The text did not appear on the screen: check where it went.";

/// The wording for one action. Typing that leaves no trace is said plainly:
/// a click just outside a field takes the focus away, the text goes nowhere,
/// and the planner used to believe "filled ... Small change." and sent an
/// empty mail. A replacing fill is left out, because the same text may have
/// been there before.
pub(super) fn action_wording(action: &Action, progress: &ActionProgress) -> &'static str {
    let text = match action {
        Action::Type { text }
        | Action::Fill {
            text,
            replace: false,
            submit: false,
            ..
        } => text.trim(),
        _ => "",
    };
    if !progress.visually_changed && text.chars().count() >= TEXT_MUST_SHOW {
        return TEXT_MISSING;
    }
    screen_wording(progress)
}

/// How much an action changed the screen, in the wording the planner sees.
/// A change too small to count as progress is still a change: a blinking
/// caret or a selection highlight must not be reported as no change at all.
pub(super) fn screen_wording(progress: &ActionProgress) -> &'static str {
    if progress.visually_changed {
        "Screen changed."
    } else if progress.changed > SMALL_CHANGE_FRACTION {
        "Small change."
    } else {
        "Screen unchanged."
    }
}

pub(super) fn action_progress(
    action: &Action,
    before: &Frame,
    after: &Frame,
    global_changed: f64,
) -> ActionProgress {
    match action {
        Action::Click { at, .. } => {
            let near = changed_near(&before.image, &after.image, *at, POINT_RADIUS);
            ActionProgress {
                changed: near.max(global_changed),
                visually_changed: near > 0.0 || global_changed >= 0.001,
            }
        }
        Action::Type { .. } | Action::Press { .. } | Action::Fill { .. } => {
            let threshold = text_change_threshold(before.image.width(), before.image.height());
            ActionProgress {
                changed: global_changed,
                visually_changed: global_changed > threshold,
            }
        }
        _ => ActionProgress {
            changed: global_changed,
            visually_changed: global_changed >= 0.001,
        },
    }
}

fn text_change_threshold(width: u32, height: u32) -> f64 {
    TEXT_CHANGE_BLOCKS / block_count(width, height)
}

fn whole_screen_change_threshold(width: u32, height: u32) -> f64 {
    WHOLE_SCREEN_CHANGE_FRACTION.max(text_change_threshold(width, height))
}

fn block_count(width: u32, height: u32) -> f64 {
    let blocks = u64::from(width.div_ceil(8)) * u64::from(height.div_ceil(8));
    blocks.max(1) as f64
}

#[cfg(test)]
mod progress_tests {
    use std::{sync::Arc, time::Duration};

    use agent_types::{Action, Frame, MouseButton, NormPoint};
    use image::{Rgb, RgbImage};

    use super::{
        ActionProgress, TEXT_MISSING, action_progress, action_wording, confirmation_change,
        screen_wording,
    };
    use crate::screen_diff::changed_fraction;

    fn frame(image: RgbImage) -> Frame {
        Frame {
            image: Arc::new(image),
            capture_time: Duration::ZERO,
        }
    }

    fn paint(image: &mut RgbImage, x1: u32, y1: u32, x2: u32, y2: u32) {
        for y in y1..y2 {
            for x in x1..x2 {
                image.put_pixel(x, y, Rgb([255, 255, 255]));
            }
        }
    }

    fn click() -> Action {
        Action::Click {
            at: NormPoint::new(0.5, 0.5),
            button: MouseButton::Left,
            count: 1,
        }
    }

    #[test]
    fn a_small_checkbox_change_counts_near_a_click() {
        let before = frame(RgbImage::from_pixel(1280, 800, Rgb([0, 0, 0])));
        let mut pixels = before.image.as_ref().clone();
        paint(&mut pixels, 640, 400, 656, 416);
        let after = frame(pixels);
        let global = changed_fraction(&before.image, &after.image);
        assert!(global < 0.001);
        let progress = action_progress(&click(), &before, &after, global);
        assert!(progress.visually_changed);
        assert!(progress.changed > 0.0);
    }

    #[test]
    fn no_point_confirmation_ignores_a_small_window_but_drops_a_large_change() {
        let before = frame(RgbImage::from_pixel(1280, 800, Rgb([0, 0, 0])));
        let action = Action::Type { text: "x".into() };
        let mut small_pixels = before.image.as_ref().clone();
        paint(&mut small_pixels, 0, 0, 16, 16);
        let small = frame(small_pixels);
        let (_, stale) = confirmation_change(&before, &small, &action);
        assert!(!stale);

        let mut large_pixels = before.image.as_ref().clone();
        paint(&mut large_pixels, 0, 0, 640, 800);
        let large = frame(large_pixels);
        let (_, stale) = confirmation_change(&before, &large, &action);
        assert!(stale);
    }

    #[test]
    fn confirmation_ignores_a_caret_but_drops_a_moved_button() {
        let before = frame(RgbImage::from_pixel(1280, 800, Rgb([0, 0, 0])));
        let action = click();
        let mut caret_pixels = before.image.as_ref().clone();
        paint(&mut caret_pixels, 640, 400, 642, 418);
        let caret = frame(caret_pixels);
        let (_, stale) = confirmation_change(&before, &caret, &action);
        assert!(!stale);

        let mut moved_pixels = before.image.as_ref().clone();
        paint(&mut moved_pixels, 600, 360, 704, 440);
        let moved = frame(moved_pixels);
        let (_, stale) = confirmation_change(&before, &moved, &action);
        assert!(stale);
    }

    #[test]
    fn screen_wording_has_three_states() {
        // A truly identical pair reads "Screen unchanged."; the boundary is
        // exclusive, so a change at the threshold still counts as small.
        let unchanged = ActionProgress {
            changed: 0.0,
            visually_changed: false,
        };
        assert_eq!(screen_wording(&unchanged), "Screen unchanged.");
        let boundary = ActionProgress {
            changed: 0.00005,
            visually_changed: false,
        };
        assert_eq!(screen_wording(&boundary), "Screen unchanged.");
        let small = ActionProgress {
            changed: 0.0001,
            visually_changed: false,
        };
        assert_eq!(screen_wording(&small), "Small change.");
        let changed = ActionProgress {
            changed: 0.5,
            visually_changed: true,
        };
        assert_eq!(screen_wording(&changed), "Screen changed.");
    }

    #[test]
    fn typing_that_leaves_no_trace_is_said_plainly() {
        let fill = |text: &str, replace, submit| Action::Fill {
            at: NormPoint::new(0.6, 0.7),
            text: text.into(),
            replace,
            submit,
        };
        let progress = |visually_changed| ActionProgress {
            changed: 0.0001,
            visually_changed,
        };
        let text = "I'll be at the pier place.";
        let typed = Action::Type { text: text.into() };
        assert_eq!(
            action_wording(&fill(text, false, false), &progress(false)),
            TEXT_MISSING
        );
        assert_eq!(action_wording(&typed, &progress(false)), TEXT_MISSING);
        for action in [
            fill(text, true, false),
            fill(text, false, true),
            fill("1", false, false),
        ] {
            assert_eq!(action_wording(&action, &progress(false)), "Small change.");
        }
        assert_eq!(action_wording(&typed, &progress(true)), "Screen changed.");
    }

    #[test]
    fn a_digit_counts_but_a_blinking_caret_does_not() {
        let before = frame(RgbImage::from_pixel(64, 64, Rgb([0, 0, 0])));
        let mut digit_pixels = before.image.as_ref().clone();
        paint(&mut digit_pixels, 8, 8, 18, 24);
        let digit = frame(digit_pixels);
        let global = changed_fraction(&before.image, &digit.image);
        let progress = action_progress(&Action::Type { text: "7".into() }, &before, &digit, global);
        assert!(progress.visually_changed);

        let mut caret_pixels = before.image.as_ref().clone();
        paint(&mut caret_pixels, 8, 8, 10, 26);
        let caret = frame(caret_pixels);
        let global = changed_fraction(&before.image, &caret.image);
        let progress = action_progress(
            &Action::Press {
                combo: "enter".parse().unwrap(),
            },
            &before,
            &caret,
            global,
        );
        assert!(!progress.visually_changed);
    }
}
