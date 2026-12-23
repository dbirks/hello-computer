//! The policy boundary used by the engine.

use agent_types::{Action, Effort, Frame, ModelError, NormPoint, Recorder, WindowInfo};
use async_trait::async_trait;

use crate::ledger::Ledger;

/// The previous action and the amount of the screen it changed.
#[derive(Debug, Clone, PartialEq)]
pub struct LastAction {
    pub action: Action,
    pub target: String,
    pub changed: f64,
}

impl LastAction {
    #[must_use]
    pub fn new(action: Action, target: impl Into<String>, changed: f64) -> Self {
        Self {
            action,
            target: target.into(),
            changed,
        }
    }
}

/// Everything a policy needs for one decision. The references deliberately do
/// not include a clock or a run identifier: those would break prompt prefixes.
#[derive(Debug)]
pub struct StepContext<'a> {
    pub goal: &'a str,
    pub ledger: &'a Ledger,
    pub frame: &'a Frame,
    pub window: Option<&'a WindowInfo>,
    pub tick: u32,
    pub last: Option<&'a LastAction>,
    pub effort: Effort,
}

/// A decision made by a policy.
///
/// Every variant carries `left`: which parts of the goal the model says are
/// still not done, in its own words. The parser normalises filler answers
/// such as "none" to empty, so an empty `left` always reads as "nothing is
/// left". The engine ends a `Done` only when it is empty; for every other
/// step the text goes into the trace, never the ledger.
#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    Act {
        action: Action,
        target: String,
        note: Option<String>,
        risk: bool,
        /// The model's own sentence about what a risky action will do, with
        /// the recipient, amount or item. Empty when the model gave none or
        /// did not mark the action risky. It is a claim, not a fact: the
        /// engine shows it after its own action and target, on one line,
        /// cut short, so it can inform the confirmation but never replace
        /// the engine's wording.
        why_risky: String,
        /// Which parts of the goal are still not done. Empty when the model
        /// says everything is done, or its answer carries no such field.
        left: String,
    },
    Done {
        message: String,
        /// Not empty: the model says the goal is not done, so the engine
        /// writes it to the ledger and asks again instead of ending the run.
        left: String,
    },
    AskUser {
        question: String,
        /// Which parts of the goal are still not done; see [`Step::Act`].
        left: String,
    },
}

#[async_trait]
pub trait Policy: Send {
    fn name(&self) -> &str;
    fn system_prompt(&self) -> &str;

    async fn next_step(
        &mut self,
        ctx: StepContext<'_>,
        recorder: &dyn Recorder,
    ) -> Result<Step, ModelError>;

    async fn summarize(&mut self, lines: &[String]) -> Result<String, ModelError>;
}

/// A short human-readable action name for prompts, banners and ledger lines.
#[must_use]
pub fn action_label(action: &Action) -> String {
    match action {
        Action::Click { button, count, .. } => match (button, count) {
            (agent_types::MouseButton::Left, 2) => "double click".into(),
            (agent_types::MouseButton::Right, _) => "right click".into(),
            _ => "click".into(),
        },
        Action::Hover { .. } => "hover".into(),
        Action::Type { .. } => "type".into(),
        Action::Fill { .. } => "fill".into(),
        Action::Press { .. } => "key".into(),
        Action::Scroll { dy, .. } => {
            if *dy < 0 {
                "scroll up".into()
            } else {
                "scroll down".into()
            }
        }
        Action::Wait { .. } => "wait".into(),
    }
}

/// The point associated with an action, when it has one.
#[must_use]
pub fn action_point(action: &Action) -> Option<NormPoint> {
    match action {
        Action::Click { at, .. } | Action::Hover { at } | Action::Scroll { at, .. } => Some(*at),
        Action::Fill { at, .. } => Some(*at),
        Action::Type { .. } | Action::Press { .. } | Action::Wait { .. } => None,
    }
}

/// The question asked before a risky action runs. A risky fill shows the
/// text it would type: the user confirms the whole action, click and all,
/// before anything happens.
#[must_use]
pub fn confirm_question(action: &Action, target: &str) -> String {
    match action {
        Action::Fill {
            text,
            replace,
            submit,
            ..
        } => {
            if text.is_empty() && *replace {
                // The engine clears the field with a BackSpace; say that,
                // not "filled ... with \"\"", so the planner knows the
                // field is now empty.
                let mut question = format!("Confirm clearing \"{target}\"");
                if *submit {
                    question.push_str(" and pressing Enter");
                }
                question.push('?');
                question
            } else {
                let mut question = format!(
                    "Confirm filling \"{target}\" with \"{}\"",
                    clip_typed_text(text)
                );
                if *replace {
                    question.push_str(", replacing the old text");
                }
                if *submit {
                    if *replace {
                        question.push_str(", and pressing Enter");
                    } else {
                        question.push_str(" and pressing Enter");
                    }
                }
                question.push('?');
                question
            }
        }
        _ => format!("Confirm {} \"{}\"?", action_label(action), target),
    }
}

/// Typed text is cut at 80 characters with an ellipsis so one ledger line
/// stays short; newlines are shown as `\n` because a ledger fact is one line.
const TYPED_TEXT_LIMIT: usize = 80;

/// One shared wording for what an action did, used by the ledger lines and
/// by both policies' "Last action" line. The engine knows the typed text,
/// the pressed combination and the scroll amount; lines that hid them
/// (`Did: type "search field"`) left the planner unable to tell whether its
/// action worked, so it repeated the same failing action.
#[must_use]
pub fn action_phrase(action: &Action, target: &str) -> String {
    match action {
        Action::Type { text } => {
            format!("typed \"{}\" in \"{target}\"", clip_typed_text(text))
        }
        Action::Fill {
            text,
            replace,
            submit,
            ..
        } => {
            if text.is_empty() && *replace {
                // The engine clears the field with a BackSpace; say that,
                // not "filled ... with \"\"", so the planner knows the
                // field is now empty.
                let mut phrase = format!("cleared \"{target}\"");
                if *submit {
                    phrase.push_str(" and pressed Enter");
                }
                phrase
            } else {
                let mut phrase = format!("filled \"{target}\" with \"{}\"", clip_typed_text(text));
                if *replace {
                    phrase.push_str(", replacing the old text");
                }
                if *submit {
                    if *replace {
                        phrase.push_str(", and pressed Enter");
                    } else {
                        phrase.push_str(" and pressed Enter");
                    }
                }
                phrase
            }
        }
        Action::Press { combo } => format!("pressed {combo} in \"{target}\""),
        Action::Scroll { dx, dy, .. } => {
            // Describe the axis that moved and how many notches. Both
            // policies only emit vertical scrolls of five notches.
            let (direction, amount) = if *dy != 0 {
                (if *dy < 0 { "up" } else { "down" }, dy.unsigned_abs())
            } else {
                (if *dx < 0 { "left" } else { "right" }, dx.unsigned_abs())
            };
            format!("scrolled {direction} {amount} in \"{target}\"")
        }
        // Clicks, double clicks, right clicks, hovers and waits keep the old
        // shape: the action name and the target.
        _ => format!("{} \"{}\"", action_label(action), target),
    }
}

fn clip_typed_text(text: &str) -> String {
    let clipped: String = text.chars().take(TYPED_TEXT_LIMIT).collect();
    let escaped = clipped.replace('\r', "\\r").replace('\n', "\\n");
    if text.chars().count() > TYPED_TEXT_LIMIT {
        format!("{escaped}…")
    } else {
        escaped
    }
}

/// The fraction at or above which the "Last action" line reports the screen
/// as changed. Kept at the engine's old 0.001: the wording change must not
/// also change what the policies consider a change.
const LAST_ACTION_CHANGED_FRACTION: f64 = 0.001;

/// Whether the last action changed the screen enough to count as a change.
/// Shared so the wording and the split policy's follow-up gate cannot
/// disagree about what counts as a change.
#[must_use]
pub fn last_action_changed(last: &LastAction) -> bool {
    last.changed >= LAST_ACTION_CHANGED_FRACTION
}

/// The "Last action" line both policies send to the model. One shared
/// function so the wording cannot drift between them.
#[must_use]
pub fn last_action_line(last: Option<&LastAction>) -> String {
    let Some(last) = last else {
        return "Last action: none. Screen changed: not applicable.".to_owned();
    };
    let changed = if last_action_changed(last) {
        "yes"
    } else {
        "no"
    };
    format!(
        "Last action: {}. Screen changed: {changed} ({:.3}).",
        action_phrase(&last.action, &last.target),
        last.changed
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_text_names_the_text_and_the_target() {
        let action = Action::Type {
            text: "Tin Travel Candle".into(),
        };
        assert_eq!(
            action_phrase(&action, "Search products field"),
            "typed \"Tin Travel Candle\" in \"Search products field\""
        );
    }

    #[test]
    fn pressed_combos_name_the_combo() {
        let action = Action::Press {
            combo: "ctrl+a".parse().unwrap(),
        };
        assert_eq!(
            action_phrase(&action, "search input"),
            "pressed ctrl+a in \"search input\""
        );
    }

    #[test]
    fn scrolls_name_the_direction_and_the_amount() {
        let down = Action::Scroll {
            at: NormPoint::new(0.5, 0.5),
            dx: 0,
            dy: 5,
        };
        let up = Action::Scroll {
            at: NormPoint::new(0.5, 0.5),
            dx: 0,
            dy: -5,
        };
        assert_eq!(
            action_phrase(&down, "State dropdown list"),
            "scrolled down 5 in \"State dropdown list\""
        );
        assert_eq!(
            action_phrase(&up, "State dropdown list"),
            "scrolled up 5 in \"State dropdown list\""
        );
    }

    #[test]
    fn clicks_and_hovers_keep_the_old_shape() {
        let click = Action::Click {
            at: NormPoint::new(0.5, 0.5),
            button: agent_types::MouseButton::Left,
            count: 2,
        };
        assert_eq!(
            action_phrase(&click, "Velvet Static row"),
            "double click \"Velvet Static row\""
        );
        let hover = Action::Hover {
            at: NormPoint::new(0.5, 0.5),
        };
        assert_eq!(action_phrase(&hover, "row"), "hover \"row\"");
    }

    #[test]
    fn long_typed_text_is_cut_at_eighty_characters() {
        let text = "a".repeat(100);
        let action = Action::Type { text: text.clone() };
        let phrase = action_phrase(&action, "field");
        assert!(phrase.contains(&"a".repeat(80)));
        assert!(phrase.ends_with("…\" in \"field\""));
        // Exactly 80 characters fit without an ellipsis.
        let exact = Action::Type {
            text: "b".repeat(80),
        };
        assert!(action_phrase(&exact, "field").contains(&"b".repeat(80)));
        assert!(!action_phrase(&exact, "field").contains('…'));
    }

    #[test]
    fn newlines_in_typed_text_stay_one_line() {
        let action = Action::Type {
            text: "line one\nline two".into(),
        };
        assert_eq!(
            action_phrase(&action, "field"),
            "typed \"line one\\nline two\" in \"field\""
        );
    }

    #[test]
    fn fills_name_the_target_the_text_and_the_flags() {
        let full = Action::Fill {
            at: NormPoint::new(0.5, 0.5),
            text: "Copper Hymn".into(),
            replace: true,
            submit: true,
        };
        assert_eq!(
            action_phrase(&full, "Search field"),
            "filled \"Search field\" with \"Copper Hymn\", replacing the old text, and pressed Enter"
        );
        let replace_only = Action::Fill {
            at: NormPoint::new(0.5, 0.5),
            text: "hello".into(),
            replace: true,
            submit: false,
        };
        assert_eq!(
            action_phrase(&replace_only, "field"),
            "filled \"field\" with \"hello\", replacing the old text"
        );
        let submit_only = Action::Fill {
            at: NormPoint::new(0.5, 0.5),
            text: "hello".into(),
            replace: false,
            submit: true,
        };
        assert_eq!(
            action_phrase(&submit_only, "field"),
            "filled \"field\" with \"hello\" and pressed Enter"
        );
        let plain = Action::Fill {
            at: NormPoint::new(0.5, 0.5),
            text: "hello".into(),
            replace: false,
            submit: false,
        };
        assert_eq!(
            action_phrase(&plain, "field"),
            "filled \"field\" with \"hello\""
        );
    }

    #[test]
    fn an_empty_replace_fill_reads_as_cleared() {
        // An empty fill with replace removes the old text with a BackSpace,
        // so the ledger must say "cleared", never "filled ... with \"\"".
        let clear = Action::Fill {
            at: NormPoint::new(0.5, 0.5),
            text: String::new(),
            replace: true,
            submit: false,
        };
        assert_eq!(
            action_phrase(&clear, "Search field"),
            "cleared \"Search field\""
        );
        let clear_submit = Action::Fill {
            at: NormPoint::new(0.5, 0.5),
            text: String::new(),
            replace: true,
            submit: true,
        };
        assert_eq!(
            action_phrase(&clear_submit, "Search field"),
            "cleared \"Search field\" and pressed Enter"
        );
        // Without replace an empty text is not a clear; the parser rejects
        // it, but the wording must still not claim a clear happened.
        let empty = Action::Fill {
            at: NormPoint::new(0.5, 0.5),
            text: String::new(),
            replace: false,
            submit: false,
        };
        assert_eq!(action_phrase(&empty, "field"), "filled \"field\" with \"\"");
    }

    #[test]
    fn a_risky_fill_question_shows_the_text_before_the_click() {
        let fill = Action::Fill {
            at: NormPoint::new(0.5, 0.5),
            text: "Copper Hymn".into(),
            replace: true,
            submit: true,
        };
        assert_eq!(
            confirm_question(&fill, "Search field"),
            "Confirm filling \"Search field\" with \"Copper Hymn\", replacing the old text, and pressing Enter?"
        );
        // A clear-with-submit fill shows what it does to the field, not an
        // empty quoted string.
        let clear = Action::Fill {
            at: NormPoint::new(0.5, 0.5),
            text: String::new(),
            replace: true,
            submit: true,
        };
        assert_eq!(
            confirm_question(&clear, "Search field"),
            "Confirm clearing \"Search field\" and pressing Enter?"
        );
        let click = Action::Click {
            at: NormPoint::new(0.5, 0.5),
            button: agent_types::MouseButton::Left,
            count: 1,
        };
        assert_eq!(
            confirm_question(&click, "Send button"),
            "Confirm click \"Send button\"?"
        );
    }

    #[test]
    fn last_action_line_is_shared_and_keeps_the_fraction() {
        assert_eq!(
            last_action_line(None),
            "Last action: none. Screen changed: not applicable."
        );
        let last = LastAction::new(
            Action::Type {
                text: "hello".into(),
            },
            "field",
            0.002,
        );
        assert_eq!(
            last_action_line(Some(&last)),
            "Last action: typed \"hello\" in \"field\". Screen changed: yes (0.002)."
        );
        let tiny = LastAction::new(
            Action::Press {
                combo: "esc".parse().unwrap(),
            },
            "field",
            0.0004,
        );
        assert_eq!(
            last_action_line(Some(&tiny)),
            "Last action: pressed escape in \"field\". Screen changed: no (0.000)."
        );
    }
}
