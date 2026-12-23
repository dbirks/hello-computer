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
