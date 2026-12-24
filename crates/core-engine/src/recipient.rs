//! The bare-recipient check: a send while the recipient field holds a
//! bare name does not run until the planner has had its turns.
//!
//! The state machine is pure and lives in the engine, so it covers every
//! policy. It runs only when `[engine] check_recipient = true` (default
//! off), which the `ENGINE_CHECK_RECIPIENT` environment variable can
//! override. A person's name never appears here: the recipient text is
//! the agent's own, read off the field at run time.

use agent_types::{Action, Key, Modifier};

/// The reason the escalation trace carries when a send is refused.
pub const BARE_RECIPIENT: &str = "bare_recipient";

/// Sends refused for one recipient text before the next goes to the
/// user: never block forever, two refusals, then the user decides.
const MAX_REFUSALS: u32 = 2;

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

/// The one plain line the history gets when a send is refused.
#[must_use]
pub fn not_sent_line(recipient: &str) -> String {
    format!(
        "Not sent yet: the recipient \"{recipient}\" is only a name. \
         Pick the suggestion or type the full address, then send."
    )
}

/// A recipient field holding a bare name: no '@', at least one letter,
/// typed without submit, and not resolved yet.
#[derive(Debug)]
struct OpenRecipient {
    text: String,
    /// Sends already refused for this exact text.
    refusals: u32,
}

/// What the engine does with an action it is about to run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SendCheck {
    /// Not a send, or no bare recipient is open: run the action.
    Run,
    /// A send while the recipient is open: refuse it, twice per text.
    Refuse { recipient: String },
    /// The third send for the same recipient: run it, but as a risky
    /// action carrying the reason, through the confirmation.
    AskUser { recipient: String },
}

/// The bare-recipient check's state, fed every action that really ran.
#[derive(Debug, Default)]
pub struct RecipientGuard {
    open: Option<OpenRecipient>,
}

impl RecipientGuard {
    /// Feeds one action that really ran.
    pub fn observe(&mut self, action: &Action, target: &str) {
        match action {
            Action::Type { text } => self.field_typed(text, target, false),
            Action::Fill { text, submit, .. } => self.field_typed(text, target, *submit),
            Action::Press { combo } => {
                // Enter or Tab resolve the field, wherever they land.
                if matches!(combo.key, Key::Enter | Key::Tab) {
                    self.open = None;
                }
            }
            Action::Click { .. } => {
                if self.click_closes(target) {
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
        if open.refusals <= MAX_REFUSALS {
            let recipient = open.text.clone();
            self.open = Some(open);
            return SendCheck::Refuse { recipient };
        }
        // The user has made the call; the check stands down so the engine
        // can never wedge on this recipient.
        SendCheck::AskUser {
            recipient: open.text.clone(),
        }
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
            // Retyping the same text keeps the spent refusals; any other
            // text starts a fresh budget.
            let refusals = self
                .open
                .as_ref()
                .filter(|open| open.text == text)
                .map_or(0, |open| open.refusals);
            self.open = Some(OpenRecipient {
                text: text.to_owned(),
                refusals,
            });
        }
    }

    /// A click resolves a bare name when its target names a suggestion,
    /// or shows one of the typed words beside an '@', like a chip with a
    /// name next to its address.
    fn click_closes(&self, target: &str) -> bool {
        let lower = target.to_lowercase();
        if words(&lower)
            .iter()
            .any(|word| SUGGESTION_WORDS.contains(&word.as_str()))
        {
            return true;
        }
        let Some(open) = self.open.as_ref() else {
            return false;
        };
        if !lower.contains('@') {
            return false;
        }
        let clicked = words(&lower);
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
