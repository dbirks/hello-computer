//! Headless CLI for `hello-computer` v3 (`cargo run -p hello-core --bin hello_cli`).
//!
//! Developer + E2E / Layer 4 harness entry point. `run-goal` and
//! `probe-minicpm` are parsed and structured but stubbed (`TODO(wave2)`)
//! until the loop-runner / voice workers land; every other subcommand
//! only calls symbols that already exist in `hello-core`.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

use anyhow::Context;
use clap::{Parser, Subcommand, ValueEnum};
use serde::Serialize;

use hello_core::config::{resolve_env_secret, AppConfig};
use hello_core::core::safety::{SafetyDecision, SafetyGate};
use hello_core::core::skycua::{SkyCuaClient, SkyCuaDomain, SkyCuaMode};

#[derive(Debug, Parser)]
#[command(name = "hello_cli", version, about = "Headless hello-computer v3 CLI")]
struct Cli {
    /// TOML config path; defaults to `AppConfig::load_default()`.
    #[arg(long, global = true, value_name = "PATH")]
    config: Option<PathBuf>,
    /// Override `config.skycua.base_url`.
    #[arg(long, global = true, value_name = "URL")]
    skycua_url: Option<String>,
    /// Override `config.voice.minicpm_ws_url`.
    #[arg(long, global = true, value_name = "URL")]
    minicpm_ws_url: Option<String>,
    /// Override `config.recorder.output_path`.
    #[arg(long, global = true, value_name = "PATH")]
    trace: Option<PathBuf>,
    /// Force dry-run mode (`safety.watch_only = true`).
    #[arg(long, global = true)]
    watch_only: bool,
    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Probe `GET /readyz` on the SkyCUA server; exit 0 only when ready.
    ProbeSkycua,
    /// Report platform capabilities and config validity as JSON.
    Doctor,
    /// Evaluate one action against the deterministic safety gate.
    CheckSafety {
        #[arg(long, value_enum)]
        kind: SafetyKind,
        #[arg(long)]
        value: String,
    },
    /// Run a goal (stubbed until wave 2).
    RunGoal {
        #[arg(long)]
        goal: String,
        #[arg(long, value_enum)]
        mode: Option<CliMode>,
        #[arg(long, value_enum)]
        domain: Option<CliDomain>,
        #[arg(long, value_name = "N")]
        max_steps: Option<u32>,
    },
    /// Probe MiniCPM-o 5.5 (stubbed until wave 2).
    ProbeMinicpm,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
#[value(rename_all = "snake_case")]
enum CliMode {
    Dual,
    Fast,
    Think,
    NoThink,
}

impl CliMode {
    fn to_sky_cua_mode(self) -> SkyCuaMode {
        match self {
            Self::Dual => SkyCuaMode::SkycuaDual,
            Self::Fast => SkyCuaMode::SkycuaFast,
            Self::Think => SkyCuaMode::NativeThink,
            Self::NoThink => SkyCuaMode::NativeNoThink,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
#[value(rename_all = "snake_case")]
enum CliDomain {
    Desktop,
    Browser,
    Mobile,
}

impl CliDomain {
    fn to_sky_cua_domain(self) -> SkyCuaDomain {
        match self {
            Self::Desktop => SkyCuaDomain::Desktop,
            Self::Browser => SkyCuaDomain::Browser,
            Self::Mobile => SkyCuaDomain::Mobile,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
#[value(rename_all = "snake_case")]
enum SafetyKind {
    Click,
    Hotkey,
    Type,
}

#[derive(Debug, Serialize)]
struct ProbeReport {
    ok: bool,
    ready: bool,
    backend: String,
    supported_modes: Vec<SkyCuaMode>,
    protocol_version: Option<u32>,
    roundtrip_ms: u64,
}

impl ProbeReport {
    fn not_ready(roundtrip_ms: u64) -> Self {
        Self {
            ok: false,
            ready: false,
            backend: String::new(),
            supported_modes: Vec::new(),
            protocol_version: None,
            roundtrip_ms,
        }
    }
}

#[derive(Debug, Serialize)]
struct DoctorReport {
    ok: bool,
    config_valid: bool,
    config_error: Option<String>,
    display: bool,
    wayland_display: bool,
    display_server: &'static str,
    hello_sandbox: bool,
    xdotool_in_path: bool,
    watch_only: bool,
    skycua_base_url: Option<String>,
    minicpm_ws_url: Option<String>,
}

/// Mask values of sensitive query parameters (`token`, `api_key`, `key`,
/// `auth`, `password`, `secret`, ...) anywhere in `text`, e.g. URLs or
/// error strings. Never use this to *unmask* anything; display only.
fn redact_sensitive_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(idx) = rest.find(['?', '&']) {
        out.push_str(&rest[..=idx]);
        rest = &rest[idx + 1..];
        let end = rest.find(['&', ' ', '\n', '"', '\'']).unwrap_or(rest.len());
        let (pair, tail) = rest.split_at(end);
        match pair.split_once('=') {
            Some((key, _)) if is_sensitive_key(key) => {
                out.push_str(key);
                out.push_str("=***");
            }
            _ => out.push_str(pair),
        }
        rest = tail;
    }
    out.push_str(rest);
    out
}

fn redact_url(url: &str) -> String {
    redact_sensitive_text(url)
}

fn is_sensitive_key(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    [
        "token",
        "api_key",
        "apikey",
        "key",
        "auth",
        "authorization",
        "password",
        "passwd",
        "secret",
        "access_token",
        "bearer",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

fn env_present(name: &str) -> bool {
    std::env::var(name)
        .map(|v| !v.trim().is_empty())
        .unwrap_or(false)
}

fn is_sandbox() -> bool {
    std::env::var("HELLO_SANDBOX")
        .map(|v| v.trim() == "1")
        .unwrap_or(false)
}

#[cfg(unix)]
fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path)
        .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

#[cfg(not(unix))]
fn is_executable(path: &Path) -> bool {
    path.is_file()
}

fn find_in_path(name: &str) -> bool {
    let Some(paths) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&paths)
        .map(|dir| dir.join(name))
        .any(|path| is_executable(&path))
}

fn load_config(cli: &Cli) -> anyhow::Result<AppConfig> {
    let mut cfg = match &cli.config {
        Some(path) => AppConfig::load_from_path(path)?,
        None => AppConfig::load_default()?,
    };
    if let Some(url) = &cli.skycua_url {
        cfg.skycua.base_url = url.clone();
    }
    if let Some(url) = &cli.minicpm_ws_url {
        cfg.voice.minicpm_ws_url = url.clone();
    }
    if let Some(path) = &cli.trace {
        cfg.recorder.output_path = path.to_string_lossy().into_owned();
    }
    if cli.watch_only {
        cfg.safety.watch_only = true;
    }
    cfg.validate()?;
    Ok(cfg)
}

/// Probe `GET /readyz`. Returns the report plus an optional redacted
/// error message; never includes bearer tokens or raw sensitive URLs.
async fn probe_readyz(
    base_url: &str,
    bearer_token: Option<String>,
) -> (ProbeReport, Option<String>) {
    let start = Instant::now();
    let elapsed_ms = || start.elapsed().as_millis() as u64;
    let client = match SkyCuaClient::new(base_url, bearer_token) {
        Ok(client) => client,
        Err(err) => {
            return (
                ProbeReport::not_ready(elapsed_ms()),
                Some(redact_sensitive_text(&err.to_string())),
            );
        }
    };
    match client.readyz().await {
        Ok(resp) => (
            ProbeReport {
                ok: resp.ready,
                ready: resp.ready,
                backend: resp.backend,
                supported_modes: resp.supported_modes,
                protocol_version: resp.protocol_version,
                roundtrip_ms: elapsed_ms(),
            },
            None,
        ),
        Err(err) => (
            ProbeReport::not_ready(elapsed_ms()),
            Some(redact_sensitive_text(&err.to_string())),
        ),
    }
}

fn doctor_report(cfg: Option<&AppConfig>, config_error: Option<String>) -> DoctorReport {
    let display = env_present("DISPLAY");
    let wayland_display = env_present("WAYLAND_DISPLAY");
    let display_server = if wayland_display {
        "wayland"
    } else if display {
        "x11"
    } else {
        "none"
    };
    DoctorReport {
        ok: cfg.is_some(),
        config_valid: cfg.is_some(),
        config_error,
        display,
        wayland_display,
        display_server,
        hello_sandbox: is_sandbox(),
        xdotool_in_path: find_in_path("xdotool"),
        watch_only: cfg.is_some_and(|c| c.safety.watch_only),
        skycua_base_url: cfg.map(|c| redact_url(&c.skycua.base_url)),
        minicpm_ws_url: cfg.map(|c| redact_url(&c.voice.minicpm_ws_url)),
    }
}

fn evaluate_safety(
    cfg: &AppConfig,
    kind: SafetyKind,
    value: &str,
) -> anyhow::Result<SafetyDecision> {
    let gate = SafetyGate::from_config(&cfg.safety).context("building safety gate")?;
    Ok(match kind {
        SafetyKind::Click => gate.check_target_click(value),
        SafetyKind::Hotkey => gate.check_hotkey(value),
        SafetyKind::Type => gate.check_typed_text(value),
    })
}

fn run_goal_stub(
    goal: &str,
    mode: Option<CliMode>,
    domain: Option<CliDomain>,
    max_steps: Option<u32>,
) -> anyhow::Result<()> {
    // TODO(wave2): wire `hello_core::core::loop_runner::EpisodeRunner` once
    // the platform backends land; resolve mode/domain/max_steps against the
    // loaded config (falling back to `skycua.default_*` / `skycua.max_steps`).
    let _ = (
        goal,
        mode.map(CliMode::to_sky_cua_mode),
        domain.map(CliDomain::to_sky_cua_domain),
        max_steps,
    );
    anyhow::bail!("wire in wave 2")
}

fn probe_minicpm_stub() -> anyhow::Result<()> {
    // TODO(wave2): wire the MiniCPM-o 5.5 WS handshake once
    // `core::voice::minicpm` lands; support both dialects.
    anyhow::bail!("wire in wave 2")
}

#[tokio::main]
async fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();
    let cli = Cli::parse();
    match cli.command {
        Commands::ProbeSkycua => match load_config(&cli) {
            Ok(cfg) => {
                let token = resolve_env_secret(&cfg.skycua.api_key_env);
                let (report, err) = probe_readyz(&cfg.skycua.base_url, token).await;
                let mut value = match serde_json::to_value(&report) {
                    Ok(v) => v,
                    Err(err) => {
                        eprintln!("error: failed to serialize probe report: {err}");
                        return ExitCode::FAILURE;
                    }
                };
                if let Some(err) = err {
                    value["error"] = serde_json::Value::String(err);
                }
                println!(
                    "{}",
                    serde_json::to_string(&value).unwrap_or_else(|_| r#"{"ok":false}"#.into())
                );
                if report.ok {
                    ExitCode::SUCCESS
                } else {
                    ExitCode::FAILURE
                }
            }
            Err(err) => {
                let mut value = serde_json::to_value(ProbeReport::not_ready(0))
                    .unwrap_or_else(|_| serde_json::json!({"ok": false}));
                value["error"] = serde_json::Value::String(redact_sensitive_text(&err.to_string()));
                println!(
                    "{}",
                    serde_json::to_string(&value).unwrap_or_else(|_| r#"{"ok":false}"#.into())
                );
                ExitCode::FAILURE
            }
        },
        Commands::Doctor => {
            let (cfg, error) = match load_config(&cli) {
                Ok(cfg) => (Some(cfg), None),
                Err(err) => (None, Some(redact_sensitive_text(&err.to_string()))),
            };
            let report = doctor_report(cfg.as_ref(), error);
            match serde_json::to_string_pretty(&report) {
                Ok(json) => println!("{json}"),
                Err(err) => {
                    eprintln!("error: failed to serialize doctor report: {err}");
                    return ExitCode::FAILURE;
                }
            }
            if report.config_valid {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Commands::CheckSafety { kind, ref value } => match load_config(&cli) {
            Ok(cfg) => match evaluate_safety(&cfg, kind, value.as_str()) {
                Ok(decision) => match serde_json::to_string(&decision) {
                    Ok(json) => {
                        println!("{json}");
                        ExitCode::SUCCESS
                    }
                    Err(err) => {
                        eprintln!("error: failed to serialize safety decision: {err}");
                        ExitCode::FAILURE
                    }
                },
                Err(err) => {
                    eprintln!("error: {err}");
                    ExitCode::FAILURE
                }
            },
            Err(err) => {
                eprintln!("error: {err}");
                ExitCode::FAILURE
            }
        },
        Commands::RunGoal {
            goal,
            mode,
            domain,
            max_steps,
        } => match run_goal_stub(&goal, mode, domain, max_steps) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("error: {err}");
                ExitCode::FAILURE
            }
        },
        Commands::ProbeMinicpm => match probe_minicpm_stub() {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("error: {err}");
                ExitCode::FAILURE
            }
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    fn parse(args: &[&str]) -> Cli {
        Cli::try_parse_from(args).unwrap()
    }

    #[test]
    fn parses_probe_skycua_and_global_flags() {
        let cli = parse(&[
            "hello_cli",
            "--config",
            "/tmp/c.toml",
            "--skycua-url",
            "http://127.0.0.1:18000",
            "--minicpm-ws-url",
            "ws://127.0.0.1:18001/v1/realtime",
            "--trace",
            "/tmp/trace.jsonl",
            "--watch-only",
            "probe-skycua",
        ]);
        assert!(matches!(cli.command, Commands::ProbeSkycua));
        assert_eq!(cli.config.as_deref(), Some(Path::new("/tmp/c.toml")));
        assert_eq!(cli.skycua_url.as_deref(), Some("http://127.0.0.1:18000"));
        assert_eq!(
            cli.minicpm_ws_url.as_deref(),
            Some("ws://127.0.0.1:18001/v1/realtime")
        );
        assert_eq!(cli.trace.as_deref(), Some(Path::new("/tmp/trace.jsonl")));
        assert!(cli.watch_only);
    }

    #[test]
    fn parses_doctor() {
        assert!(matches!(
            parse(&["hello_cli", "doctor"]).command,
            Commands::Doctor
        ));
    }

    #[test]
    fn parses_check_safety_kinds() {
        for (kind_arg, expected) in [
            ("click", SafetyKind::Click),
            ("hotkey", SafetyKind::Hotkey),
            ("type", SafetyKind::Type),
        ] {
            let cli = parse(&[
                "hello_cli",
                "check-safety",
                "--kind",
                kind_arg,
                "--value",
                "Send button",
            ]);
            match cli.command {
                Commands::CheckSafety { kind, value } => {
                    assert_eq!(kind, expected);
                    assert_eq!(value, "Send button");
                }
                _ => panic!("expected CheckSafety"),
            }
        }
        assert!(Cli::try_parse_from([
            "hello_cli",
            "check-safety",
            "--kind",
            "bogus",
            "--value",
            "x"
        ])
        .is_err());
    }

    #[test]
    fn parses_run_goal_defaults_and_explicit_options() {
        let cli = parse(&["hello_cli", "run-goal", "--goal", "open mail"]);
        match cli.command {
            Commands::RunGoal {
                goal,
                mode,
                domain,
                max_steps,
            } => {
                assert_eq!(goal, "open mail");
                assert_eq!(mode, None);
                assert_eq!(domain, None);
                assert_eq!(max_steps, None);
            }
            _ => panic!("expected RunGoal"),
        }
        let cli = parse(&[
            "hello_cli",
            "run-goal",
            "--goal",
            "g",
            "--mode",
            "no_think",
            "--domain",
            "mobile",
            "--max-steps",
            "7",
        ]);
        match cli.command {
            Commands::RunGoal {
                mode,
                domain,
                max_steps,
                ..
            } => {
                assert_eq!(mode, Some(CliMode::NoThink));
                assert_eq!(domain, Some(CliDomain::Mobile));
                assert_eq!(max_steps, Some(7));
            }
            _ => panic!("expected RunGoal"),
        }
    }

    #[test]
    fn parses_all_mode_and_domain_values_and_rejects_unknown() {
        for (arg, expected) in [
            ("dual", CliMode::Dual),
            ("fast", CliMode::Fast),
            ("think", CliMode::Think),
            ("no_think", CliMode::NoThink),
        ] {
            let cli = parse(&["hello_cli", "run-goal", "--goal", "g", "--mode", arg]);
            match cli.command {
                Commands::RunGoal { mode, .. } => assert_eq!(mode, Some(expected)),
                _ => panic!("expected RunGoal"),
            }
            assert_eq!(expected.to_sky_cua_mode(), {
                match expected {
                    CliMode::Dual => SkyCuaMode::SkycuaDual,
                    CliMode::Fast => SkyCuaMode::SkycuaFast,
                    CliMode::Think => SkyCuaMode::NativeThink,
                    CliMode::NoThink => SkyCuaMode::NativeNoThink,
                }
            });
        }
        for (arg, expected) in [
            ("desktop", CliDomain::Desktop),
            ("browser", CliDomain::Browser),
            ("mobile", CliDomain::Mobile),
        ] {
            let cli = parse(&["hello_cli", "run-goal", "--goal", "g", "--domain", arg]);
            match cli.command {
                Commands::RunGoal { domain, .. } => assert_eq!(domain, Some(expected)),
                _ => panic!("expected RunGoal"),
            }
        }
        assert!(
            Cli::try_parse_from(["hello_cli", "run-goal", "--goal", "g", "--mode", "bogus"])
                .is_err()
        );
        assert!(Cli::try_parse_from([
            "hello_cli",
            "run-goal",
            "--goal",
            "g",
            "--domain",
            "grounding"
        ])
        .is_err());
    }

    #[test]
    fn parses_probe_minicpm() {
        assert!(matches!(
            parse(&["hello_cli", "probe-minicpm"]).command,
            Commands::ProbeMinicpm
        ));
    }

    #[test]
    fn redacts_sensitive_query_params_only() {
        assert_eq!(
            redact_url("ws://h:1/v1/realtime?model=minicpm-o-5-5&api_key=sekret&mode=omni"),
            "ws://h:1/v1/realtime?model=minicpm-o-5-5&api_key=***&mode=omni"
        );
        assert_eq!(redact_url("http://h:1/readyz"), "http://h:1/readyz");
        assert!(redact_sensitive_text("failed http://h/?token=abc").contains("token=***"));
    }

    #[test]
    fn evaluates_safety_decisions_from_default_config() {
        let cfg = AppConfig::default();
        assert!(matches!(
            evaluate_safety(&cfg, SafetyKind::Click, "Send button").unwrap(),
            SafetyDecision::Confirm { .. }
        ));
        assert!(matches!(
            evaluate_safety(&cfg, SafetyKind::Hotkey, "Ctrl+C").unwrap(),
            SafetyDecision::Allow
        ));
        assert!(matches!(
            evaluate_safety(&cfg, SafetyKind::Type, "rm -rf /tmp/foo").unwrap(),
            SafetyDecision::Deny { .. }
        ));
    }

    /// Serve exactly one `/readyz` request with `body`, returning its URL.
    async fn serve_readyz_once(body: &str) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let body = body.to_string();
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buf = Vec::new();
            let mut chunk = [0u8; 1024];
            loop {
                match stream.read(&mut chunk).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        buf.extend_from_slice(&chunk[..n]);
                        if buf.windows(4).any(|w| w == b"\r\n\r\n") {
                            break;
                        }
                    }
                }
            }
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(response.as_bytes()).await;
            let _ = stream.flush().await;
        });
        format!("http://{addr}")
    }

    #[tokio::test]
    async fn probe_readyz_reports_ready_server() {
        let url = serve_readyz_once(
            r#"{"ready":true,"status":"ok","backend":"skycua-27b","supported_modes":["skycua_fast","skycua_dual","native_think","native_no_think"],"protocol_version":1}"#,
        )
        .await;
        let (report, err) = probe_readyz(&url, None).await;
        assert!(err.is_none(), "unexpected error: {err:?}");
        assert!(report.ok && report.ready);
        assert_eq!(report.backend, "skycua-27b");
        assert_eq!(report.protocol_version, Some(1));
        assert_eq!(report.supported_modes.len(), 4);
        assert_eq!(
            serde_json::to_value(&report.supported_modes).unwrap(),
            serde_json::json!([
                "skycua_fast",
                "skycua_dual",
                "native_think",
                "native_no_think"
            ])
        );
    }

    #[tokio::test]
    async fn probe_readyz_reports_not_ready_server() {
        let url =
            serve_readyz_once(r#"{"ready":false,"status":"loading","backend":"skycua-27b"}"#).await;
        let (report, err) = probe_readyz(&url, None).await;
        assert!(err.is_none());
        assert!(!report.ok && !report.ready);
        assert_eq!(report.backend, "skycua-27b");
        assert_eq!(report.protocol_version, None);
    }

    #[tokio::test]
    async fn probe_readyz_reports_transport_error_without_panic() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        drop(listener);
        let (report, err) = probe_readyz(&format!("http://{addr}"), None).await;
        assert!(!report.ok);
        assert!(err.is_some());
    }
}
