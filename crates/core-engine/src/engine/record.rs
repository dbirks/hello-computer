//! What one action left behind: the text it typed, the ledger lines for an
//! interrupted action, and how much the screen changed, which becomes the
//! mistake and escalation bookkeeping, plus the repeat check: a click that
//! repeats an earlier click of the run gains one factual sentence about the
//! count. A repeat also needs the screen to be nearly the same as it was
//! before the earlier click, so a click after a real change of scene is
//! left alone. The loop asks for this after acting and gets back either the
//! status that ends the run or nothing, meaning the turn is over and the
//! next one begins.

use std::time::Instant as StdInstant;

use image::RgbImage;

use agent_types::{
    Action, Effort, Frame, MouseButton, NormPoint, ScreenSize, SessionCommand, SessionStatus,
    TakeoverEvent, TraceEvent, WindowInfo,
};
use tokio::sync::{broadcast, mpsc};

use super::{
    Engine,
    action::{ActionOutcome, same_action},
    control::{push_ledger, settle},
    progress::{ActionProgress, action_progress, screen_wording},
    state::{Mistake, RunIo, RunState, duration_millis, failed},
};
use crate::{
    policy::{LastAction, action_label, action_phrase},
    screen_diff::{changed_fraction, thumbnail},
};

impl Engine {
    /// Records what one action left behind: the text it typed, the ledger
    /// lines an interrupted action leaves, and how much the screen changed.
    /// `Ok` means the turn is over and the loop goes on; `Err` is the status
    /// that ends the run.
    #[allow(clippy::too_many_arguments)] // one argument per piece of the turn's result, plus the run plumbing
    pub(super) async fn record_turn(
        &mut self,
        action: Action,
        target: String,
        note: Option<String>,
        frame: &Frame,
        outcome: ActionOutcome,
        started: StdInstant,
        commands: &mut mpsc::Receiver<SessionCommand>,
        io: &mut RunIo<'_>,
        takeover: &mut broadcast::Receiver<TakeoverEvent>,
        state: &mut RunState,
    ) -> Result<(), SessionStatus> {
        // The typed text of this run is what the confirmation checks
        // against the user's words. An interrupted typing leaves the
        // part that did land on screen, and so does a fill that stopped
        // part way; a fill that ran to the end left its whole text.
        let typed = match (&action, &outcome) {
            (Action::Type { text }, ActionOutcome::Completed)
            | (Action::Fill { text, .. }, ActionOutcome::Completed) => Some(text.clone()),
            (Action::Type { text }, ActionOutcome::Interrupted { typed, .. }) => {
                Some(text.chars().take(*typed).collect())
            }
            (Action::Fill { text, .. }, ActionOutcome::FillInterrupted { typed, .. }) => {
                Some(text.chars().take(*typed).collect())
            }
            _ => None,
        };
        if let Some(typed) = typed.filter(|typed| !typed.is_empty()) {
            state.typed_text.push(typed);
        }
        let took_ms = duration_millis(started.elapsed());
        io.trace(TraceEvent::ActionExec {
            tick: state.tick,
            action: action.clone(),
            target: target.clone(),
            took_ms,
        });
        if let ActionOutcome::Interrupted { typed, total } = outcome {
            let line = format!("Typing interrupted after {typed} of {total} characters.");
            push_ledger(state, line, io);
            state.tick = state.tick.saturating_add(1);
            return Ok(());
        }
        if let ActionOutcome::FillInterrupted {
            replaced,
            typed,
            total,
        } = outcome
        {
            // Say exactly what ran before the stop: the click, whether the
            // old text was selected, and how much of the text was typed.
            let selected = if replaced {
                " and selected the old text"
            } else {
                ""
            };
            let line = if typed == 0 {
                format!("Fill interrupted: clicked the field{selected}; nothing was typed.")
            } else {
                format!(
                    "Fill interrupted: clicked the field{selected}; typed {typed} of {total} characters."
                )
            };
            push_ledger(state, line, io);
            state.tick = state.tick.saturating_add(1);
            return Ok(());
        }

        let (after, changed) = match settle(
            &self.backend,
            frame,
            self.config.settle_ms,
            commands,
            io,
            takeover,
            state,
        )
        .await
        {
            Ok(result) => result,
            Err(status) => return Err(status),
        };
        io.trace(TraceEvent::ScreenDiff {
            tick: state.tick,
            changed,
        });
        let progress = action_progress(&action, frame, &after, changed);
        if let Some(status) = self.finish_action(action, target, note, progress, frame, state, io) {
            return Err(status);
        }
        state.last_stale_target = None;
        state.tick = state.tick.saturating_add(1);
        Ok(())
    }

    #[allow(clippy::too_many_arguments)] // one argument per piece of the turn's result, plus the frame and the run plumbing
    pub(super) fn finish_action(
        &mut self,
        action: Action,
        target: String,
        note: Option<String>,
        progress: ActionProgress,
        frame: &Frame,
        state: &mut RunState,
        io: &mut RunIo<'_>,
    ) -> Option<SessionStatus> {
        let counts_for_progress = !matches!(action, Action::Hover { .. } | Action::Wait { .. });
        let mut failure = None;

        if progress.visually_changed {
            state.no_progress = 0;
            state.escalations = 0;
            state.previous_mistake = None;
        } else if counts_for_progress {
            let repeated = state
                .previous_mistake
                .as_ref()
                .is_some_and(|previous| same_action(&previous.action, &action));
            if repeated {
                let line = format!(
                    "MISTAKE: repeated {} on \"{}\".",
                    action_label(&action),
                    target
                );
                push_ledger(state, line, io);
                state.effort = Effort::High;
            }
            state.previous_mistake = Some(Mistake {
                action: action.clone(),
            });
            state.no_progress = state.no_progress.saturating_add(1);
            if state.no_progress >= self.config.no_progress_limit {
                state.escalations = state.escalations.saturating_add(1);
                state.no_progress = 0;
                io.trace(TraceEvent::Escalation {
                    tick: state.tick,
                    reason: "no_visual_change".into(),
                });
                let line = format!(
                    "MISTAKE: {} on \"{}\" changed nothing.",
                    action_label(&action),
                    target
                );
                push_ledger(state, line, io);
                state.effort = Effort::High;
                if state.escalations >= 3 {
                    failure = Some(failed(io, "three no-progress escalations in a row".into()));
                }
            }
        }

        state.last = Some(LastAction::new(
            action.clone(),
            target.clone(),
            progress.changed,
        ));
        let mut line = format!(
            "Did: {}. {}",
            action_phrase(&action, &target),
            screen_wording(&progress)
        );

        // A click that repeats an earlier click of this run and changed the
        // screen: the agent may never see that its work landed, so the turn
        // gains one factual sentence with the count, telling it to check
        // where the result would show before doing it again. The two clicks
        // must also have been planned on nearly the same screen: a click
        // that follows a real change of scene starts fresh. From the third
        // time, the run also records a `repeated_action` escalation so such
        // runs can be counted. Nothing is blocked, and a click that changed
        // nothing is left to the no-progress bookkeeping above: the existing
        // "Screen unchanged" wording already covers it.
        let words = target_words(&target);
        let thumb = thumbnail(&frame.image, REPEAT_THUMB_DIVISOR);
        let repeat_count = match &action {
            Action::Click { at, button, count } if progress.visually_changed => {
                let past = repeated_clicks(
                    &state.repeats,
                    *at,
                    *button,
                    *count,
                    &words,
                    state.active_window.as_ref(),
                    frame.size(),
                    &thumb,
                );
                (past >= 1).then_some(past + 1)
            }
            _ => None,
        };
        if repeat_count.is_some_and(|count| count >= REPEAT_ESCALATION_AT) {
            io.trace(TraceEvent::Escalation {
                tick: state.tick,
                reason: "repeated_action".into(),
            });
        }

        let note = note.filter(|note| !note.trim().is_empty());
        let repeated_note = note
            .as_ref()
            .is_some_and(|note| state.last_note.as_ref() == Some(note));
        if let Some(note) = note {
            if !repeated_note {
                line.push(' ');
                line.push_str(&note);
            }
            state.last_note = Some(note);
        } else {
            state.last_note = None;
        }
        if let Some(count) = repeat_count {
            line.push(' ');
            line.push_str(&repeat_note(count));
        }
        // The click joins the history for the turns that follow it. Only
        // clicks are kept: scrolling, key presses, waits and typing have
        // their own wording, and hovers change nothing.
        if let Action::Click { at, button, count } = &action {
            state.repeats.push(Repetition {
                at: *at,
                button: *button,
                count: *count,
                words,
                window: state.active_window.clone(),
                size: frame.size(),
                thumb,
            });
        }
        push_ledger(state, line, io);
        failure
    }
}

/// How close two clicks must be, as a fraction of the screen, to count as
/// the same spot. Grounding on one element lands within a few thousandths
/// on the recorded runs, while a list row is tens of thousandths tall, so
/// this stays inside one row and cannot reach the row below or above.
const REPEAT_RADIUS: f64 = 0.03;

/// Once a click has been done this many times, the run records a
/// `repeated_action` escalation, so runs with the pattern can be counted.
/// The action itself is never blocked.
const REPEAT_ESCALATION_AT: usize = 3;

/// How much smaller the repeat thumbnails are than the frames. A quarter
/// keeps the text of a row or a menu readable to the block comparison, so
/// the same menu opened for a different row still looks different; an
/// eighth averages that text away and would call the two the same screen.
const REPEAT_THUMB_DIVISOR: u32 = 4;

/// The most of a thumbnail that may differ for two clicks to count as the
/// same screen. Measured on the recorded runs with un-annotated frames:
/// true repeats (a menu reopening exactly as before) sat at 0.000, the
/// same menu used for another row at 0.012 to 0.014, and a different page
/// at 0.30 or more, with nothing between 0.006 and 0.012. The threshold
/// sits in that gap: small moving parts (a badge, a clock, a caret) stay
/// under it, while a changed row or a changed page does not.
const REPEAT_FRAME_MAX_DIFF: f64 = 0.01;

/// Small words dropped from target names. They differ freely between two
/// names of the same element ("Add to list" and "Add to list menu item")
/// but say nothing about which element is meant.
const SMALL_WORDS: &[&str] = &[
    "the", "a", "an", "on", "in", "of", "to", "for", "at", "and", "with",
];

/// One completed click kept for the repeat check: where it landed, what
/// kind of click it was, the words that named its target, the window and
/// screen size it happened on, and a small thumbnail of the screen it was
/// planned on. Points are screen fractions, so the size says whether the
/// fraction still means the same place, and the thumbnail says whether the
/// screen still looks the same.
pub(super) struct Repetition {
    pub(super) at: NormPoint,
    pub(super) button: MouseButton,
    pub(super) count: u8,
    pub(super) words: Vec<String>,
    pub(super) window: Option<WindowInfo>,
    pub(super) size: ScreenSize,
    pub(super) thumb: RgbImage,
}

/// The lowercased words of a target, without punctuation and without the
/// small words that differ between two names of the same element.
fn target_words(target: &str) -> Vec<String> {
    target
        .to_lowercase()
        .split(|ch: char| !ch.is_alphanumeric())
        .filter(|word| !word.is_empty() && !SMALL_WORDS.contains(word))
        .map(str::to_owned)
        .collect()
}

/// Whether two target names describe the same element: one name is the
/// other with a word added or dropped, as when the model calls the same
/// menu item "Add to list" once and "Add to list menu item" the next
/// time. A different element keeps at least one word of its own, so
/// opening the same kind of menu on another row does not match.
fn target_words_match(previous: &[String], current: &[String]) -> bool {
    let previous: std::collections::HashSet<&str> = previous.iter().map(String::as_str).collect();
    let current: std::collections::HashSet<&str> = current.iter().map(String::as_str).collect();
    if previous.is_empty() || current.is_empty() {
        return false;
    }
    previous.is_subset(&current) || current.is_subset(&previous)
}

/// How many clicks in the history repeat this one: the same button and
/// count, a close point, matching target words, the same window and the
/// same screen size, and a screen that looks nearly the same as it did
/// before that click.
// One argument per piece that identifies a click, mirroring the fields of
// a stored repetition; grouping them would only rename the same list.
#[allow(clippy::too_many_arguments)]
fn repeated_clicks(
    history: &[Repetition],
    at: NormPoint,
    button: MouseButton,
    count: u8,
    words: &[String],
    window: Option<&WindowInfo>,
    size: ScreenSize,
    thumb: &RgbImage,
) -> usize {
    history
        .iter()
        .filter(|previous| {
            previous.button == button
                && previous.count == count
                && previous.window == window.cloned()
                && previous.size == size
                && point_distance(previous.at, at) <= REPEAT_RADIUS
                && target_words_match(&previous.words, words)
                && changed_fraction(&previous.thumb, thumb) <= REPEAT_FRAME_MAX_DIFF
        })
        .count()
}

fn point_distance(a: NormPoint, b: NormPoint) -> f64 {
    ((a.x - b.x).powi(2) + (a.y - b.y).powi(2)).sqrt()
}

/// The one sentence a repeated click adds to its turn's ledger line.
fn repeat_note(count: usize) -> String {
    format!(
        "Done {count} times now from the same screen. Do not just repeat it: \
         check where its result would show, or try another way."
    )
}

#[cfg(test)]
mod tests {
    use super::{Repetition, repeat_note, repeated_clicks, target_words, target_words_match};
    use agent_types::{MouseButton, NormPoint, ScreenSize, WindowInfo};
    use image::{Rgb, RgbImage};

    fn window(title: &str) -> Option<WindowInfo> {
        Some(WindowInfo {
            title: title.into(),
            class: "test".into(),
        })
    }

    fn size() -> ScreenSize {
        ScreenSize {
            width: 1280,
            height: 800,
        }
    }

    /// A plain thumbnail standing in for a stored screen: one colour, so
    /// two of the same colour are the same screen and two different
    /// colours are not.
    fn thumb(value: u8) -> RgbImage {
        let mut image = RgbImage::new(4, 4);
        for pixel in image.pixels_mut() {
            *pixel = Rgb([value, value, value]);
        }
        image
    }

    fn repetition(at: (f64, f64), target: &str) -> Repetition {
        repetition_with_thumb(at, target, thumb(128))
    }

    fn repetition_with_thumb(at: (f64, f64), target: &str, thumb: RgbImage) -> Repetition {
        Repetition {
            at: NormPoint::new(at.0, at.1),
            button: MouseButton::Left,
            count: 1,
            words: target_words(target),
            window: window("one"),
            size: size(),
            thumb,
        }
    }

    fn click_at(history: &[Repetition], at: (f64, f64), target: &str) -> usize {
        repeated_clicks(
            history,
            NormPoint::new(at.0, at.1),
            MouseButton::Left,
            1,
            &target_words(target),
            window("one").as_ref(),
            size(),
            &thumb(128),
        )
    }

    fn count_with(history: &[Repetition], current: &RgbImage) -> usize {
        repeated_clicks(
            history,
            NormPoint::new(0.4, 0.5),
            MouseButton::Left,
            1,
            &target_words("Add to list"),
            window("one").as_ref(),
            size(),
            current,
        )
    }

    #[test]
    fn target_words_drop_punctuation_case_and_small_words() {
        assert_eq!(target_words("Add to list"), vec!["add", "list"]);
        assert_eq!(target_words("The Reply Button!"), vec!["reply", "button"]);
        // Digits stay: they tell two rows apart.
        assert_eq!(target_words("row 2 menu"), vec!["row", "2", "menu"]);
        assert!(target_words("").is_empty());
    }

    #[test]
    fn target_words_match_a_name_that_only_added_or_dropped_words() {
        let short = target_words("Add to list");
        assert!(target_words_match(
            &short,
            &target_words("Add to list menu item")
        ));
        assert!(target_words_match(
            &target_words("Add to list menu item"),
            &short
        ));
        // A different element on the same kind of menu keeps a word of its
        // own, so it does not match.
        assert!(!target_words_match(
            &short,
            &target_words("Remove from list")
        ));
        assert!(!target_words_match(
            &short,
            &target_words("Add to favorites")
        ));
        // Nor do two names that only share small words.
        assert!(!target_words_match(
            &target_words("menu button"),
            &target_words("back arrow")
        ));
        // An empty name never matches anything.
        assert!(!target_words_match(&target_words(""), &short));
        assert!(!target_words_match(&short, &target_words("")));
    }

    #[test]
    fn a_repeat_needs_the_same_spot_kind_window_and_size() {
        let history = vec![repetition((0.4, 0.5), "Add to list")];
        // The same spot within the radius, a longer name, the same window
        // and size: a repeat.
        assert_eq!(
            click_at(&history, (0.405, 0.505), "Add to list menu item"),
            1
        );
        assert_eq!(click_at(&history, (0.4, 0.5), "Add to list"), 1);
        assert_eq!(click_at(&history, (0.42, 0.5), "Add to list"), 1);
        // A different spot, like the row below or above.
        assert_eq!(click_at(&history, (0.4, 0.6), "Add to list"), 0);
        assert_eq!(click_at(&history, (0.3, 0.5), "Add to list"), 0);
        // Beyond the radius does not count.
        assert_eq!(click_at(&history, (0.45, 0.5), "Add to list"), 0);
        // A different button or click count is a different action.
        assert_eq!(
            repeated_clicks(
                &history,
                NormPoint::new(0.4, 0.5),
                MouseButton::Right,
                1,
                &target_words("Add to list"),
                window("one").as_ref(),
                size(),
                &thumb(128),
            ),
            0
        );
        assert_eq!(
            repeated_clicks(
                &history,
                NormPoint::new(0.4, 0.5),
                MouseButton::Left,
                2,
                &target_words("Add to list"),
                window("one").as_ref(),
                size(),
                &thumb(128),
            ),
            0
        );
        // A different window or screen size is not the same place.
        assert_eq!(
            repeated_clicks(
                &history,
                NormPoint::new(0.4, 0.5),
                MouseButton::Left,
                1,
                &target_words("Add to list"),
                window("two").as_ref(),
                size(),
                &thumb(128),
            ),
            0
        );
        assert_eq!(
            repeated_clicks(
                &history,
                NormPoint::new(0.4, 0.5),
                MouseButton::Left,
                1,
                &target_words("Add to list"),
                window("one").as_ref(),
                ScreenSize {
                    width: 1920,
                    height: 1080
                },
                &thumb(128),
            ),
            0
        );
        // A different element at the same spot does not match.
        assert_eq!(click_at(&history, (0.4, 0.5), "Sort button"), 0);
    }

    #[test]
    fn every_match_counts() {
        let history = vec![
            repetition((0.4, 0.5), "Add to list"),
            repetition((0.401, 0.5), "Add to list menu item"),
        ];
        assert_eq!(click_at(&history, (0.4, 0.5), "Add to list"), 2);
    }

    /// A repeat also needs the two screens to look nearly the same: the
    /// same menu reopened exactly is a repeat, the same menu used for a
    /// different row (its text differs) is not, and a small moving part
    /// (a badge or a clock) stays inside the allowance either way.
    #[test]
    fn a_repeat_needs_nearly_the_same_screen() {
        // 128x128 gives 256 comparison blocks, so one changed block is
        // 0.0039 and the 0.01 allowance holds two blocks but not three.
        let mut base = RgbImage::new(128, 128);
        for pixel in base.pixels_mut() {
            *pixel = Rgb([128, 128, 128]);
        }
        let with_blocks = |count: u32| {
            let mut image = base.clone();
            for index in 0..count {
                let x = (index % 16) * 8;
                let y = (index / 16) * 8;
                for dy in 0..8 {
                    for dx in 0..8 {
                        image.put_pixel(x + dx, y + dy, Rgb([255, 255, 255]));
                    }
                }
            }
            image
        };
        let history = vec![repetition_with_thumb(
            (0.4, 0.5),
            "Add to list",
            base.clone(),
        )];
        // The same screen: a repeat.
        assert_eq!(count_with(&history, &base), 1);
        // A small moving part, one block of 256: inside the allowance.
        assert_eq!(count_with(&history, &with_blocks(1)), 1);
        assert_eq!(count_with(&history, &with_blocks(2)), 1);
        // Three blocks is more than the allowance: the scene changed.
        assert_eq!(count_with(&history, &with_blocks(3)), 0);
        // A wholly different screen: not a repeat.
        let different = RgbImage::from_pixel(128, 128, Rgb([255, 255, 255]));
        assert_eq!(count_with(&history, &different), 0);
    }

    #[test]
    fn the_repeat_sentence_names_the_count() {
        assert_eq!(
            repeat_note(2),
            "Done 2 times now from the same screen. Do not just repeat it: \
             check where its result would show, or try another way."
        );
        assert!(repeat_note(5).starts_with("Done 5 times now "));
    }
}
