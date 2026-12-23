//! End-to-end tests for `agent-mcp`.
//!
//! Each test spawns the built binary, runs the MCP handshake over its
//! stdin/stdout, and drives it with a fake `agent serve` on a temp Unix
//! socket. Nothing here touches the desktop or a model.
// Test setup unwraps freely: a failure here means the test harness broke.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    os::unix::net::{UnixListener, UnixStream},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    sync::{Arc, Mutex},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use agent_types::session::{ClientMessage, ServerMessage, SessionCommand, SessionEvent};
use agent_types::{RunSummary, SessionStatus};
use serde_json::{Value, json};
use tempfile::TempDir;

const AGENT_MCP: &str = env!("CARGO_BIN_EXE_agent-mcp");
const NOT_RUNNING: &str = "The agent isn't running. Start it with `agent serve`.";

/// A spawned `agent-mcp` plus everything one test needs around it: a temp
/// dir for the run directories and the config, and a fake service socket.
struct Harness {
    // Kept so the temp directory, with the runs and the socket, outlives the
    // child process; nothing reads it.
    _dir: TempDir,
    runs: PathBuf,
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: BufReader<ChildStdout>,
    stderr_log: Arc<Mutex<String>>,
    stderr_thread: Option<JoinHandle<()>>,
    id: u64,
    responses: u64,
}

impl Harness {
    /// Spawns `agent-mcp` against the fake service `script`, or with no
    /// service at all when `script` is `None`. `rust_log` sets RUST_LOG so a
    /// test can prove the logs stay off stdout.
    fn start(script: Option<Script>, rust_log: Option<&str>) -> Self {
        let (dir, runs, config) = fresh_dirs();
        let socket = dir.path().join("service.sock");
        if let Some(script) = script {
            start_fake_service(&socket, script);
        }
        Self::spawn(Some(&socket), rust_log, dir, runs, config)
    }

    /// Spawns `agent-mcp` with no socket environment at all: no
    /// `HELLO_COMPUTER_SOCKET` and no `XDG_RUNTIME_DIR`, so the socket path
    /// cannot be worked out and the service tools must say why.
    fn start_without_socket_env(rust_log: Option<&str>) -> Self {
        let (dir, runs, config) = fresh_dirs();
        Self::spawn(None, rust_log, dir, runs, config)
    }

    fn spawn(
        socket: Option<&Path>,
        rust_log: Option<&str>,
        dir: TempDir,
        runs: PathBuf,
        config: PathBuf,
    ) -> Self {
        let mut command = Command::new(AGENT_MCP);
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .env_remove("RUST_LOG")
            .env_remove("XDG_RUNTIME_DIR")
            .env("RUNS_DIR", &runs)
            .arg("--config")
            .arg(&config);
        match socket {
            Some(socket) => {
                command.env("HELLO_COMPUTER_SOCKET", socket);
            }
            None => {
                command.env_remove("HELLO_COMPUTER_SOCKET");
            }
        }
        if let Some(rust_log) = rust_log {
            command.env("RUST_LOG", rust_log);
        }

        let mut child = command.spawn().expect("spawn agent-mcp");
        let stdin = child.stdin.take();
        let stdout = BufReader::new(child.stdout.take().expect("stdout"));
        let stderr_log = Arc::new(Mutex::new(String::new()));
        let collector = stderr_log.clone();
        let stderr = child.stderr.take().expect("stderr");
        let stderr_thread = thread::spawn(move || {
            let mut text = String::new();
            let _ = BufReader::new(stderr).read_to_string(&mut text);
            *collector.lock().expect("stderr log") = text;
        });

        Self {
            _dir: dir,
            runs,
            child,
            stdin,
            stdout,
            stderr_log,
            stderr_thread: Some(stderr_thread),
            id: 0,
            responses: 0,
        }
    }

    /// The initialize handshake plus the initialized notification. Returns
    /// the initialize response.
    fn initialize(&mut self) -> Value {
        let response = self.request(
            "initialize",
            json!({
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": {"name": "mcp-cli-test", "version": "0"},
            }),
        );
        self.notify("notifications/initialized");
        response
    }

    /// Sends one request and returns the response with the same id, skipping
    /// anything the server sends in between.
    fn request(&mut self, method: &str, params: Value) -> Value {
        self.id += 1;
        let message = json!({"jsonrpc": "2.0", "id": self.id, "method": method, "params": params});
        writeln!(self.stdin(), "{message}").expect("write request");
        loop {
            let mut line = String::new();
            let read = self.stdout.read_line(&mut line).expect("read response");
            assert!(
                read > 0,
                "agent-mcp closed stdout before answering {method}"
            );
            let value: Value = serde_json::from_str(line.trim()).expect("response is JSON");
            if value.get("id").and_then(Value::as_u64) == Some(self.id) {
                self.responses += 1;
                return value;
            }
        }
    }

    fn notify(&mut self, method: &str) {
        let message = json!({"jsonrpc": "2.0", "method": method});
        writeln!(self.stdin(), "{message}").expect("write notification");
    }

    /// Calls a tool and returns `(is_error, text)`.
    fn call_tool(&mut self, name: &str, arguments: Value) -> (bool, String) {
        let response = self.request("tools/call", json!({"name": name, "arguments": arguments}));
        let result = response
            .get("result")
            .unwrap_or_else(|| panic!("no result in {response}"));
        let is_error = result
            .get("isError")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let text = result
            .get("content")
            .and_then(Value::as_array)
            .and_then(|content| content.first())
            .and_then(|block| block.get("text"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        (is_error, text)
    }

    fn tools_list(&mut self) -> Value {
        self.request("tools/list", json!({}))
    }

    /// Reads whatever stdout still holds, one line at a time, and fails on
    /// the first line that is not JSON-RPC.
    fn drain_stdout(&mut self) -> u64 {
        let mut lines = 0;
        let mut line = String::new();
        while self.stdout.read_line(&mut line).expect("read stdout") > 0 {
            let value: Value =
                serde_json::from_str(line.trim()).expect("stdout line is JSON: {line}");
            assert_eq!(
                value["jsonrpc"], "2.0",
                "stdout line is not JSON-RPC: {line}"
            );
            lines += 1;
            line.clear();
        }
        lines
    }

    /// Closes stdin, waits for the process to exit and returns its exit code
    /// plus everything it logged to stderr.
    fn finish(&mut self) -> (i32, String) {
        drop(self.stdin.take());
        let status = self.child.wait().expect("wait for agent-mcp");
        let _ = self.stderr_thread.take().expect("stderr thread").join();
        (
            status.code().unwrap_or(-1),
            self.stderr_log.lock().expect("stderr log").clone(),
        )
    }

    fn stdin(&mut self) -> &mut ChildStdin {
        self.stdin.as_mut().expect("stdin")
    }
}

/// What a fake `agent serve` reports, and how it answers commands.
#[derive(Clone)]
struct Script {
    /// The status sent on connect, together with the microphone state.
    initial: SessionStatus,
    /// The statuses a `start` produces, in order, `step_delay` apart.
    on_start: Vec<SessionStatus>,
    /// The status a `cancel` produces; `None` answers nothing.
    on_cancel: Option<SessionStatus>,
    step_delay: Duration,
}

impl Script {
    fn new(initial: SessionStatus) -> Self {
        Self {
            initial,
            on_start: Vec::new(),
            on_cancel: None,
            step_delay: Duration::from_millis(10),
        }
    }
}

/// Starts a fake `agent serve` on `socket`. One thread accepts connections
/// and each connection gets its own thread, because every tool call opens
/// one and a blocking run must not stall the others.
fn start_fake_service(socket: &Path, script: Script) {
    let socket = socket.to_path_buf();
    thread::spawn(move || {
        let listener = UnixListener::bind(&socket).expect("bind fake service socket");
        for stream in listener.incoming() {
            let Ok(stream) = stream else { continue };
            let script = script.clone();
            thread::spawn(move || {
                let _ = serve_connection(stream, &script);
            });
        }
    });
}

/// One connection: greet with the status and the microphone state, then
/// answer the commands, one JSON message per line.
fn serve_connection(stream: UnixStream, script: &Script) -> std::io::Result<()> {
    let reader = BufReader::new(stream.try_clone()?);
    let mut writer = stream;
    send_status(&mut writer, &script.initial)?;
    writeln!(
        writer,
        r#"{{"type":"microphone","on":false,"available":false}}"#
    )?;
    writer.flush()?;
    for line in reader.lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let Ok(ClientMessage::Command(command)) = serde_json::from_str::<ClientMessage>(&line)
        else {
            continue;
        };
        match command {
            SessionCommand::Start { .. } => {
                for status in &script.on_start {
                    thread::sleep(script.step_delay);
                    send_status(&mut writer, status)?;
                }
            }
            SessionCommand::Cancel => {
                if let Some(status) = &script.on_cancel {
                    send_status(&mut writer, status)?;
                }
            }
            _ => {}
        }
    }
    Ok(())
}

fn send_status(writer: &mut impl Write, status: &SessionStatus) -> std::io::Result<()> {
    let message = ServerMessage::Event(SessionEvent::Status {
        status: status.clone(),
    });
    writeln!(
        writer,
        "{}",
        serde_json::to_string(&message).expect("status serializes")
    )?;
    writer.flush()
}

/// A temp directory with an empty run directory and an empty config file.
fn fresh_dirs() -> (TempDir, PathBuf, PathBuf) {
    let dir = TempDir::new().expect("temp dir");
    let runs = dir.path().join("runs");
    fs::create_dir_all(&runs).expect("runs dir");
    let config = dir.path().join("config.toml");
    fs::write(&config, "").expect("empty config");
    (dir, runs, config)
}

/// Writes a run directory: `trace.jsonl` from the given event lines, each
/// stamped with `t_ms`, plus `summary.json` when there is one.
fn write_run(runs: &Path, name: &str, lines: &[Value], summary: Option<&str>) -> PathBuf {
    let dir = runs.join(name);
    fs::create_dir_all(&dir).expect("run dir");
    let mut trace = String::new();
    for (index, line) in lines.iter().enumerate() {
        let mut value = line.clone();
        value
            .as_object_mut()
            .expect("trace line is an object")
            .insert("t_ms".to_owned(), json!(index * 100));
        trace.push_str(&serde_json::to_string(&value).expect("trace line"));
        trace.push('\n');
    }
    fs::write(dir.join("trace.jsonl"), trace).expect("trace");
    if let Some(summary) = summary {
        fs::write(dir.join("summary.json"), summary).expect("summary");
    }
    dir
}

/// Writes a run directory with exact file bodies, for the damaged cases.
fn write_raw_run(runs: &Path, name: &str, trace: &str, summary: Option<&str>) -> PathBuf {
    let dir = runs.join(name);
    fs::create_dir_all(&dir).expect("run dir");
    fs::write(dir.join("trace.jsonl"), trace).expect("trace");
    if let Some(summary) = summary {
        fs::write(dir.join("summary.json"), summary).expect("summary");
    }
    dir
}

fn run_started(goal: &str) -> Value {
    json!({"event": "run_started", "goal": goal, "policy": "direct"})
}

fn action_exec(tick: u32, target: &str, took_ms: u64) -> Value {
    json!({
        "event": "action_exec",
        "tick": tick,
        "action": {"action": "click", "at": {"x": 0.5, "y": 0.5}, "button": "left", "count": 1},
        "target": target,
        "took_ms": took_ms,
    })
}

/// A full `summary.json`, because `RunSummary` has no field defaults.
fn summary_json(goal: &str, outcome: &str, duration_ms: u64, ticks: u32) -> String {
    let summary = RunSummary {
        goal: goal.to_owned(),
        outcome: outcome.to_owned(),
        duration_ms,
        ticks,
        ..RunSummary::default()
    };
    serde_json::to_string(&summary).expect("summary serializes")
}

#[test]
fn tools_list_is_exactly_the_five_tools() {
    // No service: the server must still start and list its tools.
    let mut harness = Harness::start(None, None);
    let initialized = harness.initialize();
    let result = initialized
        .get("result")
        .unwrap_or_else(|| panic!("no initialize result in {initialized}"));
    assert_eq!(result["serverInfo"]["name"], "agent-mcp");
    assert!(result.get("protocolVersion").is_some(), "{result}");

    let listed = harness.tools_list();
    let tools = listed["result"]["tools"]
        .as_array()
        .unwrap_or_else(|| panic!("no tools in {listed}"));
    let mut names: Vec<&str> = tools
        .iter()
        .map(|tool| tool["name"].as_str().expect("tool name"))
        .collect();
    names.sort_unstable();
    assert_eq!(
        names,
        [
            "cancel_task",
            "get_status",
            "inspect_last_trace",
            "list_runs",
            "run_task"
        ]
    );
    for tool in tools {
        assert!(
            tool["description"]
                .as_str()
                .is_some_and(|description| !description.is_empty()),
            "{tool}"
        );
        assert!(tool["inputSchema"].is_object(), "{tool}");
    }
    // The tools that only read are marked read-only.
    let read_only: Vec<&str> = tools
        .iter()
        .filter(|tool| tool["annotations"]["readOnlyHint"].as_bool() == Some(true))
        .map(|tool| tool["name"].as_str().expect("tool name"))
        .collect();
    assert_eq!(read_only, ["get_status", "inspect_last_trace", "list_runs"]);

    let (code, _) = harness.finish();
    assert_eq!(code, 0);
}

#[test]
fn run_task_reports_the_final_status() {
    let mut harness = Harness::start(
        Some(Script {
            initial: SessionStatus::Idle,
            on_start: vec![
                SessionStatus::Running,
                SessionStatus::Done {
                    message: "opened the music app".to_owned(),
                },
            ],
            on_cancel: None,
            step_delay: Duration::from_millis(10),
        }),
        None,
    );
    harness.initialize();
    let (is_error, text) = harness.call_tool(
        "run_task",
        json!({"goal": "Open the music app", "wait_seconds": 5}),
    );
    assert!(!is_error, "{text}");
    assert!(text.contains("done"), "{text}");
    assert!(text.contains("opened the music app"), "{text}");
    harness.finish();
}

#[test]
fn run_task_returns_the_current_status_when_the_wait_runs_out() {
    let mut harness = Harness::start(
        Some(Script {
            initial: SessionStatus::Idle,
            on_start: vec![SessionStatus::Running],
            on_cancel: None,
            step_delay: Duration::from_millis(10),
        }),
        None,
    );
    harness.initialize();
    let started = Instant::now();
    let (is_error, text) = harness.call_tool(
        "run_task",
        json!({"goal": "Open the music app", "wait_seconds": 1}),
    );
    assert!(
        started.elapsed() >= Duration::from_millis(900),
        "the wait was only {:?}",
        started.elapsed()
    );
    assert!(!is_error, "{text}");
    assert!(text.contains("running"), "{text}");
    harness.finish();
}

#[test]
fn run_task_refuses_while_a_run_is_going() {
    let mut harness = Harness::start(Some(Script::new(SessionStatus::Running)), None);
    harness.initialize();
    let (is_error, text) = harness.call_tool("run_task", json!({"goal": "Something else"}));
    assert!(is_error, "{text}");
    assert!(text.contains("already going"), "{text}");
    assert!(text.contains("running"), "{text}");
    harness.finish();
}

#[test]
fn get_status_reports_state_goal_actions_and_the_question() {
    let mut harness = Harness::start(
        Some(Script::new(SessionStatus::AwaitingConfirmation {
            question: "Open the mail app and delete spam?".to_owned(),
        })),
        None,
    );
    write_run(
        &harness.runs,
        "20260102-153000_open-the-mail-app",
        &[
            run_started("Open the mail app"),
            action_exec(1, "Mail button", 40),
            action_exec(2, "Search box", 60),
        ],
        None,
    );
    harness.initialize();
    let (is_error, text) = harness.call_tool("get_status", json!({}));
    assert!(!is_error, "{text}");
    assert!(text.contains("awaiting confirmation"), "{text}");
    assert!(
        text.contains("Open the mail app and delete spam?"),
        "{text}"
    );
    assert!(text.contains("Goal: Open the mail app"), "{text}");
    assert!(text.contains("Mail button"), "{text}");
    // A confirmation is answered by the user in the app, not by a tool.
    assert!(text.contains("desktop app"), "{text}");
    assert!(text.contains("no tool to approve"), "{text}");
    harness.finish();
}

#[test]
fn cancel_task_stops_the_run() {
    let mut harness = Harness::start(
        Some(Script {
            initial: SessionStatus::Running,
            on_start: Vec::new(),
            on_cancel: Some(SessionStatus::Cancelled),
            step_delay: Duration::from_millis(10),
        }),
        None,
    );
    harness.initialize();
    let (is_error, text) = harness.call_tool("cancel_task", json!({}));
    assert!(!is_error, "{text}");
    assert!(text.contains("cancelled"), "{text}");
    harness.finish();
}

#[test]
fn every_tool_says_how_to_start_the_service() {
    // The socket path holds nothing: the service is missing. Only the tools
    // that talk to the service report this; the run-directory tools read
    // files and still work (see the test below).
    let mut harness = Harness::start(None, None);
    harness.initialize();
    for (name, arguments) in [
        ("run_task", json!({"goal": "hi"})),
        ("get_status", json!({})),
        ("cancel_task", json!({})),
    ] {
        let (is_error, text) = harness.call_tool(name, arguments);
        assert!(is_error, "{name}: {text}");
        assert_eq!(text, NOT_RUNNING, "{name}");
    }
    harness.finish();
}

#[test]
fn run_directory_tools_work_while_the_service_is_down() {
    // No service at all: the socket path holds nothing.
    let mut harness = Harness::start(None, None);
    write_run(
        &harness.runs,
        "20260102-153000_open-the-music-app",
        &[
            run_started("Open the music app"),
            action_exec(1, "Music button", 30),
        ],
        Some(&summary_json("Open the music app", "done", 42_000, 12)),
    );
    harness.initialize();

    let (is_error, text) = harness.call_tool("inspect_last_trace", json!({}));
    assert!(!is_error, "{text}");
    assert!(text.contains("Open the music app"), "{text}");

    let (is_error, text) = harness.call_tool("list_runs", json!({}));
    assert!(!is_error, "{text}");
    assert!(text.contains("Open the music app"), "{text}");
    assert!(text.contains("42.0 s, 12 steps"), "{text}");
    harness.finish();
}

#[test]
fn run_task_returns_at_a_confirmation_instead_of_waiting() {
    // The run pauses for a confirmation: run_task must return at once, with
    // wait_seconds far in the future, instead of blocking for it.
    let mut harness = Harness::start(
        Some(Script {
            initial: SessionStatus::Idle,
            on_start: vec![
                SessionStatus::Running,
                SessionStatus::AwaitingConfirmation {
                    question: "Delete the spam folder?".to_owned(),
                },
            ],
            on_cancel: None,
            step_delay: Duration::from_millis(10),
        }),
        None,
    );
    harness.initialize();
    let started = Instant::now();
    let (is_error, text) = harness.call_tool(
        "run_task",
        json!({"goal": "Clean the mailbox", "wait_seconds": 600}),
    );
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "the call blocked for {:?}",
        started.elapsed()
    );
    assert!(!is_error, "{text}");
    assert!(text.contains("Delete the spam folder?"), "{text}");
    assert!(text.contains("desktop app"), "{text}");
    assert!(text.contains("get_status"), "{text}");
    harness.finish();
}

#[test]
fn a_missing_socket_environment_gets_a_clear_error() {
    // No HELLO_COMPUTER_SOCKET and no XDG_RUNTIME_DIR: there is no private
    // place to reach, and the error says what to do rather than blaming a
    // missing service.
    let mut harness = Harness::start_without_socket_env(None);
    harness.initialize();
    let (is_error, text) = harness.call_tool("get_status", json!({}));
    assert!(is_error, "{text}");
    assert!(text.contains("XDG_RUNTIME_DIR is not set"), "{text}");
    assert!(text.contains("never falls back to /tmp"), "{text}");
    harness.finish();
}

#[test]
fn inspect_last_trace_shows_the_timeline_and_the_report() {
    let mut harness = Harness::start(Some(Script::new(SessionStatus::Idle)), None);
    // Fifty-one events: the default shows the last forty.
    let lines: Vec<Value> = std::iter::once(run_started("Open the music app"))
        .chain((0..50).map(|tick| action_exec(tick, &format!("button {tick}"), 30)))
        .collect();
    let run = write_run(
        &harness.runs,
        "20260102-153000_open-the-music-app",
        &lines,
        Some(&summary_json("Open the music app", "done", 42_000, 12)),
    );
    harness.initialize();

    let (is_error, text) = harness.call_tool("inspect_last_trace", json!({}));
    assert!(!is_error, "{text}");
    assert!(text.contains("51 events"), "{text}");
    assert!(text.contains("showing the last 40"), "{text}");
    assert!(text.contains("\"button 49\""), "{text}");
    assert!(!text.contains("\"button 9\""), "{text}");
    let report = run.join("report.html");
    assert!(report.is_file(), "the report was written");
    assert!(
        text.contains(&format!("Report: {}", report.display())),
        "{text}"
    );

    let (is_error, text) = harness.call_tool("inspect_last_trace", json!({"max_events": 3}));
    assert!(!is_error, "{text}");
    assert!(text.contains("showing the last 3 of 51 events"), "{text}");
    harness.finish();
}

#[test]
fn inspect_last_trace_skips_a_damaged_newest_run() {
    let mut harness = Harness::start(Some(Script::new(SessionStatus::Idle)), None);
    // The newest directory holds a damaged trace; the tool falls back to the
    // run before it.
    write_raw_run(
        &harness.runs,
        "20260103-120000_damaged",
        "{not json at all\n",
        None,
    );
    write_run(
        &harness.runs,
        "20260102-110000_good",
        &[run_started("Good goal")],
        None,
    );
    harness.initialize();
    let (is_error, text) = harness.call_tool("inspect_last_trace", json!({}));
    assert!(!is_error, "{text}");
    assert!(text.contains("Good goal"), "{text}");
    assert!(text.contains("20260102-110000_good"), "{text}");
    harness.finish();
}

#[test]
fn list_runs_is_newest_first_and_skips_damaged_runs() {
    let mut harness = Harness::start(Some(Script::new(SessionStatus::Idle)), None);
    write_run(
        &harness.runs,
        "20260101-100000_old",
        &[run_started("Old goal")],
        Some(&summary_json("Old goal", "failed", 10_000, 3)),
    );
    write_run(
        &harness.runs,
        "20260102-110000_middle",
        &[run_started("Middle goal")],
        Some(&summary_json("Middle goal", "done", 20_000, 5)),
    );
    write_run(
        &harness.runs,
        "20260103-120000_newest",
        &[run_started("Newest goal")],
        Some(&summary_json("Newest goal", "done", 30_000, 7)),
    );
    // Damaged: the summary is not valid JSON.
    write_run(
        &harness.runs,
        "20260104-130000_damaged",
        &[run_started("Damaged goal")],
        Some("{oops"),
    );
    harness.initialize();

    let (is_error, text) = harness.call_tool("list_runs", json!({}));
    assert!(!is_error, "{text}");
    assert!(text.contains("3 run(s), newest first."), "{text}");
    assert!(text.contains("Skipped 1 damaged run(s)."), "{text}");
    assert!(text.contains("Newest goal"), "{text}");
    assert!(text.contains("30.0 s, 7 steps"), "{text}");
    assert!(!text.contains("Damaged goal"), "{text}");
    // Newest first: the newest run appears before the oldest.
    let newest = text.find("Newest goal").expect("newest run");
    let oldest = text.find("Old goal").expect("oldest run");
    assert!(newest < oldest, "{text}");

    let (is_error, text) = harness.call_tool("list_runs", json!({"limit": 2}));
    assert!(!is_error, "{text}");
    assert!(text.contains("2 run(s), newest first."), "{text}");
    assert!(!text.contains("Old goal"), "{text}");
    harness.finish();
}

#[test]
fn stdout_holds_only_mcp_messages() {
    // A chatty log level: every log line must land on stderr, not stdout.
    let mut harness = Harness::start(Some(Script::new(SessionStatus::Idle)), Some("trace"));
    harness.initialize();
    harness.call_tool("get_status", json!({}));
    harness.tools_list();
    // Finish first: stdout only reaches EOF once the child is gone.
    let (code, logs) = harness.finish();
    let drained = harness.drain_stdout();
    assert_eq!(code, 0);
    assert!(
        harness.responses >= 3,
        "only {} responses were read",
        harness.responses
    );
    assert!(drained + harness.responses >= 3);
    assert!(!logs.is_empty(), "nothing was logged to stderr");
}
