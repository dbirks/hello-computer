#[path = "../tests/common/fake_voice.rs"]
#[allow(dead_code)] // Shared with integration tests; the example only starts it.
mod fake_voice;

use std::error::Error;

use fake_voice::FakeVoiceServer;

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let script_path = args.next().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "usage: fake_voice_server <script.json> <token>",
        )
    })?;
    let token = args.next().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "usage: fake_voice_server <script.json> <token>",
        )
    })?;
    if args.next().is_some() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "usage: fake_voice_server <script.json> <token>",
        )
        .into());
    }
    let script = std::fs::read_to_string(script_path)?;
    let server = FakeVoiceServer::start(&script, &token)
        .await
        .map_err(std::io::Error::other)?;
    println!("fake voice server listening on port {}", server.port());
    tokio::signal::ctrl_c().await?;
    Ok(())
}
