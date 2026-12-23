//! What the user must see before a risky action: the model's own sentence
//! about it, and the details in the text the agent typed or is about to type
//! that the user never gave.

use agent_types::Action;

use crate::policy::confirm_question;

/// The model's sentence about a risky action is a claim, not a fact. It
/// follows the engine's question on one line and is cut at this length, so
/// a long sentence can inform the confirmation without crowding it out.
const WHY_RISKY_LIMIT: usize = 200;

/// Shown when the model gave no usable sentence for a risky action, either
/// because it left `why_risky` empty or because the engine itself marked the
/// action risky.
const NO_DETAILS: &str = "The agent gave no details.";

/// Builds the confirmation question for a risky action.
///
/// The shared base question names the engine's action and target, and for a
/// fill it already shows the text that would be typed; the model's sentence
/// follows, so it can inform the question but never replace it. When the
/// model gave no usable sentence, the question says so. Details in the text
/// the agent typed, or is about to type with a fill, that appear in none of
/// the goal, the corrections and the answers are listed last; they may
/// still be right, for instance copied from the screen, so this informs the
/// user and never blocks the action.
pub(super) fn confirmation_question(
    action: &Action,
    target: &str,
    risk: bool,
    why_risky: &str,
    goal: &str,
    user_lines: &[String],
    typed: &[String],
) -> String {
    let mut question = confirm_question(action, target);
    let why = one_line(why_risky);
    if risk && !why.is_empty() {
        question.push(' ');
        question.push_str(&why);
    } else {
        question.push(' ');
        question.push_str(NO_DETAILS);
    }
    let mut user_text = String::from(goal);
    for line in user_lines {
        user_text.push('\n');
        user_text.push_str(line);
    }
    // The fill being confirmed has not been typed yet, but its text is the
    // agent's all the same, so it is checked like the texts typed so far.
    let mut texts: Vec<String> = typed.to_vec();
    if let Action::Fill { text, .. } = action
        && !text.is_empty()
    {
        texts.push(text.clone());
    }
    let unknown = unprovided_details(&texts, &user_text);
    if !unknown.is_empty() {
        question.push_str(" Not from you: ");
        question.push_str(&unknown.join(", "));
        question.push('.');
    }
    question
}

/// Puts the text on one line and cuts it at WHY_RISKY_LIMIT characters.
fn one_line(text: &str) -> String {
    let mut line = String::new();
    let mut pending_space = false;
    for ch in text.chars() {
        if ch.is_whitespace() {
            pending_space = true;
            continue;
        }
        if pending_space && !line.is_empty() {
            line.push(' ');
        }
        pending_space = false;
        line.push(ch);
    }
    let clipped: String = line.chars().take(WHY_RISKY_LIMIT).collect();
    clipped.trim_end().to_owned()
}

/// The details (an email address, a web address, a phone number or a money
/// amount) that appear in the given texts but in none of the goal, the
/// corrections and the answers, in the order the texts were produced,
/// each one reported once.
pub(super) fn unprovided_details(typed: &[String], user_text: &str) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for text in typed {
        for detail in details_in(text) {
            if provided(&detail, user_text) {
                continue;
            }
            let key = detail.to_lowercase();
            if !seen.contains(&key) {
                seen.push(key);
                found.push(detail);
            }
        }
    }
    found
}

/// Whether the user's own words contain the detail. Formatting stays
/// quiet: the same address in another case, or a phone number with other
/// separators, still counts as given. A miss here only means the question
/// stays silent, which is the safe direction for this check.
fn provided(detail: &str, user_text: &str) -> bool {
    let detail = detail.to_lowercase();
    let user = user_text.to_lowercase();
    if user.contains(&detail) {
        return true;
    }
    let squeeze =
        |text: &str| -> String { text.chars().filter(|ch| ch.is_alphanumeric()).collect() };
    squeeze(&user).contains(&squeeze(&detail))
}

/// The top-level labels that make a bare dot-separated token look like a
/// web address. Deliberately short: an unknown top-level label simply means
/// the check stays quiet about that token.
const WEB_TAILS: &[&str] = &[
    "com", "org", "net", "edu", "gov", "info", "biz", "app", "dev", "io", "xyz", "co", "uk", "de",
    "fr", "es", "it", "nl", "se", "no", "fi", "dk", "pl", "cz", "at", "ch", "be", "ie", "pt", "ru",
    "jp", "cn", "in", "br", "ca", "au", "nz",
];

/// The currency words and codes that turn a number into a money amount.
const CURRENCY_WORDS: &[&str] = &[
    "usd", "eur", "gbp", "jpy", "chf", "cad", "aud", "cny", "inr", "brl", "dollar", "dollars",
    "euro", "euros", "pound", "pounds", "yen",
];

/// The candidate details in one text, in the order they appear.
fn details_in(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut spans: Vec<(usize, String)> = Vec::new();
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i] == '@'
            && let Some((start, end, email)) = email_around(&chars, i)
        {
            spans.push((start, email));
            i = end;
            continue;
        }
        if let Some((end, web)) = web_address_at(&chars, i) {
            spans.push((i, web));
            i = end;
            continue;
        }
        if let Some((end, phone)) = phone_at(&chars, i) {
            spans.push((i, phone));
            i = end;
            continue;
        }
        if let Some((end, amount)) = money_at(&chars, i) {
            spans.push((i, amount));
            i = end;
            continue;
        }
        i += 1;
    }
    spans.sort_by_key(|(start, _)| *start);
    spans.into_iter().map(|(_, detail)| detail).collect()
}

/// The email address that ends at `at`, the '@' position, when one is
/// there: a local part, then a domain with a dot and a letter top-level
/// label. Sentence punctuation after the address is not part of it.
fn email_around(chars: &[char], at: usize) -> Option<(usize, usize, String)> {
    let mut start = at;
    while start > 0 && is_email_local(chars[start - 1]) {
        start -= 1;
    }
    if start == at {
        return None;
    }
    let mut end = at + 1;
    while end < chars.len() && is_domain_char(chars[end]) {
        end += 1;
    }
    while end > at + 1 && !chars[end - 1].is_alphanumeric() {
        end -= 1;
    }
    let local: String = chars[start..at].iter().collect();
    let domain: String = chars[at + 1..end].iter().collect();
    if !valid_domain(&domain) {
        return None;
    }
    Some((start, end, format!("{local}@{domain}")))
}

fn is_email_local(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '%' | '+' | '-')
}

fn is_domain_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch == '.' || ch == '-'
}

/// A domain has at least one dot, every label is a valid piece, and the
/// last one is at least two letters, so a stray '@' is not an address.
fn valid_domain(domain: &str) -> bool {
    let labels: Vec<&str> = domain.split('.').collect();
    let Some(last) = labels.last() else {
        return false;
    };
    labels.len() >= 2
        && labels.iter().all(|label| {
            !label.is_empty()
                && label
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || ch == '-')
        })
        && last.chars().count() >= 2
        && last.chars().all(|ch| ch.is_ascii_alphabetic())
}

/// A web address at `i`: an http(s) URL, a "www." address, or a bare
/// domain with a known top-level label.
fn web_address_at(chars: &[char], i: usize) -> Option<(usize, String)> {
    if starts_with_ci(chars, i, "http://") || starts_with_ci(chars, i, "https://") {
        let scheme_end = i + if starts_with_ci(chars, i, "https://") {
            8
        } else {
            7
        };
        let end = url_end(chars, i);
        if end > scheme_end {
            return Some((end, chars[i..end].iter().collect()));
        }
        return None;
    }
    if starts_with_ci(chars, i, "www.") {
        let end = url_end(chars, i);
        if end > i + 4 {
            return Some((end, chars[i..end].iter().collect()));
        }
        return None;
    }
    let mut end = i;
    while end < chars.len() && is_domain_char(chars[end]) {
        end += 1;
    }
    // A sentence period after the domain is not part of it.
    while end > i && chars[end - 1] == '.' {
        end -= 1;
    }
    let token: String = chars[i..end].iter().collect();
    let (_, tail) = token.rsplit_once('.')?;
    if !WEB_TAILS.contains(&tail.to_lowercase().as_str()) {
        return None;
    }
    if token.split('.').any(str::is_empty) {
        return None;
    }
    Some((end, token))
}

fn starts_with_ci(chars: &[char], i: usize, prefix: &str) -> bool {
    prefix.chars().enumerate().all(|(offset, ch)| {
        chars
            .get(i + offset)
            .is_some_and(|at| at.eq_ignore_ascii_case(&ch))
    })
}

/// Up to the next whitespace, without trailing punctuation.
fn url_end(chars: &[char], start: usize) -> usize {
    let mut end = start;
    while end < chars.len() && !chars[end].is_whitespace() {
        end += 1;
    }
    while end > start && !chars[end - 1].is_alphanumeric() {
        end -= 1;
    }
    end
}

/// A phone number at `i`: seven to fifteen digits in groups separated by
/// dashes, parentheses, spaces or a leading plus. Dots are not separators
/// here, so a date such as 25.12.2026 stays out. A run of ten or more
/// digits counts without separators; shorter groups must carry one.
fn phone_at(chars: &[char], i: usize) -> Option<(usize, String)> {
    if !(chars[i].is_ascii_digit() || chars[i] == '+' || chars[i] == '(') {
        return None;
    }
    let mut end = i;
    while end < chars.len() && is_phone_char(chars[end]) {
        // Two spaces in a row end the number: the digits after them, if
        // any, belong to a second one.
        if chars[end] == ' ' && end + 1 < chars.len() && chars[end + 1] == ' ' {
            break;
        }
        end += 1;
    }
    while end > i && is_phone_pad(chars[end - 1]) {
        end -= 1;
    }
    let display: String = chars[i..end].iter().collect();
    let digits = chars[i..end]
        .iter()
        .filter(|ch| ch.is_ascii_digit())
        .count();
    let separated = chars[i..end]
        .iter()
        .any(|ch| matches!(ch, '-' | '(' | ')' | ' ' | '+'));
    if !(7..=15).contains(&digits) || (!separated && digits < 10) {
        return None;
    }
    Some((end, display))
}

fn is_phone_char(ch: char) -> bool {
    ch.is_ascii_digit() || matches!(ch, '+' | '-' | '(' | ')' | ' ')
}

fn is_phone_pad(ch: char) -> bool {
    matches!(ch, '+' | '-' | '(' | ')' | ' ')
}

/// A money amount at `i`: a currency symbol before digits, or digits
/// followed by a currency word or code standing on its own.
fn money_at(chars: &[char], i: usize) -> Option<(usize, String)> {
    let ch = chars[i];
    if matches!(ch, '$' | '\u{20ac}' | '\u{a3}') {
        let mut end = i + 1;
        if end < chars.len() && chars[end] == ' ' {
            end += 1;
        }
        let first_digit = end;
        end = amount_digits(chars, end);
        if end == first_digit {
            return None;
        }
        return Some((end, chars[i..end].iter().collect()));
    }
    if !ch.is_ascii_digit() {
        return None;
    }
    let end = amount_digits(chars, i);
    if end == i {
        return None;
    }
    let mut word_start = end;
    if word_start < chars.len() && chars[word_start] == ' ' {
        word_start += 1;
    }
    let word_end = currency_word_at(chars, word_start)?;
    Some((word_end, chars[i..word_end].iter().collect()))
}

/// Digits with optional thousand separators and one decimal part.
fn amount_digits(chars: &[char], mut end: usize) -> usize {
    let start = end;
    while end < chars.len() && chars[end].is_ascii_digit() {
        end += 1;
    }
    if end == start {
        return start;
    }
    // A comma counts only between digits, so "50, 60" stays two numbers.
    while end + 1 < chars.len() && chars[end] == ',' && chars[end + 1].is_ascii_digit() {
        end += 1;
        while end < chars.len() && chars[end].is_ascii_digit() {
            end += 1;
        }
    }
    // One decimal part, and only when digits follow it.
    if end + 1 < chars.len() && chars[end] == '.' && chars[end + 1].is_ascii_digit() {
        end += 1;
        while end < chars.len() && chars[end].is_ascii_digit() {
            end += 1;
        }
    }
    end
}

/// The end of a currency word at `start`, when one is there. The word must
/// stand alone, not be the start of a longer word.
fn currency_word_at(chars: &[char], start: usize) -> Option<usize> {
    for word in CURRENCY_WORDS {
        let word: Vec<char> = word.chars().collect();
        if start + word.len() > chars.len() {
            continue;
        }
        let matches = word
            .iter()
            .enumerate()
            .all(|(offset, ch)| chars[start + offset].eq_ignore_ascii_case(ch));
        let ends =
            start + word.len() == chars.len() || !chars[start + word.len()].is_ascii_alphanumeric();
        if matches && ends {
            return Some(start + word.len());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use agent_types::{MouseButton, NormPoint};

    use super::*;

    fn click() -> Action {
        Action::Click {
            at: NormPoint::new(0.5, 0.5),
            button: MouseButton::Left,
            count: 1,
        }
    }

    fn typed(text: &str) -> Vec<String> {
        vec![text.to_owned()]
    }

    fn fill(text: &str) -> Action {
        Action::Fill {
            at: NormPoint::new(0.5, 0.5),
            text: text.to_owned(),
            replace: false,
            submit: false,
        }
    }

    fn clearing_fill() -> Action {
        Action::Fill {
            at: NormPoint::new(0.5, 0.5),
            text: String::new(),
            replace: true,
            submit: false,
        }
    }

    #[test]
    fn the_example_question_reads_exactly_right() {
        // The engine's action and target come first; the model's sentence
        // follows; the address the user never gave is listed last.
        let question = confirmation_question(
            &click(),
            "Send button",
            true,
            "This sends \"Fwd: Invoice 2214\" to accounting@example.com.",
            "Forward the invoice to the accounting team",
            &[],
            &typed("accounting@example.com"),
        );
        assert_eq!(
            question,
            "Confirm click \"Send button\"? This sends \"Fwd: Invoice 2214\" to \
             accounting@example.com. Not from you: accounting@example.com."
        );
    }

    #[test]
    fn an_address_the_user_gave_is_not_reported() {
        let question = confirmation_question(
            &click(),
            "Send button",
            true,
            "This sends the invoice to accounting@example.com.",
            "Forward it",
            &["to accounting@example.com".to_owned()],
            &typed("accounting@example.com"),
        );
        assert_eq!(
            question,
            "Confirm click \"Send button\"? This sends the invoice to \
             accounting@example.com."
        );
    }

    #[test]
    fn an_empty_sentence_shows_no_details() {
        for why in ["", "   ", "\n\t"] {
            let question =
                confirmation_question(&click(), "Send button", true, why, "goal", &[], &[]);
            assert_eq!(
                question,
                "Confirm click \"Send button\"? The agent gave no details."
            );
        }
    }

    #[test]
    fn an_engine_marked_risk_shows_no_details_even_with_a_sentence() {
        // risk=false means the model did not mark the action; the engine
        // got there on its own, so there is no model sentence to show.
        let question = confirmation_question(
            &click(),
            "Send button",
            false,
            "This sends the invoice.",
            "goal",
            &[],
            &[],
        );
        assert_eq!(
            question,
            "Confirm click \"Send button\"? The agent gave no details."
        );
    }

    #[test]
    fn a_risky_fill_is_checked_before_its_text_is_typed() {
        // The fill has not run yet, so nothing was typed; the text it would
        // type is checked as it stands, and the base question already shows
        // it.
        let question = confirmation_question(
            &fill("accounting@example.com"),
            "To field",
            true,
            "This sends the invoice to accounting@example.com.",
            "Forward the invoice to the accounting team",
            &[],
            &[],
        );
        assert_eq!(
            question,
            "Confirm filling \"To field\" with \"accounting@example.com\"? \
             This sends the invoice to accounting@example.com. \
             Not from you: accounting@example.com."
        );
    }

    #[test]
    fn a_fill_text_the_user_gave_is_not_flagged() {
        let question = confirmation_question(
            &fill("accounting@example.com"),
            "To field",
            true,
            "This sends the invoice to accounting@example.com.",
            "Forward it",
            &["to accounting@example.com".to_owned()],
            &[],
        );
        assert_eq!(
            question,
            "Confirm filling \"To field\" with \"accounting@example.com\"? \
             This sends the invoice to accounting@example.com."
        );
    }

    #[test]
    fn a_clearing_fill_has_no_text_to_check() {
        let question =
            confirmation_question(&clearing_fill(), "Search field", true, "", "goal", &[], &[]);
        assert_eq!(
            question,
            "Confirm clearing \"Search field\"? The agent gave no details."
        );
    }

    #[test]
    fn a_long_sentence_stays_one_line_and_is_cut_at_200_characters() {
        let why = format!("This sends {} ", "x".repeat(300));
        let question = confirmation_question(&click(), "Send button", true, &why, "goal", &[], &[]);
        let expected = format!(
            "Confirm click \"Send button\"? This sends {}",
            "x".repeat(189)
        );
        assert_eq!(question, expected);
        assert!(!question.contains("The agent gave no details"));
    }

    #[test]
    fn a_sentence_with_newlines_stays_one_line() {
        let question = confirmation_question(
            &click(),
            "Send button",
            true,
            "This sends\n  the invoice\n to the team.",
            "goal",
            &[],
            &[],
        );
        assert_eq!(
            question,
            "Confirm click \"Send button\"? This sends the invoice to the team."
        );
    }

    #[test]
    fn several_missing_details_join_one_sentence() {
        let question = confirmation_question(
            &click(),
            "Send button",
            true,
            "",
            "goal",
            &[],
            &typed("a@x.com b@y.com"),
        );
        assert_eq!(
            question,
            "Confirm click \"Send button\"? The agent gave no details. \
             Not from you: a@x.com, b@y.com."
        );
    }

    #[test]
    fn email_case_and_punctuation_do_not_hide_it_from_the_user() {
        // Typed with another case and a sentence period after it.
        assert!(
            unprovided_details(
                &typed("Accounting@Example.com."),
                "please email accounting@example.com"
            )
            .is_empty()
        );
        // Leading words and a trailing comma are not part of the address.
        assert!(
            unprovided_details(
                &typed("to: accounting@example.com, thanks"),
                "accounting@example.com"
            )
            .is_empty()
        );
    }

    #[test]
    fn several_addresses_report_only_the_missing_ones() {
        let found = unprovided_details(
            &typed("a@example.com and b@example.com"),
            "send to a@example.com",
        );
        assert_eq!(found, vec!["b@example.com".to_owned()]);
    }

    #[test]
    fn a_repeated_address_is_reported_once() {
        let found = unprovided_details(
            &["x@example.com".to_owned(), "again x@example.com".to_owned()],
            "",
        );
        assert_eq!(found, vec!["x@example.com".to_owned()]);
    }

    #[test]
    fn a_stray_at_sign_is_not_an_address() {
        assert!(unprovided_details(&typed("50% off @ home"), "").is_empty());
        assert!(unprovided_details(&typed("a@b"), "").is_empty());
    }

    #[test]
    fn phone_formatting_differences_count_as_given() {
        assert!(
            unprovided_details(
                &typed("call me at (555) 123-4567"),
                "my number is 555-123-4567"
            )
            .is_empty()
        );
        let found = unprovided_details(&typed("call 555-987-6543"), "my number is 555-123-4567");
        assert_eq!(found, vec!["555-987-6543".to_owned()]);
    }

    #[test]
    fn web_addresses_are_reported_when_the_user_never_gave_them() {
        let found = unprovided_details(
            &typed("open https://shop.example.com/checkout now"),
            "the shop",
        );
        assert_eq!(found, vec!["https://shop.example.com/checkout".to_owned()]);
        assert!(
            unprovided_details(&typed("open www.example.com"), "open www.example.com").is_empty()
        );
    }

    #[test]
    fn money_amounts_need_a_symbol_or_a_currency_word() {
        let found = unprovided_details(&typed("pay 25 dollars"), "what is the total");
        assert_eq!(found, vec!["25 dollars".to_owned()]);
        assert!(unprovided_details(&typed("pay $25"), "pay $25").is_empty());
        // A bare number is not a money amount.
        assert!(unprovided_details(&typed("order 12345678"), "").is_empty());
    }

    #[test]
    fn dates_and_plain_numbers_stay_quiet() {
        assert!(unprovided_details(&typed("due 25.12.2026"), "").is_empty());
        assert!(unprovided_details(&typed("item 50, 60"), "").is_empty());
        assert!(unprovided_details(&typed("Tin Travel Candle"), "").is_empty());
    }
}
