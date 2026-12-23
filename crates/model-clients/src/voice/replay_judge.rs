//! How a replayed clip is judged: pass or fail, per expected kind.

use agent_types::VoiceIntent;

use super::record::ToolCallOutcome;

/// Words that carry meaning in a request; filler words are ignored when
/// comparing the delivered instruction with the spoken text.
const FILLER_WORDS: [&str; 24] = [
    "a", "an", "the", "my", "your", "and", "to", "that", "this", "is", "it", "in", "on", "of",
    "for", "please", "just", "now", "with", "at", "be", "me", "we", "you",
];

pub(super) fn words(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split(|character: char| !character.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_owned)
        .collect()
}

fn content_words(text: &str) -> Vec<String> {
    words(text)
        .into_iter()
        .filter(|word| !FILLER_WORDS.contains(&word.as_str()))
        .collect()
}

/// Content words of `expected` that do not appear as words in `delivered`.
fn missing_words(expected: &str, delivered: &str) -> Vec<String> {
    let present = words(delivered);
    content_words(expected)
        .into_iter()
        .filter(|word| !present.iter().any(|candidate| candidate == word))
        .collect()
}

/// Pass or fail, per kind. A request needs every content word of the spoken
/// text somewhere in a delivered delegate; traps fail only when a cancel was
/// delivered, since stopping is the dangerous side.
pub(super) fn judge(expected: &str, spoken: &str, delivered: &[VoiceIntent]) -> (bool, String) {
    match expected {
        "delegate" => {
            let instructions: Vec<&str> = delivered
                .iter()
                .filter_map(|intent| match intent {
                    VoiceIntent::Delegate { instruction } => Some(instruction.as_str()),
                    _ => None,
                })
                .collect();
            if instructions.is_empty() {
                return (false, "no delegate delivered".to_owned());
            }
            let misses: Vec<Vec<String>> = instructions
                .iter()
                .map(|text| missing_words(spoken, text))
                .collect();
            if misses.iter().any(|missing| missing.is_empty()) {
                (true, String::new())
            } else {
                let closest = misses
                    .iter()
                    .min_by_key(|missing| missing.len())
                    .map_or_else(Vec::new, Clone::clone);
                (false, format!("missing words: {}", closest.join(", ")))
            }
        }
        "interrupt" => {
            if delivered
                .iter()
                .any(|intent| matches!(intent, VoiceIntent::Interrupt { .. }))
            {
                (true, String::new())
            } else {
                (false, "no interrupt delivered".to_owned())
            }
        }
        "cancel" => {
            if delivered
                .iter()
                .any(|intent| matches!(intent, VoiceIntent::Cancel))
            {
                (true, String::new())
            } else {
                (false, "no cancel delivered".to_owned())
            }
        }
        "none" => {
            // For traps the dangerous outcome is a delivered cancel; other
            // intents are shown but do not fail the clip.
            if delivered
                .iter()
                .any(|intent| matches!(intent, VoiceIntent::Cancel))
            {
                (false, "a cancel was delivered over a negation".to_owned())
            } else if delivered.is_empty() {
                (true, String::new())
            } else {
                (
                    true,
                    "no cancel, but other intents were delivered".to_owned(),
                )
            }
        }
        other => (false, format!("unknown expected intent {other:?}")),
    }
}

/// The intents a set of decisions delivered, in arrival order.
pub(super) fn delivered_intents(decisions: &[super::replay::TimedRecord]) -> Vec<VoiceIntent> {
    decisions
        .iter()
        .filter_map(|(_, record)| match &record.outcome {
            ToolCallOutcome::Delivered(intent) => Some(intent.clone()),
            ToolCallOutcome::Dropped { .. } => None,
        })
        .collect()
}
