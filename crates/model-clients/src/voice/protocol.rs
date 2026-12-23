use std::time::Instant;

use agent_types::VoiceIntent;
use serde_json::{Value, json};

use super::dedup::IntentDedup;

/// The native server requires one provider tool even though `delegate` and
/// `memory` are built in. This inert, empty-schema tool satisfies that minimum
/// without registering an executable action.
pub(crate) fn session_start() -> Value {
    json!({
        "type": "session.start",
        "session_tools": [{
            "name": "noop",
            "description": "Inert provider slot required by the native protocol.",
            "parameters": {
                "type": "object",
                "additionalProperties": false,
                "properties": {},
                "required": []
            }
        }]
    })
}

pub(crate) fn tool_result(call_id: &str, status: &str, detail: &str) -> Value {
    json!({
        "type": "tool.result",
        "call_id": call_id,
        "status": status,
        "detail": detail
    })
}

pub(crate) struct ToolDecision {
    pub(crate) intent: Option<VoiceIntent>,
    pub(crate) receipt: Option<Value>,
    pub(crate) verbatim: Option<String>,
}

fn dropped(call_id: Option<&str>, status: &str, detail: &str) -> ToolDecision {
    tracing::warn!("dropping voice tool call outside the client whitelist");
    ToolDecision {
        intent: None,
        receipt: call_id.map(|id| tool_result(id, status, detail)),
        verbatim: None,
    }
}

/// Maps only the native built-in `delegate` envelope. In particular, separate
/// `interrupt` and `cancel` provider tools are not accepted by this client.
pub(crate) fn decide_tool_call(
    event: &Value,
    dedup: &mut IntentDedup,
    now: Instant,
) -> ToolDecision {
    let call_id = event.get("call_id").and_then(Value::as_str);
    let Some(call_id) = call_id.filter(|id| !id.is_empty()) else {
        return dropped(None, "failed", "missing call id");
    };
    let Some(name) = event.get("name").and_then(Value::as_str) else {
        return dropped(Some(call_id), "failed", "missing tool name");
    };
    let Some(arguments) = event.get("arguments").and_then(Value::as_object) else {
        return dropped(Some(call_id), "failed", "invalid tool arguments");
    };
    if name != "delegate" {
        return dropped(Some(call_id), "failed", "tool is not whitelisted");
    }

    let kind = arguments.get("kind").and_then(Value::as_str);
    let text = arguments.get("text").and_then(Value::as_str);
    // The native built-in always has exactly these two arguments, including
    // for cancel; its text is required even though the resulting intent has no
    // text field.
    let valid_shape = arguments.len() == 2
        && arguments.contains_key("kind")
        && arguments.contains_key("text")
        && text.is_some_and(|value| !value.trim().is_empty() && value.chars().count() <= 2_048);
    if kind.is_none() {
        return dropped(Some(call_id), "failed", "unknown delegate kind");
    }
    if !valid_shape {
        return dropped(Some(call_id), "failed", "invalid delegate arguments");
    }

    // Never normalize or strip this string. It is the only audio-independent
    // copy of the model's instruction available to the safety layer.
    let verbatim = text.map(str::to_owned);
    if kind == Some("cancel") && text.is_some_and(is_negated_cancel) {
        return ToolDecision {
            intent: None,
            receipt: Some(tool_result(
                call_id,
                "stopped",
                "negated cancellation dropped",
            )),
            verbatim,
        };
    }

    let intent = match kind {
        Some("task") => VoiceIntent::Delegate {
            instruction: text.map(str::to_owned).unwrap_or_default(),
        },
        Some("interrupt") => VoiceIntent::Interrupt {
            correction: text.map(str::to_owned).unwrap_or_default(),
        },
        Some("cancel") => VoiceIntent::Cancel,
        _ => return dropped(Some(call_id), "failed", "unknown delegate kind"),
    };
    if !dedup.accept(&intent, now, false) {
        return ToolDecision {
            intent: None,
            receipt: Some(tool_result(call_id, "stopped", "duplicate intent dropped")),
            verbatim,
        };
    }

    ToolDecision {
        intent: Some(intent),
        receipt: Some(tool_result(call_id, "done", "accepted")),
        verbatim,
    }
}

/// Returns true only when a stop word is directly governed by a negation.
/// Cancellation needs this narrow rule to avoid missing a real stop.
#[must_use]
pub fn is_negated_cancel(text: &str) -> bool {
    let parsed = clauses(text);
    // A question such as "why don't you stop?" is not a cancellation command.
    if parsed.iter().flatten().any(|word| word == "why") {
        return false;
    }

    let mut found_negated_stop = false;

    for words in parsed {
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

    found_negated_stop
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
    use std::time::Duration;

    use super::*;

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
}
