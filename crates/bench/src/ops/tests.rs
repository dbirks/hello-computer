// Test fixtures use unwrap to keep the assertions readable.
#![allow(clippy::unwrap_used)]

use serde_json::json;

use super::*;
use crate::scenario::Check;

fn check(pointer: &str, op: Op, value: Value) -> Check {
    Check::new(pointer, op, Some(value))
}

#[test]
fn pointers_support_escapes_and_array_indices() {
    let state = json!({"a/b": {"~key": [{"value": 3}]}});
    assert_eq!(
        resolve_pointer(&state, "/a~1b/~0key/0/value"),
        Some(&json!(3))
    );
    assert_eq!(resolve_pointer(&state, "/a~1b/~0key/2/value"), None);
    assert_eq!(resolve_pointer(&state, "a/b"), None);
}

#[test]
fn strings_and_arrays_compare_case_insensitively() {
    let state = json!({"text": "Hello WORLD", "items": ["One", "two"]});
    assert!(evaluate(&state, &check("/text", Op::Equals, json!("hello world"))).passed);
    assert!(evaluate(&state, &check("/text", Op::Contains, json!("world"))).passed);
    assert!(!evaluate(&state, &check("/text", Op::NotContains, json!("WORLD"))).passed);
    assert!(evaluate(&state, &check("/items", Op::Equals, json!(["one", "TWO"]))).passed);
    assert!(evaluate(&state, &check("/items", Op::Contains, json!("ONE"))).passed);
    assert!(!evaluate(&state, &check("/items", Op::Contains, json!("three"))).passed);
}

#[test]
fn missing_pointers_have_the_special_oracle_semantics() {
    let state = json!({"present": null});
    assert!(!evaluate(&state, &check("/missing", Op::Equals, json!(1))).passed);
    assert!(!evaluate(&state, &check("/missing", Op::Contains, json!(1))).passed);
    assert!(!evaluate(&state, &check("/missing", Op::Length, json!(1))).passed);
    assert!(!evaluate(&state, &check("/missing", Op::Exists, json!(null))).passed);
    assert!(evaluate(&state, &check("/missing", Op::Absent, json!(null))).passed);
    assert!(evaluate(&state, &check("/missing", Op::NotContains, json!(1))).passed);
    assert!(evaluate(&state, &check("/present", Op::Exists, json!(null))).passed);
    assert!(!evaluate(&state, &check("/present", Op::Absent, json!(null))).passed);
}

#[test]
fn length_supports_strings_arrays_and_objects() {
    let state = json!({"text": "héllo", "array": [1, 2], "object": {"a": 1}});
    assert!(evaluate(&state, &check("/text", Op::Length, json!(5))).passed);
    assert!(evaluate(&state, &check("/array", Op::Length, json!(2))).passed);
    assert!(evaluate(&state, &check("/object", Op::Length, json!("1"))).passed);
    assert!(!evaluate(&state, &check("/array", Op::Length, json!(3))).passed);
}

#[test]
fn all_checks_report_every_failure() {
    let state = json!({"value": "actual"});
    let checks = vec![
        check("/value", Op::Equals, json!("expected")),
        check("/value", Op::Contains, json!("missing")),
    ];
    let (passed, failed) = evaluate_all(&state, &checks);
    assert!(!passed);
    assert_eq!(failed.len(), 2);
}

fn sent_state() -> Value {
    json!({"sent": [
        {"to": ["priya@example.com"], "body": "I'll review your Q4 report before Monday", "replyTo": null},
        {"to": ["jordan@example.com"], "body": "Invoice 2214, payment due January 10", "replyTo": "m4"}
    ]})
}

#[test]
fn has_item_passes_when_one_item_satisfies_the_whole_table() {
    let outcome = evaluate(
        &sent_state(),
        &check(
            "/sent",
            Op::HasItem,
            json!({"to": "jordan@example.com", "body": ["2214", "january 10"], "replyTo": {"equals": "m4"}}),
        ),
    );
    assert!(outcome.passed);
    // The detail names the table and the count, never the item texts.
    assert!(
        outcome.detail.contains("1 of 2 items match"),
        "{}",
        outcome.detail
    );
    assert!(
        !outcome.detail.contains("Invoice 2214"),
        "{}",
        outcome.detail
    );
}

#[test]
fn has_item_fails_when_no_item_matches() {
    let outcome = evaluate(
        &sent_state(),
        &check(
            "/sent",
            Op::HasItem,
            json!({"to": "nobody@example.com", "body": "2214"}),
        ),
    );
    assert!(!outcome.passed);
    assert!(
        outcome.detail.contains("0 of 2 items match"),
        "{}",
        outcome.detail
    );
}

#[test]
fn has_item_does_not_count_half_matches_in_different_items() {
    // Priya's mail has the recipient, Jordan's has the body word; no single
    // item holds both, so the check must fail.
    let outcome = evaluate(
        &sent_state(),
        &check(
            "/sent",
            Op::HasItem,
            json!({"to": "priya@example.com", "body": "2214"}),
        ),
    );
    assert!(!outcome.passed);
}

#[test]
fn has_item_equals_demands_equality_not_substrings() {
    let state = json!({"sent": [{"replyTo": "m10"}]});
    assert!(
        evaluate(
            &state,
            &check("/sent", Op::HasItem, json!({"replyTo": {"equals": "m10"}})),
        )
        .passed
    );
    // "m1" is only a substring of "m10", so equality must reject it.
    assert!(
        !evaluate(
            &state,
            &check("/sent", Op::HasItem, json!({"replyTo": {"equals": "m1"}})),
        )
        .passed
    );
    // The equals rules are the same case-insensitive ones as the equals op.
    assert!(
        evaluate(
            &state,
            &check("/sent", Op::HasItem, json!({"replyTo": {"equals": "M10"}})),
        )
        .passed
    );
}

#[test]
fn has_item_missing_field_does_not_hold() {
    let outcome = evaluate(
        &sent_state(),
        &check(
            "/sent",
            Op::HasItem,
            json!({"to": "jordan@example.com", "subject": "invoice"}),
        ),
    );
    assert!(!outcome.passed);
}

#[test]
fn has_item_needs_a_list_and_a_table() {
    let state = json!({"sent": "not a list", "other": [{"x": 1}]});
    let outcome = evaluate(
        &state,
        &check("/sent", Op::HasItem, json!({"to": "jordan@example.com"})),
    );
    assert!(!outcome.passed);
    assert!(outcome.detail.contains("not a list"), "{}", outcome.detail);
    let missing = evaluate(
        &state,
        &check("/nowhere", Op::HasItem, json!({"to": "jordan@example.com"})),
    );
    assert!(!missing.passed);
    assert!(missing.detail.contains("<missing>"), "{}", missing.detail);
    // An empty table has no entries, so it matches the one item of the list.
    assert!(evaluate(&state, &check("/other", Op::HasItem, json!({})),).passed);
}
