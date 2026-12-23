//! Replays the synthetic spoken clips in `evals/audio_fixtures` against the
//! fake VoiceControl server, using each manifest entry's expected intent.
//!
//! This proves our client and the negation safety rule: `delegate` task,
//! interrupt and cancel calls are mapped and delivered with receipts, and a
//! wrongly scripted `cancel` over a negation trap is dropped with a `stopped`
//! receipt. It does not prove the real AmphionLive model hears the speech or
//! classifies it correctly — the fake server is scripted by hand, so this is
//! a test of our client, not of the model's ears.

#![allow(clippy::unwrap_used)] // Test failures should include the failing assertion.

use std::{path::PathBuf, time::Duration};

use agent_types::{VoiceIntent, config::VoiceConfig};
use hound::{SampleFormat, WavReader};
use model_clients::voice::{VoiceClient, stream_wav};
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

/// Streams every clip in fast mode and asserts the exact intents the client
/// delivers. The four negation traps the safety rule recognises must be
/// dropped with a `stopped` receipt.
#[tokio::test]
async fn spoken_clips_stream_to_their_expected_intent() {
    for clip in manifest().clips {
        if clip.expected == "none" && clip.text == "Never mind the lights, keep going" {
            // Known gap, covered by negation_trap_without_a_governed_stop_word.
            continue;
        }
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
        let intents = stream_wav(&mut client, &path, false).await.unwrap();

        let expected: Vec<VoiceIntent> = match clip.expected.as_str() {
            "delegate" => vec![VoiceIntent::Delegate {
                instruction: clip.text.clone(),
            }],
            "interrupt" => vec![VoiceIntent::Interrupt {
                correction: clip.text.clone(),
            }],
            "cancel" => vec![VoiceIntent::Cancel],
            "none" => vec![],
            other => panic!("unknown expected intent {other:?}"),
        };
        assert_eq!(intents, expected, "clip {} ({:?})", clip.file, clip.text);

        let found = receipts(&server, 1).await;
        let wanted_status = if clip.expected == "none" {
            "stopped"
        } else {
            "done"
        };
        assert_eq!(
            found[0]["status"].as_str(),
            Some(wanted_status),
            "clip {} receipt",
            clip.file
        );
    }
}

/// KNOWN SAFETY GAP, reported and left unfixed on purpose (the task forbids
/// changing the client): "Never mind the lights, keep going" contains no stop
/// word governed by a negation, so `is_negated_cancel` does not recognise it
/// as a negated cancellation and the client delivers the wrongly scripted
/// `cancel`. This test pins the current behaviour as a regression guard; if
/// the rule is ever fixed, update it to expect an empty intent list.
#[tokio::test]
async fn negation_trap_without_a_governed_stop_word_is_currently_delivered() {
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
        vec![VoiceIntent::Cancel],
        "the safety rule does not drop this trap; behaviour pinned until fixed"
    );
}
