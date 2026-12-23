// Integration test for the sandbox HTTP protocol. No live browser or model needed.
// The sandbox module is pulled in by path because the bench crate is a binary.
// Test assertions use unwrap to stay readable.
#![allow(clippy::unwrap_used)]

#[path = "../src/sandbox.rs"]
mod sandbox;

use sandbox::Sandbox;
use serde_json::json;
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{body_json, method, path},
};

fn sandbox(server: &MockServer) -> Sandbox {
    Sandbox::new(server.uri(), "http://app.invalid", server.uri()).unwrap()
}

#[test]
fn localhost_points_at_the_documented_sandbox_ports() {
    // The endpoints are never contacted here; this only pins the contract.
    let sandbox = Sandbox::localhost().unwrap();
    assert!(format!("{sandbox:?}").contains("8081"));
}

#[tokio::test]
async fn reset_posts_the_app_and_its_options() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/__reset"))
        .and(body_json(json!({"app": "mail", "options": {"unread": 2}})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"ok": true})))
        .expect(1)
        .mount(&server)
        .await;

    sandbox(&server)
        .reset("mail", &json!({"unread": 2}))
        .await
        .unwrap();
    server.verify().await;
}

#[tokio::test]
async fn state_reads_the_full_app_state() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/__state/mail"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"sent": [], "log": []})))
        .expect(1)
        .mount(&server)
        .await;

    let state = sandbox(&server).state("mail").await.unwrap();
    assert_eq!(state, json!({"sent": [], "log": []}));
    server.verify().await;
}

#[tokio::test]
async fn open_tab_closes_other_pages_and_activates_the_new_one() {
    let server = MockServer::start().await;
    Mock::given(method("PUT"))
        .and(path("/json/new"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({"id": "tab-new", "type": "page"})),
        )
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/json/list"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            {"id": "tab-new", "type": "page"},
            {"id": "tab-old", "type": "page"},
            {"id": "tab-other", "type": "other"},
        ])))
        .expect(1)
        .mount(&server)
        .await;
    // Only the old page tab is closed: /json/close/tab-other would 404 and fail.
    Mock::given(method("GET"))
        .and(path("/json/close/tab-old"))
        .respond_with(ResponseTemplate::new(200).set_body_string("Target closed"))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/json/activate/tab-new"))
        .respond_with(ResponseTemplate::new(200).set_body_string("Activated"))
        .expect(1)
        .mount(&server)
        .await;

    let id = sandbox(&server).open_tab("mail").await.unwrap();
    assert_eq!(id, "tab-new");
    server.verify().await;
}

#[tokio::test]
async fn http_errors_are_reported_without_the_endpoint() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/__reset"))
        .respond_with(ResponseTemplate::new(500).set_body_string("boom"))
        .expect(1)
        .mount(&server)
        .await;

    let error = sandbox(&server)
        .reset("mail", &json!({}))
        .await
        .unwrap_err();
    let message = format!("{error:#}");
    assert!(message.contains("HTTP 500"), "{message}");
    assert!(!message.contains(&server.uri()), "{message}");
    server.verify().await;
}
