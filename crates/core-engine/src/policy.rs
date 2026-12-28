//! The policy boundary used by the engine.

use std::{collections::BTreeMap, sync::Arc};

use agent_types::{Action, Effort, Frame, ModelError, NormPoint, Recorder, WindowInfo};
use async_trait::async_trait;
use image::RgbImage;

use crate::{ledger::Ledger, safety};

/// The screen just before the last step of a saved recipe, handed over when
/// the recipe ends and another policy takes the turns. The replay policy
/// builds it; the inner policy of a replay run shows it once, so its first
/// request after the handover knows what the last recipe step ran on.
#[derive(Debug)]
pub struct Handover {
    /// The picture the last recipe step was decided on.
    pub before: Arc<RgbImage>,
}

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
#[derive(Debug, Clone)]
pub struct StepContext<'a> {
    pub goal: &'a str,
    pub ledger: &'a Ledger,
    pub frame: &'a Frame,
    pub window: Option<&'a WindowInfo>,
    /// The turns already taken in this run; the decision being made is the
    /// next turn. The policies show it in the volatile tail as the turn
    /// line, never in the system prompt or the ledger.
    pub tick: u32,
    pub last: Option<&'a LastAction>,
    pub effort: Effort,
    /// The run's turn limit, when one is set. Without a limit the policies
    /// show no turn line.
    pub turn_limit: Option<u32>,
}

/// A decision made by a policy.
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
    },
    Done {
        message: String,
    },
    AskUser {
        question: String,
    },
    /// The planner calls a saved stretch of steps by name: `name` is the
    /// tool's name, `values` the planner's answers for the tool's values,
    /// one entry per value. Only the replay policy understands it; it
    /// fills the steps and runs them as a recipe. Every other policy
    /// answers `use_tool` as an error of the model's answer, because the
    /// answer schema offers the action only with a tool library.
    UseTool {
        name: String,
        values: BTreeMap<String, String>,
    },
}

#[async_trait]
pub trait Policy: Send {
    fn name(&self) -> &str;
    fn system_prompt(&self) -> &str;

    /// The saved picture of the recipe step the policy would carry out
    /// next, when it knows one. The engine ends the post-action wait as
    /// soon as that button is on a screen that changed against the one
    /// before the action. The default answers None; the replay policy is
    /// the one that holds the pictures of its steps.
    fn expected_next(&self) -> Option<crate::replay::picture::StepPicture> {
        None
    }

    async fn next_step(
        &mut self,
        ctx: StepContext<'_>,
        recorder: &dyn Recorder,
    ) -> Result<Step, ModelError>;

    async fn summarize(&mut self, lines: &[String]) -> Result<String, ModelError>;

    /// The engine returned a step but did not carry it out: the
    /// confirmation skipped it, or the last look before acting found the
    /// screen had moved. A policy that moved its own state when it proposed
    /// the step can go back here; the turn starts over with a fresh
    /// picture. The default does nothing.
    fn action_not_run(&mut self) {}

    /// The engine refused the step it returned: the recipient check
    /// refused a send on a bare recipient, or the user said no to the
    /// confirmation. Unlike a look-again skip the step is spent: the
    /// policy must not propose it again, and the planner takes the next
    /// turn. The default treats a refusal as a step that did not run, so
    /// a policy that only overrides [`Policy::action_not_run`] still
    /// hears about it.
    fn action_refused(&mut self) {
        self.action_not_run();
    }

    /// The turns before this one came from a saved recipe: `handover.before`
    /// is the screen the recipe's last step was decided on. A policy that
    /// continues a conversation can show it once, in its next request. The
    /// default does nothing; the plain direct policy keeps ignoring it.
    fn handover(&mut self, _handover: Handover) {}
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
/// before anything happens. The developer-tools guard of [`safety::is_devtools`]
/// asks its own fixed question instead, whatever the target is called.
#[must_use]
pub fn confirm_question(action: &Action, target: &str) -> String {
    if safety::is_devtools(action, target) {
        return safety::DEVTOOLS_CONFIRM_QUESTION.to_owned();
    }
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
            // Action::Type is typing without a target: there is no click point
            // and no field to name, the text goes where the cursor is. The
            // ledger line and the planner's "Last action" line both say that.
            format!("typed \"{}\" at the cursor", clip_typed_text(text))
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
/// also change what the policies consider a change. The recipe saver uses
/// the same threshold so saving a run cannot disagree with the engine about
/// whether an action changed anything.
pub(crate) const LAST_ACTION_CHANGED_FRACTION: f64 = 0.001;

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

/// The warning the turn line carries once a run is close to its turn
/// limit. One shared wording on every turn it appears: it tells the agent
/// to finish or to ask the user for what is missing, and nothing else.
const FEW_TURNS_WARNING: &str = "Few turns remain: finish, or ask the user for what is missing.";

/// The one turn line both policies add to the volatile tail: which turn of
/// the run it is, plus the warning once few turns remain. `turns_used` is
/// the number of turns already taken, so the decision being made is turn
/// `turns_used + 1`. Returns `None` when the run has no usable turn
/// limit, and then the line must not appear.
///
/// The warning covers the last max(3, limit / 4 rounded up) turns, so a
/// short run warns on every turn and a long run warns over its whole last
/// quarter, leaving the agent turns to act on it. For a 14-turn run that
/// is turn 11 onward; for a 26-turn run, turn 20 onward; a one-turn run
/// warns on its only turn.
#[must_use]
pub fn turns_line(turns_used: u32, limit: Option<u32>) -> Option<String> {
    let limit = limit.filter(|limit| *limit > 0)?;
    // The engine never calls a policy at or past the limit; the clamp keeps
    // the line sane for any other host that does.
    let turn = turns_used.saturating_add(1).min(limit);
    let mut line = format!("Turn {turn} of {limit}.");
    if few_turns_remain(turn, limit) {
        line.push(' ');
        line.push_str(FEW_TURNS_WARNING);
    }
    Some(line)
}

/// Whether the turn falls in the warning window: the last
/// max(3, limit / 4 rounded up) turns of the run. The `saturating_sub`
/// keeps a limit of one to three turns warning on every turn.
fn few_turns_remain(turn: u32, limit: u32) -> bool {
    let warn_window = limit.div_ceil(4).max(3);
    turn > limit.saturating_sub(warn_window)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_turn_line_is_exact_at_the_start_threshold_and_the_end() {
        // The start of a run: the plain count, no warning.
        assert_eq!(turns_line(0, Some(14)).as_deref(), Some("Turn 1 of 14."));
        // Mid-run stays plain until the threshold.
        assert_eq!(turns_line(4, Some(14)).as_deref(), Some("Turn 5 of 14."));
        assert_eq!(turns_line(9, Some(14)).as_deref(), Some("Turn 10 of 14."));
        // The threshold, and every turn from it on, carries the warning.
        assert_eq!(
            turns_line(10, Some(14)).as_deref(),
            Some("Turn 11 of 14. Few turns remain: finish, or ask the user for what is missing.")
        );
        assert_eq!(
            turns_line(13, Some(14)).as_deref(),
            Some("Turn 14 of 14. Few turns remain: finish, or ask the user for what is missing.")
        );
    }

    #[test]
    fn small_limits_make_sense() {
        // Runs of one to three turns warn on every turn: each turn is
        // within the last three.
        assert_eq!(
            turns_line(0, Some(1)).as_deref(),
            Some("Turn 1 of 1. Few turns remain: finish, or ask the user for what is missing.")
        );
        assert_eq!(
            turns_line(0, Some(2)).as_deref(),
            Some("Turn 1 of 2. Few turns remain: finish, or ask the user for what is missing.")
        );
        assert_eq!(
            turns_line(1, Some(2)).as_deref(),
            Some("Turn 2 of 2. Few turns remain: finish, or ask the user for what is missing.")
        );
        assert_eq!(
            turns_line(0, Some(3)).as_deref(),
            Some("Turn 1 of 3. Few turns remain: finish, or ask the user for what is missing.")
        );
        // Four turns: the window is the last three, so turn 2 onward.
        assert_eq!(turns_line(0, Some(4)).as_deref(), Some("Turn 1 of 4."));
        assert_eq!(
            turns_line(1, Some(4)).as_deref(),
            Some("Turn 2 of 4. Few turns remain: finish, or ask the user for what is missing.")
        );
        assert_eq!(
            turns_line(3, Some(4)).as_deref(),
            Some("Turn 4 of 4. Few turns remain: finish, or ask the user for what is missing.")
        );
    }

    #[test]
    fn a_long_run_warns_over_its_whole_last_quarter() {
        // A 26-turn run has a quarter of seven turns, wider than the
        // minimum three, so it warns from turn 20 and the agent still has
        // turns left to act on the warning.
        assert_eq!(turns_line(18, Some(26)).as_deref(), Some("Turn 19 of 26."));
        assert_eq!(
            turns_line(19, Some(26)).as_deref(),
            Some("Turn 20 of 26. Few turns remain: finish, or ask the user for what is missing.")
        );
        assert_eq!(
            turns_line(25, Some(26)).as_deref(),
            Some("Turn 26 of 26. Few turns remain: finish, or ask the user for what is missing.")
        );
    }

    #[test]
    fn no_limit_means_no_turn_line() {
        assert_eq!(turns_line(0, None), None);
        assert_eq!(turns_line(5, None), None);
        // A zero limit is no usable limit; the engine never reaches a turn
        // with one, and the line must not claim "Turn 1 of 0.".
        assert_eq!(turns_line(0, Some(0)), None);
    }

    #[test]
    fn typed_text_names_the_text_and_says_at_the_cursor() {
        // Action::Type is typing without a target: the line names the text
        // and says it went at the cursor, never a field.
        let action = Action::Type {
            text: "Tin Travel Candle".into(),
        };
        assert_eq!(
            action_phrase(&action, "Search products field"),
            "typed \"Tin Travel Candle\" at the cursor"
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
        assert!(phrase.ends_with("…\" at the cursor"));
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
            "typed \"line one\\nline two\" at the cursor"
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
    fn the_developer_tools_cases_ask_the_fixed_question() {
        for combo in ["f12", "ctrl+shift+i", "ctrl+shift+j"] {
            let press = Action::Press {
                combo: combo.parse().unwrap(),
            };
            assert_eq!(
                confirm_question(&press, "browser window"),
                safety::DEVTOOLS_CONFIRM_QUESTION,
                "{combo}"
            );
        }
        let click = Action::Click {
            at: NormPoint::new(0.5, 0.5),
            button: agent_types::MouseButton::Left,
            count: 1,
        };
        assert_eq!(
            confirm_question(&click, "Developer Tools"),
            safety::DEVTOOLS_CONFIRM_QUESTION
        );
        assert_eq!(
            confirm_question(&click, "Inspect Element"),
            safety::DEVTOOLS_CONFIRM_QUESTION
        );
        // The question is the fixed wording, word for word.
        assert_eq!(
            safety::DEVTOOLS_CONFIRM_QUESTION,
            "Use the browser's developer tools? They can read and change everything on the page."
        );
    }

    #[test]
    fn ordinary_risky_actions_keep_their_old_questions() {
        let click = Action::Click {
            at: NormPoint::new(0.5, 0.5),
            button: agent_types::MouseButton::Left,
            count: 1,
        };
        // "Console" in a game shop is not a developer-tools case.
        assert_eq!(
            confirm_question(&click, "Console table"),
            "Confirm click \"Console table\"?"
        );
        assert_eq!(
            confirm_question(&click, "Send button"),
            "Confirm click \"Send button\"?"
        );
        let press = Action::Press {
            combo: "ctrl+c".parse().unwrap(),
        };
        // ctrl+c is not a developer-tools combo; with a safe target it is
        // not risky at all, and the generic wording stays as it was.
        assert_eq!(
            confirm_question(&press, "Copy button"),
            "Confirm key \"Copy button\"?"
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
            "Last action: typed \"hello\" at the cursor. Screen changed: yes (0.002)."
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
