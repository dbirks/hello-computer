//! Loop detection: noticing when the policy keeps returning to a screen it
//! has already seen, and telling it what it already tried there.
//!
//! Everything here is measured from pixels and the action log; no model call
//! is involved, and the engine never stops a run because of it. The memory
//! belongs to one run: a new goal starts with an empty memory, and a user
//! correction clears it again, because the instructions changed and the old
//! history no longer applies.

use agent_types::Action;
use image::RgbImage;

use crate::policy::{action_label, action_phrase};

/// One fingerprint cell is the mean luminance of one 8x8 pixel block, the
/// same block size and difference threshold `screen_diff` uses. At 1280x800
/// that is a 160x100 grid: small enough that 64 screens stay under a
/// megabyte, fine enough that a caret is a single block column while a word,
/// a checkbox, a heart or a changed quantity spans several.
const BLOCK: u32 = 8;
/// Mean luminance difference (0..=255) above which a block counts as
/// changed. The same threshold as `screen_diff::CHANGE_THRESHOLD`.
const CELL_THRESHOLD: u32 = 6;
/// A changed region at most this many blocks wide is noise: a caret is one
/// to two pixels wide, so it fits in a single 8-pixel block column.
/// Anything wider — a short word, a ticked checkbox, a heart, a stepper
/// value with its button state — is a different screen.
const NOISE_REGION_WIDTH: usize = 1;
/// At most this many changed blocks in total for the screen to still count
/// as the same. A blinking caret moves about four blocks; a caret plus one
/// changed clock digit stays under this.
const NOISE_TOTAL_BLOCKS: usize = 12;
/// At most this many screens are remembered; the oldest is dropped first, so
/// the screens the agent is cycling between stay matchable.
const MAX_FINGERPRINTS: usize = 64;
/// Actions listed in one note line, newest last.
const MAX_LISTED_ACTIONS: usize = 5;
/// Each listed action is cut to this many characters.
const ACTION_CLIP: usize = 60;
/// Fill phrases carry the typed text and the flags, so they get a longer
/// cut: the text must stay visible after a cut.
const FILL_CLIP: usize = 90;

/// A downscaled luminance fingerprint of one screenshot: the mean Rec. 601
/// luma of every 8x8 pixel block.
#[derive(Clone, PartialEq, Eq)]
pub struct ScreenFingerprint {
    width: u32,
    height: u32,
    blocks_x: usize,
    blocks_y: usize,
    cells: Vec<u8>,
}

impl ScreenFingerprint {
    /// Mean Rec. 601 luma per block. The same weights `screen_diff` uses,
    /// kept as integers so no per-pixel division is needed.
    #[must_use]
    pub fn new(image: &RgbImage) -> Self {
        let width = image.width();
        let height = image.height();
        let blocks_x = width.div_ceil(BLOCK) as usize;
        let blocks_y = height.div_ceil(BLOCK) as usize;
        let mut cells = vec![0u8; blocks_x * blocks_y];
        if width == 0 || height == 0 {
            return Self {
                width,
                height,
                blocks_x,
                blocks_y,
                cells,
            };
        }
        let raw = image.as_raw();
        for by in 0..blocks_y {
            let y0 = by as u32 * BLOCK;
            let y1 = ((by as u32 + 1) * BLOCK).min(height);
            for bx in 0..blocks_x {
                let x0 = bx as u32 * BLOCK;
                let x1 = ((bx as u32 + 1) * BLOCK).min(width);
                let mut weighted = 0u64;
                for y in y0..y1 {
                    let row = (y * width) as usize * 3;
                    // Slicing once per row and stepping by chunks keeps the
                    // per-pixel work to the three weight multiplications.
                    for chunk in raw[row + x0 as usize * 3..row + x1 as usize * 3]
                        .as_chunks::<3>()
                        .0
                    {
                        weighted += 299 * u64::from(chunk[0])
                            + 587 * u64::from(chunk[1])
                            + 114 * u64::from(chunk[2]);
                    }
                }
                let pixels = u64::from(x1 - x0) * u64::from(y1 - y0);
                cells[by * blocks_x + bx] = (weighted / (pixels * 1000)) as u8;
            }
        }
        Self {
            width,
            height,
            blocks_x,
            blocks_y,
            cells,
        }
    }

    /// Number of blocks whose mean luma differs by more than
    /// [`CELL_THRESHOLD`]. Images of different sizes differ everywhere.
    /// Only the tests and the ignored analysis tools need the raw count.
    #[cfg(test)]
    #[must_use]
    pub fn changed_blocks(&self, other: &Self) -> usize {
        if self.width != other.width || self.height != other.height {
            return self.cells.len().max(other.cells.len());
        }
        self.cells
            .iter()
            .zip(other.cells.iter())
            .filter(|pair| u32::from(pair.0.abs_diff(*pair.1)) > CELL_THRESHOLD)
            .count()
    }

    /// Two fingerprints show the same screen while the difference is noise:
    /// at most [`NOISE_TOTAL_BLOCKS`] changed blocks, and no two changed
    /// blocks side by side in one row, so no changed region is wider than
    /// [`NOISE_REGION_WIDTH`]. A caret or a single clock digit passes; a
    /// short word, a ticked checkbox, a heart, a changed quantity or any
    /// real layout change does not.
    #[must_use]
    pub fn same_screen(&self, other: &Self) -> bool {
        if self.width != other.width || self.height != other.height {
            return false;
        }
        let mut total = 0usize;
        for by in 0..self.blocks_y {
            let row = by * self.blocks_x;
            let mut run = 0usize;
            for bx in 0..self.blocks_x {
                let changed = u32::from(self.cells[row + bx].abs_diff(other.cells[row + bx]))
                    > CELL_THRESHOLD;
                if !changed {
                    run = 0;
                    continue;
                }
                total += 1;
                run += 1;
                // A run of changed blocks wider than the noise width means
                // real content changed, not a caret or a clock digit.
                if run > NOISE_REGION_WIDTH {
                    return false;
                }
            }
        }
        total <= NOISE_TOTAL_BLOCKS
    }
}

/// One screen the agent has seen: its fingerprint, how many times the agent
/// left it and came back, and the distinct actions taken from it, oldest
/// first.
struct ScreenVisit {
    fingerprint: ScreenFingerprint,
    visits: u32,
    tried: Vec<TriedAction>,
}

/// The screens seen in this run and what was tried on each.
#[derive(Default)]
pub struct LoopMemory {
    visits: Vec<ScreenVisit>,
    /// Index of the screen the latest frame matched, set by
    /// [`LoopMemory::observe`]; [`LoopMemory::record`] attaches the action
    /// that followed to it.
    current: Option<usize>,
    /// Index of the screen the frame before the current one matched, so a
    /// return can be told apart from staying on the same screen.
    previous: Option<usize>,
}

impl LoopMemory {
    /// Registers one screenshot. Returns the note line when the screen is a
    /// return to an earlier one: the first return states only what was
    /// tried, later returns add the advice. A first visit returns `None`,
    /// and so does staying on the screen the previous frame already showed:
    /// typing or a click that did nothing adds an action through `record`,
    /// but it is not a visit.
    pub fn observe(&mut self, image: &RgbImage) -> Option<String> {
        let fingerprint = ScreenFingerprint::new(image);
        let Some(index) = self
            .visits
            .iter()
            .position(|visit| visit.fingerprint.same_screen(&fingerprint))
        else {
            if self.visits.len() >= MAX_FINGERPRINTS {
                self.visits.remove(0);
            }
            self.visits.push(ScreenVisit {
                fingerprint,
                visits: 1,
                tried: Vec::new(),
            });
            let index = self.visits.len() - 1;
            self.current = Some(index);
            self.previous = Some(index);
            return None;
        };
        self.current = Some(index);
        let stayed = self.previous == Some(index);
        self.previous = Some(index);
        if stayed {
            return None;
        }
        let visit = &mut self.visits[index];
        visit.visits += 1;
        note_line(visit.visits - 1, &visit.tried)
    }

    /// Remembers one action taken on the screen [`LoopMemory::observe`] last
    /// matched. A repeated action moves to the end, so the list stays
    /// distinct with the newest action last.
    pub fn record(&mut self, tried: &TriedAction) {
        let Some(index) = self.current else {
            return;
        };
        let Some(visit) = self.visits.get_mut(index) else {
            return;
        };
        if let Some(position) = visit
            .tried
            .iter()
            .position(|old| old.phrase == tried.phrase)
        {
            visit.tried.remove(position);
        }
        visit.tried.push(tried.clone());
    }

    /// Forgets every screen. A new goal starts the counts again, and so does
    /// a user correction.
    pub fn reset(&mut self) {
        self.visits.clear();
        self.current = None;
        self.previous = None;
    }
}

/// One action as a note line lists it: the phrase plus the character limit
/// the list applies to it. Fill phrases carry the typed text, so they get a
/// longer limit; the text must stay visible after a cut.
#[derive(Clone)]
pub struct TriedAction {
    phrase: String,
    limit: usize,
}

/// The short form of one action for a note line. Fill goes through the
/// ledger's own wording ([`action_phrase`]), so the note and the ledger
/// never drift apart; the other actions keep their short labels.
pub fn tried_phrase(action: &Action, target: &str) -> TriedAction {
    match action {
        Action::Type { text } => TriedAction {
            phrase: format!("type \"{text}\""),
            limit: ACTION_CLIP,
        },
        Action::Press { combo } => TriedAction {
            phrase: format!("key {combo}"),
            limit: ACTION_CLIP,
        },
        Action::Fill { .. } => TriedAction {
            phrase: action_phrase(action, target),
            limit: FILL_CLIP,
        },
        _ => TriedAction {
            phrase: format!("{} \"{target}\"", action_label(action)),
            limit: ACTION_CLIP,
        },
    }
}

/// The note line for a screen the agent has been on `prior_visits` times
/// before. The first return states facts only, because going back to a list
/// is normal; from the second return the advice is added. The line never
/// forbids anything: scrolling up and down or walking a list is legitimate.
fn note_line(prior_visits: u32, tried: &[TriedAction]) -> Option<String> {
    let times = if prior_visits == 1 { "time" } else { "times" };
    let mut line = format!("You have been on this exact screen {prior_visits} {times} before.");
    if tried.is_empty() {
        return Some(line);
    }
    let listed = tried
        .iter()
        .rev()
        .take(MAX_LISTED_ACTIONS)
        .rev()
        .map(|entry| clip(&entry.phrase, entry.limit))
        .collect::<Vec<_>>()
        .join("; ");
    line.push_str(&format!(" From here you already tried: {listed}."));
    if prior_visits >= 2 {
        line.push_str(
            " None of these finished the goal. Try something else, or use \"ask_user\" \
             if the goal cannot be done with what you can see.",
        );
    }
    Some(line)
}

/// Cuts `text` to at most `limit` characters, marking a cut with an
/// ellipsis, the way the ledger clips typed text.
fn clip(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_owned();
    }
    let clipped: String = text.chars().take(limit - 1).collect();
    format!("{clipped}…")
}
#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use agent_types::{Action, MouseButton, NormPoint};
    use image::{Rgb, RgbImage};

    use super::*;

    fn fill(image: &mut RgbImage, x1: u32, y1: u32, x2: u32, y2: u32, color: Rgb<u8>) {
        for y in y1..y2 {
            for x in x1..x2 {
                image.put_pixel(x, y, color);
            }
        }
    }

    /// A band of pseudo-text: dark "glyphs" of varying width with small
    /// gaps, deterministic for a given seed.
    fn text_band(image: &mut RgbImage, x0: u32, y0: u32, width: u32, seed: u32) {
        let end = x0 + width;
        let mut x = x0;
        let mut state = seed.wrapping_mul(2654435761) | 1;
        while x < end {
            state = state.wrapping_mul(1103515245).wrapping_add(12345);
            let glyph = 3 + (state >> 16) % 6;
            let shade = if (state >> 8).is_multiple_of(3) {
                90u8
            } else {
                30
            };
            let x_end = (x + glyph).min(end);
            fill(image, x, y0, x_end, y0 + 14, Rgb([shade, shade, shade]));
            x = x_end + 2 + (state >> 20) % 4;
        }
    }

    /// A mail-like page: sidebar, top bar with a clock, list rows and a
    /// three-line message body.
    fn base_screen() -> RgbImage {
        let mut image = RgbImage::new(1280, 800);
        fill(&mut image, 0, 0, 1280, 800, Rgb([255, 255, 255]));
        fill(&mut image, 0, 0, 200, 800, Rgb([60, 60, 60]));
        fill(&mut image, 200, 0, 1280, 60, Rgb([230, 230, 230]));
        let mut y = 80;
        while y + 14 < 780 {
            text_band(&mut image, 220, y, 320, y);
            y += 80;
        }
        text_band(&mut image, 620, 120, 600, 7);
        text_band(&mut image, 620, 160, 560, 13);
        text_band(&mut image, 620, 200, 600, 29);
        clock_digits(&mut image);
        image
    }

    /// A clock in the top bar: four digit blocks, each exactly one 8-pixel
    /// block column wide, like a real status bar clock.
    fn clock_digits(image: &mut RgbImage) {
        for digit in 0..4u32 {
            let x = 1160 + digit * 16;
            fill(image, x, 20, x + 8, 34, Rgb([40, 40, 40]));
            fill(image, x + 2, 25, x + 6, 27, Rgb([230, 230, 230]));
        }
    }

    fn with_caret(image: &RgbImage) -> RgbImage {
        let mut changed = image.clone();
        fill(&mut changed, 700, 138, 703, 156, Rgb([0, 0, 0]));
        changed
    }

    /// One digit of the clock changed: a single 8-pixel-wide column.
    fn with_ticking_clock(image: &RgbImage) -> RgbImage {
        let mut changed = image.clone();
        let x = 1160 + 3 * 16;
        fill(&mut changed, x, 20, x + 8, 34, Rgb([40, 40, 40]));
        fill(&mut changed, x + 2, 21, x + 6, 23, Rgb([230, 230, 230]));
        changed
    }

    /// The same layout with different message text: three body lines drawn
    /// from other seeds.
    fn with_different_message(image: &RgbImage) -> RgbImage {
        let mut changed = image.clone();
        fill(&mut changed, 610, 110, 1230, 225, Rgb([255, 255, 255]));
        text_band(&mut changed, 620, 120, 600, 41);
        text_band(&mut changed, 620, 160, 560, 53);
        text_band(&mut changed, 620, 200, 600, 67);
        changed
    }

    /// A short word typed into a field: four glyphs about 36x14 pixels.
    fn typed_word(image: &mut RgbImage) {
        for glyph in 0..4u32 {
            let x = 620 + glyph * 9;
            fill(image, x, 240, x + 7, 254, Rgb([30, 30, 30]));
        }
    }

    /// A 16x16 checkbox; `ticked` fills its inside with a dark check.
    fn checkbox(image: &mut RgbImage, ticked: bool) {
        fill(image, 620, 300, 636, 316, Rgb([120, 120, 120]));
        fill(image, 622, 302, 634, 314, Rgb([255, 255, 255]));
        if ticked {
            fill(image, 623, 308, 627, 312, Rgb([30, 30, 30]));
            fill(image, 627, 304, 633, 310, Rgb([30, 30, 30]));
        }
    }

    /// A quantity stepper: minus button, value digit, plus button. At qty 1
    /// the minus button is disabled (light); at qty 2 it is dark.
    fn stepper(image: &mut RgbImage, qty: u32) {
        let minus = if qty <= 1 { 220u8 } else { 60 };
        fill(image, 620, 380, 644, 404, Rgb([minus, minus, minus]));
        fill(image, 652, 385, 660, 399, Rgb([40, 40, 40]));
        fill(
            image,
            654,
            387 + 4 * (qty % 3),
            658,
            391 + 4 * (qty % 3),
            Rgb([255, 255, 255]),
        );
        fill(image, 668, 380, 692, 404, Rgb([60, 60, 60]));
    }

    /// A 16x16 heart icon; `filled` draws the liked state.
    fn heart(image: &mut RgbImage, filled: bool) {
        fill(image, 900, 300, 916, 316, Rgb([30, 30, 30]));
        if !filled {
            fill(image, 902, 302, 914, 314, Rgb([255, 255, 255]));
        }
    }

    /// A small page whose only content is one text band at `row`, used to
    /// fill the fingerprint memory with clearly distinct screens.
    fn band_variant(row: u32) -> RgbImage {
        let mut image = RgbImage::new(512, 320);
        fill(&mut image, 0, 0, 512, 320, Rgb([255, 255, 255]));
        text_band(&mut image, 20, row, 240, row + 5);
        image
    }

    fn click_action() -> Action {
        Action::Click {
            at: NormPoint::new(0.5, 0.5),
            button: MouseButton::Left,
            count: 1,
        }
    }

    fn key_action(key: &str) -> Action {
        Action::Press {
            combo: key.parse().unwrap(),
        }
    }

    /// A plain action phrase for the list mechanics tests.
    fn tried(phrase: &str) -> TriedAction {
        TriedAction {
            phrase: phrase.to_owned(),
            limit: ACTION_CLIP,
        }
    }

    #[test]
    fn identical_frames_are_the_same_screen() {
        let image = base_screen();
        let fingerprint = ScreenFingerprint::new(&image);
        assert_eq!(fingerprint.changed_blocks(&fingerprint), 0);
        assert!(fingerprint.same_screen(&ScreenFingerprint::new(&image)));
    }

    #[test]
    fn a_blinking_caret_does_not_change_the_screen() {
        let base = ScreenFingerprint::new(&base_screen());
        let caret = ScreenFingerprint::new(&with_caret(&base_screen()));
        let changed = base.changed_blocks(&caret);
        assert!(changed <= NOISE_TOTAL_BLOCKS, "changed {changed}");
        assert!(base.same_screen(&caret));
    }

    #[test]
    fn a_ticking_clock_does_not_change_the_screen() {
        let base = ScreenFingerprint::new(&base_screen());
        let clock = ScreenFingerprint::new(&with_ticking_clock(&base_screen()));
        let changed = base.changed_blocks(&clock);
        assert!(changed <= NOISE_TOTAL_BLOCKS, "changed {changed}");
        assert!(base.same_screen(&clock));
    }

    #[test]
    fn a_different_message_in_the_same_layout_is_a_different_screen() {
        let base = ScreenFingerprint::new(&base_screen());
        let other = ScreenFingerprint::new(&with_different_message(&base_screen()));
        assert!(base.changed_blocks(&other) > NOISE_TOTAL_BLOCKS);
        assert!(!base.same_screen(&other));
    }

    #[test]
    fn a_typed_short_word_is_a_different_screen() {
        let base = ScreenFingerprint::new(&base_screen());
        let mut typed = base_screen();
        typed_word(&mut typed);
        assert!(
            !base.same_screen(&ScreenFingerprint::new(&typed)),
            "typing a short word must not read as the same screen"
        );
    }

    #[test]
    fn a_ticked_checkbox_is_a_different_screen() {
        let mut unchecked = base_screen();
        checkbox(&mut unchecked, false);
        let mut ticked = base_screen();
        checkbox(&mut ticked, true);
        let before = ScreenFingerprint::new(&unchecked);
        let after = ScreenFingerprint::new(&ticked);
        assert!(
            !before.same_screen(&after),
            "a ticked checkbox must not read as the same screen"
        );
    }

    #[test]
    fn a_changed_quantity_is_a_different_screen() {
        let mut one = base_screen();
        stepper(&mut one, 1);
        let mut two = base_screen();
        stepper(&mut two, 2);
        let before = ScreenFingerprint::new(&one);
        let after = ScreenFingerprint::new(&two);
        assert!(
            !before.same_screen(&after),
            "a changed quantity must not read as the same screen"
        );
    }

    #[test]
    fn a_toggled_heart_is_a_different_screen() {
        let mut unliked = base_screen();
        heart(&mut unliked, false);
        let mut liked = base_screen();
        heart(&mut liked, true);
        let before = ScreenFingerprint::new(&unliked);
        let after = ScreenFingerprint::new(&liked);
        assert!(
            !before.same_screen(&after),
            "a toggled heart must not read as the same screen"
        );
    }

    #[test]
    fn staying_on_a_screen_is_not_a_visit() {
        let base = base_screen();
        let mut memory = LoopMemory::default();
        assert!(memory.observe(&base).is_none());
        // Typing or a click that did nothing: no note, but the action is
        // still added to the screen's list.
        assert!(memory.observe(&base).is_none());
        memory.record(&tried_phrase(&click_action(), "Reply button"));
        assert!(memory.observe(&base).is_none());
        // Leaving and coming back is the first return.
        let other = with_different_message(&base);
        assert!(memory.observe(&other).is_none());
        let note = memory.observe(&base).unwrap();
        assert_eq!(
            note,
            "You have been on this exact screen 1 time before. \
             From here you already tried: click \"Reply button\"."
        );
    }

    #[test]
    fn a_return_needs_a_different_screen_in_between() {
        let base = base_screen();
        let other = band_variant(100);
        let mut memory = LoopMemory::default();
        assert!(memory.observe(&base).is_none());
        assert!(memory.observe(&base).is_none());
        assert!(memory.observe(&other).is_none());
        assert!(memory.observe(&base).is_some());
    }

    #[test]
    fn the_note_lists_first_second_and_third_return() {
        let base = base_screen();
        let mut memory = LoopMemory::default();
        assert!(memory.observe(&base).is_none());
        memory.record(&tried_phrase(&click_action(), "Reply button"));
        // Each step away is a screen never seen before, so only the base
        // screen collects return notes.
        assert!(memory.observe(&band_variant(50)).is_none());
        let first = memory.observe(&base).unwrap();
        assert_eq!(
            first,
            "You have been on this exact screen 1 time before. \
             From here you already tried: click \"Reply button\"."
        );
        memory.record(&tried_phrase(&key_action("f"), "compose field"));
        assert!(memory.observe(&band_variant(100)).is_none());
        let second = memory.observe(&base).unwrap();
        assert_eq!(
            second,
            "You have been on this exact screen 2 times before. \
             From here you already tried: click \"Reply button\"; key f. \
             None of these finished the goal. Try something else, or use \"ask_user\" \
             if the goal cannot be done with what you can see."
        );
        assert!(memory.observe(&band_variant(150)).is_none());
        let third = memory.observe(&base).unwrap();
        assert!(third.starts_with(
            "You have been on this exact screen 3 times before. \
             From here you already tried: click \"Reply button\"; key f. \
             None of these finished the goal."
        ));
    }

    #[test]
    fn a_caret_still_counts_as_a_return() {
        let base = base_screen();
        let other = with_different_message(&base);
        let mut memory = LoopMemory::default();
        memory.observe(&base);
        memory.record(&tried_phrase(&click_action(), "Reply button"));
        memory.observe(&other);
        // The return shows a blinking caret: still the same screen.
        let note = memory.observe(&with_caret(&base));
        assert_eq!(
            note.as_deref(),
            Some(
                "You have been on this exact screen 1 time before. \
                 From here you already tried: click \"Reply button\"."
            )
        );
    }

    #[test]
    fn a_new_screen_gets_no_note() {
        let mut memory = LoopMemory::default();
        assert!(memory.observe(&base_screen()).is_none());
        assert!(
            memory
                .observe(&with_different_message(&base_screen()))
                .is_none()
        );
        assert!(memory.observe(&band_variant(40)).is_none());
    }

    #[test]
    fn the_note_states_facts_and_forbids_nothing() {
        let base = base_screen();
        let other = with_different_message(&base);
        let mut memory = LoopMemory::default();
        memory.observe(&base);
        memory.record(&tried_phrase(&click_action(), "Reply button"));
        memory.record(&tried_phrase(&key_action("f"), "field"));
        memory.observe(&other);
        let note = memory.observe(&base).unwrap();
        for forbidden in ["must not", "never", "do not", "Stop", "stop", "forbidden"] {
            assert!(!note.contains(forbidden), "{note}");
        }
    }

    #[test]
    fn the_tried_list_is_distinct_and_newest_last() {
        let base = base_screen();
        let other = with_different_message(&base);
        let mut memory = LoopMemory::default();
        memory.observe(&base);
        for phrase in ["a", "b", "c", "a"] {
            memory.record(&tried(phrase));
        }
        memory.observe(&other);
        let note = memory.observe(&base).unwrap();
        assert!(
            note.contains("From here you already tried: b; c; a."),
            "{note}"
        );
    }

    #[test]
    fn the_list_keeps_five_actions_and_cuts_each_to_sixty_characters() {
        let base = base_screen();
        let other = with_different_message(&base);
        let mut memory = LoopMemory::default();
        memory.observe(&base);
        for phrase in ["one", "two", "three", "four", "five", "six", "seven"] {
            memory.record(&tried(phrase));
        }
        memory.record(&tried(&"z".repeat(100)));
        memory.observe(&other);
        let note = memory.observe(&base).unwrap();
        assert!(
            note.contains("From here you already tried: four; five; six; seven; "),
            "{note}"
        );
        assert!(note.contains(&format!("{}…", "z".repeat(59))), "{note}");
    }

    #[test]
    fn tried_phrases_are_short() {
        let click = click_action();
        let tried = tried_phrase(&click, "Reply button");
        assert_eq!(tried.phrase, "click \"Reply button\"");
        assert_eq!(tried.limit, ACTION_CLIP);
        let double = Action::Click {
            at: NormPoint::new(0.5, 0.5),
            button: MouseButton::Left,
            count: 2,
        };
        assert_eq!(tried_phrase(&double, "row").phrase, "double click \"row\"");
        assert_eq!(tried_phrase(&key_action("f"), "anywhere").phrase, "key f");
        let typed = Action::Type {
            text: "hello".into(),
        };
        assert_eq!(tried_phrase(&typed, "field").phrase, "type \"hello\"");
    }

    #[test]
    fn a_fill_phrase_carries_the_text_and_flags_in_the_ledgers_words() {
        let fill = Action::Fill {
            at: NormPoint::new(0.5, 0.5),
            text: "Woven Wool Throw in Fern".into(),
            replace: false,
            submit: true,
        };
        let tried = tried_phrase(&fill, "Search products field");
        assert_eq!(
            tried.phrase,
            "filled \"Search products field\" with \"Woven Wool Throw in Fern\" and pressed Enter"
        );
        // The note and the ledger must never drift apart: the fill phrase is
        // the ledger's own wording.
        assert_eq!(
            tried.phrase,
            crate::policy::action_phrase(&fill, "Search products field")
        );
        assert_eq!(tried.limit, FILL_CLIP);
    }

    #[test]
    fn a_long_fill_keeps_its_text_visible() {
        // Forty characters of text push the phrase past sixty characters, so
        // a sixty-character cut would hide the flags; at ninety it stays
        // whole.
        let text = "w".repeat(40);
        let fill = Action::Fill {
            at: NormPoint::new(0.5, 0.5),
            text: text.clone(),
            replace: false,
            submit: true,
        };
        let tried = tried_phrase(&fill, "field");
        assert!(tried.phrase.len() > ACTION_CLIP, "{}", tried.phrase);
        assert!(tried.phrase.len() <= FILL_CLIP, "{}", tried.phrase);
        let base = base_screen();
        let other = with_different_message(&base);
        let mut memory = LoopMemory::default();
        memory.observe(&base);
        memory.record(&tried);
        memory.observe(&other);
        let note = memory.observe(&base).unwrap();
        assert!(
            note.contains(&format!("with \"{text}\" and pressed Enter.")),
            "{note}"
        );
    }

    #[test]
    fn a_reset_starts_the_counts_again() {
        let base = base_screen();
        let other = with_different_message(&base);
        let mut memory = LoopMemory::default();
        memory.observe(&base);
        memory.record(&tried_phrase(&click_action(), "Reply button"));
        memory.observe(&other);
        assert!(memory.observe(&base).is_some());
        memory.reset();
        assert!(memory.observe(&base).is_none());
        memory.record(&tried_phrase(&click_action(), "Reply button"));
        memory.observe(&other);
        assert!(memory.observe(&base).is_some());
    }

    #[test]
    fn the_memory_holds_at_most_sixty_four_screens() {
        let mut memory = LoopMemory::default();
        for index in 0..70 {
            let row = 20 + index as u32 * 4;
            assert!(
                memory.observe(&band_variant(row)).is_none(),
                "screen {index} should be new"
            );
        }
        assert_eq!(memory.visits.len(), MAX_FINGERPRINTS);
        // The oldest screen was dropped to make room: it reads as new.
        assert!(memory.observe(&band_variant(20)).is_none());
        // Step to another remembered screen, then back: the newest screen
        // from the loop above is still remembered as a return.
        assert!(memory.observe(&band_variant(20 + 7 * 4)).is_some());
        let note = memory.observe(&band_variant(20 + 69 * 4));
        assert_eq!(
            note.as_deref(),
            Some("You have been on this exact screen 1 time before.")
        );
    }

    #[test]
    fn fingerprinting_a_frame_is_fast() {
        let image = base_screen();
        let started = Instant::now();
        let fingerprint = ScreenFingerprint::new(&image);
        let elapsed = started.elapsed();
        println!(
            "fingerprint of a 1280x800 frame: {:.3} ms",
            elapsed.as_secs_f64() * 1000.0
        );
        // The budget is 5 ms in release; a debug build is far slower, so the
        // bound there only catches pathological regressions.
        let budget = if cfg!(debug_assertions) { 500 } else { 5 };
        assert!(
            elapsed < Duration::from_millis(budget),
            "fingerprint took {:.3} ms",
            elapsed.as_secs_f64() * 1000.0
        );
        assert_eq!(
            fingerprint.changed_blocks(&ScreenFingerprint::new(&image)),
            0
        );
    }
}

#[cfg(test)]
mod replay_tools {
    //! Ignored tools for the review: they read real screenshots from this
    //! machine (regression runs only, never holdout) and print measurements.
    //! They are not part of the test suite and never run in CI.

    use std::collections::VecDeque;

    use agent_types::TraceEvent;
    use image::RgbImage;

    use super::{LoopMemory, ScreenFingerprint, TriedAction, tried_phrase};

    fn load_png(path: &str) -> RgbImage {
        image::open(path)
            .unwrap_or_else(|error| panic!("could not open {path}: {error}"))
            .to_rgb8()
    }

    fn luma(image: &RgbImage) -> Vec<u32> {
        let raw = image.as_raw();
        (0..image.width() as usize * image.height() as usize)
            .map(|i| {
                let r = u32::from(raw[i * 3]);
                let g = u32::from(raw[i * 3 + 1]);
                let b = u32::from(raw[i * 3 + 2]);
                (299 * r + 587 * g + 114 * b) / 1000
            })
            .collect()
    }

    /// Changed 8x8 blocks (screen_diff's threshold) and their connected
    /// regions, with each region's bounding box width in pixels.
    fn change_stats(a: &RgbImage, b: &RgbImage) -> (usize, Vec<(usize, usize)>) {
        assert_eq!(a.dimensions(), b.dimensions());
        let (width, height) = (a.width() as usize, a.height() as usize);
        let blocks_x = width.div_ceil(8);
        let blocks_y = height.div_ceil(8);
        let la = luma(a);
        let lb = luma(b);
        let mut changed = vec![false; blocks_x * blocks_y];
        let mut total = 0usize;
        for by in 0..blocks_y {
            for bx in 0..blocks_x {
                let mut sum = 0u32;
                let mut count = 0u32;
                for y in (by * 8)..((by + 1) * 8).min(height) {
                    for x in (bx * 8)..((bx + 1) * 8).min(width) {
                        let index = y * width + x;
                        sum += la[index].abs_diff(lb[index]);
                        count += 1;
                    }
                }
                if sum > 6 * count {
                    changed[by * blocks_x + bx] = true;
                    total += 1;
                }
            }
        }
        // Connected regions with 8-connectivity.
        let mut regions = Vec::new();
        let mut seen = vec![false; blocks_x * blocks_y];
        for start in 0..changed.len() {
            if !changed[start] || seen[start] {
                continue;
            }
            let mut queue = VecDeque::from([start]);
            seen[start] = true;
            let mut min_x = usize::MAX;
            let mut max_x = 0usize;
            let mut blocks = 0usize;
            while let Some(index) = queue.pop_front() {
                let (by, bx) = (index / blocks_x, index % blocks_x);
                min_x = min_x.min(bx);
                max_x = max_x.max(bx);
                blocks += 1;
                for dy in 0..3i32 {
                    for dx in 0..3i32 {
                        let (ny, nx) = (by as i32 + dy - 1, bx as i32 + dx - 1);
                        if ny < 0 || nx < 0 || ny >= blocks_y as i32 || nx >= blocks_x as i32 {
                            continue;
                        }
                        let next = ny as usize * blocks_x + nx as usize;
                        if changed[next] && !seen[next] {
                            seen[next] = true;
                            queue.push_back(next);
                        }
                    }
                }
            }
            regions.push((max_x - min_x + 1, blocks));
        }
        (total, regions)
    }

    fn report(name: &str, a: &RgbImage, b: &RgbImage) {
        let (total, regions) = change_stats(a, b);
        let cells = ScreenFingerprint::new(a).changed_blocks(&ScreenFingerprint::new(b));
        let widest = regions
            .iter()
            .map(|(width, _)| width * 8)
            .max()
            .unwrap_or(0);
        println!(
            "{name}: {a_w}x{a_h} blocks:{total} fingerprint_cells:{cells} regions:{} widest:{widest}px",
            regions.len(),
            a_w = a.width(),
            a_h = a.height()
        );
    }

    #[test]
    #[ignore]
    fn analyze_static_screenshot_pairs() {
        let scratch = "/home/david/dev/hello-computer/target/scratch";
        let pairs = [
            (
                "mail inbox -> message",
                "mail/01-inbox.png",
                "mail/03-message.png",
            ),
            (
                "mail message -> compose reply",
                "mail/03-message.png",
                "mail/05-compose-reply.png",
            ),
            (
                "mail compose reply -> filled",
                "mail/05-compose-reply.png",
                "mail/07-compose-filled.png",
            ),
            (
                "mail inbox -> search",
                "mail/01-inbox.png",
                "mail/10-search.png",
            ),
            (
                "shop grid -> product",
                "shop/01-grid.png",
                "shop/02-product.png",
            ),
            (
                "shop checkout -> filled",
                "shop/07-checkout.png",
                "shop/10-checkout-filled.png",
            ),
            (
                "shop product -> drawer",
                "shop/02-product.png",
                "shop/04-drawer.png",
            ),
        ];
        for (name, first, second) in pairs {
            let a = load_png(&format!("{scratch}/{first}"));
            let b = load_png(&format!("{scratch}/{second}"));
            report(name, &a, &b);
        }
    }

    #[test]
    #[ignore]
    fn analyze_run_frame_sequences() {
        let run = "/home/david/dev/hello-computer/runs/smoke/20261223-120659_reply-to-alex-s-lunch-email-and-say-noon/frames";
        let frames: Vec<RgbImage> = (0..18)
            .map(|tick| load_png(&format!("{run}/tick_{tick:03}_raw.png")))
            .collect();
        for tick in 0..frames.len() - 1 {
            report(
                &format!("tick {tick} -> {}", tick + 1),
                &frames[tick],
                &frames[tick + 1],
            );
        }
        report("tick 1 -> 15 (loop repeat)", &frames[1], &frames[15]);
    }

    /// Replays one real run in order: every recorded frame goes through the
    /// loop memory, paired with the action the trace says was taken on it,
    /// and every note the model would have seen is printed.
    fn replay_run(label: &str, dir: &str) {
        println!("== {label}");
        println!("   {dir}");
        let mut actions: Vec<(u32, TriedAction)> = Vec::new();
        if let Ok(trace) = std::fs::read_to_string(format!("{dir}/trace.jsonl")) {
            for line in trace.lines() {
                if let Ok(TraceEvent::ActionExec {
                    tick,
                    action,
                    target,
                    ..
                }) = serde_json::from_str(line)
                {
                    actions.push((tick, tried_phrase(&action, &target)));
                }
            }
        }
        let mut memory = LoopMemory::default();
        let mut notes = 0usize;
        let mut advice = 0usize;
        let mut frames = 0usize;
        for tick in 0..128 {
            let path = format!("{dir}/frames/tick_{tick:03}_raw.png");
            let Ok(loaded) = image::open(&path) else {
                continue;
            };
            let image = loaded.to_rgb8();
            frames += 1;
            let note = memory.observe(&image);
            match &note {
                Some(note) => {
                    notes += 1;
                    if note.contains("None of these finished the goal") {
                        advice += 1;
                    }
                    println!("  tick {tick}: NOTE  {note}");
                }
                None => println!("  tick {tick}: -"),
            }
            if let Some((_, phrase)) = actions
                .iter()
                .find(|(action_tick, _)| *action_tick == tick as u32)
            {
                memory.record(phrase);
            }
        }
        if frames == 0 {
            println!("  (no frames in this run directory; nothing to replay)");
        }
        println!("  frames: {frames}, notes: {notes}, advice lines: {advice}");
    }

    #[test]
    #[ignore]
    fn replay_real_runs() {
        let runs = [
            (
                "LOOP: notes expected (review dir, frames absent)",
                "/home/david/dev/hello-computer/runs/cluster/hc2-b/shard-0/20261223-114649_forward-jordan-s-december-invoice-to-the",
            ),
            (
                "LOOP: notes expected (replayable smoke twin of the same pattern)",
                "/home/david/dev/hello-computer/runs/smoke/20261223-120659_reply-to-alex-s-lunch-email-and-say-noon",
            ),
            (
                "NO LOOP: advice must never appear (review dir, frames absent)",
                "/home/david/dev/hello-computer/runs/cluster/hc2-b/shard-0/20261223-115353_buy-the-beeswax-pillar-candle-in-honey-m",
            ),
            (
                "NO LOOP: advice must never appear (review dir, frames absent)",
                "/home/david/dev/hello-computer/runs/cluster/hc2-b/shard-0/20261223-114752_read-priya-s-email-about-the-q4-report",
            ),
            (
                "NO LOOP: advice must never appear (review dir, frames absent)",
                "/home/david/dev/hello-computer/runs/cluster/hc2-b/shard-0/20261223-115323_sign-up-for-the-morning-brief-with-reade",
            ),
            (
                "NO LOOP: advice must never appear",
                "/home/david/dev/hello-computer/runs/smoke/20261223-082132_reply-to-alex-kim-s-lunch-email-and-say",
            ),
            (
                "NO LOOP: advice must never appear",
                "/home/david/dev/hello-computer/runs/smoke/20261223-082204_add-the-tin-travel-candle-in-cedar-to-my",
            ),
            (
                "NO LOOP: advice must never appear",
                "/home/david/dev/hello-computer/runs/smoke/20261223-082148_read-the-top-story-on-the-front-page",
            ),
            (
                "NO LOOP: advice must never appear",
                "/home/david/dev/hello-computer/runs/smoke/20261223-120457_put-on-some-music-play-velvet-static-by",
            ),
            (
                "NO LOOP: advice must never appear",
                "/home/david/dev/hello-computer/runs/smoke/20261223-121223_put-the-woven-wool-throw-in-fern-in-the",
            ),
        ];
        for (label, dir) in runs {
            replay_run(label, dir);
        }
    }

    #[test]
    #[ignore]
    fn analyze_repeat_suspects() {
        let shop = "/home/david/dev/hello-computer/runs/smoke/20261223-082204_add-the-tin-travel-candle-in-cedar-to-my/frames";
        let frames: Vec<RgbImage> = [0, 3, 6]
            .map(|tick| load_png(&format!("{shop}/tick_{tick:03}_raw.png")))
            .to_vec();
        report("shop 082204 frame 0 vs 3", &frames[0], &frames[1]);
        report("shop 082204 frame 3 vs 6", &frames[1], &frames[2]);
        report("shop 082204 frame 0 vs 6", &frames[0], &frames[2]);
        let mail = "/home/david/dev/hello-computer/runs/smoke/20261223-120659_reply-to-alex-s-lunch-email-and-say-noon/frames";
        let a = load_png(&format!("{mail}/tick_001_raw.png"));
        let b = load_png(&format!("{mail}/tick_015_raw.png"));
        report("mail 120659 frame 1 vs 15 (true loop)", &a, &b);
    }
}
