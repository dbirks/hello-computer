//! Deterministic JSON-pointer oracle operations.

use serde_json::Value;

use crate::scenario::{Check, Op};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckOutcome {
    pub passed: bool,
    pub detail: String,
}

/// Resolves an RFC 6901 pointer. Invalid pointers and missing array elements do not resolve.
#[must_use]
pub fn resolve_pointer<'a>(state: &'a Value, pointer: &str) -> Option<&'a Value> {
    if !pointer.starts_with('/') {
        return None;
    }
    let mut current = state;
    for raw in pointer[1..].split('/') {
        let token = raw.replace("~1", "/").replace("~0", "~");
        current = match current {
            Value::Object(object) => object.get(&token)?,
            Value::Array(array) => {
                let index = token.parse::<usize>().ok()?;
                array.get(index)?
            }
            _ => return None,
        };
    }
    Some(current)
}

pub fn evaluate(state: &Value, check: &Check) -> CheckOutcome {
    let actual = resolve_pointer(state, &check.pointer);
    let expected = check.value.as_ref();
    let passed = match check.op {
        Op::Absent => actual.is_none(),
        Op::Exists => actual.is_some(),
        Op::NotContains => actual.is_none_or(|value| !contains(value, expected)),
        Op::Equals => actual.is_some_and(|value| equals(value, expected)),
        Op::Contains => actual.is_some_and(|value| contains(value, expected)),
        Op::Length => actual.is_some_and(|value| has_length(value, expected)),
    };
    let detail = match (check.op, actual) {
        (Op::Absent, None) | (Op::Exists, Some(_)) => "pointer resolved as expected".into(),
        (Op::NotContains, None) => "pointer is absent; not_contains passes".into(),
        _ => format!(
            "{} {} expected {}, actual {}",
            check.pointer,
            op_name(check.op),
            display(expected),
            display(actual)
        ),
    };
    CheckOutcome { passed, detail }
}

pub fn evaluate_all(state: &Value, checks: &[Check]) -> (bool, Vec<String>) {
    let mut failed = Vec::new();
    for check in checks {
        let outcome = evaluate(state, check);
        if !outcome.passed {
            failed.push(outcome.detail);
        }
    }
    (failed.is_empty(), failed)
}

fn op_name(op: Op) -> &'static str {
    match op {
        Op::Equals => "equals",
        Op::Contains => "contains",
        Op::NotContains => "not_contains",
        Op::Length => "length",
        Op::Exists => "exists",
        Op::Absent => "absent",
    }
}

fn display(value: Option<&Value>) -> String {
    value
        .and_then(|value| serde_json::to_string(value).ok())
        .unwrap_or_else(|| "<missing>".into())
}

/// String comparison is case-insensitive; arrays compare element by element.
fn equals(actual: &Value, expected: Option<&Value>) -> bool {
    let Some(expected) = expected else {
        return false;
    };
    match (actual, expected) {
        (Value::String(actual), Value::String(expected)) => {
            actual.to_lowercase() == expected.to_lowercase()
        }
        (Value::Array(actual), Value::Array(expected)) => {
            actual.len() == expected.len()
                && actual
                    .iter()
                    .zip(expected)
                    .all(|(actual, expected)| equals(actual, Some(expected)))
        }
        (Value::Object(actual), Value::Object(expected)) => {
            actual.len() == expected.len()
                && actual.iter().all(|(key, actual)| {
                    expected
                        .get(key)
                        .is_some_and(|expected| equals(actual, Some(expected)))
                })
        }
        _ => actual == expected,
    }
}

fn contains(actual: &Value, expected: Option<&Value>) -> bool {
    let Some(expected) = expected else {
        return false;
    };
    match actual {
        Value::String(actual) => match expected {
            Value::String(expected) => actual.to_lowercase().contains(&expected.to_lowercase()),
            _ => false,
        },
        Value::Array(actual) => match expected {
            Value::Array(expected) => expected
                .iter()
                .all(|expected| actual.iter().any(|actual| equals(actual, Some(expected)))),
            expected => actual.iter().any(|actual| equals(actual, Some(expected))),
        },
        _ => false,
    }
}

fn has_length(actual: &Value, expected: Option<&Value>) -> bool {
    let Some(expected) = expected else {
        return false;
    };
    let length = match actual {
        Value::String(value) => value.chars().count(),
        Value::Array(value) => value.len(),
        Value::Object(value) => value.len(),
        _ => return false,
    };
    match expected {
        Value::Number(number) => number.as_u64() == u64::try_from(length).ok(),
        Value::String(value) => value.parse::<usize>().ok() == Some(length),
        _ => false,
    }
}

#[cfg(test)]
mod tests;
