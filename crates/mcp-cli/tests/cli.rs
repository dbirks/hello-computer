//! End-to-end tests for the `agent` command line.
//!
// They never call a live model: the planner probe runs against a small
// stand-in server written here, and replay works on a fixture trace.
// Test setup unwraps freely: a failure here means the test harness broke.
#![allow(clippy::unwrap_used)]

use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    path::Path,
    process::{Command, Stdio},
    thread,
};

const AGENT: &str = env!("CARGO_BIN_EXE_agent");

/// One run of the binary: what it printed and how it exited.
struct Output {
    stdout: String,
    stderr: String,
    code: i32,
}

fn agent(args: &[&str]) -> Output {
    let mut command = Command::new(AGENT);
    command.args(args).stdin(Stdio::null());
    // Environment variables would override the test config file.
    for name in [
        "PLANNER_BASE_URL",
        "PLANNER_MODEL",
        "PLANNER_API_KEY",
        "VALEN_BASE_URL",
        "VALEN_MODEL",
        "VALEN_API_KEY",
        "VOICE_WS_URL",
        "VOICE_API_KEY",
        "RUST_LOG",
    ] {
        command.env_remove(name);
    }
    let output = command.output().unwrap();
    Output {
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        code: output.status.code().unwrap_or(-1),
    }
}

/// A minimal stand-in for the planner server: it answers the model list and
/// chat completion requests that `--probe` makes, then keeps listening.
fn start_mock_planner(models: &[&str], answer: &str) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let models: Vec<String> = models.iter().map(|model| (*model).to_owned()).collect();
    let answer = answer.to_owned();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let _ = handle_connection(&mut stream, &models, &answer);
        }
    });
    port
}

fn handle_connection(
    stream: &mut std::net::TcpStream,
    models: &[String],
    answer: &str,
) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut request_line = String::new();
    reader.read_line(&mut request_line)?;
    let mut content_length = 0usize;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 {
            break;
        }
        let line = line.trim();
        if line.is_empty() {
            break;
        }
        if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            content_length = value.trim().parse().unwrap_or(0);
        }
    }
    let mut body = vec![0u8; content_length];
    reader.read_exact(&mut body)?;

    let path = request_line.split_whitespace().nth(1).unwrap_or("");
    let (status, body_out) = if path.ends_with("/models") {
        let data: Vec<String> = models
            .iter()
            .map(|model| format!(r#"{{"id":"{model}"}}"#))
            .collect();
        ("200 OK", format!(r#"{{"data":[{}]}}"#, data.join(",")))
    } else if path.ends_with("/chat/completions") {
        (
            "200 OK",
            format!(
                r#"{{"choices":[{{"message":{{"content":{answer:?}}},"finish_reason":"stop"}}],"usage":{{"prompt_tokens":120,"completion_tokens":9,"prompt_tokens_details":{{"cached_tokens":40}}}}}}"#
            ),
        )
    } else {
        ("404 Not Found", "{}".to_string())
    };
    write!(
        stream,
        "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body_out}",
        body_out.len()
    )?;
    stream.flush()
}

fn write_planner_config(dir: &Path, port: u16) -> String {
    let path = dir.join("config.toml");
    fs::write(
        &path,
        format!("[planner]\nbase_url = \"http://127.0.0.1:{port}/v1\"\nmodel = \"test-model\"\n"),
    )
    .unwrap();
    path.to_str().unwrap().to_owned()
}

/// A config with a planner on `port` and a Valen decider whose URL carries
/// credentials and whose port nothing listens on, so the decider checks fail
/// and their error text gets printed.
fn write_valen_config(dir: &Path, port: u16, dead: u16, api_key: &str) -> String {
    let path = dir.join("config.toml");
    fs::write(
        &path,
        format!(
            "[planner]\nbase_url = \"http://127.0.0.1:{port}/v1\"\nmodel = \"test-model\"\n\n\
             [decider]\nkind = \"valen\"\n\
             base_url = \"http://user:pass@127.0.0.1:{dead}/v1\"\n\
             model = \"valen-test\"\napi_key = \"{api_key}\"\ntimeout_secs = 2\n"
        ),
    )
    .unwrap();
    path.to_str().unwrap().to_owned()
}

/// A port on this machine that nothing listens on.
fn dead_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    port
}

#[test]
fn help_lists_every_command() {
    let output = agent(&["--help"]);
    assert_eq!(output.code, 0);
    for expected in ["--probe", "run", "replay", "wav-test", "ui", "--config"] {
        assert!(
            output.stdout.contains(expected),
            "--help is missing {expected}:\n{}",
            output.stdout
        );
    }
}

#[test]
fn probe_prints_an_aligned_table_and_passes() {
    let dir = tempfile::TempDir::new().unwrap();
    let port = start_mock_planner(&["test-model", "another-model"], r#"{"x":750,"y":250}"#);
    let config = write_planner_config(dir.path(), port);
    let output = agent(&["--config", &config, "--probe"]);
    assert_eq!(output.code, 0, "{}{}", output.stdout, output.stderr);
    for check in [
        "planner: model list",
        "planner: screenshot + JSON",
        "planner: prefix cache",
    ] {
        assert!(
            output.stdout.contains(check),
            "missing {check}:\n{}",
            output.stdout
        );
    }
    assert!(output.stdout.contains("ok"), "{}", output.stdout);
    assert!(!output.stdout.contains("FAIL"), "{}", output.stdout);
    assert!(output.stdout.contains("latency"), "{}", output.stdout);
}

#[test]
fn probe_fails_with_exit_code_1_when_a_check_fails() {
    let dir = tempfile::TempDir::new().unwrap();
    // The server does not list the configured model, so the first check fails.
    let port = start_mock_planner(&["something-else"], r#"{"x":750,"y":250}"#);
    let config = write_planner_config(dir.path(), port);
    let output = agent(&["--config", &config, "--probe"]);
    assert_eq!(output.code, 1, "{}{}", output.stdout, output.stderr);
    assert!(output.stdout.contains("FAIL"), "{}", output.stdout);
    assert!(output.stderr.contains("checks failed"), "{}", output.stderr);
}

#[test]
fn probe_skips_the_disabled_decider_and_voice() {
    let dir = tempfile::TempDir::new().unwrap();
    let port = start_mock_planner(&["test-model"], r#"{"x":750,"y":250}"#);
    let config = write_planner_config(dir.path(), port);
    let output = agent(&["--config", &config, "--probe"]);
    assert_eq!(output.code, 0, "{}{}", output.stdout, output.stderr);
    assert!(
        output.stdout.contains("skipped (voice is off)"),
        "{}",
        output.stdout
    );
    assert!(
        output.stdout.contains("skipped (decider"),
        "{}",
        output.stdout
    );
    assert!(!output.stdout.contains("FAIL"), "{}", output.stdout);
}

#[test]
fn probe_fails_when_the_decider_is_down_and_keeps_going() {
    let dir = tempfile::TempDir::new().unwrap();
    let port = start_mock_planner(&["test-model"], r#"{"x":750,"y":250}"#);
    let config = write_valen_config(dir.path(), port, dead_port(), "cli-probe-secret");
    let output = agent(&["--config", &config, "--probe"]);
    assert_eq!(output.code, 1, "{}{}", output.stdout, output.stderr);
    // The planner checks still passed; only the two decider checks failed.
    assert!(
        output.stdout.contains("planner: model list"),
        "{}",
        output.stdout
    );
    assert!(
        output.stderr.contains("2 of 6 checks failed"),
        "{}",
        output.stderr
    );
    // The failure names the setting to fix.
    assert!(output.stdout.contains("[decider]"), "{}", output.stdout);
}

#[test]
fn probe_never_prints_a_key_or_a_credential_url() {
    let dir = tempfile::TempDir::new().unwrap();
    let port = start_mock_planner(&["test-model"], r#"{"x":750,"y":250}"#);
    let config = write_valen_config(dir.path(), port, dead_port(), "cli-probe-secret");
    let output = agent(&["--config", &config, "--probe"]);
    assert_eq!(output.code, 1, "{}{}", output.stdout, output.stderr);
    let everything = format!("{}{}", output.stdout, output.stderr);
    for secret in ["cli-probe-secret", "user:pass"] {
        assert!(!everything.contains(secret), "leaked {secret:?}");
    }
}

#[test]
fn replay_prints_a_timeline_and_writes_a_report() {
    let dir = tempfile::TempDir::new().unwrap();
    let run_dir = dir.path().join("run");
    fs::create_dir_all(run_dir.join("frames")).unwrap();
    let trace = [
        r#"{"event":"run_started","goal":"open the mail","policy":"direct","t_ms":0}"#,
        r#"{"event":"planner_request","tick":0,"effort":"low","prompt":"goal","t_ms":10}"#,
        r#"{"event":"planner_response","tick":0,"text":"I will click the Compose button.","latency_ms":1200,"usage":{"prompt_tokens":100,"completion_tokens":20,"cached_tokens":0},"t_ms":1210}"#,
        r#"{"event":"action_exec","tick":0,"action":{"action":"click","at":{"x":0.42,"y":0.18},"button":"left","count":1},"target":"Compose button","took_ms":52,"t_ms":1300}"#,
        r#"{"event":"screen_diff","tick":0,"changed":0.25,"t_ms":1700}"#,
        r#"{"event":"escalation","tick":1,"reason":"no visual change","t_ms":2000}"#,
        r#"{"event":"confirmation","tick":2,"question":"Confirm click \"Send\"?","approved":true,"t_ms":2500}"#,
        r#"{"event":"run_finished","outcome":"done","message":"the mail is sent","t_ms":3000}"#,
    ];
    fs::write(run_dir.join("trace.jsonl"), trace.join("\n")).unwrap();

    let output = agent(&["replay", run_dir.to_str().unwrap()]);
    assert_eq!(output.code, 0, "{}{}", output.stdout, output.stderr);
    assert!(
        output.stdout.contains("run started: open the mail"),
        "{}",
        output.stdout
    );
    assert!(
        output
            .stdout
            .contains("tick 0: click \"Compose button\" (52 ms)"),
        "{}",
        output.stdout
    );
    assert!(
        output
            .stdout
            .contains("tick 1: escalated: no visual change"),
        "{}",
        output.stdout
    );
    assert!(
        output
            .stdout
            .contains("run finished: done: the mail is sent"),
        "{}",
        output.stdout
    );
    assert!(output.stdout.contains("report:"), "{}", output.stdout);
    assert!(run_dir.join("report.html").is_file());
}

#[test]
fn replay_of_a_missing_directory_says_what_to_do() {
    let dir = tempfile::TempDir::new().unwrap();
    let missing = dir.path().join("no-such-run");
    let output = agent(&["replay", missing.to_str().unwrap()]);
    assert_eq!(output.code, 1);
    assert!(
        output.stderr.contains("not a directory"),
        "{}",
        output.stderr
    );
}

#[test]
fn a_bad_config_message_reads_as_a_sentence() {
    let dir = tempfile::TempDir::new().unwrap();
    let config = dir.path().join("config.toml");
    fs::write(&config, "[planner]\nmodle = \"typo\"\n").unwrap();
    let output = agent(&["--config", config.to_str().unwrap(), "--probe"]);
    assert_eq!(output.code, 1);
    assert!(output.stderr.contains("modle"), "{}", output.stderr);
    assert!(
        output.stderr.contains("config.example.toml"),
        "{}",
        output.stderr
    );
}

#[test]
fn a_missing_config_file_says_what_to_do() {
    let dir = tempfile::TempDir::new().unwrap();
    let config = dir.path().join("nope.toml");
    let output = agent(&["--config", config.to_str().unwrap(), "--probe"]);
    assert_eq!(output.code, 1);
    assert!(
        output.stderr.contains("no config file at"),
        "{}",
        output.stderr
    );
    assert!(
        output.stderr.contains("config.example.toml"),
        "{}",
        output.stderr
    );
}

#[test]
fn ui_explains_and_exits_with_2() {
    let output = agent(&["ui"]);
    assert_eq!(output.code, 2);
    assert!(
        output.stdout.contains("hello-computer-ui"),
        "{}",
        output.stdout
    );
    assert!(output.stdout.contains("cargo build"), "{}", output.stdout);
}

#[test]
fn probe_refuses_to_run_alongside_a_subcommand() {
    let output = agent(&["--probe", "ui"]);
    assert_eq!(output.code, 1);
    assert!(output.stderr.contains("--probe"), "{}", output.stderr);
}
