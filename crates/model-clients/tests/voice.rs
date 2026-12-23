#![allow(clippy::unwrap_used)] // Test failures should include the failing assertion.

use std::time::Duration;

use agent_types::{VoiceIntent, config::VoiceConfig};
use futures_util::{SinkExt, StreamExt};
use model_clients::voice::{IntentDedup, VoiceClient, is_negated_cancel, stream_wav};
use serde_json::{Value, json};
use tokio_tungstenite::{
    connect_async,
    tungstenite::{
        Message,
        client::IntoClientRequest,
        http::{HeaderValue, header},
    },
};

#[path = "common/fake_voice.rs"]
#[allow(dead_code)] // Shared with the example; individual tests use different helpers.
mod fake_voice;

use fake_voice::{FakeVoiceServer, TEST_TOKEN, VOICE_PATH};

fn config(server: &FakeVoiceServer) -> VoiceConfig {
    VoiceConfig {
        enabled: true,
        ws_url: server.url(),
        api_key: server.token().to_owned().into(),
        dedup_secs: 30,
    }
}

async fn fake(script: Value) -> FakeVoiceServer {
    FakeVoiceServer::start(&script.to_string(), TEST_TOKEN)
        .await
        .unwrap()
}

async fn connected(server: &FakeVoiceServer) -> VoiceClient {
    VoiceClient::connect(&config(server)).await.unwrap()
}

async fn next_intent(client: &mut VoiceClient) -> Option<VoiceIntent> {
    tokio::time::timeout(Duration::from_secs(2), client.next_intent())
        .await
        .unwrap()
        .unwrap()
}

fn tool(name: &str, text: &str, kind: &str) -> Value {
    json!({
        "name": name,
        "arguments": {"text": text, "kind": kind}
    })
}

#[tokio::test]
async fn handshake_sends_smallest_native_start_without_delegate() {
    let server = fake(json!([])).await;
    let client = connected(&server).await;
    let starts = server.starts();
    assert_eq!(starts.len(), 1);
    let start = &starts[0];
    assert_eq!(start["type"], "session.start");
    // The README documents model and lang as part of the start message; the
    // server defaults both, and the cluster adapter rewrites model anyway.
    assert_eq!(start["model"], "AmphionLive-VoiceControl-9B");
    assert_eq!(start["lang"], "en");
    let tools = start["session_tools"].as_array().unwrap();
    assert_eq!(tools.len(), 1);
    assert_ne!(tools[0]["name"], "delegate");
    assert_eq!(tools[0]["parameters"]["additionalProperties"], false);
    drop(client);
}

#[tokio::test]
async fn wrong_token_is_rejected() {
    let server = fake(json!([])).await;
    let mut config = config(&server);
    config.api_key = "wrong-voice-token-123456789".to_owned().into();
    let error = VoiceClient::connect(&config).await.unwrap_err();
    assert!(matches!(
        error,
        agent_types::ModelError::Status { status: 403, .. }
    ));
}

#[tokio::test]
async fn audio_is_packetized_and_partial_packet_is_padded() {
    let server = fake(json!([])).await;
    let mut client = connected(&server).await;
    client.send_audio(&vec![7; 321]).await.unwrap();
    client.finish_with_silence(0).await.unwrap();
    tokio::time::sleep(Duration::from_millis(60)).await;
    let packets = server.packets();
    assert!(packets.len() >= 2);
    assert!(packets.iter().all(|packet| packet.len() == 640));
    assert!(packets[0].iter().step_by(2).all(|byte| *byte == 7));
    assert!(packets[0].iter().skip(1).step_by(2).all(|byte| *byte == 0));
    assert_eq!(&packets[1][..2], &[7, 0]);
    assert!(packets[1][2..].iter().all(|byte| *byte == 0));
}

#[tokio::test]
async fn maps_all_delegate_kinds_and_sends_receipts() {
    let server = fake(json!([
        {"after_ms": 0, "tool": tool("delegate", "open the editor", "task")},
        {"after_ms": 20, "tool": tool("delegate", "use dark mode", "interrupt")},
        {"after_ms": 40, "tool": tool("delegate", "stop now", "cancel")}
    ]))
    .await;
    let mut client = connected(&server).await;
    client.send_audio(&[0; 960]).await.unwrap();
    assert_eq!(
        next_intent(&mut client).await,
        Some(VoiceIntent::Delegate {
            instruction: "open the editor".into()
        })
    );
    assert_eq!(
        next_intent(&mut client).await,
        Some(VoiceIntent::Interrupt {
            correction: "use dark mode".into()
        })
    );
    assert_eq!(next_intent(&mut client).await, Some(VoiceIntent::Cancel));
    let receipts = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let receipts: Vec<Value> = server
                .text_messages()
                .into_iter()
                .filter(|message| message["type"] == "tool.result")
                .collect();
            if receipts.len() == 3 {
                break receipts;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert!(receipts.iter().all(|receipt| receipt["status"] == "done"));
}

#[tokio::test]
async fn unknown_tool_is_dropped_but_gets_a_failure_receipt() {
    let server = fake(json!([
        {"after_ms": 0, "tool": {"name": "close_window", "arguments": {}}},
        {"after_ms": 20, "tool": tool("delegate", "open editor", "task")}
    ]))
    .await;
    let mut client = connected(&server).await;
    client.send_audio(&[0; 640]).await.unwrap();
    assert_eq!(
        next_intent(&mut client).await,
        Some(VoiceIntent::Delegate {
            instruction: "open editor".into()
        })
    );
    assert!(
        tokio::time::timeout(Duration::from_millis(150), client.next_intent())
            .await
            .is_err()
    );
    let receipts: Vec<Value> = server
        .text_messages()
        .into_iter()
        .filter(|message| message["type"] == "tool.result")
        .collect();
    assert_eq!(receipts.len(), 2);
    assert_eq!(receipts[0]["status"], "failed");
    assert_eq!(receipts[1]["status"], "done");
}

#[tokio::test]
async fn dedup_drops_repeats_but_not_cancel() {
    let server = fake(json!([
        {"after_ms": 0, "tool": tool("delegate", "same", "task")},
        {"after_ms": 20, "tool": tool("delegate", "same", "task")},
        {"after_ms": 40, "tool": tool("delegate", "stop", "cancel")},
        {"after_ms": 60, "tool": tool("delegate", "stop", "cancel")}
    ]))
    .await;
    let mut client = connected(&server).await;
    client.send_audio(&[0; 1280]).await.unwrap();
    assert!(matches!(
        next_intent(&mut client).await,
        Some(VoiceIntent::Delegate { .. })
    ));
    assert_eq!(next_intent(&mut client).await, Some(VoiceIntent::Cancel));
    assert_eq!(next_intent(&mut client).await, Some(VoiceIntent::Cancel));
    assert!(
        tokio::time::timeout(Duration::from_millis(150), client.next_intent())
            .await
            .is_err()
    );

    let start = std::time::Instant::now();
    let mut dedup = IntentDedup::with_window_secs(30);
    let intent = VoiceIntent::Delegate {
        instruction: "same".into(),
    };
    assert!(dedup.accept(&intent, start, false));
    assert!(!dedup.accept(&intent, start + Duration::from_secs(1), false));
    assert!(dedup.accept(&intent, start + Duration::from_secs(1), true));
}

#[tokio::test]
async fn negation_text_is_preserved_and_negated_cancel_is_dropped() {
    assert!(is_negated_cancel("don't close the window"));
    assert!(!is_negated_cancel("do not send it"));
    assert!(!is_negated_cancel("never mind sending that"));
    assert!(!is_negated_cancel("close the window"));

    let server = fake(json!([
        {"after_ms": 0, "tool": tool("delegate", "don't close the window", "task")},
        {"after_ms": 20, "tool": tool("delegate", "do not send it", "interrupt")},
        {"after_ms": 40, "tool": tool("delegate", "don't cancel", "cancel")}
    ]))
    .await;
    let mut client = connected(&server).await;
    client.send_audio(&[0; 960]).await.unwrap();
    assert_eq!(
        next_intent(&mut client).await,
        Some(VoiceIntent::Delegate {
            instruction: "don't close the window".into()
        })
    );
    assert_eq!(
        next_intent(&mut client).await,
        Some(VoiceIntent::Interrupt {
            correction: "do not send it".into()
        })
    );
    assert_eq!(client.last_instruction().as_deref(), Some("do not send it"));
    assert!(
        tokio::time::timeout(Duration::from_millis(150), client.next_intent())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn idle_clock_gets_real_time_silence_packets() {
    let server = fake(json!([])).await;
    let _client = connected(&server).await;
    tokio::time::sleep(Duration::from_millis(240)).await;
    let packets = server.packets();
    assert!(packets.len() >= 2);
    assert!(
        packets
            .iter()
            .all(|packet| { packet.len() == 640 && packet.iter().all(|byte| *byte == 0) })
    );
}

#[tokio::test]
async fn server_close_is_a_normal_end_of_session() {
    let server = fake(json!([
        {"after_ms": 0, "tool": {"type": "close"}}
    ]))
    .await;
    let mut client = connected(&server).await;
    client.send_audio(&[0; 320]).await.unwrap();
    assert_eq!(next_intent(&mut client).await, None);
    assert_eq!(client.next_intent().await.unwrap(), None);
}

#[tokio::test]
async fn fake_rejects_an_invalid_audio_packet() {
    let server = fake(json!([])).await;
    let mut request = server.url().into_client_request().unwrap();
    request.headers_mut().insert(
        header::AUTHORIZATION,
        HeaderValue::from_str(&format!("Bearer {TEST_TOKEN}")).unwrap(),
    );
    let (socket, _) = connect_async(request).await.unwrap();
    let (mut writer, mut reader) = socket.split();
    let start = json!({
        "type": "session.start",
        "session_tools": [{
            "name": "noop",
            "description": "Inert provider slot.",
            "parameters": {
                "type": "object", "additionalProperties": false,
                "properties": {}, "required": []
            }
        }]
    });
    writer.send(Message::text(start.to_string())).await.unwrap();
    let ready = tokio::time::timeout(Duration::from_secs(2), reader.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(ready.is_text());
    writer.send(Message::binary(vec![0; 1])).await.unwrap();
    let closed = tokio::time::timeout(Duration::from_secs(2), reader.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(matches!(closed, Message::Close(_)));
}

#[tokio::test]
async fn fake_rejects_origin_and_wrong_path() {
    let server = fake(json!([])).await;
    let mut origin_request = server.url().into_client_request().unwrap();
    origin_request.headers_mut().insert(
        header::AUTHORIZATION,
        HeaderValue::from_str(&format!("Bearer {TEST_TOKEN}")).unwrap(),
    );
    origin_request
        .headers_mut()
        .insert(header::ORIGIN, HeaderValue::from_static("http://localhost"));
    assert!(connect_async(origin_request).await.is_err());

    let wrong_url = server.url().replace(VOICE_PATH, "/wrong");
    let mut path_request = wrong_url.into_client_request().unwrap();
    path_request.headers_mut().insert(
        header::AUTHORIZATION,
        HeaderValue::from_str(&format!("Bearer {TEST_TOKEN}")).unwrap(),
    );
    assert!(connect_async(path_request).await.is_err());
}

#[tokio::test]
async fn wav_replay_streams_and_collects_intents() {
    let server = fake(json!([
        {"after_ms": 0, "tool": tool("delegate", "from wav", "task")}
    ]))
    .await;
    let mut client = connected(&server).await;
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("input.wav");
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 16_000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut writer = hound::WavWriter::create(&path, spec).unwrap();
    for sample in [0_i16; 320] {
        writer.write_sample(sample).unwrap();
    }
    writer.finalize().unwrap();
    let intents = stream_wav(&mut client, &path, false).await.unwrap();
    assert_eq!(
        intents,
        vec![VoiceIntent::Delegate {
            instruction: "from wav".into()
        }]
    );
}

#[tokio::test]
async fn wav_replay_rejects_wrong_format() {
    let server = fake(json!([])).await;
    let mut client = connected(&server).await;
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("wrong.wav");
    let spec = hound::WavSpec {
        channels: 2,
        sample_rate: 8_000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut writer = hound::WavWriter::create(&path, spec).unwrap();
    writer.write_sample(0_i16).unwrap();
    writer.write_sample(0_i16).unwrap();
    writer.finalize().unwrap();
    let error = stream_wav(&mut client, &path, false).await.unwrap_err();
    assert!(error.to_string().contains("16 kHz mono"));
}
