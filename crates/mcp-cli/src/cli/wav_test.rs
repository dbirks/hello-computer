//! `agent wav-test <file.wav>`: stream a recording to the voice server and
//! print each intent the server returns, with its time.

use std::{path::Path, time::Instant};

use agent_types::{Config, ModelError, VoiceIntent};
use anyhow::{Result, anyhow};
use model_clients::voice::{VoiceClient, stream_wav};

/// Connects to the configured voice server, streams the file and prints each
/// intent. `fast` replays the file as quickly as the socket allows instead of
/// at recording speed. Returns 0 when the server answered with at least one
/// intent.
pub async fn wav_test(file: &Path, fast: bool, config: &Config) -> Result<u8> {
    if !file.is_file() {
        anyhow::bail!(
            "{} is not a file. Point wav-test at a 16 kHz mono PCM16 WAV recording.",
            file.display()
        );
    }
    if !config.voice.enabled && std::env::var("VOICE_ENABLED").is_err() {
        anyhow::bail!(
            "voice is switched off in the config. Set enabled = true in the [voice] section (or VOICE_ENABLED=1), then try again."
        );
    }
    let mut client = VoiceClient::connect(&config.voice).await.map_err(|error| {
        anyhow!(
            "could not reach the voice server: {error}. Check the [voice] section of the config and the VOICE_WS_URL environment variable, then try again."
        )
    })?;

    let started = Instant::now();
    let intents = stream_wav(&mut client, file, !fast)
        .await
        .map_err(|error| session_error(file, error))?;

    // stream_wav collects everything before returning, so every intent gets
    // the time the session finished; the order is the order the server gave.
    for intent in &intents {
        println!(
            "{:>8.1}s  {}",
            started.elapsed().as_secs_f64(),
            describe_intent(intent)
        );
    }

    if intents.is_empty() {
        anyhow::bail!(
            "the voice session ended without an intent. If the clip should have produced one, check the recording and the voice server, then try again."
        );
    }
    Ok(0)
}

fn session_error(file: &Path, error: ModelError) -> anyhow::Error {
    anyhow!(
        "the voice session with {} failed: {error}. Check that the voice server is running and the file is 16 kHz mono PCM16, then try again.",
        file.display()
    )
}

fn describe_intent(intent: &VoiceIntent) -> String {
    match intent {
        VoiceIntent::Delegate { instruction } => format!("delegate \"{instruction}\""),
        VoiceIntent::Interrupt { correction } => format!("interrupt \"{correction}\""),
        VoiceIntent::Cancel => "cancel".to_string(),
    }
}
