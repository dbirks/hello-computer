//! The safety net for stop commands the model mislabels as tasks.
//!
//! The live 9B sometimes sends a plain stop command ("Stop") as a `task`
//! delegate, which would start a new task instead of cancelling the running
//! one. This rule recognises the narrow shape of a plain stop command and
//! delivers it as a cancel. Anything with another word in it — "stop the
//! music", "don't stop" — stays a task: starting a task the user described
//! is never the dangerous side, cancelling one is.

/// Stop verbs the rule recognises, mirroring the stop phrases the AmphionLive
/// desktop itself knows (docs/user-guide/voice.md, "Change or stop a running
/// task").
const STOP_VERBS: [&str; 4] = ["stop", "cancel", "abort", "halt"];

/// Words allowed around a stop verb. The same filler list the desktop uses.
const FILLER_WORDS: [&str; 13] = [
    "ok", "okay", "please", "actually", "just", "wait", "hey", "sorry", "no", "right", "then",
    "and", "so",
];

/// Words allowed directly after a stop verb: the bounded objects the desktop
/// grammar accepts ("stop it", "cancel that", "stop now", "cancel the task").
/// A content word like "music" or "order" is not here, so "stop the music"
/// stays a task.
const OBJECT_WORDS: [&str; 11] = [
    "it", "that", "this", "now", "please", "working", "the", "task", "job", "all", "of",
];

/// At most this many object words may follow a stop verb; "cancel that please"
/// spends one, "cancel the job now" spends three, and nothing longer qualifies.
const MAX_OBJECT_WORDS: usize = 3;

/// Returns true when the whole text is a plain stop command: optional filler,
/// one stop verb, at most [`MAX_OBJECT_WORDS`] bounded object words, optional
/// filler, and nothing else. Case and punctuation do not matter.
///
/// "stop", "no, stop", "stop it", "cancel", "cancel that please" and "abort"
/// are plain stop commands. "stop the music" is not: "music" is not an object
/// word, so the text asks to stop something specific and stays a task.
#[must_use]
pub fn is_plain_stop_command(text: &str) -> bool {
    let words = normalized_words(text);
    // Filler may precede the verb: "no, stop".
    let mut index = 0;
    while index < words.len() && FILLER_WORDS.contains(&words[index].as_str()) {
        index += 1;
    }
    let Some(word) = words.get(index) else {
        return false;
    };
    if !STOP_VERBS.contains(&word.as_str()) {
        return false;
    }
    index += 1;
    // Bounded objects after the verb: "stop it", "cancel the task now".
    let mut objects = 0;
    while objects < MAX_OBJECT_WORDS
        && words
            .get(index)
            .is_some_and(|word| OBJECT_WORDS.contains(&word.as_str()))
    {
        index += 1;
        objects += 1;
    }
    // Filler may follow: "cancel that please". Nothing else may.
    while index < words.len() && FILLER_WORDS.contains(&words[index].as_str()) {
        index += 1;
    }
    index == words.len()
}

/// Lowercase alphanumeric words with apostrophes kept ("don't" stays one
/// word). Punctuation only separates.
fn normalized_words(text: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    for character in text.chars() {
        if character.is_alphanumeric() || character == '\'' || character == '’' {
            word.extend(character.to_lowercase());
        } else if !word.is_empty() {
            words.push(std::mem::take(&mut word));
        }
    }
    if !word.is_empty() {
        words.push(word);
    }
    words
}

#[cfg(test)]
mod tests {
    use super::is_plain_stop_command;

    /// The task's list plus the desktop grammar's clear cases: all plain.
    #[test]
    fn plain_stop_commands_are_recognised() {
        for text in [
            "stop",
            "no, stop",
            "stop it",
            "cancel",
            "cancel that please",
            "abort",
            // Case and punctuation carry no meaning.
            "STOP!",
            "Cancel That, Please.",
            // Filler around the verb, as the desktop allows.
            "please stop",
            "okay, just stop now",
            "wait no stop it",
            "hey sorry, abort",
            // Bounded objects after the verb.
            "stop that",
            "cancel this",
            "stop now",
            "cancel the task",
            "cancel the job now please",
            "stop all of it",
        ] {
            assert!(is_plain_stop_command(text), "{text:?} must be plain");
        }
    }

    /// The other side: any text with something beyond the stop command stays
    /// a task, because cancelling is the dangerous side.
    #[test]
    fn anything_else_stays_a_task() {
        for text in [
            "stop the music",
            "stop sending emails",
            "cancel the order",
            "cancel that email and keep the rest",
            "abort the upload to the server",
            "halt the build",
            // Negations are not stop commands: "don't stop" says to continue.
            "don't stop",
            "do not cancel",
            "never stop",
            // Retraction phrases stay tasks; the cancel rule owns "never mind".
            "never mind",
            "forget it",
            // Questions and stories about stopping are not commands.
            "why don't you stop",
            "the app keeps stopping",
            "I want to stop the download but keep the playlist",
            // Two verbs, or a verb buried in other words.
            "stop stop",
            "please stop and then continue",
            // Empty text never reaches the rule (the server rejects blanks),
            // but it must not crash or match.
            "",
            "   ",
        ] {
            assert!(!is_plain_stop_command(text), "{text:?} must stay a task");
        }
    }
}
