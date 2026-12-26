//! Refusing to go in circles.
//!
//! The most common failure of the planner is a loop: the same action is
//! proposed from the same screen over and over until the turns run out
//! (`evals/failures/goes-in-circles` searches for the same missing item six
//! times). Notes in the history did not stop it, because the model reads the
//! note and repeats anyway, so this module lets code refuse the repeat.
//!
//! It remembers every action that ran, with a signature of the screen it ran
//! on. A *repeat* is a proposal of the same action (same kind, same typed
//! text, and the same point within two percent of the screen or the same
//! target text) from a screen that looks like the screen an earlier copy ran
//! on. The first repeat is allowed, because some things need doing twice; the
//! third time from the same screen is not run. `DirectPolicy` asks the
//! planner once more with the refusal wording below, and ends in
//! `Step::AskUser` when the second answer is again a refused action.
//!
//! Screens are compared by sliding a window of 16 x 24 pixels over both
//! screenshots in steps of 8: the screens differ as soon as one window holds
//! changed pixels in at least four distinct columns and four distinct rows.
//! The measure is position independent. The step is half the window, so a
//! digit six pixels or more wide always falls inside some window whole and
//! reaches at least four columns, wherever on the screen it sits, while a
//! text cursor is one or two columns wide and never does. "Different" is the
//! safe answer: it only means the planner is not refused, so a clock ticking
//! in a corner costs at most a missed loop. "Same" is the answer that can
//! stop a run, because a third proposal from the same screen is refused. The
//! tests in this file sweep a changed digit and a cursor over every offset
//! of the window at 1280x800 to pin both sides.
//!
//! Scrolling and counter buttons ("+" pressed four times) are saved by the
//! screen check, not by an exemption: their screen changes every time, so no
//! earlier entry matches the new screen. Only `wait` is exempt outright;
//! "done" and "ask_user" end the run instead of acting.

use std::sync::Arc;

use agent_types::{Action, Frame, NormPoint};
use image::RgbImage;

use crate::policy::{LastAction, action_phrase, action_point};

/// The sliding window the screen comparison moves over both screenshots:
/// 16 pixels wide, 24 high.
const WINDOW_WIDTH: u32 = 16;
const WINDOW_HEIGHT: u32 = 24;

/// The step of the window in both directions: half the window, so every
/// pixel of a feature at least as wide as the step falls inside some window
/// whole, whatever its position on the screen.
const WINDOW_STEP: u32 = 8;

/// The cells of 8 x 8 pixels that one window covers: two columns, three
/// rows. Window positions are multiples of the step, so a window covers
/// whole cells and no pixel needs filtering.
const WINDOW_CELL_COLUMNS: u32 = WINDOW_WIDTH / WINDOW_STEP;
const WINDOW_CELL_ROWS: u32 = WINDOW_HEIGHT / WINDOW_STEP;

/// A window holds a real change when its changed pixels reach this many
/// distinct columns and rows. A text cursor is one or two columns wide and
/// never reaches four; a digit six pixels or more wide always does, because
/// the step is half the window.
const WINDOW_MIN_COLUMNS: u32 = 4;
const WINDOW_MIN_ROWS: u32 = 4;

/// A pixel is changed when its brightness differs by more than 40.
/// Brightness is luma; the scan compares the luma numerators (brightness x
/// 1000) so it needs no division, and rounding moves the threshold by at
/// most one luma unit, in the safe direction: a difference of exactly 40 may
/// count as changed.
const PIXEL_CHANGE: u32 = 40_000;

/// The point tolerance of a repeat: two points count as the same point when
/// they are within this fraction of the screen of each other.
const POINT_TOLERANCE: f64 = 0.02;

/// The proposal number that is refused. The first time an action is
/// proposed from a screen it runs; the second time is the first repeat and
/// also runs, because some things need doing twice; the third time does not.
pub(crate) const REFUSAL_AFTER: usize = 3;

/// Whether two screenshots look like the same screen. A window of 16 x 24
/// pixels slides over both in steps of 8, and the screens differ as soon as
/// one window holds changed pixels in at least four distinct columns and
/// four distinct rows. The measure is position independent, so a changed
/// digit reads as a change wherever it falls and a thin cursor never does.
/// "Different" is the safe answer — it only means the planner is not
/// refused — and "same" is the answer that can stop a run, because a third
/// proposal from the same screen is refused. Screens of different sizes are
/// completely different; two empty screens are the same, because no pixel
/// changes.
#[must_use]
pub(crate) fn screens_look_same(before: &RgbImage, after: &RgbImage) -> bool {
    if before.dimensions() != after.dimensions() {
        return false;
    }
    let changed = changed_pixels(before, after);
    if changed.is_empty() {
        return true;
    }
    !CellGrid::build(&changed, before.width(), before.height()).holds_a_shape()
}

/// The changed pixels of two screenshots, in row order: a pixel is changed
/// when its brightness differs by more than [`PIXEL_CHANGE`] on the
/// numerator scale. Identical pixels cannot differ in brightness, so the
/// scan skips them before the luma weights; almost every pixel of a cursor
/// or a digit change is identical, and the byte comparison is the cheap
/// part of the scan.
fn changed_pixels(before: &RgbImage, after: &RgbImage) -> Vec<(u32, u32)> {
    let width = before.width();
    if width == 0 || before.height() == 0 {
        return Vec::new();
    }
    let row_bytes = width as usize * 3;
    let mut changed = Vec::new();
    for (y, (left_row, right_row)) in before
        .as_raw()
        .chunks_exact(row_bytes)
        .zip(after.as_raw().chunks_exact(row_bytes))
        .enumerate()
    {
        for (x, (left, right)) in left_row
            .as_chunks::<3>()
            .0
            .iter()
            .zip(right_row.as_chunks::<3>().0.iter())
            .enumerate()
        {
            if left != right {
                let left_brightness = luma_numerator(left[0], left[1], left[2]);
                let right_brightness = luma_numerator(right[0], right[1], right[2]);
                if left_brightness.abs_diff(right_brightness) > PIXEL_CHANGE {
                    changed.push((x as u32, y as u32));
                }
            }
        }
    }
    changed
}

/// Brightness on the 0..=255 luma scale times 1000, with the usual Rec. 601
/// weights and no division, so the scan of two full screenshots stays fast.
fn luma_numerator(red: u8, green: u8, blue: u8) -> u32 {
    299 * u32::from(red) + 587 * u32::from(green) + 114 * u32::from(blue)
}

/// The changed pixels grouped by the 8 x 8 cell that holds them, so a window
/// only visits the pixels that can be in it. `starts` is the prefix sum of
/// the cell counts: cell `index` owns `pixels[starts[index]..starts[index +
/// 1]]`, and `cells_x` x `cells_y` cells cover the screen.
struct CellGrid {
    cells_x: u32,
    cells_y: u32,
    starts: Vec<u32>,
    pixels: Vec<(u32, u32)>,
}

impl CellGrid {
    fn build(changed: &[(u32, u32)], width: u32, height: u32) -> Self {
        let cells_x = width.div_ceil(WINDOW_STEP);
        let cells_y = height.div_ceil(WINDOW_STEP);
        let mut starts = vec![0u32; (cells_x * cells_y + 1) as usize];
        for (x, y) in changed {
            let index = (y / WINDOW_STEP) * cells_x + x / WINDOW_STEP;
            starts[index as usize + 1] += 1;
        }
        for index in 1..starts.len() {
            starts[index] += starts[index - 1];
        }
        // A write cursor per cell, so every pixel lands in its cell's slice.
        let mut writes = starts[..starts.len() - 1].to_vec();
        let mut pixels = vec![(0u32, 0u32); changed.len()];
        for (x, y) in changed {
            let index = ((y / WINDOW_STEP) * cells_x + x / WINDOW_STEP) as usize;
            let at = writes[index];
            pixels[at as usize] = (*x, *y);
            writes[index] += 1;
        }
        Self {
            cells_x,
            cells_y,
            starts,
            pixels,
        }
    }

    /// Whether any window position holds a real change. A window at cell
    /// (`column`, `row`) covers the cells from there to (`column + 1`,
    /// `row + 2`), so the last usable window starts one or two cells short
    /// of the edge in each direction.
    fn holds_a_shape(&self) -> bool {
        let last_column = self.cells_x.saturating_sub(WINDOW_CELL_COLUMNS - 1);
        let last_row = self.cells_y.saturating_sub(WINDOW_CELL_ROWS - 1);
        for row in 0..last_row {
            for column in 0..last_column {
                if self.window_holds_a_shape(column, row) {
                    return true;
                }
            }
        }
        false
    }

    /// Whether the window whose top-left cell is (`column`, `row`) holds a
    /// real change. Every pixel of the window's cells is inside the window,
    /// so the distinct columns and rows are counted straight from them.
    fn window_holds_a_shape(&self, column: u32, row: u32) -> bool {
        let x0 = column * WINDOW_STEP;
        let y0 = row * WINDOW_STEP;
        let mut columns = 0u16;
        let mut rows = 0u32;
        for cell_row in row..row + WINDOW_CELL_ROWS {
            for cell_column in column..column + WINDOW_CELL_COLUMNS {
                let index = (cell_row * self.cells_x + cell_column) as usize;
                let start = self.starts[index] as usize;
                let end = self.starts[index + 1] as usize;
                for (x, y) in &self.pixels[start..end] {
                    columns |= 1u16 << (x - x0);
                    rows |= 1u32 << (y - y0);
                }
            }
        }
        columns.count_ones() >= WINDOW_MIN_COLUMNS && rows.count_ones() >= WINDOW_MIN_ROWS
    }
}

/// Whether two actions are the same kind of action. A click matches only
/// the same button and click count; a scroll matches the same direction,
/// not the exact amount; an action that types matches only the same text.
#[must_use]
pub(crate) fn same_action(previous: &Action, current: &Action) -> bool {
    match (previous, current) {
        (
            Action::Click {
                button: left_button,
                count: left_count,
                ..
            },
            Action::Click {
                button: right_button,
                count: right_count,
                ..
            },
        ) => left_button == right_button && left_count == right_count,
        (Action::Hover { .. }, Action::Hover { .. }) => true,
        (Action::Type { text: left }, Action::Type { text: right }) => left == right,
        (Action::Fill { text: left, .. }, Action::Fill { text: right, .. }) => left == right,
        (Action::Press { combo: left }, Action::Press { combo: right }) => left == right,
        (
            Action::Scroll {
                dx: left_x,
                dy: left_y,
                ..
            },
            Action::Scroll {
                dx: right_x,
                dy: right_y,
                ..
            },
        ) => left_x.signum() == right_x.signum() && left_y.signum() == right_y.signum(),
        (Action::Wait { .. }, Action::Wait { .. }) => true,
        _ => false,
    }
}

/// Whether two actions are the same action aimed at the same place: the
/// same kind, and either the same point within two percent of the screen or
/// the same target text. An action without a point — a key press, a wait —
/// matches on the target text alone.
#[must_use]
pub(crate) fn aimed_at(
    previous: &Action,
    previous_target: &str,
    current: &Action,
    current_target: &str,
) -> bool {
    if !same_action(previous, current) {
        return false;
    }
    match (action_point(previous), action_point(current)) {
        (Some(left), Some(right)) => {
            points_within(left, right) || previous_target == current_target
        }
        _ => previous_target == current_target,
    }
}

fn points_within(left: NormPoint, right: NormPoint) -> bool {
    let dx = left.x - right.x;
    let dy = left.y - right.y;
    (dx * dx + dy * dy).sqrt() <= POINT_TOLERANCE
}

/// One action that ran, with the screen it ran on. The screen is kept whole,
/// as the captured image itself, so the window comparison can check it at
/// full resolution: a mean over a thumbnail hides a changed digit, and any
/// downsampling spreads a thin cursor so widely that the two become hard to
/// tell apart. A run holds at most `max_ticks` of them, so the memory stays
/// bounded.
#[derive(Debug, Clone)]
struct Entry {
    action: Action,
    target: String,
    screen: Arc<RgbImage>,
}

/// The repeat memory of one `DirectPolicy`, used only while the engine
/// config sets `[engine] refuse_repeats = true`.
#[derive(Debug, Default)]
pub(crate) struct CircleMemory {
    /// Every action that ran, oldest first.
    entries: Vec<Entry>,
    /// The action the last decision proposed, kept until the engine
    /// confirms it ran.
    pending: Option<Entry>,
}

impl CircleMemory {
    #[must_use]
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// A user correction clears the memory: the planner starts fresh, and
    /// the actions the correction replaces are no longer a circle.
    pub(crate) fn clear(&mut self) {
        self.entries.clear();
        self.pending = None;
    }

    /// The engine's last action. When it is the action the last decision
    /// proposed, that action ran and goes into the memory. Anything else —
    /// a refused confirmation, an interrupted typing, no action at all —
    /// drops the proposal, because the action never ran.
    pub(crate) fn ran(&mut self, last: Option<&LastAction>) {
        let Some(pending) = self.pending.take() else {
            return;
        };
        let Some(last) = last else {
            return;
        };
        if same_action(&pending.action, &last.action) && pending.target == last.target {
            self.entries.push(pending);
        }
    }

    /// The engine reported that the proposed action did not run: a skip
    /// or a refusal. The proposal is dropped here, so a later [`ran`]
    /// cannot match an older action that did run and count this one as
    /// done.
    pub(crate) fn not_run(&mut self) {
        self.pending = None;
    }

    /// How many earlier actions match this proposal: the same action, from
    /// a screen that looks like the screen an earlier copy ran on. The
    /// proposal itself is not counted; the caller adds one.
    #[must_use]
    pub(crate) fn matches(&self, action: &Action, target: &str, frame: &Frame) -> usize {
        self.entries
            .iter()
            .filter(|entry| {
                aimed_at(&entry.action, &entry.target, action, target)
                    && screens_look_same(&entry.screen, &frame.image)
            })
            .count()
    }

    /// Remembers that a decision proposed this action on this screen. It
    /// runs only when the next decision sees it as the engine's last
    /// action.
    pub(crate) fn propose(&mut self, action: &Action, target: &str, frame: &Frame) {
        self.pending = Some(Entry {
            action: action.clone(),
            target: target.into(),
            screen: Arc::clone(&frame.image),
        });
    }
}

/// Whether an action is never refused. A wait only burns time; it cannot
/// work and it cannot hurt, so a planner that keeps waiting is not a
/// circle. "done" and "ask_user" end the run instead of acting, and
/// scrolling and counter buttons are saved by the screen check: their
/// screen changes every time, so no entry matches.
#[must_use]
pub(crate) fn never_refused(action: &Action) -> bool {
    matches!(action, Action::Wait { .. })
}

/// The one extra paragraph of the second planner call, at the end of the
/// text and before the screenshot: which action was refused, how often it
/// was tried from this screen, that it will not be run, and that the
/// planner must choose something different.
#[must_use]
pub(crate) fn refusal_paragraph(action: &Action, target: &str, tried: usize) -> String {
    let times = if tried == 1 { "time" } else { "times" };
    format!(
        "STOP: the action you chose, {}, is a repeat. It was already tried {} {} from this \
same screen and it will not be run. Choose a different action, or \"ask_user\" if nothing \
else is left.",
        action_phrase(action, target),
        tried,
        times
    )
}

/// The plain question of the `AskUser` step when the second answer is again
/// a refused action: what the run kept trying, and that it will not run.
#[must_use]
pub(crate) fn give_up_question(action: &Action, target: &str, tried: usize) -> String {
    let times = if tried == 1 { "time" } else { "times" };
    format!(
        "I kept trying to {}, {} {} from the same screen, and the engine will not run it \
again. What should I do instead?",
        action_phrase(action, target),
        tried,
        times
    )
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use agent_types::{Action, Frame, MouseButton, NormPoint};
    use image::{Rgb, RgbImage};

    use super::*;
    use crate::policy::LastAction;

    fn frame(gray: u8) -> Frame {
        Frame {
            image: Arc::new(RgbImage::from_pixel(64, 40, Rgb([gray, gray, gray]))),
            capture_time: std::time::Duration::ZERO,
        }
    }

    fn click(at: NormPoint) -> Action {
        Action::Click {
            at,
            button: MouseButton::Left,
            count: 1,
        }
    }

    /// A white 1280x800 screen: the size the evals run at.
    fn white_screen() -> RgbImage {
        RgbImage::from_pixel(1280, 800, Rgb([255, 255, 255]))
    }

    /// Paints a rectangle of `color`, the way the digit and cursor tests draw.
    fn paint(image: &mut RgbImage, x: u32, y: u32, width: u32, height: u32, color: Rgb<u8>) {
        for py in y..y + height {
            for px in x..x + width {
                image.put_pixel(px, py, color);
            }
        }
    }

    /// The rectangles of a digit glyph on an 8 x 12 grid, as (x, y, width,
    /// height) offsets from the glyph's top-left corner, with strokes two
    /// pixels wide. The sweep below draws them at every offset of the window.
    const DIGIT_TWO: [(u32, u32, u32, u32); 6] = [
        (1, 0, 6, 2),  // top bar
        (5, 2, 2, 2),  // right side, upper
        (4, 4, 2, 2),  // diagonal, upper
        (3, 6, 2, 2),  // diagonal, middle
        (2, 8, 2, 2),  // diagonal, lower
        (0, 10, 8, 2), // bottom bar
    ];

    const DIGIT_THREE: [(u32, u32, u32, u32); 5] = [
        (1, 0, 6, 2),  // top bar
        (5, 2, 2, 3),  // right side, upper
        (2, 5, 5, 2),  // middle bar
        (5, 7, 2, 3),  // right side, lower
        (1, 10, 6, 2), // bottom bar
    ];

    /// Paints a digit glyph at (`x`, `y`) on a screen.
    fn paint_glyph(
        image: &mut RgbImage,
        glyph: &[(u32, u32, u32, u32)],
        x: u32,
        y: u32,
        color: Rgb<u8>,
    ) {
        for (dx, dy, width, height) in glyph {
            paint(image, x + dx, y + dy, *width, *height, color);
        }
    }

    #[test]
    fn identical_screens_look_the_same() {
        let a = white_screen();
        let b = white_screen();
        assert!(screens_look_same(&a, &b));
    }

    /// The counter of the failure trace: a digit changes from "2" to "3".
    /// Drawn at every offset of one window sweep (x 0..15, y 0..23), in
    /// black and in light grey, the change must read as different everywhere:
    /// the step is half the window, so some window always holds the whole
    /// glyph, and a glyph eight pixels wide reaches the four columns the rule
    /// asks for.
    #[test]
    fn a_changed_digit_reads_as_different_at_every_offset() {
        for (name, color) in [
            ("black", Rgb([0u8, 0, 0])),
            ("grey", Rgb([0x77, 0x77, 0x77])),
        ] {
            // One base per colour, cloned per offset: building 1536 full
            // 1280x800 screens from scratch would dominate the test.
            let base = white_screen();
            for x in 0..16u32 {
                for y in 0..24u32 {
                    let mut two = base.clone();
                    paint_glyph(&mut two, &DIGIT_TWO, x, y, color);
                    let mut three = base.clone();
                    paint_glyph(&mut three, &DIGIT_THREE, x, y, color);
                    assert!(
                        !screens_look_same(&two, &three),
                        "a {name} digit at ({x}, {y}) must read as a change"
                    );
                }
            }
        }
    }

    /// A text cursor that appears: one or two pixels wide, twenty high, at
    /// every x offset. A cursor is one or two columns wide, so no window ever
    /// holds changed pixels in four columns, and the screen stays the same.
    #[test]
    fn a_text_cursor_reads_as_the_same_screen_at_every_offset() {
        let before = white_screen();
        for x in 0..16u32 {
            for width in [1u32, 2] {
                let mut after = before.clone();
                paint(&mut after, x, 100, width, 20, Rgb([0, 0, 0]));
                assert!(
                    screens_look_same(&before, &after),
                    "a {width} pixel cursor at x = {x} must read as the same screen"
                );
            }
        }
    }

    #[test]
    fn a_large_change_is_a_different_screen() {
        let before = white_screen();
        let mut after = before.clone();
        for y in 0..800 {
            for x in 0..640 {
                after.put_pixel(x, y, Rgb([0, 0, 0]));
            }
        }
        assert!(!screens_look_same(&before, &after));
    }

    #[test]
    fn empty_screens_are_the_same_and_odd_sizes_are_not_compared() {
        let empty = RgbImage::new(0, 0);
        assert!(screens_look_same(&empty, &empty));
        assert!(!screens_look_same(
            &RgbImage::new(16, 16),
            &RgbImage::new(32, 16)
        ));
    }

    #[test]
    fn the_same_kind_means_the_same_button_count_and_direction() {
        let at = NormPoint::new(0.5, 0.5);
        assert!(same_action(&click(at), &click(NormPoint::new(0.501, 0.5))));
        let double = Action::Click {
            at,
            button: MouseButton::Left,
            count: 2,
        };
        assert!(!same_action(&click(at), &double));
        let right = Action::Click {
            at,
            button: MouseButton::Right,
            count: 1,
        };
        assert!(!same_action(&click(at), &right));
        let scroll_down = Action::Scroll { at, dx: 0, dy: 5 };
        let scroll_up = Action::Scroll { at, dx: 0, dy: -5 };
        assert!(!same_action(&scroll_down, &scroll_up));
        // The amount is not part of the kind.
        let scroll_far = Action::Scroll { at, dx: 0, dy: 12 };
        assert!(same_action(&scroll_down, &scroll_far));
        assert!(same_action(
            &Action::Wait { ms: 1000 },
            &Action::Wait { ms: 1000 }
        ));
    }

    #[test]
    fn typing_matches_only_the_same_text() {
        let a = Action::Type {
            text: "candle".into(),
        };
        let b = Action::Type {
            text: "candles".into(),
        };
        assert!(!same_action(&a, &b));
        let same = Action::Type {
            text: "candle".into(),
        };
        assert!(same_action(&a, &same));
        let fill = Action::Fill {
            at: NormPoint::new(0.25, 0.35),
            text: "candle".into(),
            replace: true,
            submit: false,
        };
        // "type" and the engine's fill are different action kinds; the
        // planner's typing arrives as a fill, so the two never meet here.
        assert!(!same_action(&a, &fill));
    }

    #[test]
    fn aiming_is_the_point_or_the_target() {
        let click_a = click(NormPoint::new(0.5, 0.5));
        // Within two percent of the screen: the same place.
        let near = click(NormPoint::new(0.51, 0.5));
        assert!(aimed_at(
            &click_a,
            "Clear filters button",
            &near,
            "Something else"
        ));
        // Farther away: only the same target text still matches.
        let far = click(NormPoint::new(0.6, 0.5));
        assert!(aimed_at(&click_a, "Send", &far, "Send"));
        assert!(!aimed_at(&click_a, "Send", &far, "Compose"));
        // An action without a point matches on the target text alone.
        let enter_a = Action::Press {
            combo: "enter".parse().unwrap(),
        };
        let enter_b = Action::Press {
            combo: "enter".parse().unwrap(),
        };
        let enter_c = Action::Press {
            combo: "tab".parse().unwrap(),
        };
        assert!(aimed_at(&enter_a, "Search field", &enter_b, "Search field"));
        assert!(!aimed_at(
            &enter_a,
            "Search field",
            &enter_c,
            "Search field"
        ));
        assert!(!aimed_at(
            &enter_a,
            "Search field",
            &enter_b,
            "Compose field"
        ));
    }

    #[test]
    fn the_memory_counts_copies_from_the_same_screen() {
        let mut memory = CircleMemory::new();
        let screen = frame(100);
        let action = click(NormPoint::new(0.5, 0.5));
        // Nothing ran yet: the first proposal matches nothing.
        assert_eq!(memory.matches(&action, "button", &screen), 0);
        // The proposal runs, and the next decision confirms it.
        memory.propose(&action, "button", &screen);
        memory.ran(Some(&LastAction::new(action.clone(), "button", 0.0)));
        assert_eq!(memory.matches(&action, "button", &screen), 1);
        // A second copy runs, so the third proposal sees two.
        memory.propose(&action, "button", &screen);
        memory.ran(Some(&LastAction::new(action.clone(), "button", 0.0)));
        assert_eq!(memory.matches(&action, "button", &screen), 2);
        // A proposal that never ran does not enter the memory.
        memory.propose(&action, "button", &screen);
        memory.ran(None);
        assert_eq!(memory.matches(&action, "button", &screen), 2);
        // A different place and a different target do not match; the same
        // place with another target name still does, because the point is
        // what the action aims at.
        let other_screen = frame(255);
        let elsewhere = click(NormPoint::new(0.7, 0.7));
        assert_eq!(memory.matches(&elsewhere, "other button", &screen), 0);
        assert_eq!(memory.matches(&action, "button", &other_screen), 0);
        assert_eq!(memory.matches(&action, "other button", &screen), 2);
        // A correction clears everything.
        memory.clear();
        assert_eq!(memory.matches(&action, "button", &screen), 0);
    }

    #[test]
    fn a_confirmation_refusal_drops_the_pending_action() {
        let mut memory = CircleMemory::new();
        let screen = frame(100);
        let action = click(NormPoint::new(0.5, 0.5));
        memory.propose(&action, "button", &screen);
        // The engine's last action is an older one: the proposal was
        // skipped, so it never ran.
        let older = click(NormPoint::new(0.2, 0.2));
        memory.ran(Some(&LastAction::new(older, "older", 0.0)));
        assert_eq!(memory.matches(&action, "button", &screen), 0);
    }

    #[test]
    fn a_skipped_proposal_is_not_confirmed_by_an_older_action() {
        let mut memory = CircleMemory::new();
        let screen = frame(100);
        let action = click(NormPoint::new(0.5, 0.5));
        // The same click ran earlier and is in the memory.
        memory.propose(&action, "button", &screen);
        memory.ran(Some(&LastAction::new(action.clone(), "button", 0.0)));
        assert_eq!(memory.matches(&action, "button", &screen), 1);
        // The planner proposes it again, but the engine reports the action
        // did not run: the skip drops the proposal.
        memory.propose(&action, "button", &screen);
        memory.not_run();
        // The older action that ran cannot confirm the skipped proposal:
        // the click never ran, so it is not counted as done.
        memory.ran(Some(&LastAction::new(action.clone(), "button", 0.0)));
        assert_eq!(memory.matches(&action, "button", &screen), 1);
    }

    #[test]
    fn the_wording_names_the_action_the_count_and_the_way_out() {
        let action = click(NormPoint::new(0.5, 0.5));
        let paragraph = refusal_paragraph(&action, "Clear filters button", 3);
        assert!(paragraph.contains("Clear filters button"));
        assert!(paragraph.contains("3 times"));
        assert!(paragraph.contains("will not be run"));
        assert!(paragraph.contains("ask_user"));
        let question = give_up_question(&action, "Clear filters button", 3);
        assert!(question.contains("kept trying"));
        assert!(question.contains("Clear filters button"));
        // One try reads as one time, not one times.
        assert!(refusal_paragraph(&action, "button", 1).contains("1 time from"));
    }

    #[test]
    fn only_a_wait_is_never_refused() {
        assert!(never_refused(&Action::Wait { ms: 1000 }));
        assert!(!never_refused(&click(NormPoint::new(0.5, 0.5))));
        assert!(!never_refused(&Action::Scroll {
            at: NormPoint::new(0.5, 0.5),
            dx: 0,
            dy: 5
        }));
    }
}
