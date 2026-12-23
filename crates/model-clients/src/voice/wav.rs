use std::{
    path::Path,
    time::{Duration, Instant},
};

use agent_types::{ModelError, VoiceIntent, VoiceSession};
use hound::{SampleFormat, WavReader};

const SAMPLE_RATE: u32 = 16_000;
const CHUNK_SAMPLES: usize = 1_280; // 80 ms, split into four native packets by the client.
const COLLECT_QUIET_PERIOD: Duration = Duration::from_millis(250);
const COLLECT_MAX_PERIOD: Duration = Duration::from_secs(2);

/// Streams a 16 kHz mono PCM16 WAV file and collects the resulting intents.
///
/// The final two seconds of silence give the native model a chance to finish
/// its tool call. `realtime` paces the WAV chunks instead of replaying them as
/// quickly as the local socket allows.
pub async fn stream_wav<S, P>(
    session: &mut S,
    path: P,
    realtime: bool,
) -> Result<Vec<VoiceIntent>, ModelError>
where
    S: VoiceSession + ?Sized,
    P: AsRef<Path>,
{
    let path = path.as_ref();
    let mut reader = WavReader::open(path).map_err(|error| {
        ModelError::BadResponse(format!("could not read WAV {}: {error}", path.display()))
    })?;
    let spec = reader.spec();
    if spec.sample_rate != SAMPLE_RATE
        || spec.channels != 1
        || spec.bits_per_sample != 16
        || spec.sample_format != SampleFormat::Int
    {
        return Err(ModelError::BadResponse(format!(
            "WAV {} must be 16 kHz mono signed PCM16 (got {} Hz, {} channels, {} bits, {:?})",
            path.display(),
            spec.sample_rate,
            spec.channels,
            spec.bits_per_sample,
            spec.sample_format
        )));
    }

    let mut chunk = Vec::with_capacity(CHUNK_SAMPLES);
    let mut tail_samples = 0;
    for sample in reader.samples::<i16>() {
        let sample = sample.map_err(|error| {
            ModelError::BadResponse(format!("could not decode WAV {}: {error}", path.display()))
        })?;
        chunk.push(sample);
        if chunk.len() == CHUNK_SAMPLES {
            session.send_audio(&chunk).await?;
            if realtime {
                tokio::time::sleep(chunk_duration(chunk.len())).await;
            }
            chunk.clear();
            tail_samples = 0;
        }
    }
    if !chunk.is_empty() {
        tail_samples = chunk.len();
        session.send_audio(&chunk).await?;
        if realtime {
            tokio::time::sleep(chunk_duration(chunk.len())).await;
        }
    }

    // Complete a partial WAV packet with zero samples, then append two
    // seconds of silence. The padding is needed to flush the client's remainder.
    let padding = (320 - tail_samples % 320) % 320;
    if realtime {
        if padding > 0 {
            session.send_audio(&vec![0; padding]).await?;
        }
        for _ in 0..25 {
            session.send_audio(&[0; CHUNK_SAMPLES]).await?;
            tokio::time::sleep(chunk_duration(CHUNK_SAMPLES)).await;
        }
    } else {
        session
            .send_audio(&vec![0; padding + SAMPLE_RATE as usize * 2])
            .await?;
    }
    collect_intents(session).await
}

fn chunk_duration(samples: usize) -> Duration {
    Duration::from_secs_f64(samples as f64 / SAMPLE_RATE as f64)
}

async fn collect_intents<S>(session: &mut S) -> Result<Vec<VoiceIntent>, ModelError>
where
    S: VoiceSession + ?Sized,
{
    let started = Instant::now();
    let mut intents = Vec::new();
    loop {
        let remaining = COLLECT_MAX_PERIOD
            .checked_sub(started.elapsed())
            .unwrap_or_default();
        if remaining.is_zero() {
            break;
        }
        let wait = remaining.min(COLLECT_QUIET_PERIOD);
        match tokio::time::timeout(wait, session.next_intent()).await {
            Ok(Ok(Some(intent))) => intents.push(intent),
            Ok(Ok(None)) => break,
            Ok(Err(error)) => return Err(error),
            Err(_) => break,
        }
    }
    Ok(intents)
}
