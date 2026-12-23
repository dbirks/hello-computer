//! Starts the fake VoiceControl server in replay mode for `voice_replay`.
//!
//! ```text
//! cargo run -p model-clients --example voice_replay_server -- [token] [--clips DIR]
//! ```
//!
//! Answers every session from the audio fixture manifest: clip `i` (manifest
//! order) gets its expected intent in session `i`, cycling for repeats.
//! Negation traps are scripted with a *wrong* `cancel` carrying the spoken
//! text — the failure mode the client's safety rule exists for — so the
//! replay shows those calls dropped, not absent. Test use only; a real
//! server needs no such stub. Prints the URL and token to export; the
//! default token is the repo's public test constant, not a secret.

#[path = "../tests/common/fake_voice.rs"]
#[allow(dead_code)] // Shared with the integration tests; the example only starts it.
mod fake_voice;

use std::{error::Error, path::PathBuf};

use fake_voice::{FakeVoiceServer, TEST_TOKEN};

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let mut token = None;
    let mut clips = PathBuf::from("evals/audio_fixtures");
    while let Some(argument) = args.next() {
        match argument.as_str() {
            "--clips" => {
                clips = PathBuf::from(args.next().ok_or("--clips needs a directory")?);
            }
            "--help" | "-h" => {
                println!("usage: voice_replay_server [token] [--clips DIR]");
                return Ok(());
            }
            other if token.is_none() && !other.starts_with('-') => token = Some(other.to_owned()),
            other => return Err(format!("unknown argument {other:?}").into()),
        }
    }
    let token = token.unwrap_or_else(|| TEST_TOKEN.to_owned());
    let server = FakeVoiceServer::start_replay(&clips.join("manifest.json"), &token).await?;
    println!(
        "fake voice server (replay mode) listening on {}",
        server.url()
    );
    println!("export VOICE_WS_URL={}", server.url());
    if token == TEST_TOKEN {
        println!("export VOICE_API_KEY={TEST_TOKEN}");
    } else {
        println!("export VOICE_API_KEY=<the token you passed>");
    }
    println!("stop with Ctrl-C");
    tokio::signal::ctrl_c().await?;
    Ok(())
}
