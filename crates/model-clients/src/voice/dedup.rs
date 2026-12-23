use std::time::{Duration, Instant};

use agent_types::VoiceIntent;

/// Suppresses repeated intents without changing the intent payloads.
#[derive(Debug, Clone)]
pub struct IntentDedup {
    /// How long an identical non-cancel intent is suppressed.
    pub window: Duration,
    last: Option<(VoiceIntent, Instant)>,
}

impl IntentDedup {
    #[must_use]
    pub fn new(window: Duration) -> Self {
        Self { window, last: None }
    }

    #[must_use]
    pub fn with_window_secs(window_secs: u64) -> Self {
        Self::new(Duration::from_secs(window_secs))
    }

    /// Returns whether `intent` should be delivered.
    ///
    /// A new speech turn bypasses the window. Cancellation is deliberately
    /// exempt: a repeated stop request must never be hidden by deduplication.
    pub fn accept(&mut self, intent: &VoiceIntent, now: Instant, new_speech: bool) -> bool {
        if matches!(intent, VoiceIntent::Cancel) {
            return true;
        }

        let duplicate = self.last.as_ref().is_some_and(|(previous, at)| {
            previous == intent
                && !new_speech
                && now
                    .checked_duration_since(*at)
                    .is_some_and(|elapsed| elapsed < self.window)
        });
        if duplicate {
            return false;
        }

        self.last = Some((intent.clone(), now));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn delegate(text: &str) -> VoiceIntent {
        VoiceIntent::Delegate {
            instruction: text.to_owned(),
        }
    }

    #[test]
    fn repeated_intent_is_dropped_until_window_or_new_speech() {
        let start = Instant::now();
        let mut dedup = IntentDedup::new(Duration::from_secs(30));
        let intent = delegate("open the editor");
        assert!(dedup.accept(&intent, start, false));
        assert!(!dedup.accept(&intent, start + Duration::from_secs(2), false));
        assert!(dedup.accept(&intent, start + Duration::from_secs(2), true));
        assert!(!dedup.accept(&intent, start + Duration::from_secs(31), false));
    }

    #[test]
    fn cancel_is_never_deduplicated() {
        let start = Instant::now();
        let mut dedup = IntentDedup::new(Duration::from_secs(30));
        assert!(dedup.accept(&VoiceIntent::Cancel, start, false));
        assert!(dedup.accept(&VoiceIntent::Cancel, start, false));
    }
}
