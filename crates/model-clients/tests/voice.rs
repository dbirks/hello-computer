#![allow(clippy::unwrap_used)] // Test failures should include the failing assertion.

use std::time::Duration;

use agent_types::{ModelError, VoiceIntent, config::VoiceConfig};
use futures_util::{SinkExt, StreamExt};
use model_clients::voice::{
    IntentDedup, TaskEnd, ToolCallOutcome, VoiceClient, is_negated_cancel, stream_wav,
};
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

async fn next_record(client: &mut VoiceClient) -> model_clients::voice::ToolCallRecord {
    tokio::time::timeout(Duration::from_secs(2), client.next_tool_call())
        .await
        .unwrap()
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
async fn maps_all_delegate_kinds_and_reports_task_ends() {
    let server = fake(json!([
        {"after_ms": 0, "tool": tool("delegate", "open the editor", "task")},
        {"after_ms": 20, "tool": tool("delegate", "use dark mode", "interrupt")},
        {"after_ms": 40, "tool": tool("delegate", "stop now", "cancel")}
    ]))
    .await;
    let mut client = connected(&server).await;
    client.send_audio(&[0; 960]).await.unwrap();
    let first = next_record(&mut client).await;
    let second = next_record(&mut client).await;
    let third = next_record(&mut client).await;
    assert!(matches!(
        first.outcome,
        ToolCallOutcome::Delivered(VoiceIntent::Delegate { .. })
    ));
    assert!(matches!(
        second.outcome,
        ToolCallOutcome::Delivered(VoiceIntent::Interrupt { .. })
    ));
    assert!(matches!(
        third.outcome,
        ToolCallOutcome::Delivered(VoiceIntent::Cancel)
    ));

    // Delivered calls stay open: no receipt goes out until the caller
    // reports the end of each task.
    let early_receipts = server
        .text_messages()
        .into_iter()
        .filter(|message| message["type"] == "tool.result")
        .collect::<Vec<_>>();
    assert!(
        early_receipts.is_empty(),
        "delivered calls must not auto-receipt"
    );
    assert_eq!(client.open_call_ids().len(), 3);

    client
        .report_task_end(&first.call_id, TaskEnd::Done, "finished")
        .await
        .unwrap();
    client
        .report_task_end(&second.call_id, TaskEnd::Failed, "could not")
        .await
        .unwrap();
    client
        .report_task_end(&third.call_id, TaskEnd::Stopped, "cancelled")
        .await
        .unwrap();
    assert!(client.open_call_ids().is_empty());

    let found = receipts(&server, 3).await;
    assert_eq!(found[0]["status"], "done");
    assert_eq!(found[0]["detail"], "finished");
    assert_eq!(found[1]["status"], "failed");
    assert_eq!(found[2]["status"], "stopped");
    for (receipt, record) in found.iter().zip([&first, &second, &third]) {
        assert_eq!(receipt["call_id"], record.call_id);
    }
}

async fn receipts(server: &FakeVoiceServer, count: usize) -> Vec<Value> {
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let found: Vec<Value> = server
                .text_messages()
                .into_iter()
                .filter(|message| message["type"] == "tool.result")
                .collect();
            if found.len() >= count {
                return found;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap()
}

/// The delivered call the service reads: the intent together with the call
/// id `report_task_end` needs.
#[tokio::test]
async fn next_delivered_call_pairs_the_intent_with_its_call_id() {
    let server = fake(json!([
        {"after_ms": 0, "tool": tool("delegate", "open the editor", "task")},
        {"after_ms": 20, "tool": tool("delegate", "stop now", "cancel")}
    ]))
    .await;
    let mut client = connected(&server).await;
    client.send_audio(&[0; 960]).await.unwrap();
    let first = tokio::time::timeout(Duration::from_secs(2), client.next_delivered_call())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(
        first.intent,
        VoiceIntent::Delegate {
            instruction: "open the editor".into()
        }
    );
    let second = tokio::time::timeout(Duration::from_secs(2), client.next_delivered_call())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(second.intent, VoiceIntent::Cancel);
    assert_ne!(first.call_id, second.call_id);

    // The id is the one the receipt goes out for.
    client
        .report_task_end(&first.call_id, TaskEnd::Done, "finished")
        .await
        .unwrap();
    let found = receipts(&server, 1).await;
    assert_eq!(found[0]["call_id"], first.call_id);
    drop(client);
}

/// A call the safety rules dropped never reaches `next_delivered_call`: it
/// was receipted at once and carries no task.
#[tokio::test]
async fn next_delivered_call_never_returns_a_dropped_call() {
    let server = fake(json!([
        {"after_ms": 0, "tool": tool("delegate", "never mind the lights, keep going", "cancel")},
        {"after_ms": 20, "tool": tool("delegate", "open the editor", "task")}
    ]))
    .await;
    let mut client = connected(&server).await;
    client.send_audio(&[0; 960]).await.unwrap();
    let call = tokio::time::timeout(Duration::from_secs(2), client.next_delivered_call())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    // The negated cancel was dropped; the first delivered call is the task
    // that follows it.
    assert_eq!(
        call.intent,
        VoiceIntent::Delegate {
            instruction: "open the editor".into()
        }
    );
    drop(client);
}

/// The safety net at the client boundary: a plain stop command the model
/// mislabels as a task is delivered as Cancel; a stop command with anything
/// else in it stays a task delegate.
#[tokio::test]
async fn plain_stop_command_task_is_delivered_as_cancel() {
    let server = fake(json!([
        {"after_ms": 0, "tool": tool("delegate", "stop", "task")},
        {"after_ms": 20, "tool": tool("delegate", "stop the music", "task")},
        {"after_ms": 40, "tool": tool("delegate", "cancel that please", "task")}
    ]))
    .await;
    let mut client = connected(&server).await;
    client.send_audio(&[0; 1280]).await.unwrap();

    let first = next_record(&mut client).await;
    assert_eq!(first.kind.as_deref(), Some("task"));
    assert_eq!(first.text.as_deref(), Some("stop"));
    assert!(
        matches!(
            first.outcome,
            ToolCallOutcome::Delivered(VoiceIntent::Cancel)
        ),
        "a plain stop sent as a task must be delivered as Cancel"
    );

    let second = next_record(&mut client).await;
    assert!(
        matches!(
            second.outcome,
            ToolCallOutcome::Delivered(VoiceIntent::Delegate { instruction })
                if instruction == "stop the music"
        ),
        "stop the music must stay a task"
    );

    let third = next_record(&mut client).await;
    assert!(
        matches!(
            third.outcome,
            ToolCallOutcome::Delivered(VoiceIntent::Cancel)
        ),
        "cancel that please sent as a task must be delivered as Cancel"
    );
}

/// A session that ends with calls still open must not leave them without a
/// receipt: dropping the client flushes a `stopped` receipt for each.
#[tokio::test]
async fn dropping_the_client_receipts_open_calls() {
    let server = fake(json!([
        {"after_ms": 0, "tool": tool("delegate", "open the editor", "task")}
    ]))
    .await;
    let mut client = connected(&server).await;
    client.send_audio(&[0; 640]).await.unwrap();
    let record = next_record(&mut client).await;
    assert!(matches!(
        record.outcome,
        ToolCallOutcome::Delivered(VoiceIntent::Delegate { .. })
    ));
    drop(client);
    let found = receipts(&server, 1).await;
    assert_eq!(found[0]["call_id"], record.call_id);
    assert_eq!(found[0]["status"], "stopped");
}

/// Reporting an id that is not open is an error and sends nothing: the
/// server closes a session on a stale call id, so the client must not
/// forward one.
#[tokio::test]
async fn report_task_end_rejects_unknown_ids() {
    let server = fake(json!([
        {"after_ms": 0, "tool": tool("delegate", "open the editor", "task")}
    ]))
    .await;
    let mut client = connected(&server).await;
    client.send_audio(&[0; 640]).await.unwrap();
    let record = next_record(&mut client).await;

    let error = client
        .report_task_end("not-an-open-call", TaskEnd::Done, "x")
        .await
        .unwrap_err();
    assert!(matches!(error, ModelError::BadResponse(_)));
    client
        .report_task_end(&record.call_id, TaskEnd::Done, "x")
        .await
        .unwrap();
    // The call is closed now; a second report is the stale case the server
    // would punish with a session close.
    let error = client
        .report_task_end(&record.call_id, TaskEnd::Done, "x")
        .await
        .unwrap_err();
    assert!(matches!(error, ModelError::BadResponse(_)));
    let found = receipts(&server, 1).await;
    assert_eq!(found.len(), 1);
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
    // The dropped close_window record arrives first; the delivered task is
    // the record to report.
    let record = loop {
        let record = next_record(&mut client).await;
        if matches!(record.outcome, ToolCallOutcome::Delivered(_)) {
            break record;
        }
    };
    assert!(matches!(
        record.outcome,
        ToolCallOutcome::Delivered(VoiceIntent::Delegate { .. })
    ));
    // The dropped call receipted at once; the delivered call stays open.
    let found = receipts(&server, 1).await;
    assert_eq!(found[0]["status"], "failed");
    client
        .report_task_end(&record.call_id, TaskEnd::Done, "x")
        .await
        .unwrap();
    let found = receipts(&server, 2).await;
    assert_eq!(found[1]["status"], "done");
    assert_eq!(found[1]["call_id"], record.call_id);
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
