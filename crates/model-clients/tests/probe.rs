//! The `--probe` checks against fake local servers: no live model anywhere.
#![allow(clippy::unwrap_used)] // Test failures should include the failing value.

use std::{net::TcpListener, time::Duration};

use agent_types::config::{Config, DeciderConfig, DeciderKind, PlannerConfig, VoiceConfig};
use model_clients::probe::{self, ProbeResult};
use serde_json::{Value, json};
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{method, path},
};

#[path = "common/fake_voice.rs"]
#[allow(dead_code)] // The probe tests only need the handshake half of the fake.
mod fake_voice;

use fake_voice::{FakeVoiceServer, TEST_TOKEN};

/// A config with the planner pointed at `planner`; the test sets the decider
/// and voice itself. The default config has the decider off and voice off.
fn config(planner: &MockServer) -> Config {
    Config {
        planner: PlannerConfig {
            base_url: format!("{}/v1", planner.uri()),
            model: "test-model".into(),
            ..PlannerConfig::default()
        },
        ..Config::default()
    }
}

/// The planner fake: it lists the configured model and answers every chat
/// request with one JSON object that satisfies both the rectangle-centre
/// check and the chat decider's yes/no question.
async fn mount_planner(server: &MockServer) {
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": [{"id": "test-model"}, {"id": "other-model"}],
        })))
        .mount(server)
        .await;
    let content = r#"{"x":750,"y":250,"red_square_present":{"yes":true,"confidence":90}}"#;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "choices": [{
                "message": {"content": content, "finish_reason": "stop"},
                "usage": {
                    "prompt_tokens": 120,
                    "completion_tokens": 9,
                    "prompt_tokens_details": {"cached_tokens": 40},
                },
            }],
        })))
        .mount(server)
        .await;
}

/// The valen answer: a high yes/no probability and a located point. The
/// probe image puts the red square at the fractions 0.25 to 0.75, so
/// (0.5, 0.5) is inside it and (0.85, 0.85) is not.
fn valen_answer(point: (f64, f64)) -> Value {
    json!({
        "answers": {
            "red_square_present": {"type": "noul", "noul": 0.98},
            "red_square_location": {
                "type": "bbox",
                "bbox": [0.25, 0.25, 0.75, 0.75],
                "point": [point.0, point.1],
                "confidence": 0.9,
            },
        },
        "usage": {"input_tokens": 100, "output_tokens": 10},
    })
}

async fn mount_valen(server: &MockServer, point: (f64, f64)) {
    Mock::given(method("POST"))
        .and(path("/v1/systemone"))
        .respond_with(ResponseTemplate::new(200).set_body_json(valen_answer(point)))
        .mount(server)
        .await;
}

fn valen_decider(server: &MockServer) -> DeciderConfig {
    DeciderConfig {
        kind: DeciderKind::Valen,
        base_url: format!("{}/v1", server.uri()),
        model: "valen-test".into(),
        api_key: "valen-probe-key".to_owned().into(),
        timeout_secs: 5,
    }
}

fn voice_config(server: &FakeVoiceServer) -> VoiceConfig {
    VoiceConfig {
        enabled: true,
        ws_url: server.url(),
        api_key: server.token().to_owned().into(),
        ..VoiceConfig::default()
    }
}

async fn fake_voice() -> FakeVoiceServer {
    FakeVoiceServer::start("[]", TEST_TOKEN).await.unwrap()
}

/// A port on this machine that nothing listens on.
fn dead_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    port
}

/// One row of the table by name.
fn row<'a>(results: &'a [ProbeResult], name: &str) -> &'a ProbeResult {
    results
        .iter()
        .find(|result| result.name == name)
        .unwrap_or_else(|| panic!("no check named {name}"))
}

#[tokio::test]
async fn every_check_passes_when_the_fake_servers_answer() {
    let planner = MockServer::start().await;
    mount_planner(&planner).await;
    let valen = MockServer::start().await;
    mount_valen(&valen, (0.5, 0.5)).await;
    let voice = fake_voice().await;
    let mut config = config(&planner);
    config.decider = valen_decider(&valen);
    config.voice = voice_config(&voice);

    let results = probe::probe(&config).await;
    for name in [
        "planner: model list",
        "planner: screenshot + JSON",
        "planner: prefix cache",
        "valen: yes/no probability",
        "valen: locate point",
        "voice: session handshake",
    ] {
        let result = row(&results, name);
        assert!(result.ok, "{name} failed: {}", result.detail);
        assert!(!result.detail.starts_with("skipped"), "{name} was skipped");
    }
    assert!(results.iter().all(|result| result.ok), "{results:?}");
}

#[tokio::test]
async fn a_disabled_decider_and_voice_are_skipped_not_failed() {
    let planner = MockServer::start().await;
    mount_planner(&planner).await;
    // The default config: decider off, voice off.
    let config = config(&planner);

    let results = probe::probe(&config).await;
    assert!(results.iter().all(|result| result.ok), "{results:?}");
    let decider = row(&results, "decider");
    assert!(decider.detail.starts_with("skipped"), "{}", decider.detail);
    let voice = row(&results, "voice: session handshake");
    assert_eq!(voice.detail, "skipped (voice is off)");
    assert_eq!(voice.latency, Duration::ZERO);
}

#[tokio::test]
async fn the_chat_decider_gets_a_valid_answer() {
    let planner = MockServer::start().await;
    mount_planner(&planner).await;
    let mut config = config(&planner);
    config.decider.kind = DeciderKind::Chat;

    let results = probe::probe(&config).await;
    let decider = row(&results, "decider: chat answer");
    assert!(decider.ok, "{}", decider.detail);
    assert!(decider.detail.contains("probability"), "{}", decider.detail);
    // This setup has no valen server, so no valen rows may appear.
    assert!(
        !results
            .iter()
            .any(|result| result.name.starts_with("valen"))
    );
}

#[tokio::test]
async fn a_failing_valen_does_not_stop_the_other_checks() {
    let planner = MockServer::start().await;
    mount_planner(&planner).await;
    let valen = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/systemone"))
        .respond_with(ResponseTemplate::new(500).set_body_string("decider is down"))
        .mount(&valen)
        .await;
    let voice = fake_voice().await;
    let mut config = config(&planner);
    config.decider = valen_decider(&valen);
    config.voice = voice_config(&voice);

    let results = probe::probe(&config).await;
    for name in ["valen: yes/no probability", "valen: locate point"] {
        let result = row(&results, name);
        assert!(!result.ok, "{name} should have failed");
        assert!(result.detail.contains("[decider]"), "{}", result.detail);
    }
    // The checks that do not depend on valen keep going and pass.
    assert!(row(&results, "planner: model list").ok);
    assert!(row(&results, "planner: screenshot + JSON").ok);
    assert!(row(&results, "planner: prefix cache").ok);
    assert!(row(&results, "voice: session handshake").ok);
}

#[tokio::test]
async fn a_dead_voice_server_fails_only_the_voice_check() {
    let planner = MockServer::start().await;
    mount_planner(&planner).await;
    let mut config = config(&planner);
    config.voice = VoiceConfig {
        enabled: true,
        ws_url: format!("ws://127.0.0.1:{}/v1/voice-control", dead_port()),
        ..VoiceConfig::default()
    };

    let results = probe::probe(&config).await;
    let voice = row(&results, "voice: session handshake");
    assert!(!voice.ok, "{}", voice.detail);
    assert!(voice.detail.contains("[voice]"), "{}", voice.detail);
    assert!(row(&results, "planner: model list").ok);
}

#[tokio::test]
async fn no_key_or_credential_url_appears_in_any_detail() {
    let planner = MockServer::start().await;
    mount_planner(&planner).await;
    let mut config = config(&planner);
    config.planner.api_key = "planner-probe-secret".to_owned().into();
    // The decider URL carries credentials and the port is dead, so the
    // decider check fails and its error text gets printed.
    config.decider = DeciderConfig {
        kind: DeciderKind::Valen,
        base_url: format!("http://user:pass@127.0.0.1:{}/v1", dead_port()),
        model: "valen-test".into(),
        api_key: "valen-probe-secret".to_owned().into(),
        timeout_secs: 2,
    };

    let results = probe::probe(&config).await;
    let printed: String = results
        .iter()
        .map(|result| format!("{} {}", result.name, result.detail))
        .collect();
    for secret in ["planner-probe-secret", "valen-probe-secret", "user:pass"] {
        assert!(!printed.contains(secret), "leaked {secret:?}: {printed}");
    }
}

#[tokio::test]
async fn a_locate_point_outside_the_square_fails_the_check() {
    let planner = MockServer::start().await;
    mount_planner(&planner).await;
    let valen = MockServer::start().await;
    mount_valen(&valen, (0.85, 0.85)).await;
    let mut config = config(&planner);
    config.decider = valen_decider(&valen);

    let results = probe::probe(&config).await;
    assert!(row(&results, "valen: yes/no probability").ok);
    let locate = row(&results, "valen: locate point");
    assert!(!locate.ok, "{}", locate.detail);
    assert!(locate.detail.contains("[decider]"), "{}", locate.detail);
}
