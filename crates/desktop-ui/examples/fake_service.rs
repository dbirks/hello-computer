//! A scripted stand-in for `agent serve`, for screenshots and demos.
//! Standard library only. Usage: `fake_service <socket-path>`.
//!
//! On every connection it sends the microphone state and the current status,
//! then answers commands. A `start` plays one scripted run: idle, running,
//! six steps with one escalation, awaiting confirmation, done.

use std::{
    io::{BufRead, BufReader, Write},
    os::unix::net::{UnixListener, UnixStream},
    path::{Path, PathBuf},
    sync::mpsc,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    thread,
    time::Duration,
};

#[derive(Debug)]
enum ScriptCommand {
    Start(String),
    Correct(String),
    Confirm(bool),
    Cancel,
    Microphone(bool),
}

/// What every connected client sees.
struct Shared {
    status: Mutex<String>,
    microphone: Mutex<(bool, bool)>,
    clients: Mutex<Vec<(u64, mpsc::Sender<String>)>>,
    next_id: AtomicU64,
}

impl Shared {
    fn new() -> Arc<Shared> {
        Arc::new(Shared {
            status: Mutex::new(r#"{"state":"idle"}"#.to_string()),
            microphone: Mutex::new((false, true)),
            clients: Mutex::new(Vec::new()),
            next_id: AtomicU64::new(1),
        })
    }

    fn broadcast(&self, line: &str) {
        let mut clients = self
            .clients
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        clients.retain(|(_, sender)| sender.send(line.to_string()).is_ok());
    }

    /// Sets the run status and tells every client.
    fn set_status(&self, fragment: &str) {
        *self
            .status
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = fragment.to_string();
        self.broadcast(&format!("{{\"type\":\"status\",\"status\":{fragment}}}"));
    }

    fn set_microphone(&self, on: bool) {
        *self
            .microphone
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = (on, true);
        let (on, available) = *self
            .microphone
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        self.broadcast(&format!(
            "{{\"type\":\"microphone\",\"on\":{on},\"available\":{available}}}"
        ));
    }

    fn register(&self, sender: mpsc::Sender<String>) -> u64 {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        self.clients
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push((id, sender));
        id
    }

    fn unregister(&self, id: u64) {
        self.clients
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .retain(|(client, _)| *client != id);
    }

    /// The snapshot a client gets the moment it connects.
    fn snapshot(&self) -> String {
        let status = self
            .status
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        let (on, available) = *self.microphone.lock().unwrap_or_else(|p| p.into_inner());
        format!(
            "{{\"type\":\"status\",\"status\":{status}}}\n\
             {{\"type\":\"microphone\",\"on\":{on},\"available\":{available}}}\n"
        )
    }
}

fn main() {
    let Some(path) = std::env::args_os().nth(1) else {
        eprintln!("usage: fake_service <socket-path>");
        std::process::exit(2);
    };
    let path = PathBuf::from(path);
    remove_socket(&path);

    let listener = match UnixListener::bind(&path) {
        Ok(listener) => listener,
        Err(error) => {
            eprintln!("fake_service: cannot bind {}: {error}", path.display());
            std::process::exit(1);
        }
    };
    eprintln!("fake_service: listening on {}", path.display());

    let shared = Shared::new();
    let (command_tx, command_rx) = mpsc::channel();
    let script_shared = Arc::clone(&shared);
    thread::spawn(move || script(script_shared, command_rx));

    for stream in listener.incoming() {
        match stream {
            Ok(stream) => {
                let shared = Arc::clone(&shared);
                let command_tx = command_tx.clone();
                thread::spawn(move || handle_connection(stream, &shared, command_tx.clone()));
            }
            Err(error) => {
                eprintln!("fake_service: accept failed: {error}");
                break;
            }
        }
    }
    let _ = command_tx;
}

fn remove_socket(path: &Path) {
    if path.exists() {
        let _ = std::fs::remove_file(path);
    }
}

/// One thread per connection: reads commands and forwards them to the
/// script, while a second thread pumps broadcast lines to the socket.
fn handle_connection(
    mut stream: UnixStream,
    shared: &Arc<Shared>,
    command_tx: mpsc::Sender<ScriptCommand>,
) {
    let Ok(writer_stream) = stream.try_clone() else {
        return;
    };
    let (line_tx, line_rx) = mpsc::channel::<String>();
    let id = shared.register(line_tx);

    let mut writer_stream = writer_stream;
    thread::spawn(move || {
        for line in line_rx {
            if writer_stream
                .write_all(line.as_bytes())
                .and_then(|()| writer_stream.write_all(b"\n"))
                .and_then(|()| writer_stream.flush())
                .is_err()
            {
                break;
            }
        }
    });

    let _ = stream.write_all(shared.snapshot().as_bytes());

    let mut lines = BufReader::new(stream);
    let mut line = String::new();
    loop {
        line.clear();
        match lines.read_line(&mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        if let Some(command) = parse_command(&line) {
            if let ScriptCommand::Microphone(on) = &command {
                shared.set_microphone(*on);
            }
            if command_tx.send(command).is_err() {
                break;
            }
        }
    }
    shared.unregister(id);
}

/// The scripted run. Blocks for commands between steps, never longer than
/// the rhythm of the script, so Cancel always lands quickly.
fn script(shared: Arc<Shared>, command_rx: mpsc::Receiver<ScriptCommand>) {
    loop {
        let goal = match command_rx.recv() {
            Ok(ScriptCommand::Start(goal)) => goal,
            Ok(ScriptCommand::Cancel) => continue,
            Ok(_) => continue,
            Err(_) => return,
        };
        if run_once(&shared, &command_rx, &goal) {
            continue;
        }
    }
}

/// Plays one run. Returns true when the user cancelled it.
fn run_once(shared: &Shared, command_rx: &mpsc::Receiver<ScriptCommand>, goal: &str) -> bool {
    shared.set_status(r#"{"state":"running"}"#);
    shared.broadcast(&format!(
        "{{\"type\":\"trace\",\"event\":{{\"event\":\"run_started\",\"goal\":\"{}\",\"policy\":\"split\"}}}}",
        json_escape(goal)
    ));

    // (tick, action json, target, took_ms, seen)
    let steps = [
        (
            1,
            r#"{"action":"click","at":{"x":0.42,"y":0.18},"button":"left","count":1}"#,
            "Compose button",
            52,
            "The mail inbox is open and the Compose button is visible.",
        ),
        (
            2,
            r#"{"action":"type","text":"The report is ready."}"#,
            "Message field",
            31,
            "The compose window is open with an empty message field.",
        ),
        (
            3,
            r#"{"action":"click","at":{"x":0.88,"y":0.92},"button":"left","count":1}"#,
            "Send button",
            44,
            "The message is drafted and the Send button is ready.",
        ),
        (
            4,
            r#"{"action":"hover","at":{"x":0.12,"y":0.35}}"#,
            "Sent folder",
            18,
            "The folder list is visible on the left.",
        ),
        (
            5,
            r#"{"action":"click","at":{"x":0.12,"y":0.35},"button":"left","count":1}"#,
            "Sent folder",
            27,
            "The Sent folder is open and shows recent messages.",
        ),
        (
            6,
            r#"{"action":"wait","ms":1000}"#,
            "",
            1000,
            "The new message sits at the top of the Sent list.",
        ),
    ];

    for (index, (tick, action, target, took_ms, seen)) in steps.iter().enumerate() {
        thread::sleep(Duration::from_millis(700));
        // Keep Cancel responsive between steps.
        match command_rx.recv_timeout(Duration::from_millis(50)) {
            Ok(ScriptCommand::Cancel) => {
                shared.set_status(r#"{"state":"cancelled"}"#);
                return true;
            }
            Ok(ScriptCommand::Correct(text)) => {
                shared.broadcast(&format!(
                    "{{\"type\":\"trace\",\"event\":{{\"event\":\"user_update\",\"text\":\"{}\"}}}}",
                    json_escape(&text)
                ));
            }
            Ok(ScriptCommand::Microphone(on)) => shared.set_microphone(on),
            _ => {}
        }
        shared.broadcast(&format!(
            "{{\"type\":\"trace\",\"event\":{{\"event\":\"planner_response\",\"tick\":{tick},\
             \"text\":\"{}\",\"latency_ms\":900,\
             \"usage\":{{\"prompt_tokens\":0,\"completion_tokens\":0,\"cached_tokens\":0}}}}}}",
            json_escape(&format!("{{\"seen\":\"{seen}\"}}"))
        ));
        shared.broadcast(&format!(
            "{{\"type\":\"trace\",\"event\":{{\"event\":\"action_exec\",\"tick\":{tick},\
             \"action\":{action},\"target\":\"{}\",\"took_ms\":{took_ms}}}}}",
            json_escape(target)
        ));
        if index == 2 {
            // One escalation in the middle of the run.
            shared.broadcast(
                "{\"type\":\"trace\",\"event\":{\"event\":\"escalation\",\"tick\":3,\
                 \"reason\":\"the Sent folder did not open on the first try\"}}",
            );
        }
    }

    if std::env::var_os("HELLO_FAKE_FAIL").is_some() {
        // A failing run, so the UI has a reason to show on the pill.
        shared.set_status(r#"{"state":"failed","reason":"The screen went away mid-run."}"#);
        return false;
    }

    let question = "Send the report to the team list?";
    shared.set_status(&format!(
        "{{\"state\":\"awaiting_confirmation\",\"question\":\"{}\"}}",
        json_escape(question)
    ));

    // Wait for the answer, but let Cancel out of it.
    let approved = loop {
        match command_rx.recv() {
            Ok(ScriptCommand::Confirm(approved)) => break approved,
            Ok(ScriptCommand::Cancel) => {
                shared.set_status(r#"{"state":"cancelled"}"#);
                return true;
            }
            Ok(_) => {}
            Err(_) => return false,
        }
    };

    shared.broadcast(&format!(
        "{{\"type\":\"trace\",\"event\":{{\"event\":\"confirmation\",\"tick\":6,\"question\":\"{}\",\"approved\":{approved}}}}}",
        json_escape(question)
    ));
    let message = if approved {
        "The report is on its way."
    } else {
        "Nothing was sent."
    };
    shared.set_status(&format!(
        "{{\"state\":\"done\",\"message\":\"{}\"}}",
        json_escape(message)
    ));
    false
}

/// Minimal command parsing: the wire format is one flat JSON object per
/// line, so a substring search plus a small string scanner is enough.
fn parse_command(line: &str) -> Option<ScriptCommand> {
    let line = line.trim();
    if line.contains("\"type\":\"start\"") {
        Some(ScriptCommand::Start(json_string(line, "goal")?))
    } else if line.contains("\"type\":\"correct\"") {
        Some(ScriptCommand::Correct(json_string(line, "text")?))
    } else if line.contains("\"type\":\"confirm\"") {
        Some(ScriptCommand::Confirm(json_bool(line, "approved")?))
    } else if line.contains("\"type\":\"cancel\"") {
        Some(ScriptCommand::Cancel)
    } else if line.contains("\"type\":\"microphone\"") {
        Some(ScriptCommand::Microphone(json_bool(line, "on")?))
    } else {
        None
    }
}

/// Reads the value of a string field, unescaped.
fn json_string(line: &str, key: &str) -> Option<String> {
    let pattern = format!("\"{key}\":\"");
    let start = line.find(&pattern)? + pattern.len();
    let bytes = line.as_bytes();
    let mut end = start;
    while end < bytes.len() {
        match bytes[end] {
            b'\\' => end += 2,
            b'\"' => break,
            _ => end += 1,
        }
    }
    if end >= bytes.len() {
        return None;
    }
    let raw = &line[start..end];
    // Unescape only what the UI can put in a goal or a correction.
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next()? {
                'n' => out.push('\n'),
                escaped => out.push(escaped),
            }
        } else {
            out.push(c);
        }
    }
    Some(out)
}

fn json_bool(line: &str, key: &str) -> Option<bool> {
    let pattern = format!("\"{key}\":");
    let start = line.find(&pattern)? + pattern.len();
    if line[start..].starts_with("true") {
        Some(true)
    } else if line[start..].starts_with("false") {
        Some(false)
    } else {
        None
    }
}

/// Escapes a string for embedding in a JSON document.
fn json_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 8);
    for c in text.chars() {
        match c {
            '\"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            control if control < ' ' => {
                out.push_str(&format!("\\u{:04x}", control as u32));
            }
            plain => out.push(plain),
        }
    }
    out
}
