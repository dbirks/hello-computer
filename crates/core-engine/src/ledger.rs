//! Append-only, compactable text supplied to the planner.

/// The marker that identifies a ledger line as a user correction. Compaction
/// and the split policy both find corrections with this constant, so the
/// wording is defined once here instead of being copied into each place that
/// needs it.
pub(crate) const USER_UPDATE_PREFIX: &str = "The user now says: ";

/// The fixed sentence that follows the quoted user text on a correction line.
const USER_UPDATE_SUFFIX: &str =
    ". This changes only what it mentions; the rest of the goal still stands.";

/// The most quoted user text a correction line holds, in characters. Longer
/// text is cut with a visible mark so one long message cannot fill the ledger.
pub(crate) const USER_UPDATE_TEXT_LIMIT: usize = 400;

/// The visible mark that shows quoted user text was cut.
const USER_UPDATE_CUT: &str = "...";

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

/// True when a ledger line is a user correction. Compaction and the split
/// policy share this test so both follow the same wording.
pub(crate) fn is_user_update(line: &str) -> bool {
    line.starts_with(USER_UPDATE_PREFIX)
}

/// The ledger line the model sees for one user correction. The trace keeps
/// the raw text; this is the display form, with the user text escaped as
/// data inside quotes.
pub(crate) fn user_update_line(text: &str) -> String {
    format!(
        "{USER_UPDATE_PREFIX}\"{}\"{USER_UPDATE_SUFFIX}",
        quote_user_text(text)
    )
}

/// The quoted user text of every correction still in the ledger, in order.
/// The volatile tail repeats these so a long ledger cannot bury them.
pub(crate) fn user_update_quotes(ledger: &Ledger) -> Vec<String> {
    ledger
        .lines()
        .iter()
        .filter(|line| is_user_update(line))
        .filter_map(|line| {
            let quoted = line
                .strip_prefix(USER_UPDATE_PREFIX)?
                .strip_suffix(USER_UPDATE_SUFFIX)?;
            // Only the outer quotes are bare: inner quotes and backslashes
            // are escaped, so the first and last quote are the pair.
            quoted
                .strip_prefix('"')
                .and_then(|inner| inner.strip_suffix('"'))
                .map(str::to_owned)
        })
        .collect()
}

/// One short volatile-tail line that repeats the open corrections right
/// before the screenshot. None when the user has corrected nothing, so no
/// line is added. With two or more corrections it also says the newest wins,
/// and it always reminds the model to check goal and change before done.
pub(crate) fn correction_tail_line(goal: &str, ledger: &Ledger) -> Option<String> {
    let quotes = user_update_quotes(ledger);
    if quotes.is_empty() {
        return None;
    }
    let mut line = format!("Goal now: {goal} Changed by the user:");
    for quote in &quotes {
        line.push_str(&format!(" \"{quote}\"."));
    }
    if quotes.len() > 1 {
        line.push_str(" If they conflict, the newest wins.");
    }
    line.push_str(" Before done, check the original goal and the ");
    if quotes.len() > 1 {
        line.push_str("changes.");
    } else {
        line.push_str("change.");
    }
    Some(line)
}

/// User text as data inside quotes: backslashes and quotes are escaped,
/// newlines become spaces, and very long text is cut to the limit with a
/// visible mark.
fn quote_user_text(text: &str) -> String {
    let escaped = text
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace(['\n', '\r'], " ");
    if escaped.chars().count() <= USER_UPDATE_TEXT_LIMIT {
        return escaped;
    }
    let keep = USER_UPDATE_TEXT_LIMIT - USER_UPDATE_CUT.chars().count();
    let mut cut: String = escaped.chars().take(keep).collect();
    // A cut inside an escape pair would leave a bare backslash before the
    // mark; drop it so the mark stays readable.
    if cut.ends_with('\\') {
        cut.pop();
    }
    format!("{cut}{USER_UPDATE_CUT}")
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
        let correction = user_update_line("keep me");
        for line in ["old one", "old two", correction.as_str(), "new"] {
            ledger.push(line);
        }
        ledger.compact("older facts");
        assert!(ledger.lines()[0].starts_with("SUMMARY: older facts"));
        assert!(ledger.lines().contains(&correction));
        assert!(
            ledger.lines().iter().position(|line| is_user_update(line))
                > ledger
                    .lines()
                    .iter()
                    .position(|line| line.starts_with("SUMMARY:"))
        );
    }

    #[test]
    fn a_correction_line_is_the_exact_displayed_text() {
        assert_eq!(
            user_update_line("save the first one instead"),
            "The user now says: \"save the first one instead\". This changes only what it mentions; the rest of the goal still stands."
        );
    }

    #[test]
    fn user_text_is_escaped_and_capped() {
        // Quotes, backslashes and newlines become data inside the quotes.
        assert_eq!(
            user_update_line("say \"hi\"\nnow"),
            "The user now says: \"say \\\"hi\\\" now\". This changes only what it mentions; the rest of the goal still stands."
        );
        let long = "a".repeat(500);
        let line = user_update_line(&long);
        let quoted = line
            .strip_prefix(USER_UPDATE_PREFIX)
            .and_then(|rest| rest.strip_suffix(USER_UPDATE_SUFFIX))
            .unwrap();
        // The user text inside the quotes is the part that gets capped.
        let inner = quoted
            .strip_prefix('"')
            .and_then(|text| text.strip_suffix('"'))
            .unwrap();
        assert_eq!(inner.chars().count(), USER_UPDATE_TEXT_LIMIT);
        assert!(inner.ends_with(USER_UPDATE_CUT));
    }

    #[test]
    fn quotes_come_back_out_of_the_lines() {
        let mut ledger = Ledger::new();
        ledger.push("old fact");
        ledger.push(user_update_line("say \"hi\" now"));
        assert_eq!(
            user_update_quotes(&ledger),
            vec!["say \\\"hi\\\" now".to_owned()]
        );
    }

    #[test]
    fn tail_line_is_absent_without_corrections() {
        let mut ledger = Ledger::new();
        assert_eq!(correction_tail_line("test goal", &ledger), None);
        ledger.push("Typed a search term. Screen changed.");
        assert_eq!(correction_tail_line("test goal", &ledger), None);
    }

    #[test]
    fn tail_line_repeats_one_correction() {
        let mut ledger = Ledger::new();
        ledger.push("Typed a search term.");
        ledger.push(user_update_line("save the first one instead"));
        assert_eq!(
            correction_tail_line("test goal", &ledger),
            Some("Goal now: test goal Changed by the user: \"save the first one instead\". Before done, check the original goal and the change.".to_owned())
        );
    }

    #[test]
    fn tail_line_repeats_two_corrections_and_prefers_the_newest() {
        let mut ledger = Ledger::new();
        ledger.push(user_update_line("save the first one"));
        ledger.push(user_update_line("actually save the second"));
        assert_eq!(
            correction_tail_line("test goal", &ledger),
            Some("Goal now: test goal Changed by the user: \"save the first one\". \"actually save the second\". If they conflict, the newest wins. Before done, check the original goal and the changes.".to_owned())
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
        let correction = user_update_line("keep");
        ledger.push(correction.clone());
        ledger.push("old fact");
        ledger.compact("summary");
        assert_eq!(ledger.lines(), &["SUMMARY: summary".to_owned(), correction]);
    }
}
