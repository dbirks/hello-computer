//! Replays the spoken fixture clips against a voice server and prints one
//! table row per clip: what was said, what was expected, what the model
//! sent, what the client delivered after its safety rules, the delay from
//! the end of speech, and pass or fail.
//!
//! ```text
//! cargo run -p model-clients --example voice_replay -- \
//!     [--clips evals/audio_fixtures] [--repeats 1] [--realtime] \
//!     [--receipt-mode done|deferred] [--gap SECONDS] [--json OUT]
//! ```
//!
//! `VOICE_WS_URL` and `VOICE_API_KEY` select the server exactly as they do
//! for the client; neither value is ever printed. Without `--realtime` the
//! clips replay as fast as the socket allows, which still tests routing but
//! not latency. `--receipt-mode` picks when the spoken setup task's receipt
//! goes out in interrupt and cancel sessions (the live experiment; the
//! measured table is in docs/voice.md). `--gap` pauses between sessions for
//! the live server, which needs about 20 s between them. Exit code is 1 when
//! any clip fails.
//!
//! The engine lives in `model_clients::voice::replay_all` so the test suite
//! runs the same code against the fake server. See docs/voice.md.

use std::{path::PathBuf, process::ExitCode, time::Duration};

use agent_types::config::VoiceConfig;
use model_clients::voice::{
    ReceiptMode, ReplayClip, ReplaySettings, json_report, render_table, replay_all, totals,
};
use serde::Deserialize;

struct Options {
    clips: PathBuf,
    repeats: u32,
    realtime: bool,
    receipt_mode: ReceiptMode,
    session_gap: Duration,
    json_out: Option<PathBuf>,
}

#[derive(Deserialize)]
struct Manifest {
    clips: Vec<ReplayClip>,
}

fn parse_args() -> Result<Options, String> {
    let mut options = Options {
        clips: PathBuf::from("evals/audio_fixtures"),
        repeats: 1,
        realtime: false,
        receipt_mode: ReceiptMode::default(),
        session_gap: Duration::ZERO,
        json_out: None,
    };
    let mut args = std::env::args().skip(1);
    while let Some(argument) = args.next() {
        let mut value = |flag: &str| -> Result<String, String> {
            args.next().ok_or_else(|| format!("{flag} needs a value"))
        };
        match argument.as_str() {
            "--clips" => options.clips = PathBuf::from(value("--clips")?),
            "--repeats" => {
                options.repeats = value("--repeats")?
                    .parse()
                    .map_err(|_| "--repeats needs a number".to_owned())?;
            }
            "--realtime" => options.realtime = true,
            "--receipt-mode" => {
                let name = value("--receipt-mode")?;
                options.receipt_mode = ReceiptMode::parse(&name)
                    .ok_or_else(|| "--receipt-mode must be done or deferred".to_owned())?;
            }
            "--gap" => {
                let seconds: f64 = value("--gap")?
                    .parse()
                    .map_err(|_| "--gap needs a number of seconds".to_owned())?;
                if seconds < 0.0 {
                    return Err("--gap cannot be negative".to_owned());
                }
                options.session_gap = Duration::from_secs_f64(seconds);
            }
            "--json" => options.json_out = Some(PathBuf::from(value("--json")?)),
            "--help" | "-h" => {
                println!(
                    "usage: voice_replay [--clips DIR] [--repeats N] [--realtime] [--receipt-mode done|deferred] [--gap SECONDS] [--json OUT]"
                );
                println!("reads VOICE_WS_URL and VOICE_API_KEY; never prints them.");
                std::process::exit(0);
            }
            other => return Err(format!("unknown argument {other:?}")),
        }
    }
    if options.repeats == 0 {
        return Err("--repeats must be at least 1".to_owned());
    }
    Ok(options)
}

#[tokio::main]
async fn main() -> ExitCode {
    match run().await {
        Ok(failures) => ExitCode::from(u8::from(failures > 0)),
        Err(error) => {
            eprintln!("voice_replay: {error}");
            ExitCode::FAILURE
        }
    }
}

async fn run() -> Result<u32, Box<dyn std::error::Error>> {
    let options = parse_args()?;
    // The URL and the token are read here and only handed to the client;
    // nothing below this point can print them.
    let url = std::env::var("VOICE_WS_URL")
        .ok()
        .filter(|url| !url.trim().is_empty())
        .ok_or_else(|| "VOICE_WS_URL is not set; point it at the voice server".to_owned())?;
    let key = std::env::var("VOICE_API_KEY")
        .ok()
        .filter(|key| !key.trim().is_empty())
        .ok_or_else(|| "VOICE_API_KEY is not set; point it at the voice server token".to_owned())?;
    let manifest_path = options.clips.join("manifest.json");
    let manifest: Manifest = serde_json::from_str(
        &std::fs::read_to_string(&manifest_path)
            .map_err(|error| format!("cannot read {}: {error}", manifest_path.display()))?,
    )?;
    if manifest.clips.is_empty() {
        return Err("the manifest has no clips".to_owned().into());
    }

    let config = VoiceConfig {
        enabled: true,
        ws_url: url,
        api_key: key.into(),
        dedup_secs: 30,
    };
    let settings = ReplaySettings {
        clips_dir: options.clips.clone(),
        repeats: options.repeats,
        realtime: options.realtime,
        receipt_mode: options.receipt_mode,
        session_gap: options.session_gap,
    };
    println!(
        "replaying {} clips x{} {} (receipt-mode {}, gap {} s)",
        manifest.clips.len(),
        options.repeats,
        if options.realtime {
            "at real speed"
        } else {
            "as fast as the socket allows (pass --realtime for latency)"
        },
        options.receipt_mode.as_str(),
        options.session_gap.as_secs()
    );

    let outcomes = replay_all(&config, &manifest.clips, &settings).await?;
    println!("{}", render_table(&outcomes, options.repeats));
    let totals = totals(&outcomes);
    let line: Vec<String> = totals
        .iter()
        .map(|(category, passed, total)| format!("{category}: {passed}/{total}"))
        .collect();
    println!("totals: {}", line.join("  "));
    if let Some(path) = &options.json_out {
        let report = json_report(&settings, &outcomes, &totals);
        std::fs::write(path, serde_json::to_string_pretty(&report)?)
            .map_err(|error| format!("cannot write {}: {error}", path.display()))?;
        println!("wrote {}", path.display());
    }
    Ok(outcomes.iter().filter(|outcome| !outcome.pass).count() as u32)
}
