//! The type-at-cursor safety net: a replace-fill that follows directly on a
//! selection types over it instead of selecting everything.
//!
//! In a real editor the agent selects a line (click, Home, Shift+End) and
//! then types the corrected line. A `Fill` with `replace` would click the
//! target first — losing the selection — and press select-all, so the whole
//! document gets replaced by one line. This module recognises that the last
//! action already made a selection and turns the fill into [`Action::Type`],
//! which types where the cursor is. It runs only when `[engine]
//! type_at_cursor` is on; with the option off the fill runs as before.

use agent_types::{Action, Key, Modifier, NormPoint};

use crate::policy::LastAction;

/// The reason the escalation trace carries when a fill keeps a selection.
pub(super) const KEPT_SELECTION: &str = "kept_selection";

/// How close, as a fraction of the screen height, the fill's point must be to
/// a double or triple click's point for that click to count as the selection
/// the fill types over. Five percent of the screen height.
const SELECTION_NEAR: f64 = 0.05;

/// Whether the last action selected something a replace-fill should type
/// over: a key press whose combo holds Shift (like shift+end), or a double or
/// triple click near the fill's point. A key press has no point, so its
/// selection is wherever the cursor is and the proximity check does not apply.
fn selection_before(last: Option<&LastAction>, fill_at: NormPoint) -> bool {
    let Some(last) = last else {
        return false;
    };
    match &last.action {
        // Only keys that move the cursor select text when Shift is held.
        // Shift+Tab goes to another field and Ctrl+Shift+N opens a window.
        Action::Press { combo } => {
            combo.modifiers.contains(&Modifier::Shift)
                && matches!(
                    combo.key,
                    Key::Home | Key::End | Key::Left | Key::Right | Key::Up | Key::Down
                )
        }
        Action::Click { count, at, .. } => {
            (*count == 2 || *count == 3) && (fill_at.y - at.y).abs() <= SELECTION_NEAR
        }
        _ => false,
    }
}

/// The type-at-cursor safety net. Returns `Some` when the action is a
/// replace-fill that follows a selection and should type over it: the fill
/// becomes [`Action::Type`], which types where the cursor is instead of
/// clicking and selecting everything. A submitting fill is left alone, since
/// `Action::Type` cannot press Enter and the fill must not silently lose it.
#[must_use]
pub(super) fn kept_selection_action(action: &Action, last: Option<&LastAction>) -> Option<Action> {
    let Action::Fill {
        at,
        text,
        replace,
        submit,
        ..
    } = action
    else {
        return None;
    };
    if !replace || *submit {
        return None;
    }
    if !selection_before(last, *at) {
        return None;
    }
    Some(Action::Type { text: text.clone() })
}

#[cfg(test)]
mod tests {
    use agent_types::{MouseButton, NormPoint};

    use super::*;

    fn last(action: Action) -> LastAction {
        LastAction::new(action, "field", 0.0)
    }

    fn fill(at: NormPoint, replace: bool, submit: bool) -> Action {
        Action::Fill {
            at,
            text: "corrected line".into(),
            replace,
            submit,
        }
    }

    fn shift_press() -> Action {
        Action::Press {
            combo: "shift+end".parse().unwrap(),
        }
    }

    fn click(count: u8, at: NormPoint) -> Action {
        Action::Click {
            at,
            button: MouseButton::Left,
            count,
        }
    }

    #[test]
    fn a_shift_press_before_a_replace_fill_types_over_the_selection() {
        let out = kept_selection_action(
            &fill(NormPoint::new(0.5, 0.5), true, false),
            Some(&last(shift_press())),
        );
        assert!(matches!(out, Some(Action::Type { .. })));
    }

    #[test]
    fn a_double_click_near_the_fill_types_over_it() {
        let out = kept_selection_action(
            &fill(NormPoint::new(0.5, 0.52), true, false),
            Some(&last(click(2, NormPoint::new(0.5, 0.5)))),
        );
        assert!(matches!(out, Some(Action::Type { .. })));
    }

    #[test]
    fn a_distant_click_does_not_count() {
        let out = kept_selection_action(
            &fill(NormPoint::new(0.5, 0.9), true, false),
            Some(&last(click(2, NormPoint::new(0.5, 0.5)))),
        );
        assert_eq!(out, None);
    }

    #[test]
    fn a_single_click_and_a_plain_press_do_not_count() {
        assert_eq!(
            kept_selection_action(
                &fill(NormPoint::new(0.5, 0.5), true, false),
                Some(&last(click(1, NormPoint::new(0.5, 0.5))))
            ),
            None
        );
        let plain = Action::Press {
            combo: "home".parse().unwrap(),
        };
        assert_eq!(
            kept_selection_action(
                &fill(NormPoint::new(0.5, 0.5), true, false),
                Some(&last(plain))
            ),
            None
        );
    }

    #[test]
    fn shift_with_a_key_that_selects_nothing_does_not_count() {
        for combo in ["shift+tab", "ctrl+shift+n"] {
            let press = Action::Press {
                combo: combo.parse().unwrap(),
            };
            let out = kept_selection_action(
                &fill(NormPoint::new(0.5, 0.5), true, false),
                Some(&last(press)),
            );
            assert_eq!(out, None, "{combo}");
        }
    }

    #[test]
    fn a_submitting_fill_is_left_alone() {
        let out = kept_selection_action(
            &fill(NormPoint::new(0.5, 0.5), true, true),
            Some(&last(shift_press())),
        );
        assert_eq!(out, None);
    }

    #[test]
    fn a_non_replace_fill_is_left_alone() {
        let out = kept_selection_action(
            &fill(NormPoint::new(0.5, 0.5), false, false),
            Some(&last(shift_press())),
        );
        assert_eq!(out, None);
    }

    #[test]
    fn no_last_action_means_no_selection() {
        assert_eq!(
            kept_selection_action(&fill(NormPoint::new(0.5, 0.5), true, false), None),
            None
        );
    }
}
