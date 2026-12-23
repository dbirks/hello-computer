//! The narrow rule that decides when a wrongly sent `cancel` is really a
//! request to continue. Cancellation is the safe side to deliver, so this
//! rule only fires on clearly negated stops and explicit continue phrases.

/// Returns true when a wrongly sent `cancel` should be dropped, i.e. when the
/// text asks to continue rather than to stop:
///
/// - a stop word directly governed by a negation ("don't stop"), or
/// - "never mind" combined with an explicit continue phrase ("never mind the
///   lights, keep going").
///
/// Everything else is delivered: a bare "never mind", "never mind, stop" or
/// any text with an unnegated stop word is a real cancel, and when in doubt
/// stopping is the safe side.
#[must_use]
pub fn is_negated_cancel(text: &str) -> bool {
    let parsed = clauses(text);
    // A question such as "why don't you stop?" is not a cancellation command.
    if parsed.iter().flatten().any(|word| word == "why") {
        return false;
    }

    let mut found_negated_stop = false;

    for words in &parsed {
        let mut negated_stops = vec![false; words.len()];
        for (index, word) in words.iter().enumerate() {
            let next = words.get(index + 1).map(String::as_str);
            let Some(negation_len) = negation_len(word, next) else {
                continue;
            };
            let content_start = index + negation_len;
            if content_start >= words.len() {
                continue;
            }
            let last = content_start.saturating_add(2).min(words.len() - 1);
            for stop_index in content_start..=last {
                if is_stop_word(&words[stop_index]) {
                    negated_stops[stop_index] = true;
                    found_negated_stop = true;
                    break;
                }
                if !is_filler_word(&words[stop_index]) {
                    break;
                }
            }
        }

        // A stop outside the negated phrase is an instruction to stop, even
        // when another stop word earlier in the text was negated.
        if words
            .iter()
            .enumerate()
            .any(|(index, word)| is_stop_word(word) && !negated_stops[index])
        {
            return false;
        }
    }

    // "Never mind the lights, keep going" retracts the first half and asks to
    // continue. The two signals may sit in different clauses. A continue
    // phrase without "never mind" does not qualify: only this combination is
    // safe to drop, everything else was already delivered above.
    if has_never_mind(&parsed) && parsed.iter().any(|words| has_continue_phrase(words)) {
        return true;
    }

    found_negated_stop
}

/// True when a clause carries "never mind" (also the one-word spelling).
fn has_never_mind(clauses: &[Vec<String>]) -> bool {
    clauses.iter().any(|words| {
        words.iter().enumerate().any(|(index, word)| {
            word == "nevermind"
                || (word == "never" && words.get(index + 1).is_some_and(|next| next == "mind"))
        })
    })
}

/// The explicit continue phrases: "continue", "carry on", "keep going",
/// "keep it going". "don't stop" needs no phrase here: its governed negation
/// already drops the cancel.
fn has_continue_phrase(words: &[String]) -> bool {
    words.iter().enumerate().any(|(index, word)| {
        if word == "continue" {
            return true;
        }
        let next = words.get(index + 1).map(String::as_str);
        let after_next = words.get(index + 2).map(String::as_str);
        matches!(
            (word.as_str(), next),
            ("carry", Some("on")) | ("keep", Some("going"))
        ) || (word == "keep" && next == Some("it") && after_next == Some("going"))
    })
}

fn negation_len(word: &str, next: Option<&str>) -> Option<usize> {
    match word {
        "don't" | "dont" | "never" | "not" => Some(1),
        "do" if next == Some("not") => Some(2),
        _ => None,
    }
}

fn is_stop_word(word: &str) -> bool {
    matches!(
        word,
        "stop" | "cancel" | "abort" | "quit" | "halt" | "end" | "close"
    )
}

fn is_filler_word(word: &str) -> bool {
    matches!(
        word,
        "please"
            | "you"
            | "dare"
            | "ever"
            | "just"
            | "even"
            | "actually"
            | "really"
            | "to"
            | "try"
            | "want"
    )
}

/// Splits at punctuation and clause-break words. Whitespace only separates
/// words; it does not erase the boundaries that safety depends on.
fn clauses(text: &str) -> Vec<Vec<String>> {
    let mut clauses = vec![Vec::new()];
    let mut word = String::new();
    for character in text.chars() {
        if character.is_whitespace() && !matches!(character, '\n' | '\r') {
            finish_word(&mut clauses, &mut word);
        } else if character.is_alphanumeric() || matches!(character, '\'' | '’') {
            word.extend(character.to_lowercase());
        } else {
            finish_word(&mut clauses, &mut word);
            clauses.push(Vec::new());
        }
    }
    finish_word(&mut clauses, &mut word);
    clauses
        .into_iter()
        .filter(|words| !words.is_empty())
        .collect()
}

fn finish_word(clauses: &mut Vec<Vec<String>>, word: &mut String) {
    if word.is_empty() {
        return;
    }
    let normalized = word.replace('’', "'");
    word.clear();
    if is_clause_break_word(&normalized) {
        clauses.push(Vec::new());
    } else if let Some(clause) = clauses.last_mut() {
        clause.push(normalized);
    }
}

fn is_clause_break_word(word: &str) -> bool {
    matches!(
        word,
        "and"
            | "or"
            | "but"
            | "yet"
            | "so"
            | "although"
            | "though"
            | "because"
            | "while"
            | "whereas"
            | "however"
            | "nevertheless"
            | "nonetheless"
            | "instead"
    )
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use agent_types::VoiceIntent;
    use serde_json::json;

    use crate::voice::dedup::IntentDedup;
    use crate::voice::protocol::decide_tool_call;

    #[test]
    fn cancel_negation_requires_a_governing_stop_word() {
        // True means drop the cancel; false means deliver it.
        let cases = [
            ("don't stop", true),
            ("please do not cancel", true),
            ("please dont stop", true),
            ("don't you dare stop", true),
            ("never halt", true),
            ("not quit", true),
            ("do not end", true),
            ("don't close the window", true),
            ("please don't cancel", true),
            ("never stop", true),
            ("not now cancel", false),
            ("don't please halt", true),
            ("No, stop!", false),
            ("Stop, don't send it", false),
            ("Cancel, not that one", false),
            ("never mind, stop", false),
            ("no no no stop", false),
            ("stop", false),
            ("not now, cancel", false),
            ("Don't close it, just stop", false),
            ("do not send it", false),
            ("never mind sending that", false),
            ("don't you know please stop", false),
            ("don't stop, cancel", false),
            ("don't do that stop", false),
            ("don't send it stop", false),
            ("won't you stop", false),
            ("why don't you stop", false),
            ("I don't want to cancel", true),
            ("don't ever stop", true),
            ("don't even cancel", true),
            ("don't actually halt", true),
            ("don't really quit", true),
            ("don't want to stop", true),
        ];
        assert_eq!(cases.len(), 34);
        assert_eq!(
            cases.iter().filter(|(_, drop)| *drop).count(),
            cases.len() / 2
        );

        for (text, should_drop) in cases {
            let event = json!({
                "type": "tool_call",
                "name": "delegate",
                "call_id": "test-call",
                "arguments": {"text": text, "kind": "cancel"}
            });
            let mut dedup = IntentDedup::new(Duration::ZERO);
            let decision = decide_tool_call(&event, &mut dedup, Instant::now());
            let expected = if should_drop {
                None
            } else {
                Some(VoiceIntent::Cancel)
            };
            assert_eq!(
                decision.intent, expected,
                "unexpected decision for {text:?}"
            );
        }
    }

    #[test]
    fn never_mind_with_a_continue_phrase_is_not_a_cancel() {
        // True means drop the cancel; false means deliver it.
        let cases = [
            // "never mind" plus an explicit continue phrase: drop.
            ("never mind the lights, keep going", true),
            ("Never mind the lights. Keep going.", true),
            ("never mind, keep going", true),
            ("never mind keep going", true),
            ("never mind, carry on", true),
            ("never mind, continue", true),
            ("never mind, keep it going", true),
            ("never mind the lights, don't stop", true),
            ("nevermind, carry on", true),
            ("keep going, never mind", true),
            // Real cancels must stay delivered.
            ("never mind, stop", false),
            ("stop, never mind the lights", false),
            ("cancel that", false),
            ("never mind", false),
            ("never mind the lights", false),
            ("never mind, stop the music", false),
            // Scope guard: a continue phrase without "never mind" is not a
            // cancel candidate we may drop, and "going" alone is not a phrase.
            ("keep going", false),
            ("carry on", false),
            ("never mind the going", false),
        ];

        for (text, should_drop) in cases {
            let event = json!({
                "type": "tool_call",
                "name": "delegate",
                "call_id": "test-call",
                "arguments": {"text": text, "kind": "cancel"}
            });
            let mut dedup = IntentDedup::new(Duration::ZERO);
            let decision = decide_tool_call(&event, &mut dedup, Instant::now());
            let expected = if should_drop {
                None
            } else {
                Some(VoiceIntent::Cancel)
            };
            assert_eq!(
                decision.intent, expected,
                "unexpected decision for {text:?}"
            );
        }
    }
}
