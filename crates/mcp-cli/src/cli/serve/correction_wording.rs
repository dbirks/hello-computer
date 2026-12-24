//! The wording rule for a spoken task that is really a correction.
//!
//! After a task ends the voice model calls the correction a new task
//! (`delegate`, kind task), so the service cannot trust the label:
//! "Actually, make it Alex Moreno instead." is not a new task, it corrects
//! the task that just ended. This is the safety net for that mislabelling,
//! in the style of the stop-command rule in model-clients: a short list in
//! one place, tolerant of case and punctuation, and a full new request
//! never matches.

/// A request this short that ends with "instead" corrects something.
const MAX_INSTEAD_WORDS: usize = 12;

/// True when the spoken text is worded like a correction of the task that
/// just ended rather than a new request.
pub fn looks_like_correction(text: &str) -> bool {
    let words = normalized_words(text);
    // Match on borrowed &str so the pattern literals below work.
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    if words.len() < 2 {
        return false;
    }
    // "… instead": a short request that ends with the word corrects the
    // previous one ("send it to amoreno@example.com instead").
    if words.len() <= MAX_INSTEAD_WORDS && words[words.len() - 1] == "instead" {
        return true;
    }
    // The openers a correction starts with. Every opener needs words after
    // it: a bare "Actually" is a stray word, not a correction.
    match words.as_slice() {
        ["actually", rest @ ..]
        | ["no", rest @ ..]
        | ["wait", rest @ ..]
        | ["sorry", rest @ ..]
            if !rest.is_empty() =>
        {
            true
        }
        ["i", "meant", rest @ ..]
        | ["make", "it", rest @ ..]
        | ["change", "it", rest @ ..]
        | ["change", "that", rest @ ..]
            if !rest.is_empty() =>
        {
            true
        }
        // "not … but": the first word is "not" and a "but" follows it.
        ["not", rest @ ..] if rest.len() >= 2 && rest.contains(&"but") => true,
        _ => false,
    }
}

/// Lowercase words with apostrophes kept ("o'clock" stays one word);
/// punctuation only separates. Same shape as the stop-command rule's.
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
    use super::looks_like_correction;

    /// Full new requests never match; corrections do. The list is the one
    /// from the review, with the tricky pair: "make a …" is not "make it …".
    #[test]
    fn corrections_match_and_new_requests_do_not() {
        for text in [
            // Full new requests.
            "Play Velvet Static",
            "Make a new playlist called Garden Party",
            "Open my mail and reply to Alex",
            "Send a note to Sam",
            // A bare opener is a stray word, not a correction.
            "Actually",
            "Wait",
            "Make it",
            "Instead",
            "",
        ] {
            assert!(!looks_like_correction(text), "not a correction: {text:?}");
        }
        for text in [
            "Actually, make it Alex Moreno instead.",
            "No, I meant the blue one",
            "Make it one o'clock",
            // Case and punctuation carry no meaning.
            "ACTUALLY, make it ALEX MORENO instead!",
            "no, the blue one",
            "Wait, sorry, I meant Sam",
            "Sorry, not that one but the other one",
            "Change that to the evening",
            "Change it to the evening",
            "I meant the blue one",
            // Short and ending with "instead".
            "Send it to amoreno@example.com instead",
            "The blue one instead",
        ] {
            assert!(looks_like_correction(text), "a correction: {text:?}");
        }
    }

    /// The 12-word limit of the "instead" rule.
    #[test]
    fn the_instead_rule_stops_at_twelve_words() {
        let twelve = std::iter::repeat_n("word", 11)
            .chain(std::iter::once("instead"))
            .collect::<Vec<_>>()
            .join(" ");
        assert!(looks_like_correction(&twelve));
        let thirteen = std::iter::repeat_n("word", 12)
            .chain(std::iter::once("instead"))
            .collect::<Vec<_>>()
            .join(" ");
        assert!(!looks_like_correction(&thirteen));
    }
}
