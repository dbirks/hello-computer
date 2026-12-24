//! The short settle wait: when the screen may stop changing enough for the
//! next decision, and which actions never take the short path. Both settle
//! loops — `control::settle` and `head_start::wait::settle_loop` — ask the
//! functions here, so the rule lives in one place and neither loop can
//! drift from the other.

use std::collections::VecDeque;

use agent_types::{Action, Frame, Key};

use crate::screen_diff::changed_fraction;

/// The picture the short wait takes first, in milliseconds after the action.
pub(super) const FIRST_POLL_MS: u64 = 80;
/// The gap between the pictures the short wait takes afterwards.
pub(super) const POLL_MS: u64 = 70;
/// The fraction of the screen that counts as changed; the limit the settle
/// loop has always used.
pub(super) const CHANGE_LIMIT: f64 = 0.002;
/// The wait an unchanged screen gets beyond `settle_ms`. Today's loop ends
/// an unchanged screen here — the fixed wait plus one poll pair — and a
/// slow page must not look like a click that did nothing.
pub(super) const UNCHANGED_FLOOR_MS: u64 = 100;
/// The upper limit of the whole settle wait after an action, as today.
pub(super) const WAIT_LIMIT_MS: u64 = 1500;

/// Whether an action always takes today's full settle loop. A `wait`, an
/// Enter press and a fill that submits can start a page load, and a page
/// load often stands still for a moment before it goes on loading, so
/// these never end the wait on a short pause of the screen.
pub(super) fn full_wait_action(action: &Action) -> bool {
    match action {
        Action::Wait { .. } => true,
        Action::Press { combo } => combo.key == Key::Enter,
        Action::Fill { submit, .. } => *submit,
        _ => false,
    }
}

/// Whether the settle loop may stop after its newest picture.
///
/// * `since_action_ms` — milliseconds since the action ended.
/// * `changed_since_action` — [`changed_fraction`] of the newest picture
///   and the picture before the action.
/// * `newest_pair` — [`changed_fraction`] of the two newest pictures.
/// * `older_pair` — [`changed_fraction`] of the two pictures before the
///   newest pair, or `None` while fewer than three pictures have been
///   taken.
///
/// The wait ends early only when the screen really changed (at least
/// [`CHANGE_LIMIT`] against the picture before the action) and the three
/// newest pictures agree with each other — three, not two, because a page
/// can stand still for a moment before it goes on loading. While nothing
/// has changed, the loop waits at least `settle_ms + UNCHANGED_FLOOR_MS`,
/// which is today's time, and then uses today's rule: two pictures that
/// agree.
pub(super) fn may_stop(
    since_action_ms: u64,
    settle_ms: u64,
    changed_since_action: f64,
    newest_pair: f64,
    older_pair: Option<f64>,
) -> bool {
    let pair_agrees = newest_pair < CHANGE_LIMIT;
    if changed_since_action >= CHANGE_LIMIT {
        match older_pair {
            Some(older) => pair_agrees && older < CHANGE_LIMIT,
            None => false,
        }
    } else {
        since_action_ms >= settle_ms.saturating_add(UNCHANGED_FLOOR_MS) && pair_agrees
    }
}

/// The pictures taken since the action, newest first, and the stop
/// question asked of them. One per settle wait; both loops use it, so the
/// rule and the bookkeeping stay in one place.
#[derive(Default)]
pub(super) struct Settling {
    /// At most the three newest pictures; older ones cannot change the
    /// answer and are dropped.
    pictures: VecDeque<Frame>,
}

impl Settling {
    #[must_use]
    pub(super) fn new() -> Self {
        Self::default()
    }

    /// Remembers one freshly taken picture.
    pub(super) fn push(&mut self, frame: Frame) {
        self.pictures.push_front(frame);
        self.pictures.truncate(3);
    }

    /// The newest picture, which is what the turn records.
    #[must_use]
    pub(super) fn newest(&self) -> Option<&Frame> {
        self.pictures.front()
    }

    /// Whether the wait may stop, judging the pictures taken so far
    /// against the picture from before the action.
    pub(super) fn may_stop(&self, since_action_ms: u64, settle_ms: u64, before: &Frame) -> bool {
        let (Some(newest), Some(middle)) = (self.pictures.front(), self.pictures.get(1)) else {
            return false;
        };
        let older_pair = self
            .pictures
            .get(2)
            .map(|oldest| changed_fraction(&oldest.image, &middle.image));
        may_stop(
            since_action_ms,
            settle_ms,
            changed_fraction(&before.image, &newest.image),
            changed_fraction(&middle.image, &newest.image),
            older_pair,
        )
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use agent_types::KeyCombo;
    use image::{Rgb, RgbImage};

    use super::*;

    fn frame(color: u8) -> Frame {
        let mut image = RgbImage::new(8, 8);
        for pixel in image.pixels_mut() {
            *pixel = Rgb([color, color, color]);
        }
        Frame {
            image: Arc::new(image),
            capture_time: std::time::Duration::ZERO,
        }
    }

    fn combo(key: Key) -> KeyCombo {
        KeyCombo {
            modifiers: Vec::new(),
            key,
        }
    }

    #[test]
    fn only_wait_enter_and_submit_fill_take_the_full_loop() {
        assert!(full_wait_action(&Action::Wait { ms: 10 }));
        assert!(full_wait_action(&Action::Press {
            combo: combo(Key::Enter)
        }));
        assert!(full_wait_action(&Action::Press {
            combo: KeyCombo {
                modifiers: vec![agent_types::Modifier::Ctrl],
                key: Key::Enter,
            }
        }));
        assert!(full_wait_action(&Action::Fill {
            at: agent_types::NormPoint::new(0.5, 0.5),
            text: "x".into(),
            replace: false,
            submit: true,
        }));
        assert!(!full_wait_action(&Action::Press {
            combo: combo(Key::Tab)
        }));
        assert!(!full_wait_action(&Action::Fill {
            at: agent_types::NormPoint::new(0.5, 0.5),
            text: "x".into(),
            replace: false,
            submit: false,
        }));
        assert!(!full_wait_action(&Action::Click {
            at: agent_types::NormPoint::new(0.5, 0.5),
            button: agent_types::MouseButton::Left,
            count: 1,
        }));
        assert!(!full_wait_action(&Action::Type { text: "x".into() }));
        assert!(!full_wait_action(&Action::Hover {
            at: agent_types::NormPoint::new(0.5, 0.5)
        }));
        assert!(!full_wait_action(&Action::Scroll {
            at: agent_types::NormPoint::new(0.5, 0.5),
            dx: 0,
            dy: 1,
        }));
    }

    #[test]
    fn a_changed_screen_stops_on_three_agreeing_pictures() {
        // Changed, newest pair agrees, and the older pair agrees too.
        assert!(may_stop(220, 350, 1.0, 0.0, Some(0.0)));
        // Changed, newest pair agrees, but the one before it differs: the
        // page stood still for a moment and went on loading.
        assert!(!may_stop(220, 350, 1.0, 0.0, Some(1.0)));
        // Changed, newest pair still differs: keep waiting.
        assert!(!may_stop(220, 350, 1.0, 1.0, Some(0.0)));
        // Changed, but fewer than three pictures so far.
        assert!(!may_stop(150, 350, 1.0, 0.0, None));
        // The exact limit counts as changed, and as agreeing under it.
        assert!(may_stop(
            220,
            350,
            CHANGE_LIMIT,
            CHANGE_LIMIT / 2.0,
            Some(0.0)
        ));
        assert!(!may_stop(220, 350, CHANGE_LIMIT, CHANGE_LIMIT, Some(0.0)));
    }

    #[test]
    fn an_unchanged_screen_waits_for_todays_time_then_uses_todays_rule() {
        // Nothing changed yet and today's time has not passed: no stop,
        // even when the pictures agree.
        assert!(!may_stop(430, 350, 0.0, 0.0, Some(0.0)));
        assert!(!may_stop(449, 350, 0.0, 0.0, None));
        // Today's time has passed and two pictures agree: stop.
        assert!(may_stop(450, 350, 0.0, 0.0, None));
        assert!(may_stop(500, 350, 0.0, 0.0, Some(0.0)));
        // Today's time has passed but the pictures disagree: keep waiting.
        assert!(!may_stop(500, 350, 0.0, 1.0, Some(0.0)));
    }

    #[test]
    fn settling_judges_the_last_three_pictures_only() {
        let before = frame(0);
        let mut settling = Settling::new();
        settling.push(frame(255));
        // One picture: never enough to stop on.
        assert!(!settling.may_stop(1000, 350, &before));
        settling.push(frame(255));
        // Two agreeing pictures of a changed screen: not yet — three
        // agreeing pictures are needed, and the third is not taken.
        assert!(!settling.may_stop(1000, 350, &before));
        settling.push(frame(255));
        // Three agreeing pictures of a changed screen: stop.
        assert!(settling.may_stop(1000, 350, &before));
        // A fourth picture that differs again drops the agreement.
        settling.push(frame(128));
        assert!(!settling.may_stop(1000, 350, &before));
    }

    #[test]
    fn settling_keeps_at_most_three_pictures() {
        let mut settling = Settling::new();
        for _ in 0..10 {
            settling.push(frame(255));
        }
        assert_eq!(settling.pictures.len(), 3);
    }
}
