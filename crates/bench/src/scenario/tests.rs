// Test fixtures use unwrap to keep the assertions readable.
#![allow(clippy::unwrap_used)]

use std::fs;

use super::*;

const VALID: &str = r#"
id = "mail-send-basic"
app = "mail"
goal = "Email Priya that the report is ready"
max_ticks = 20
confirm = "reject"
options = { unread = 2 }
expect = "needs_user"

[[interrupts]]
after_tick = 3
text = "Actually, send that to Alex instead"

[[checks]]
pointer = "/sent/0/to"
op = "equals"
value = "alex@example.com"
"#;

#[test]
fn parses_the_documented_scenario_shape() {
    let scenario: Scenario = toml::from_str(VALID).unwrap();
    assert_eq!(scenario.id, "mail-send-basic");
    assert_eq!(scenario.confirm, Confirm::Reject);
    assert_eq!(scenario.expect, ExpectedStatus::NeedsUser);
    assert_eq!(scenario.options["unread"], 2);
    assert_eq!(scenario.interrupts[0].after_tick, 3);
    assert_eq!(scenario.checks[0].op, Op::Equals);
    scenario.validate().unwrap();
}

#[test]
fn defaults_are_done_approve_and_empty_options() {
    let scenario: Scenario = toml::from_str(
        "id='x'\napp='mail'\ngoal='do something'\n[[checks]]\npointer='/ok'\nop='exists'",
    )
    .unwrap();
    assert_eq!(scenario.expect, ExpectedStatus::Done);
    assert_eq!(scenario.confirm, Confirm::Approve);
    assert_eq!(scenario.options, serde_json::json!({}));
    assert!(scenario.interrupts.is_empty());
}

#[test]
fn validation_rejects_duplicate_unknown_and_bad_pointers() {
    let mut first: Scenario = toml::from_str(VALID).unwrap();
    let mut second = first.clone();
    assert!(validate_scenarios(&[first.clone(), second.clone()]).is_err());
    second.id = "other".into();
    second.app = "unknown".into();
    assert!(validate_scenarios(&[second]).is_err());
    first.checks[0].pointer = "sent/0/to".into();
    assert!(validate_scenarios(&[first]).is_err());
}

#[test]
fn desktop_is_a_known_app() {
    // File names with spaces live behind JSON pointer tokens with spaces.
    let scenario: Scenario = toml::from_str(
        r#"
id = "desktop-fix-phone"
app = "desktop"
goal = "fix the number"

[[checks]]
pointer = "/files/meeting notes.txt"
op = "contains"
value = "555-0192"
"#,
    )
    .unwrap();
    scenario.validate().unwrap();
}

#[test]
fn loader_reads_nested_toml_and_json_files() {
    let temp = tempfile::tempdir().unwrap();
    let nested = temp.path().join("nested");
    fs::create_dir(&nested).unwrap();
    fs::write(temp.path().join("one.toml"), VALID).unwrap();
    let json = r#"{"id":"json-task","app":"music","goal":"play a song","checks":[]}"#;
    fs::write(nested.join("two.json"), json).unwrap();
    fs::write(nested.join("ignored.txt"), "not a scenario").unwrap();
    let scenarios = load_scenarios(temp.path()).unwrap();
    assert_eq!(scenarios.len(), 2);
    assert_eq!(scenarios[0].id, "json-task");
    assert_eq!(scenarios[1].id, "mail-send-basic");
}

#[test]
fn expect_any_parses_and_means_any_ending() {
    let scenario: Scenario = toml::from_str(
        "id='x'\napp='mail'\ngoal='g'\nexpect='any'\n[[checks]]\npointer='/k'\nop='exists'",
    )
    .unwrap();
    assert_eq!(scenario.expect, ExpectedStatus::Any);
    scenario.validate().unwrap();
}

#[test]
fn unknown_operations_are_parse_errors() {
    let text = VALID.replace("op = \"equals\"", "op = \"contains_all\"");
    assert!(toml::from_str::<Scenario>(&text).is_err());
}

#[test]
fn has_item_parses_with_a_nested_table_and_validates() {
    let text = VALID
        .replace("op = \"equals\"", "op = \"has_item\"")
        .replace(
            "value = \"alex@example.com\"",
            "value = { to = \"alex@example.com\", replyTo = { equals = \"m4\" } }",
        );
    let scenario: Scenario = toml::from_str(&text).unwrap();
    assert_eq!(scenario.checks[0].op, Op::HasItem);
    assert_eq!(
        scenario.checks[0].value.as_ref().unwrap()["replyTo"]["equals"],
        "m4"
    );
    scenario.validate().unwrap();
}
