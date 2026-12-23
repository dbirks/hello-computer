//! The first action of a still-streaming planner answer.
//!
//! The planner writes its answer field by field, in the schema's own
//! order: `seen`, the action and its fields, `progress`, then `otherwise`
//! and `then`. The first action can run as soon as `progress` closes,
//! without waiting for the follow-up lists; this module lifts that prefix
//! out of the partial text.
//!
//! The scan is character by character, with a depth counter and string
//! and escape state. It never searches raw text for field names, because
//! string values may contain them — and braces and quotes too — and a
//! search would cut the answer at the wrong place.

use serde_json::{Map, Value};

/// The fields the direct parser needs with no default of its own. An
/// answer missing one is not a first action yet, whatever else it carries.
const REQUIRED_FIELDS: [&str; 7] = ["seen", "action", "target", "x", "y", "text", "risky"];

/// The field whose closure marks the first action complete: everything
/// the action needs has been written by then, and `otherwise` and `then`
/// follow.
const ACTION_DONE: &str = "progress";

/// The complete first action, or `None` while the partial answer has not
/// reached it: cut before `progress` closes, missing a required field, or
/// not starting with a JSON object at all. Leading prose or a code fence
/// stays `None`: the full answer goes through the normal parser when the
/// stream ends.
pub(crate) fn first_action(partial: &str) -> Option<Value> {
    let text = partial.trim_start();
    let mut rest = text.strip_prefix('{')?;
    let mut object = Map::new();
    let mut progress_seen = false;
    loop {
        rest = skip_whitespace(rest);
        if rest.is_empty() {
            // Cut mid-answer: nothing complete to return yet.
            return None;
        }
        if rest.starts_with('}') {
            // The object ended: without `progress` it never was a first
            // action, and whatever came before is all there is.
            return finished(object, progress_seen);
        }
        if rest.starts_with(',') {
            // A comma where a key should be: malformed, not ours to fix.
            return None;
        }
        let (key, after) = parse_string(rest)?;
        let after = skip_whitespace(after);
        let after = after.strip_prefix(':')?;
        let (value, after) = parse_value(skip_whitespace(after))?;
        object.insert(key.to_owned(), value);
        if key == ACTION_DONE {
            progress_seen = true;
            // The earliest a first action can be complete. A required
            // field missing means the answer is out of the schema's
            // order; keep scanning rather than acting on a fragment.
            if let Some(value) = complete(object.clone()) {
                return Some(value);
            }
        }
        let after = skip_whitespace(after);
        if let Some(after) = after.strip_prefix(',') {
            rest = after;
        } else if after.starts_with('}') {
            // The object ends here: the first action is complete only if
            // `progress` arrived and every required field is present.
            return finished(object, progress_seen);
        } else {
            // Malformed: a key or a comma is missing.
            return None;
        }
    }
}

/// The first action once every required field is present, or `None`.
fn complete(object: Map<String, Value>) -> Option<Value> {
    if REQUIRED_FIELDS
        .iter()
        .any(|field| !object.contains_key(*field))
    {
        return None;
    }
    Some(Value::Object(object))
}

/// The object at the end of the scan: a first action only if `progress`
/// arrived and every required field is present.
fn finished(object: Map<String, Value>, progress_seen: bool) -> Option<Value> {
    progress_seen.then(|| complete(object)).flatten()
}

fn skip_whitespace(text: &str) -> &str {
    text.trim_start_matches([' ', '\t', '\r', '\n'])
}

/// One JSON string at the start of `text`. The content is the raw slice
/// between the quotes; escapes are skipped, never interpreted, so a
/// string value carrying `\"`, a brace or the word `then` cannot end it
/// early. `None` while the string has not closed yet.
fn parse_string(text: &str) -> Option<(&str, &str)> {
    let rest = text.strip_prefix('"')?;
    let mut escaped = false;
    for (offset, byte) in rest.bytes().enumerate() {
        if escaped {
            escaped = false;
            continue;
        }
        match byte {
            b'\\' => escaped = true,
            b'"' => return Some((&rest[..offset], &rest[offset + 1..])),
            _ => {}
        }
    }
    None
}

/// One value at the start of `text`: an object or array parsed whole, a
/// string parsed through serde so its escapes are validated, or a scalar.
fn parse_value(text: &str) -> Option<(Value, &str)> {
    match text.chars().next()? {
        '{' | '[' => parse_container(text),
        '"' => {
            let end = string_end(text)?;
            let value: Value = serde_json::from_str(&text[..end]).ok()?;
            Some((value, &text[end..]))
        }
        _ => parse_scalar(text),
    }
}

/// The index just past the closing quote of the string at the start of
/// `text`, or `None` while the string has not closed yet.
fn string_end(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    if bytes.first() != Some(&b'"') {
        return None;
    }
    let mut escaped = false;
    for (offset, byte) in bytes.iter().enumerate().skip(1) {
        if escaped {
            escaped = false;
            continue;
        }
        match byte {
            b'\\' => escaped = true,
            b'"' => return Some(offset + 1),
            _ => {}
        }
    }
    None
}

/// An object or array value at the start of `text`, parsed whole. The
/// scan counts depth and tracks string and escape state, so braces and
/// brackets inside strings cannot end it early.
fn parse_container(text: &str) -> Option<(Value, &str)> {
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    for (offset, byte) in text.bytes().enumerate() {
        if in_string {
            if escaped {
                escaped = false;
            } else {
                match byte {
                    b'\\' => escaped = true,
                    b'"' => in_string = false,
                    _ => {}
                }
            }
            continue;
        }
        match byte {
            b'"' => in_string = true,
            b'{' | b'[' => depth += 1,
            b'}' | b']' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    let value: Value = serde_json::from_str(&text[..=offset]).ok()?;
                    return Some((value, &text[offset + 1..]));
                }
            }
            _ => {}
        }
    }
    None
}

/// A number, boolean or null value: it ends at the first delimiter
/// outside the value. A cut in the middle of the number fails the parse
/// or leaves the answer cut, and waits for the next partial.
fn parse_scalar(text: &str) -> Option<(Value, &str)> {
    let end = text
        .find([',', '}', ']', ' ', '\t', '\r', '\n'])
        .unwrap_or(text.len());
    let value: Value = serde_json::from_str(text[..end].trim_end()).ok()?;
    Some((value, &text[end..]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The sample answer, in the schema's own field order. `HEAD` ends
    /// exactly where `progress` closes, so a test can cut the sample at
    /// every byte and know the first moment the prefix is complete. The
    /// `text` value carries an escaped quote, a brace and the word
    /// `then`, which a raw-text search would cut on.
    const HEAD: &str = concat!(
        r#"{"seen": "A list is open.", "#,
        r#""action": "type", "#,
        r#""target": "the field", "#,
        r#""x": 42, "#,
        r#""y": 80, "#,
        r#""text": "a \"then\" {brace} inside", "#,
        r#""replace": false, "#,
        r#""submit": false, "#,
        r#""amount": 0, "#,
        r#""why_risky": "", "#,
        r#""risky": false, "#,
        r#""progress": "the field holds the text""#,
    );
    const TAIL: &str = concat!(
        r#", "otherwise": [], "#,
        r#""then": [{"expect": "the field is filled", "#,
        r#""action": "click", "#,
        r#""target": "the button", "#,
        r#""text": "", "#,
        r#""replace": false, "#,
        r#""submit": false, "#,
        r#""amount": 0, "#,
        r#""risky": false}]"#,
        "}",
    );
    /// The whole sample: `HEAD` with `TAIL` appended.
    fn sample() -> String {
        format!("{HEAD}{TAIL}")
    }

    /// The object the prefix must be: every complete top-level field at
    /// the moment `progress` closes, and nothing of the tail.
    fn expected_prefix() -> Value {
        json!({
            "seen": "A list is open.",
            "action": "type",
            "target": "the field",
            "x": 42,
            "y": 80,
            "text": "a \"then\" {brace} inside",
            "replace": false,
            "submit": false,
            "amount": 0,
            "why_risky": "",
            "risky": false,
            "progress": "the field holds the text",
        })
    }

    #[test]
    fn every_cut_point_before_progress_is_none_and_after_it_is_some() {
        let sample = sample();
        for cut in 0..=sample.len() {
            let found = first_action(&sample[..cut]);
            if cut < HEAD.len() {
                assert!(
                    found.is_none(),
                    "cut at {cut} is before `progress` closes, got {found:?}"
                );
            } else {
                assert_eq!(
                    found,
                    Some(expected_prefix()),
                    "cut at {cut} is at or after `progress` closing"
                );
            }
        }
    }

    #[test]
    fn the_prefix_survives_quotes_braces_and_the_word_then_in_strings() {
        // The whole sample parses, and the tricky `text` value comes
        // through with its escapes resolved: the scan never searched raw
        // text for a field name or a brace.
        let found = first_action(&sample()).expect("the full answer has a prefix");
        assert_eq!(found, expected_prefix());
        assert_eq!(
            found.get("text").and_then(Value::as_str),
            Some("a \"then\" {brace} inside")
        );
    }

    #[test]
    fn leading_prose_or_a_code_fence_stays_none() {
        let sample = sample();
        let prose = format!("Sure, here it is: {sample}");
        assert!(first_action(&prose).is_none());
        let fenced = format!("```json\n{sample}\n```");
        assert!(first_action(&fenced).is_none());
        assert!(first_action("").is_none());
        assert!(first_action("{").is_none());
    }

    #[test]
    fn a_missing_required_field_keeps_the_answer_none() {
        // The answer skips `risky`: without it the direct parser cannot
        // build an action, so the prefix is not a first action, however
        // much of the answer arrives.
        let sample = sample();
        let without_risky = sample.replace(r#""risky": false, "#, "");
        assert!(first_action(&without_risky).is_none());
        // The cut at the same moment `progress` closes, in the shorter
        // answer: still none, the required field never arrives.
        let cut = HEAD.len() - r#""risky": false, "#.len();
        assert!(first_action(&without_risky[..cut]).is_none());
    }

    #[test]
    fn an_answer_out_of_schema_order_waits_for_every_field() {
        // `progress` first, the action fields after it: the prefix is
        // only complete once the whole object has arrived.
        let shuffled = concat!(
            r#"{"progress": "done", "#,
            r#""seen": "a list", "action": "click", "target": "the button", "#,
            r#""x": 1, "y": 2, "text": "", "risky": false}"#,
        );
        assert!(first_action(&shuffled[..shuffled.len() - 1]).is_none());
        let found = first_action(shuffled).expect("the full answer has a prefix");
        assert_eq!(found.get("action").and_then(Value::as_str), Some("click"));
    }
}
