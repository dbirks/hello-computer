//! Append-only, compactable text supplied to the planner.

/// A sequence of single-line facts. New lines are always appended, so rendering
/// an older ledger is a byte prefix of rendering the same ledger after a push.
#[derive(Debug, Clone, Default)]
pub struct Ledger {
    lines: Vec<String>,
}

impl Ledger {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, line: impl Into<String>) {
        self.lines.push(one_line(line.into()));
    }

    #[must_use]
    pub fn lines(&self) -> &[String] {
        &self.lines
    }

    #[must_use]
    pub fn render(&self) -> String {
        self.lines.join("\n")
    }

    /// A deliberately small estimate: four characters per token, rounded up.
    #[must_use]
    pub fn tokens(&self) -> u32 {
        let characters = self.render().chars().count();
        u32::try_from(characters.div_ceil(4)).unwrap_or(u32::MAX)
    }

    #[must_use]
    pub fn needs_compaction(&self, threshold: u32) -> bool {
        self.tokens() > threshold
    }

    /// Summarize the oldest half, while retaining every user update. Protected
    /// updates are placed immediately after the summary so a later planner call
    /// cannot accidentally discard a correction.
    pub fn compact(&mut self, summary: impl Into<String>) {
        let split = (self.lines.len() / 2).max(1);
        if self.lines.is_empty() {
            return;
        }

        let mut updates = Vec::new();
        let mut remaining = Vec::new();
        let mut summarized = 0;
        for (index, line) in self.lines.drain(..).enumerate() {
            if is_user_update(&line) {
                updates.push(line);
            } else if index < split {
                summarized += 1;
            } else {
                remaining.push(line);
            }
        }

        // If protected updates fill the raw oldest half, use the oldest
        // removable facts instead of silently skipping compaction altogether.
        if summarized == 0 {
            let remove = split.min(remaining.len());
            if remove == 0 {
                self.lines = updates;
                self.lines.extend(remaining);
                return;
            }
            remaining.drain(..remove);
        }

        let mut compacted = Vec::with_capacity(updates.len() + remaining.len() + 1);
        compacted.push(format!("SUMMARY: {}", one_line(summary.into())));
        compacted.extend(updates);
        compacted.extend(remaining);
        self.lines = compacted;
    }
}

fn is_user_update(line: &str) -> bool {
    line.starts_with("UserUpdate:")
}

fn one_line(line: String) -> String {
    line.replace(['\n', '\r'], " ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rendering_is_prefix_stable() {
        let mut ledger = Ledger::new();
        ledger.push("one");
        let before = ledger.render();
        ledger.push("two");
        assert!(ledger.render().starts_with(&before));
        assert_eq!(ledger.render(), "one\ntwo");
    }

    #[test]
    fn compaction_preserves_user_updates() {
        let mut ledger = Ledger::new();
        for line in ["old one", "old two", "UserUpdate: keep me", "new"] {
            ledger.push(line);
        }
        ledger.compact("older facts");
        assert!(ledger.lines()[0].starts_with("SUMMARY: older facts"));
        assert!(
            ledger
                .lines()
                .iter()
                .any(|line| line == "UserUpdate: keep me")
        );
        assert!(
            ledger
                .lines()
                .iter()
                .position(|line| line.starts_with("UserUpdate:"))
                > ledger
                    .lines()
                    .iter()
                    .position(|line| line.starts_with("SUMMARY:"))
        );
    }

    #[test]
    fn token_estimate_rounds_up() {
        let mut ledger = Ledger::new();
        ledger.push("abcde");
        assert_eq!(ledger.tokens(), 2);
    }

    #[test]
    fn a_single_fact_can_be_compacted() {
        let mut ledger = Ledger::new();
        ledger.push("old fact");
        ledger.compact("summary");
        assert_eq!(ledger.lines(), &["SUMMARY: summary".to_owned()]);
    }

    #[test]
    fn updates_do_not_prevent_compaction() {
        let mut ledger = Ledger::new();
        ledger.push("UserUpdate: keep");
        ledger.push("old fact");
        ledger.compact("summary");
        assert_eq!(
            ledger.lines(),
            &["SUMMARY: summary".to_owned(), "UserUpdate: keep".to_owned()]
        );
    }
}
