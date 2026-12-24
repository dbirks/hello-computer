//! Parser for the compact, coordinate-free action strings.

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CompactAction {
    pub verb: String,
    pub target: String,
    pub text: String,
    pub replace: bool,
    pub submit: bool,
    pub risky: bool,
}

const VERBS: &[&str] = &[
    "click",
    "double_click",
    "right_click",
    "hover",
    "fill",
    "key",
    "scroll_down",
    "scroll_up",
];

/// Parses one compact action. Only a leading `!` is a risk marker; markers
/// inside the target or text remain ordinary text. Fill text is split at the
/// first ` = `, so later separators belong to the text.
pub(crate) fn parse_action_line(line: &str, max_words: usize) -> Option<CompactAction> {
    let mut rest = line.trim_start();
    let risky = rest.starts_with('!');
    if risky {
        rest = rest[1..].trim_start();
    }
    let verb_end = rest.find(char::is_whitespace)?;
    let verb = rest[..verb_end].to_owned();
    if !VERBS.contains(&verb.as_str()) {
        return None;
    }
    let rest = rest[verb_end..].trim_start();
    if rest.is_empty() {
        return None;
    }

    let (target, text, replace, submit) = if verb == "fill" {
        let (target, text) = rest.split_once(" = ")?;
        let (target, target_replace, target_submit) = fill_flags(target);
        let (text, text_replace, text_submit) = fill_flags(text);
        (
            target,
            text,
            target_replace || text_replace,
            target_submit || text_submit,
        )
    } else if verb == "key" {
        if let Some((target, text)) = rest.split_once(" = ") {
            (target.to_owned(), text.to_owned(), false, false)
        } else {
            // The compact key form names the combination after the verb.
            (rest.to_owned(), rest.to_owned(), false, false)
        }
    } else {
        (rest.to_owned(), String::new(), false, false)
    };
    let target = cut_words(&target, max_words);
    if target.is_empty() {
        return None;
    }
    Some(CompactAction {
        verb,
        target,
        text,
        replace,
        submit,
        risky,
    })
}

/// Cuts rather than rejects an over-long target or completion condition.
pub(crate) fn cut_words(text: &str, maximum: usize) -> String {
    text.split_whitespace()
        .take(maximum)
        .collect::<Vec<_>>()
        .join(" ")
}

/// Reads fill flags only at the end. If no flag is present, the original text
/// is returned byte-for-byte, including any line breaks or trailing spaces.
fn fill_flags(text: &str) -> (String, bool, bool) {
    let core_end = text.trim_end_matches([' ', '\t', '\r', '\n']).len();
    let mut core = text[..core_end].to_owned();
    let mut replace = false;
    let mut submit = false;
    loop {
        if let Some(prefix) = core.strip_suffix(" >enter") {
            core = prefix.to_owned();
            submit = true;
        } else if let Some(prefix) = core.strip_suffix(" >replace") {
            core = prefix.to_owned();
            replace = true;
        } else {
            break;
        }
    }
    if replace || submit {
        (core, replace, submit)
    } else {
        (text.to_owned(), false, false)
    }
}

#[cfg(test)]
mod tests {
    // Test fixtures use unwrap to keep the assertions readable.
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn parses_risky_fill_and_only_the_first_separator() {
        let action = parse_action_line(
            "!fill Search songs field = Dry Season = Special >replace >enter",
            10,
        )
        .unwrap();
        assert_eq!(action.verb, "fill");
        assert_eq!(action.target, "Search songs field");
        assert_eq!(action.text, "Dry Season = Special");
        assert!(action.replace);
        assert!(action.submit);
        assert!(action.risky);
    }

    #[test]
    fn preserves_line_breaks_bangs_and_internal_markers() {
        let action = parse_action_line("fill field = first ! line\nsecond >enter", 10).unwrap();
        assert_eq!(action.text, "first ! line\nsecond");
        assert!(action.submit);
        let action = parse_action_line("fill field = a >enter b ! c", 10).unwrap();
        assert_eq!(action.text, "a >enter b ! c");
        assert!(!action.submit);
        assert!(!action.risky);
    }

    #[test]
    fn accepts_suffix_before_a_formatting_newline() {
        let action = parse_action_line("fill field = text >enter\n", 10).unwrap();
        assert_eq!(action.text, "text");
        assert!(action.submit);
    }

    #[test]
    fn cuts_targets_and_rejects_unreadable_lines() {
        let action = parse_action_line("click one two three four", 3).unwrap();
        assert_eq!(action.target, "one two three");
        assert!(parse_action_line("wait page", 10).is_none());
        assert!(parse_action_line("unknown target", 10).is_none());
        assert!(parse_action_line("fill field without separator", 10).is_none());
        assert!(parse_action_line("click", 10).is_none());
    }

    #[test]
    fn key_form_keeps_the_combination() {
        let action = parse_action_line("key ctrl+enter", 10).unwrap();
        assert_eq!(action.target, "ctrl+enter");
        assert_eq!(action.text, "ctrl+enter");
        let action = parse_action_line("key search field = enter", 10).unwrap();
        assert_eq!(action.target, "search field");
        assert_eq!(action.text, "enter");
    }
}
