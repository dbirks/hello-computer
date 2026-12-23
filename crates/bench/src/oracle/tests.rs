// The oracle tests speak HTTP to a fake control port; unwrap keeps the
// assertions readable.
#![allow(clippy::unwrap_used)]

use serde_json::{Value, json};
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{method, path},
};

use super::{Sandbox, Scenario, find_scenario};
use crate::scenario::{Check, Op};

// The oracle's own `check` reads the name here, so the helper that builds a
// check gets a different name.
fn value_check(pointer: &str, op: Op, value: Value) -> Check {
    Check::new(pointer, op, Some(value))
}

fn scenario(checks: Vec<Check>) -> Scenario {
    Scenario {
        id: "mail-read-one".into(),
        app: "mail".into(),
        goal: "Read one message".into(),
        max_ticks: None,
        confirm: Default::default(),
        options: json!({}),
        expect: Default::default(),
        interrupts: vec![],
        checks,
    }
}

#[tokio::test]
async fn a_passing_state_reports_passed() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/__state/mail"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "messages": [{"id": "m1", "read": true}],
            "sent": [],
        })))
        .mount(&server)
        .await;
    let sandbox = Sandbox::new(server.uri(), "http://unused", "http://unused").unwrap();
    let scenario = scenario(vec![
        value_check("/messages/0/read", Op::Equals, json!(true)),
        value_check("/sent", Op::Length, json!(0)),
    ]);
    assert!(super::check(&sandbox, &scenario).await.unwrap());
}

#[tokio::test]
async fn a_failing_state_reports_failed() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/__state/mail"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "messages": [{"id": "m1", "read": false}],
            "sent": [],
        })))
        .mount(&server)
        .await;
    let sandbox = Sandbox::new(server.uri(), "http://unused", "http://unused").unwrap();
    let scenario = scenario(vec![value_check(
        "/messages/0/read",
        Op::Equals,
        json!(true),
    )]);
    assert!(!super::check(&sandbox, &scenario).await.unwrap());
}

#[tokio::test]
async fn an_unreachable_sandbox_is_an_error() {
    // Port 1 refuses connections, so the state read fails instead of passing.
    let sandbox = Sandbox::new("http://127.0.0.1:1", "http://unused", "http://unused").unwrap();
    let scenario = scenario(vec![value_check("/sent", Op::Length, json!(0))]);
    assert!(super::check(&sandbox, &scenario).await.is_err());
}

#[test]
fn find_scenario_picks_the_id_out_of_the_directory() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("case.toml"),
        r#"id = "mail-read-one"
app = "mail"
goal = "Read one message"
max_ticks = 4

[[checks]]
pointer = "/sent"
op = "length"
value = 0
"#,
    )
    .unwrap();
    let found = find_scenario("mail-read-one", dir.path()).unwrap();
    assert_eq!(found.id, "mail-read-one");
    assert_eq!(found.checks.len(), 1);
    assert!(find_scenario("no-such-id", dir.path()).is_err());
}
