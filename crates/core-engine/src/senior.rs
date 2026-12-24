//! The senior takes the decisive turns.
//!
//! The planner is a small, fast model, and in recorded runs its failures
//! go through a few moments that code can recognise. The senior is a big,
//! slow model the hosts build from `[engine] senior_model`; this module
//! holds the rules that decide when it takes a turn, as pure functions.
//! [`crate::growing`] only calls them.
//!
//! The senior takes a turn INSTEAD of the planner, before anyone else is
//! asked, when a new user correction arrived with the turn (`Correction`)
//! or the last action left the screen unchanged (`Unchanged`). Otherwise
//! the planner is asked as today, and its answer is thrown away — the
//! senior is asked when the answer ends the run or asks the user (`End`),
//! is a risky step (`Risky`), or repeats one of the last steps of the
//! policy (`Repeat`). Every senior call carries a fresh request — the one
//! the policy sends when it starts its conversation again: system prompt,
//! goal zone, history and one picture — and never the growing conversation:
//! the senior has none of it in its cache, so a request without it is a
//! fast call. The done check asks the senior on the fresh request too,
//! when the senior's answer is the one that stands. A failed senior call
//! traces `Error` in addition, and the planner's answer stands when there
//! is one; the run fails only when both fail. In an instead-of turn the
//! planner is then asked with its normal request.
//!
//! Every reason the senior traces starts with `senior (`, and the bench
//! counts all of them towards the escalation score: unlike the aim,
//! recipe hint and done-check records, each one is an escalation to
//! another model.

use agent_types::Action;

use crate::{policy::LastAction, policy::Step, policy::action_point, safety};

/// Why the senior takes a turn. One per turn the senior takes; the trace
/// carries it as `senior (correction|unchanged|end|risky|repeat|error)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Reason {
    /// A new user correction arrived with this turn.
    Correction,
    /// The last action left the screen unchanged.
    Unchanged,
    /// The planner's answer ended the run or asked the user.
    End,
    /// The planner's step is risky, by the model's own mark or by
    /// [`safety::is_risky`].
    Risky,
    /// The planner's step repeats one of the last [`REPEAT_MEMORY`] steps
    /// of the policy.
    Repeat,
}

impl Reason {
    /// The lower-case word the trace reason carries.
    fn as_str(self) -> &'static str {
        match self {
            Self::Correction => "correction",
            Self::Unchanged => "unchanged",
            Self::End => "end",
            Self::Risky => "risky",
            Self::Repeat => "repeat",
        }
    }
}

/// The trace reason of a turn the senior takes, e.g. `senior (correction)`.
#[must_use]
pub(crate) fn escalation_reason(reason: Reason) -> String {
    format!("senior ({})", reason.as_str())
}

/// The reason recorded when a senior call fails, in addition to the reason
/// that made the senior take the turn. The planner's answer stands when
/// there is one; the run fails only when both fail.
#[must_use]
pub(crate) fn error_reason() -> String {
    "senior (error)".to_owned()
}

/// The fraction at or below which the engine writes "Screen unchanged."
/// into the history: the `SMALL_CHANGE_FRACTION` of `engine/progress.rs`.
/// The policy only sees the fraction of the last action, not the per-action
/// visual change the engine also measures, so a fraction at or below this
/// is the signal the policy has that the screen stands still.
const UNCHANGED_FRACTION: f64 = 0.00005;

/// The rules of the turn that comes INSTEAD of the planner: the senior is
/// asked before anyone else is asked when a new user correction arrived
/// with this turn, or when the last action left the screen unchanged.
/// `None` when the planner drives, as it does with the option off.
#[must_use]
pub(crate) fn before_planner(correction: bool, last: Option<&LastAction>) -> Option<Reason> {
    if correction {
        return Some(Reason::Correction);
    }
    last.is_some_and(screen_unchanged)
        .then_some(Reason::Unchanged)
}

/// Whether the last action left the screen unchanged: the same fraction
/// threshold the engine's "Screen unchanged." wording uses.
fn screen_unchanged(last: &LastAction) -> bool {
    last.changed <= UNCHANGED_FRACTION
}

/// The rules of the turn where the planner was asked first: its answer is
/// thrown away and the senior is asked with exactly the same request when
/// the answer ends the run or asks the user, is a risky step, or repeats
/// one of the last [`REPEAT_MEMORY`] steps of the policy. The senior's
/// answer is final, also when it says the same. `None` when the planner's
/// answer stands.
#[must_use]
pub(crate) fn after_planner(step: &Step, history: &[Step]) -> Option<Reason> {
    match step {
        Step::Done { .. } | Step::AskUser { .. } => Some(Reason::End),
        Step::Act {
            action,
            target,
            risk,
            ..
        } => {
            if *risk || safety::is_risky(target, action) {
                Some(Reason::Risky)
            } else if repeats(history, action, target) {
                Some(Reason::Repeat)
            } else {
                None
            }
        }
    }
}

/// The number of recent steps the repeat rule looks back over: a repeat
/// after more steps than this does not count.
pub(crate) const REPEAT_MEMORY: usize = 4;

/// The point tolerance of the repeat rule, the same one the `circles`
/// module uses: two points are the same point within this fraction of the
/// screen of each other.
pub(crate) const POINT_TOLERANCE: f64 = 0.02;

/// Whether a step repeats one of the recent steps: the same action kind on
/// the same target, compared without upper case, or within
/// [`POINT_TOLERANCE`] of the same point. Scrolls and waits are left out
/// on both sides — some things need doing twice, and a wait changes
/// nothing on purpose.
fn repeats(history: &[Step], action: &Action, target: &str) -> bool {
    if matches!(action, Action::Scroll { .. } | Action::Wait { .. }) {
        return false;
    }
    history.iter().any(|previous| match previous {
        Step::Act {
            action: past,
            target: past_target,
            ..
        } => {
            same_kind(past, action)
                && (same_target(past_target, target) || points_close(past, action))
        }
        // Done and AskUser end the run; they never repeat.
        _ => false,
    })
}

/// Whether two actions are the same kind of action. The repeat rule reads
/// the kind from the action variant alone: a click repeats a click, whatever
/// the point, button, count or text. A press only repeats a press of the
/// same keys: ctrl+a and then Enter on one field are two different steps.
fn same_kind(left: &Action, right: &Action) -> bool {
    if let (Action::Press { combo: past }, Action::Press { combo }) = (left, right) {
        return past == combo;
    }
    matches!(
        (left, right),
        (Action::Click { .. }, Action::Click { .. })
            | (Action::Hover { .. }, Action::Hover { .. })
            | (Action::Type { .. }, Action::Type { .. })
            | (Action::Fill { .. }, Action::Fill { .. })
    )
}

/// Whether two targets are the same target, compared without upper case.
fn same_target(left: &str, right: &str) -> bool {
    left.to_lowercase() == right.to_lowercase()
}

/// Whether two actions aim at the same point: both carry a point and the
/// two points are within [`POINT_TOLERANCE`] of each other.
fn points_close(left: &Action, right: &Action) -> bool {
    match (action_point(left), action_point(right)) {
        (Some(left), Some(right)) => {
            let dx = left.x - right.x;
            let dy = left.y - right.y;
            (dx * dx + dy * dy).sqrt() <= POINT_TOLERANCE
        }
        // An action without a point — a type or a press — has no point to
        // repeat; the target text alone decides it.
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use agent_types::{KeyCombo, MouseButton, NormPoint};

    use super::*;

    fn click(at: NormPoint, target: &str) -> Step {
        Step::Act {
            action: Action::Click {
                at,
                button: MouseButton::Left,
                count: 1,
            },
            target: target.into(),
            note: None,
            risk: false,
            why_risky: String::new(),
        }
    }

    fn risky_click(target: &str) -> Step {
        Step::Act {
            action: Action::Click {
                at: NormPoint::new(0.5, 0.5),
                button: MouseButton::Left,
                count: 1,
            },
            target: target.into(),
            note: None,
            risk: true,
            why_risky: "it sends the mail".into(),
        }
    }

    fn scroll(target: &str) -> Step {
        Step::Act {
            action: Action::Scroll {
                at: NormPoint::new(0.5, 0.5),
                dx: 0,
                dy: 5,
            },
            target: target.into(),
            note: None,
            risk: false,
            why_risky: String::new(),
        }
    }

    fn wait() -> Step {
        Step::Act {
            action: Action::Wait { ms: 1000 },
            target: "page".into(),
            note: None,
            risk: false,
            why_risky: String::new(),
        }
    }

    fn last(changed: f64) -> LastAction {
        LastAction::new(
            Action::Click {
                at: NormPoint::new(0.5, 0.5),
                button: MouseButton::Left,
                count: 1,
            },
            "button",
            changed,
        )
    }

    #[test]
    fn a_correction_sends_the_turn_to_the_senior() {
        assert_eq!(before_planner(true, None), Some(Reason::Correction));
        // A correction wins over every other signal.
        assert_eq!(
            before_planner(true, Some(&last(0.0))),
            Some(Reason::Correction)
        );
    }

    #[test]
    fn an_unchanged_screen_sends_the_turn_to_the_senior() {
        assert_eq!(
            before_planner(false, Some(&last(0.0))),
            Some(Reason::Unchanged)
        );
        // The threshold itself reads unchanged, like the wording does.
        assert_eq!(
            before_planner(false, Some(&last(UNCHANGED_FRACTION))),
            Some(Reason::Unchanged)
        );
        // A change above the threshold is a change.
        assert_eq!(before_planner(false, Some(&last(0.5))), None);
        assert_eq!(
            before_planner(false, Some(&last(UNCHANGED_FRACTION * 2.0))),
            None
        );
        // The first turn has no last action; nothing was unchanged.
        assert_eq!(before_planner(false, None), None);
    }

    #[test]
    fn the_end_reason_covers_done_and_ask_user() {
        assert_eq!(
            after_planner(
                &Step::Done {
                    message: "x".into()
                },
                &[]
            ),
            Some(Reason::End)
        );
        assert_eq!(
            after_planner(
                &Step::AskUser {
                    question: "?".into()
                },
                &[]
            ),
            Some(Reason::End)
        );
    }

    #[test]
    fn a_risky_step_goes_to_the_senior() {
        // The model's own mark.
        assert_eq!(
            after_planner(&risky_click("Search"), &[]),
            Some(Reason::Risky)
        );
        // The engine's safety net, without any mark of the model: a click
        // on "Send button" is risky by the words alone.
        assert_eq!(
            after_planner(&click(NormPoint::new(0.5, 0.5), "Send button"), &[]),
            Some(Reason::Risky)
        );
        // A safe target without a mark stays with the planner.
        assert_eq!(
            after_planner(&click(NormPoint::new(0.5, 0.5), "Search field"), &[]),
            None
        );
    }

    #[test]
    fn a_repeated_action_goes_to_the_senior() {
        // The same kind on the same target.
        let history = vec![click(NormPoint::new(0.5, 0.5), "Search field")];
        assert_eq!(
            after_planner(&click(NormPoint::new(0.2, 0.2), "Search field"), &history),
            Some(Reason::Repeat)
        );
        // The target compared without upper case.
        assert_eq!(
            after_planner(&click(NormPoint::new(0.2, 0.2), "SEARCH FIELD"), &history),
            Some(Reason::Repeat)
        );
        // A different target and a different point: no repeat. The target
        // stays safe, so the risk rule cannot be what the assertion reads.
        assert_eq!(
            after_planner(&click(NormPoint::new(0.2, 0.2), "Results row"), &history),
            None
        );
    }

    #[test]
    fn the_same_point_within_the_tolerance_counts_as_a_repeat() {
        let history = vec![click(NormPoint::new(0.5, 0.5), "row")];
        // Within 0.02 of the same point, even on another target.
        assert_eq!(
            after_planner(&click(NormPoint::new(0.51, 0.5), "link"), &history),
            Some(Reason::Repeat)
        );
        // A point well within the tolerance counts, and one well beyond it
        // does not. The boundary itself is inclusive, but a fraction like
        // 0.02 cannot be hit exactly in binary floating point, so the
        // assertions stay on the clear sides.
        let at = |x: f64| Action::Click {
            at: NormPoint::new(x, 0.5),
            button: MouseButton::Left,
            count: 1,
        };
        assert!(points_close(&at(0.5), &at(0.5 + POINT_TOLERANCE / 2.0)));
        assert!(!points_close(&at(0.5), &at(0.5 + POINT_TOLERANCE * 2.0)));
    }

    #[test]
    fn a_repeat_after_more_than_four_steps_does_not_count() {
        // The history holds the last four steps only; an older copy of the
        // action is out of the window.
        let mut history = vec![click(NormPoint::new(0.5, 0.5), "Search field")];
        for n in 0..REPEAT_MEMORY {
            history.push(click(
                NormPoint::new(0.1 * n as f64, 0.1),
                &format!("other {n}"),
            ));
        }
        assert_eq!(history.len(), REPEAT_MEMORY + 1);
        // The copy is the oldest step; the caller's window never holds it.
        let window = &history[history.len() - REPEAT_MEMORY..];
        assert_eq!(window.len(), REPEAT_MEMORY);
        assert_eq!(
            after_planner(&click(NormPoint::new(0.5, 0.5), "Search field"), window),
            None
        );
        // With the copy still in the window, the same proposal counts.
        assert_eq!(
            after_planner(&click(NormPoint::new(0.5, 0.5), "Search field"), &history),
            Some(Reason::Repeat)
        );
    }

    #[test]
    fn scrolls_and_waits_are_left_out() {
        // Scrolling twice does not count, however similar the two are.
        let history = vec![scroll("list")];
        assert_eq!(after_planner(&scroll("list"), &history), None);
        // A wait never repeats, and nothing repeats a wait.
        assert_eq!(after_planner(&wait(), &[wait()]), None);
        // A click is not a repeat of a scroll at the same point.
        assert_eq!(
            after_planner(&click(NormPoint::new(0.5, 0.5), "list"), &history),
            None
        );
    }

    #[test]
    fn a_press_repeats_only_with_the_same_keys_on_the_same_target() {
        let press = |combo: &str| Step::Act {
            action: Action::Press {
                combo: combo.parse::<KeyCombo>().unwrap(),
            },
            target: "search field".into(),
            note: None,
            risk: false,
            why_risky: String::new(),
        };
        let history = vec![press("ctrl+a")];
        assert_eq!(
            after_planner(&press("ctrl+a"), &history),
            Some(Reason::Repeat)
        );
        // Other keys on the same target are the next step, not a repeat.
        assert_eq!(after_planner(&press("ctrl+c"), &history), None);
        // A different target is not a repeat.
        let other = Step::Act {
            action: Action::Press {
                combo: "ctrl+a".parse::<KeyCombo>().unwrap(),
            },
            target: "other field".into(),
            note: None,
            risk: false,
            why_risky: String::new(),
        };
        assert_eq!(after_planner(&other, &history), None);
    }

    #[test]
    fn the_reasons_read_the_way_the_trace_carries_them() {
        assert_eq!(escalation_reason(Reason::Correction), "senior (correction)");
        assert_eq!(escalation_reason(Reason::Unchanged), "senior (unchanged)");
        assert_eq!(escalation_reason(Reason::End), "senior (end)");
        assert_eq!(escalation_reason(Reason::Risky), "senior (risky)");
        assert_eq!(escalation_reason(Reason::Repeat), "senior (repeat)");
        assert_eq!(error_reason(), "senior (error)");
    }
}
