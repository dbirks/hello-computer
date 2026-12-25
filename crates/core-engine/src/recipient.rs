//! The bare-recipient check: a send while the recipient field holds a
//! bare name does not run until the planner has had its turns.
//!
//! The state machine is pure and lives in the engine, so it covers every
//! policy. It runs only when `[engine] check_recipient = true` (default
//! off), which the `ENGINE_CHECK_RECIPIENT` environment variable can
//! override. A person's name never appears here: the recipient text is
//! the agent's own, read off the field at run time.
//!
//! The look reasons also live here: when the engine is about to press
//! Enter or Tab on an open name it asks the decider whether a suggestion
//! list is open (see `engine/recipient_look.rs`), and the reasons of
//! that ask carry the [`LOOK_REASON_PREFIX`] below.

use agent_types::{Action, Key, Modifier};

/// The reason the escalation trace carries when a send is refused.
pub const BARE_RECIPIENT: &str = "bare_recipient";

/// Sends refused for one recipient text before the next goes to the
/// user: never block forever, two refusals, then the user decides.
const MAX_REFUSALS: u32 = 2;

/// Every reason the recipient look records starts with this prefix;
/// the bench reads it through [`is_recipient_look_reason`] to keep the
/// records out of the escalation score.
const LOOK_REASON_PREFIX: &str = "recipient_look";

/// Whole words that mark a target as a recipient field; the phrase
/// "to field" and the colon word "to:" are checked separately.
const RECIPIENT_WORDS: &[&str] = &["recipient", "recipients", "cc", "bcc"];

/// A target carrying any of these is never a recipient field, even when
/// it also says a recipient word.
const EXCLUDED_WORDS: &[&str] = &["subject", "body", "message"];

/// Click targets that mean a resolved recipient was picked: a
/// suggestion, autocomplete, option, dropdown, contact or result.
const SUGGESTION_WORDS: &[&str] = &[
    "suggestion",
    "suggestions",
    "autocomplete",
    "option",
    "options",
    "dropdown",
    "dropdowns",
    "contact",
    "contacts",
    "result",
    "results",
];

/// Click targets that mean the chip's remove button: the word is only
/// one half of the check; the target must also name the open name (see
/// [`RecipientGuard::click_closes`]).
const REMOVE_WORDS: &[&str] = &["remove", "delete", "clear"];

/// The one plain line the history gets when a send is refused.
#[must_use]
pub fn not_sent_line(recipient: &str) -> String {
    format!(
        "Not sent yet: the recipient \"{recipient}\" is only a name. \
         Pick the suggestion or type the full address, then send."
    )
}

/// The line for a name that stayed open after an Enter the look saw no
/// suggestion list on: there was nothing to pick, so the advice names
/// the removal and asks for an address.
#[must_use]
pub fn not_sent_line_stayed_open(recipient: &str) -> String {
    format!(
        "Not sent yet: the recipient \"{recipient}\" is only a name without an address. \
         Remove it and pick a contact or type the full address. \
         If no address is known, ask the user."
    )
}

/// The refusal line for one recipient text: the plain line, or the
/// stayed-open line for a name an Enter left open.
#[must_use]
pub fn refusal_line(recipient: &str, stayed_open: bool) -> String {
    if stayed_open {
        not_sent_line_stayed_open(recipient)
    } else {
        not_sent_line(recipient)
    }
}

/// One reason the recipient look records: `recipient_look (list)`,
/// `recipient_look (no list)` or `recipient_look (error)`.
#[must_use]
pub fn look_reason(detail: &str) -> String {
    format!("{LOOK_REASON_PREFIX} ({detail})")
}

/// True for the reasons the recipient look records. They say what the
/// decider saw on one screen; they are not an escalation to the
/// planner, so the bench keeps them out of the escalation score.
#[must_use]
pub fn is_recipient_look_reason(reason: &str) -> bool {
    reason.starts_with(LOOK_REASON_PREFIX)
}

/// Holds back the Enter of a fill that would submit a bare name into a
/// recipient field, so the recipient look can ask before the key goes
/// down. Returns the action to run and whether the Enter was held back.
///
/// A fill with `submit: true` into a recipient field whose text is a bare
/// name — no '@' and at least one letter — comes back as the same fill
/// with `submit: false`, and `true`. Anything else is unchanged, and
/// `false`. Without this the submitting fill presses Enter in one action,
/// [`RecipientGuard::field_typed`] treats the name as resolved, and the
/// mail can go out to a bare name nobody looked at.
#[must_use]
pub fn hold_back_enter(action: Action, target: &str) -> (Action, bool) {
    if let Action::Fill {
        at,
        text,
        replace,
        submit: true,
    } = &action
        && is_recipient_target(target)
        && !text.contains('@')
        && text.chars().any(|ch| ch.is_alphabetic())
    {
        return (
            Action::Fill {
                at: *at,
                text: text.clone(),
                replace: *replace,
                submit: false,
            },
            true,
        );
    }
    (action, false)
}

/// A recipient field holding a bare name: no '@', at least one letter,
/// typed without submit, and not resolved yet.
#[derive(Debug)]
struct OpenRecipient {
    text: String,
    /// Sends already refused for this exact text.
    refusals: u32,
    /// Set when an Enter or Tab left the name open because the look saw
    /// no suggestion list: the refusal line then says there is no
    /// address, because there was nothing to pick.
    stayed_open: bool,
}

/// What the engine does with an action it is about to run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SendCheck {
    /// Not a send, or no bare recipient is open: run the action.
    Run,
    /// A send while the recipient is open: refuse it, twice per text.
    Refuse {
        recipient: String,
        /// Whether an Enter had left the name open: the refusal line
        /// then says there is no address.
        stayed_open: bool,
    },
    /// The third send for the same recipient: run it, but as a risky
    /// action carrying the reason, through the confirmation.
    AskUser {
        recipient: String,
        /// Whether an Enter had left the name open.
        stayed_open: bool,
    },
}

/// The bare-recipient check's state, fed every action that really ran.
#[derive(Debug, Default)]
pub struct RecipientGuard {
    open: Option<OpenRecipient>,
    /// Set by the engine when the look just before a press saw no list:
    /// that one press keeps the open name instead of resolving it.
    keep_on_press: bool,
}

impl RecipientGuard {
    /// Feeds one action that really ran.
    pub fn observe(&mut self, action: &Action, target: &str) {
        match action {
            Action::Type { text } => self.field_typed(text, target, false),
            Action::Fill { text, submit, .. } => self.field_typed(text, target, *submit),
            Action::Press { combo } => {
                // Enter or Tab resolve the field, wherever they land —
                // unless the engine asked the decider just before this
                // press and no suggestion list is open: the name then
                // stays open, and the next send is refused with the
                // stayed-open line.
                if matches!(combo.key, Key::Enter | Key::Tab) {
                    if self.keep_on_press {
                        self.keep_on_press = false;
                        if let Some(open) = &mut self.open {
                            open.stayed_open = true;
                        }
                    } else {
                        self.open = None;
                    }
                }
            }
            Action::Click { .. } => {
                // A send click that ran while the name is open was asked
                // about and approved: every refused or skipped send never
                // runs, so an observed send can only be the user's yes.
                // The approval resolves the name.
                if self.click_closes(target) || is_send(action, target) {
                    self.open = None;
                }
            }
            Action::Hover { .. } | Action::Scroll { .. } | Action::Wait { .. } => {}
        }
    }

    /// The bare recipient currently open, when there is one.
    #[must_use]
    pub fn open(&self) -> Option<&str> {
        self.open.as_ref().map(|open| open.text.as_str())
    }

    /// Checks an action the engine is about to run. A send while a bare
    /// recipient is open is refused at most `MAX_REFUSALS` times for that
    /// text; the next send goes to the user. Retyping the same text keeps
    /// its spent refusals so the loop cannot spin; a different text, or a
    /// closed field, starts fresh.
    pub fn send_check(&mut self, action: &Action, target: &str) -> SendCheck {
        if !is_send(action, target) {
            return SendCheck::Run;
        }
        let Some(mut open) = self.open.take() else {
            return SendCheck::Run;
        };
        open.refusals += 1;
        let recipient = open.text.clone();
        let stayed_open = open.stayed_open;
        let spent = open.refusals > MAX_REFUSALS;
        // The open name stays open until the send it was asked about has
        // run: a refusal leaves it open with its spent refusals, so the
        // next send asks the user again and never runs by itself.
        self.open = Some(open);
        if !spent {
            return SendCheck::Refuse {
                recipient,
                stayed_open,
            };
        }
        // The user has made the call; the check stands down so the engine
        // can never wedge on this recipient.
        SendCheck::AskUser {
            recipient,
            stayed_open,
        }
    }

    /// Says whether the next Enter or Tab press keeps the open name. The
    /// engine sets this after every look, just before the press, so the
    /// answer for a press that never ran cannot decide a later one.
    pub fn keep_open_on_press(&mut self, keep: bool) {
        self.keep_on_press = keep;
    }

    /// A type or fill into a recipient field: an address refills it and a
    /// submitting fill presses Enter; either resolves a bare name. A bare
    /// name reopens the check with the new text.
    fn field_typed(&mut self, text: &str, target: &str, submit: bool) {
        if !is_recipient_target(target) {
            return;
        }
        if submit || text.contains('@') {
            self.open = None;
        } else if text.chars().any(|ch| ch.is_alphabetic()) {
            // Retyping the same text keeps the spent refusals and the
            // stayed-open mark; any other text starts a fresh budget.
            let (refusals, stayed_open) = self
                .open
                .as_ref()
                .filter(|open| open.text == text)
                .map_or((0, false), |open| (open.refusals, open.stayed_open));
            self.open = Some(OpenRecipient {
                text: text.to_owned(),
                refusals,
                stayed_open,
            });
        }
    }

    /// A click resolves a bare name when its target names a suggestion,
    /// when it removes the chip of the open name, or when it shows one
    /// of the typed words beside an '@', like a chip with a name next to
    /// its address.
    fn click_closes(&self, target: &str) -> bool {
        let lower = target.to_lowercase();
        let clicked = words(&lower);
        if clicked
            .iter()
            .any(|word| SUGGESTION_WORDS.contains(&word.as_str()))
        {
            return true;
        }
        let Some(open) = self.open.as_ref() else {
            return false;
        };
        // The chip's remove button closes the name when the target says
        // remove, delete or clear beside the typed name. The word
        // "recipient" alone is not enough: "Remove Jordan recipient"
        // takes away somebody else and leaves this name in the field.
        if clicked
            .iter()
            .any(|word| REMOVE_WORDS.contains(&word.as_str()))
            && words(&open.text).iter().any(|word| clicked.contains(word))
        {
            return true;
        }
        if !lower.contains('@') {
            return false;
        }
        words(&open.text).iter().any(|word| clicked.contains(word))
    }
}

/// Whether an action is a send attempt: a click whose target carries the
/// whole word "send", or a press of ctrl+Enter.
fn is_send(action: &Action, target: &str) -> bool {
    match action {
        Action::Click { .. } => words(target).iter().any(|word| word == "send"),
        Action::Press { combo } => {
            combo.key == Key::Enter && combo.modifiers.contains(&Modifier::Ctrl)
        }
        _ => false,
    }
}

/// Whether a target names a recipient field, by the words the model gave
/// it. The exclusion wins: a "subject", "body" or "message" target is
/// never one, whatever else it says.
fn is_recipient_target(target: &str) -> bool {
    let lower = target.to_lowercase();
    let words = words(&lower);
    if words
        .iter()
        .any(|word| EXCLUDED_WORDS.contains(&word.as_str()))
    {
        return false;
    }
    if words
        .iter()
        .any(|word| RECIPIENT_WORDS.contains(&word.as_str()))
    {
        return true;
    }
    words
        .windows(2)
        .any(|pair| pair[0] == "to" && pair[1] == "field")
        || has_to_colon(&lower)
}

/// "to:" with its colon and a boundary before it, so "photo:" stays out.
fn has_to_colon(lower: &str) -> bool {
    lower.match_indices("to:").any(|(start, _)| {
        start == 0
            || !lower[..start]
                .chars()
                .next_back()
                .is_some_and(char::is_alphanumeric)
    })
}

/// Lowercase whole words: the same split `safety.rs` uses.
fn words(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split(|ch: char| !(ch.is_alphanumeric() || ch == '_'))
        .filter(|word| !word.is_empty())
        .map(str::to_owned)
        .collect()
}
