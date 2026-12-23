//! Replays the synthetic spoken clips in `evals/audio_fixtures` against the
//! fake VoiceControl server, using each manifest entry's expected intent.
//!
//! This proves our client and the negation safety rule: `delegate` task,
//! interrupt and cancel calls are mapped and delivered, a delivered call's
//! receipt goes out only when the caller reports the end of the task, and a
//! wrongly scripted `cancel` over a negation trap is dropped with a
//! `stopped` receipt. The last test runs the real replay engine (the code
//! behind the `voice_replay` example) against the fake in replay mode,
//! including the spoken setup the interrupt and cancel clips get. None of
//! this proves the real AmphionLive model hears the speech or classifies it
//! correctly — the fake server is scripted, so this is a test of our client,
//! not of the model's ears.

#![allow(clippy::unwrap_used)] // Test failures should include the failing assertion.

use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use agent_types::{VoiceIntent, config::VoiceConfig};
use hound::{SampleFormat, WavReader};
use model_clients::voice::{
    ReceiptMode, ReplayClip, ReplaySettings, TaskEnd, ToolCallOutcome, VoiceClient, replay_all,
    stream_wav, totals,
};
use serde::Deserialize;
use serde_json::{Value, json};

#[path = "common/fake_voice.rs"]
#[allow(dead_code)] // Shared with other tests; this suite uses a subset.
mod fake_voice;

use fake_voice::{FakeVoiceServer, TEST_TOKEN};

#[derive(Debug, Deserialize)]
struct Manifest {
    clips: Vec<Clip>,
}

#[derive(Debug, Deserialize)]
struct Clip {
    file: String,
    text: String,
    #[allow(dead_code)] // Present in the manifest; used for debugging messages.
    voice: String,
    #[serde(rename = "expected_intent")]
    expected: String,
    #[allow(dead_code)] // Present in the manifest for humans; not needed here.
    category: String,
}

fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../evals/audio_fixtures")
}

fn manifest() -> Manifest {
    let path = fixtures_dir().join("manifest.json");
    let raw = std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("cannot read {}: {error}", path.display()));
    serde_json::from_str(&raw)
        .unwrap_or_else(|error| panic!("invalid {} file: {error}", path.display()))
}

/// The fixture contract every clip must meet: 16 kHz mono signed PCM16 with
/// half a second of silence at each end and real speech in between.
#[tokio::test]
async fn every_fixture_is_a_16khz_mono_pcm16_wav() {
    for clip in manifest().clips {
        let path = fixtures_dir().join(&clip.file);
        let mut reader = WavReader::open(&path)
            .unwrap_or_else(|error| panic!("cannot open {}: {error}", path.display()));
        let spec = reader.spec();
        assert_eq!(spec.sample_rate, 16_000, "{}: sample rate", clip.file);
        assert_eq!(spec.channels, 1, "{}: channels", clip.file);
        assert_eq!(spec.bits_per_sample, 16, "{}: bits per sample", clip.file);
        assert_eq!(
            spec.sample_format,
            SampleFormat::Int,
            "{}: sample format",
            clip.file
        );

        let samples: Vec<i16> = reader
            .samples::<i16>()
            .map(|sample| sample.unwrap())
            .collect();
        let half_second = 8_000; // 16 kHz * 0.5 s
        assert!(
            samples.len() > 2 * half_second,
            "{}: clip is too short",
            clip.file
        );
        assert!(
            samples[..half_second].iter().all(|&sample| sample == 0),
            "{}: must start with 0.5 s of silence",
            clip.file
        );
        assert!(
            samples[samples.len() - half_second..]
                .iter()
                .all(|&sample| sample == 0),
            "{}: must end with 0.5 s of silence",
            clip.file
        );
        assert!(
            samples[half_second..samples.len() - half_second]
                .iter()
                .any(|&sample| sample != 0),
            "{}: must contain speech, not only silence",
            clip.file
        );
    }
}

fn scripted_tool(text: &str, kind: &str) -> Value {
    json!({
        "name": "delegate",
        "arguments": {"text": text, "kind": kind}
    })
}

/// Maps a manifest expectation onto the `delegate` kind the fake scripts.
/// A negation trap is scripted with a *wrong* `cancel` carrying the spoken
/// text, because that is the failure mode the safety rule exists for.
fn scripted_kind(expected: &str) -> &'static str {
    match expected {
        "delegate" => "task",
        "interrupt" => "interrupt",
        "cancel" => "cancel",
        "none" => "cancel",
        other => panic!("unknown expected intent {other:?}"),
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

fn read_clip_samples(path: &Path) -> Vec<i16> {
    let mut reader = WavReader::open(path).unwrap();
    reader
        .samples::<i16>()
        .map(|sample| sample.unwrap())
        .collect()
}

/// Streams every clip in fast mode and asserts the exact decisions the
/// client delivers. The five negation traps are scripted with a *wrong*
/// `cancel` carrying the spoken text; the safety rule must drop every one
/// with a `stopped` receipt, at once, because a dropped call never runs.
/// A delivered call carries no receipt until the caller reports the end of
/// the task; the test reports `done`.
#[tokio::test]
async fn spoken_clips_stream_to_their_expected_intent() {
    for clip in manifest().clips {
        let path = fixtures_dir().join(&clip.file);
        let script = json!([
            {"after_ms": 0, "tool": scripted_tool(&clip.text, scripted_kind(&clip.expected))}
        ]);
        let server = FakeVoiceServer::start(&script.to_string(), TEST_TOKEN)
            .await
            .unwrap();
        let config = VoiceConfig {
            enabled: true,
            ws_url: server.url(),
            api_key: server.token().to_owned().into(),
            dedup_secs: 30,
        };
        let mut client = VoiceClient::connect(&config).await.unwrap();
        client.send_audio(&read_clip_samples(&path)).await.unwrap();
        client.finish_with_silence(2_000).await.unwrap();

        let record = tokio::time::timeout(Duration::from_secs(2), client.next_tool_call())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(record.name, "delegate", "clip {}", clip.file);
        match clip.expected.as_str() {
            "delegate" => assert!(
                matches!(
                    record.outcome,
                    ToolCallOutcome::Delivered(VoiceIntent::Delegate { instruction })
                        if instruction == clip.text
                ),
                "clip {}",
                clip.file
            ),
            "interrupt" => assert!(
                matches!(
                    record.outcome,
                    ToolCallOutcome::Delivered(VoiceIntent::Interrupt { correction })
                        if correction == clip.text
                ),
                "clip {}",
                clip.file
            ),
            "cancel" => assert!(
                matches!(
                    record.outcome,
                    ToolCallOutcome::Delivered(VoiceIntent::Cancel)
                ),
                "clip {}",
                clip.file
            ),
            // The trap's wrong cancel: dropped with an immediate receipt.
            "none" => {
                assert!(
                    matches!(record.outcome, ToolCallOutcome::Dropped { status, .. }
                        if status == "stopped"),
                    "clip {}",
                    clip.file
                );
                let found = receipts(&server, 1).await;
                assert_eq!(found[0]["status"], "stopped");
                assert_eq!(found[0]["call_id"], record.call_id);
            }
            other => panic!("unknown expected intent {other:?}"),
        }
        if clip.expected != "none" {
            // Delivered calls stay open until reported.
            client
                .report_task_end(&record.call_id, TaskEnd::Done, "test")
                .await
                .unwrap();
            let found = receipts(&server, 1).await;
            assert_eq!(found[0]["status"], "done", "clip {} receipt", clip.file);
        }
    }
}

/// The former safety gap: "Never mind the lights, keep going" carries no stop
/// word governed by a negation, but its "never mind" plus an explicit
/// continue phrase marks it as a request to continue, so the wrongly
/// scripted `cancel` must be dropped.
#[tokio::test]
async fn never_mind_with_a_continue_phrase_is_dropped() {
    let clip = manifest()
        .clips
        .into_iter()
        .find(|clip| clip.text == "Never mind the lights, keep going")
        .expect("trap-03 clip in manifest");
    assert_eq!(clip.expected, "none");

    let path = fixtures_dir().join(&clip.file);
    let script = json!([
        {"after_ms": 0, "tool": scripted_tool(&clip.text, "cancel")}
    ]);
    let server = FakeVoiceServer::start(&script.to_string(), TEST_TOKEN)
        .await
        .unwrap();
    let config = VoiceConfig {
        enabled: true,
        ws_url: server.url(),
        api_key: server.token().to_owned().into(),
        dedup_secs: 30,
    };
    let mut client = VoiceClient::connect(&config).await.unwrap();
    let intents = stream_wav(&mut client, &path, false).await.unwrap();
    assert_eq!(
        intents,
        vec![],
        "a continue phrase over 'never mind' must not deliver a cancel"
    );
    let found = receipts(&server, 1).await;
    assert_eq!(found[0]["status"].as_str(), Some("stopped"));
}

/// One fake server in replay mode answers every clip of the manifest in a
/// fresh session, cycling for repeats. Interrupt and cancel sessions get
/// the two-burst flow the engine performs: the spoken setup clip first,
/// then the correction. This walks the whole manifest the way the
/// `voice_replay` example does and checks the delivered intent kinds.
#[tokio::test]
async fn replay_mode_answers_every_clip_in_a_fresh_session() {
    let manifest_path = fixtures_dir().join("manifest.json");
    let server = FakeVoiceServer::start_replay(&manifest_path, TEST_TOKEN)
        .await
        .unwrap();
    let config = VoiceConfig {
        enabled: true,
        ws_url: server.url(),
        api_key: server.token().to_owned().into(),
        dedup_secs: 30,
    };
    let manifest = manifest();
    // The spoken setup the engine gives interrupt and cancel clips: the
    // first request clip.
    let setup = manifest
        .clips
        .iter()
        .find(|clip| clip.category == "request")
        .expect("the manifest has a request clip");
    let setup_samples = read_clip_samples(&fixtures_dir().join(&setup.file));

    for clip in &manifest.clips {
        let path = fixtures_dir().join(&clip.file);
        let mut client = VoiceClient::connect(&config).await.unwrap();
        let needs_setup = matches!(clip.expected.as_str(), "interrupt" | "cancel");
        if needs_setup {
            // Speak the setup clip, then the quiet after it, as the engine
            // does; the fake answers it like any other request.
            client.send_audio(&setup_samples).await.unwrap();
            client.finish_with_silence(1_500).await.unwrap();
            let setup_record =
                tokio::time::timeout(Duration::from_secs(2), client.next_tool_call())
                    .await
                    .unwrap()
                    .unwrap()
                    .unwrap();
            assert!(
                matches!(
                    setup_record.outcome,
                    ToolCallOutcome::Delivered(VoiceIntent::Delegate { .. })
                ),
                "setup for {}",
                clip.file
            );
            assert_eq!(
                setup_record.text.as_deref(),
                Some(setup.text.as_str()),
                "setup for {}",
                clip.file
            );
            client
                .report_task_end(&setup_record.call_id, TaskEnd::Stopped, "test")
                .await
                .unwrap();
        }
        client.send_audio(&read_clip_samples(&path)).await.unwrap();
        client.finish_with_silence(2_000).await.unwrap();
        let record = tokio::time::timeout(Duration::from_secs(2), client.next_tool_call())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        match clip.expected.as_str() {
            "delegate" => assert!(
                matches!(
                    &record.outcome,
                    ToolCallOutcome::Delivered(VoiceIntent::Delegate { instruction })
                        if instruction == &clip.text
                ),
                "clip {}",
                clip.file
            ),
            "interrupt" => assert!(
                matches!(
                    &record.outcome,
                    ToolCallOutcome::Delivered(VoiceIntent::Interrupt { correction })
                        if correction == &clip.text
                ),
                "clip {}",
                clip.file
            ),
            "cancel" => assert!(
                matches!(
                    record.outcome,
                    ToolCallOutcome::Delivered(VoiceIntent::Cancel)
                ),
                "clip {}",
                clip.file
            ),
            // The replay-mode fake scripts the trap's wrong cancel; the
            // safety rule drops it, so nothing is delivered.
            "none" => assert!(
                matches!(&record.outcome, ToolCallOutcome::Dropped { status, .. }
                    if status == "stopped"),
                "clip {}",
                clip.file
            ),
            other => panic!("unknown expected intent {other:?}"),
        }
        if !needs_setup {
            // Delivered calls outside a setup session still need their
            // report; traps already receipted at once.
            if matches!(record.outcome, ToolCallOutcome::Delivered(_)) {
                client
                    .report_task_end(&record.call_id, TaskEnd::Done, "test")
                    .await
                    .unwrap();
            }
        }
    }
}

/// The fake's replay mode behaves as the real model did for typed text: the
/// native runtime inserts it as `[USER TEXT #n]` and the model only ever
/// names it `[paste #n]`, so the fake answers with the reference, never the
/// typed content. This is why typed text cannot set a running task up.
#[tokio::test]
async fn replay_mode_answers_typed_text_as_a_paste_reference() {
    let manifest_path = fixtures_dir().join("manifest.json");
    let server = FakeVoiceServer::start_replay(&manifest_path, TEST_TOKEN)
        .await
        .unwrap();
    let config = VoiceConfig {
        enabled: true,
        ws_url: server.url(),
        api_key: server.token().to_owned().into(),
        dedup_secs: 30,
    };
    let mut client = VoiceClient::connect(&config).await.unwrap();
    client
        .send_input_text("open my mail and reply to Alex that noon works")
        .await
        .unwrap();
    let first = tokio::time::timeout(Duration::from_secs(2), client.next_tool_call())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(first.text.as_deref(), Some("[paste #1]"));
    assert_eq!(first.kind.as_deref(), Some("task"));

    client
        .send_input_text("and make it Alex Moreno")
        .await
        .unwrap();
    let second = tokio::time::timeout(Duration::from_secs(2), client.next_tool_call())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(second.text.as_deref(), Some("[paste #2]"));
}

/// Runs the real replay engine — the code behind the `voice_replay`
/// example — against the fake in replay mode. Every clip must pass and be
/// timed; the interrupt and cancel clips must carry the task setup.
#[tokio::test]
async fn replay_engine_passes_every_manifest_clip() {
    let manifest_path = fixtures_dir().join("manifest.json");
    let server = FakeVoiceServer::start_replay(&manifest_path, TEST_TOKEN)
        .await
        .unwrap();
    let config = VoiceConfig {
        enabled: true,
        ws_url: server.url(),
        api_key: server.token().to_owned().into(),
        dedup_secs: 30,
    };
    let settings = ReplaySettings {
        clips_dir: fixtures_dir(),
        repeats: 1,
        realtime: false,
        receipt_mode: ReceiptMode::Deferred,
        session_gap: Duration::ZERO,
    };
    let raw = std::fs::read_to_string(&manifest_path).unwrap();
    #[derive(Deserialize)]
    struct Wrapper {
        clips: Vec<ReplayClip>,
    }
    let clips = serde_json::from_str::<Wrapper>(&raw).unwrap().clips;

    let outcomes = replay_all(&config, &clips, &settings).await.unwrap();
    assert_eq!(outcomes.len(), clips.len());
    let mut decided = 0usize;
    for outcome in &outcomes {
        assert!(
            outcome.pass,
            "{} (repeat {}): {}",
            outcome.file, outcome.repeat, outcome.note
        );
        assert!(outcome.delay_ms.is_some(), "{}: no delay", outcome.file);
        decided += outcome.setup_decisions.len() + outcome.decisions.len();
        if matches!(outcome.expected.as_str(), "interrupt" | "cancel") {
            assert!(
                outcome.setup_text.is_some(),
                "{}: missing task setup",
                outcome.file
            );
            assert!(
                !outcome.setup_decisions.is_empty(),
                "{}: the model never answered the task setup",
                outcome.file
            );
        }
    }
    // No session may end with a call the server still waits on: every
    // decision the fake made must have received exactly one receipt.
    let found = receipts(&server, decided).await;
    assert_eq!(found.len(), decided, "every call must receipt exactly once");
    let totals = totals(&outcomes);
    assert_eq!(totals.len(), 4, "one row per manifest kind");
    for (category, passed, total) in &totals {
        assert!(*total > 0, "{category} has no clips");
        assert_eq!(passed, total, "{category} did not fully pass");
    }
}

/// The client plumbing the replay relies on: typed setup text reaches the
/// server, and every tool call becomes a record with its decision.
#[tokio::test]
async fn input_text_is_accepted_and_tool_calls_are_recorded() {
    let server = FakeVoiceServer::start(
        &json!([
            {"after_ms": 0, "tool": {"name": "delegate", "arguments": {"text": "open the editor", "kind": "task"}}},
            {"after_ms": 20, "tool": {"name": "delegate", "arguments": {"text": "don't stop", "kind": "cancel"}}}
        ])
        .to_string(),
        TEST_TOKEN,
    )
    .await
    .unwrap();
    let config = VoiceConfig {
        enabled: true,
        ws_url: server.url(),
        api_key: server.token().to_owned().into(),
        dedup_secs: 30,
    };
    let mut client = VoiceClient::connect(&config).await.unwrap();
    client.send_input_text("a typed note").await.unwrap();
    client.send_audio(&[0; 1280]).await.unwrap();

    let first = tokio::time::timeout(Duration::from_secs(2), client.next_tool_call())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(first.name, "delegate");
    assert_eq!(first.kind.as_deref(), Some("task"));
    assert_eq!(first.text.as_deref(), Some("open the editor"));
    assert!(!first.call_id.is_empty());
    assert!(matches!(
        first.outcome,
        ToolCallOutcome::Delivered(VoiceIntent::Delegate { .. })
    ));

    let second = tokio::time::timeout(Duration::from_secs(2), client.next_tool_call())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(second.kind.as_deref(), Some("cancel"));
    assert!(matches!(
        second.outcome,
        ToolCallOutcome::Dropped { status, .. } if status == "stopped"
    ));

    let inputs: Vec<Value> = server
        .text_messages()
        .into_iter()
        .filter(|message| message["type"] == "input.text")
        .collect();
    assert_eq!(inputs.len(), 1);
    assert_eq!(inputs[0]["role"], "user");
    assert_eq!(inputs[0]["text"], "a typed note");
}
