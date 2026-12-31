//! Deterministic local safety gates, kill switch, and UNIX control socket.
//! Full implementation + unit test vectors per docs/safety-rules.md in task v2-m0-safety.

use crate::config::SafetyConfig;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use thiserror::Error;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::mpsc::UnboundedSender;
use tokio_util::sync::CancellationToken;

#[derive(Debug, Error)]
pub enum SafetyError {
    #[error("invalid safety regex pattern '{pattern}': {source}")]
    InvalidPattern {
        pattern: String,
        #[source]
        source: regex::Error,
    },
    #[error("control socket I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("control socket JSON error: {0}")]
    Json(#[from] serde_json::Error),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SafetyVerdict {
    Allow,
    RequireConfirm { reason: String },
    Deny { reason: String },
}

impl SafetyVerdict {
    pub fn is_gated(&self) -> bool {
        matches!(self, Self::RequireConfirm { .. } | Self::Deny { .. })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActKind {
    Click,
    DoubleClick,
    RightClick,
    Type,
    ScrollUp,
    ScrollDown,
}

const DEVTOOLS_PHRASES: &[&str] = &[
    "developer tools",
    "devtools",
    "dev tools",
    "view source",
    "view page source",
    "inspect element",
];

const RISKY_PHRASES: &[&str] = &[
    "send",
    "delete",
    "remove",
    "pay",
    "buy",
    "purchase",
    "order",
    "submit",
    "confirm",
    "checkout",
    "place order",
    "discard",
    "erase",
    "subscribe",
    "unsubscribe",
    "publish",
    "post comment",
    "post a comment",
    "post your comment",
    "post the comment",
];

const DESCRIPTORS: &[&str] = &[
    "link", "links", "folder", "folders", "tab", "tabs", "field", "fields", "box", "boxes",
    "checkbox", "search", "searches",
];

const ALWAYS_EXEMPT_DESCRIPTORS: &[&str] =
    &["field", "fields", "box", "boxes", "search", "searches"];

const GATED_FIRST_WORDS: &[&str] = &[
    "delete",
    "remove",
    "erase",
    "discard",
    "send",
    "pay",
    "buy",
    "purchase",
    "subscribe",
    "unsubscribe",
    "publish",
];

const DEFAULT_DESTRUCTIVE_PATTERNS: &[&str] = &[
    r"sudo\s+",
    r"rm\s+-[a-zA-Z]*r[a-zA-Z]*f",
    r"rm\s+-[a-zA-Z]*f[a-zA-Z]*r",
    r"\bmkfs\b",
    r"\bdd\s+if=",
    r"\bshutdown\b",
    r"\breboot\b",
    r":\(\)\s*\{",
];

#[derive(Debug, Clone)]
pub struct SafetyGate {
    deny_patterns: Vec<Regex>,
    extra_confirm_patterns: Vec<Regex>,
    destructive_patterns: Vec<Regex>,
    devtools_pattern: Regex,
    risky_pattern: Regex,
}

fn compile_pattern(pattern: &str) -> Result<Regex, SafetyError> {
    Regex::new(pattern).map_err(|source| SafetyError::InvalidPattern {
        pattern: pattern.to_string(),
        source,
    })
}

fn compile_phrase_pattern(phrases: &[&str]) -> Result<Regex, SafetyError> {
    let alternatives = phrases
        .iter()
        .map(|phrase| {
            phrase
                .split(' ')
                .map(regex::escape)
                .collect::<Vec<_>>()
                .join(r"\s+")
        })
        .collect::<Vec<_>>()
        .join("|");
    compile_pattern(&format!(r"(?i)\b(?:{alternatives})\b"))
}

impl SafetyGate {
    pub fn new(cfg: SafetyConfig) -> Result<Self, SafetyError> {
        let deny_patterns = cfg
            .deny_patterns
            .iter()
            .map(|pattern| compile_pattern(pattern))
            .collect::<Result<Vec<_>, _>>()?;
        let extra_confirm_patterns = cfg
            .extra_confirm_patterns
            .iter()
            .map(|pattern| compile_pattern(pattern))
            .collect::<Result<Vec<_>, _>>()?;
        let destructive_patterns = DEFAULT_DESTRUCTIVE_PATTERNS
            .iter()
            .map(|pattern| compile_pattern(pattern))
            .collect::<Result<Vec<_>, _>>()?;
        let devtools_pattern = compile_phrase_pattern(DEVTOOLS_PHRASES)?;
        let risky_pattern = compile_phrase_pattern(RISKY_PHRASES)?;

        Ok(Self {
            deny_patterns,
            extra_confirm_patterns,
            destructive_patterns,
            devtools_pattern,
            risky_pattern,
        })
    }

    pub fn check_act(&self, kind: ActKind, target: &str, text: Option<&str>) -> SafetyVerdict {
        if matches_configured_pattern(&self.deny_patterns, target, text) {
            return SafetyVerdict::Deny {
                reason: "target or text matches a configured deny pattern".to_string(),
            };
        }
        if matches_configured_pattern(&self.extra_confirm_patterns, target, text) {
            return SafetyVerdict::RequireConfirm {
                reason: "target or text matches a configured confirmation pattern".to_string(),
            };
        }

        if matches!(
            kind,
            ActKind::Click | ActKind::DoubleClick | ActKind::RightClick
        ) {
            let verdict = self.check_click_target(target);
            if verdict != SafetyVerdict::Allow {
                return verdict;
            }
        }

        if matches!(kind, ActKind::Type) || text.is_some() {
            if let Some(text) = text {
                if self
                    .destructive_patterns
                    .iter()
                    .any(|pattern| pattern.is_match(text))
                {
                    return SafetyVerdict::RequireConfirm {
                        reason: "typed text matches a destructive shell command".to_string(),
                    };
                }
            }
        }

        SafetyVerdict::Allow
    }

    fn check_click_target(&self, target: &str) -> SafetyVerdict {
        // Devtools phrases deliberately have no descriptor exemptions.
        if self.devtools_pattern.is_match(target) {
            return SafetyVerdict::RequireConfirm {
                reason: "target refers to developer tools".to_string(),
            };
        }

        let words = ascii_words(target);
        let first_word = words.first().map(String::as_str);
        let last_word = words.last().map(String::as_str);
        let always_exempt = last_word.is_some_and(|word| ALWAYS_EXEMPT_DESCRIPTORS.contains(&word));
        let descriptor_exempt = last_word.is_some_and(|word| DESCRIPTORS.contains(&word))
            && !first_word.is_some_and(|word| GATED_FIRST_WORDS.contains(&word));

        if !always_exempt && !descriptor_exempt && self.risky_pattern.is_match(target) {
            return SafetyVerdict::RequireConfirm {
                reason: "target contains a risky action word".to_string(),
            };
        }

        SafetyVerdict::Allow
    }

    pub fn check_hotkey(&self, keys: &str, target_context: Option<&str>) -> SafetyVerdict {
        let normalized = normalize_hotkey(keys);
        if let [primary] = normalized.primary_keys.as_slice() {
            if primary == "f12" && normalized.modifiers.is_empty() {
                return devtools_hotkey_verdict();
            }
            if primary == "i" && has_exact_modifiers(&normalized.modifiers, &["ctrl", "shift"]) {
                return devtools_hotkey_verdict();
            }
            if primary == "j" && has_exact_modifiers(&normalized.modifiers, &["ctrl", "shift"]) {
                return devtools_hotkey_verdict();
            }
            if primary == "enter" && normalized.modifiers.is_empty() {
                if let Some(context) = target_context {
                    let verdict = self.check_click_target(context);
                    if verdict != SafetyVerdict::Allow {
                        return verdict;
                    }
                }
            }
        }

        SafetyVerdict::Allow
    }
}

fn matches_configured_pattern(patterns: &[Regex], target: &str, text: Option<&str>) -> bool {
    patterns
        .iter()
        .any(|pattern| pattern.is_match(target) || text.is_some_and(|text| pattern.is_match(text)))
}

fn ascii_words(target: &str) -> Vec<String> {
    target
        .split(|character: char| !character.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(|word| word.to_ascii_lowercase())
        .collect()
}

#[derive(Debug, Default)]
struct NormalizedHotkey {
    modifiers: BTreeSet<String>,
    primary_keys: Vec<String>,
}

fn normalize_hotkey(keys: &str) -> NormalizedHotkey {
    let mut normalized = NormalizedHotkey::default();
    for part in keys.split('+') {
        let key = part.trim().to_ascii_lowercase();
        if key.is_empty() {
            continue;
        }
        let modifier = match key.as_str() {
            "ctrl" | "control" => Some("ctrl"),
            "shift" => Some("shift"),
            "alt" | "option" => Some("alt"),
            "meta" | "super" | "cmd" | "command" => Some("meta"),
            _ => None,
        };
        if let Some(modifier) = modifier {
            normalized.modifiers.insert(modifier.to_string());
        } else {
            let primary = match key.as_str() {
                "return" => "enter",
                "esc" => "escape",
                _ => key.as_str(),
            };
            normalized.primary_keys.push(primary.to_string());
        }
    }
    normalized
}

fn has_exact_modifiers(modifiers: &BTreeSet<String>, expected: &[&str]) -> bool {
    modifiers.len() == expected.len()
        && expected
            .iter()
            .all(|modifier| modifiers.contains(*modifier))
}

fn devtools_hotkey_verdict() -> SafetyVerdict {
    SafetyVerdict::RequireConfirm {
        reason: "hotkey opens developer tools".to_string(),
    }
}

#[derive(Debug, Clone)]
pub struct KillSwitch {
    token: Arc<RwLock<CancellationToken>>,
}

impl KillSwitch {
    pub fn new() -> Self {
        Self {
            token: Arc::new(RwLock::new(CancellationToken::new())),
        }
    }

    pub fn token(&self) -> CancellationToken {
        self.current_token()
    }

    pub fn trigger(&self, reason: &str) {
        tracing::warn!(reason = %reason, "kill switch triggered");
        self.current_token().cancel();
    }

    pub fn is_triggered(&self) -> bool {
        self.current_token().is_cancelled()
    }

    pub fn reset(&self) {
        match self.token.write() {
            Ok(mut token) => *token = CancellationToken::new(),
            Err(poisoned) => *poisoned.into_inner() = CancellationToken::new(),
        }
    }

    fn current_token(&self) -> CancellationToken {
        match self.token.read() {
            Ok(token) => token.clone(),
            Err(poisoned) => poisoned.into_inner().clone(),
        }
    }
}

impl Default for KillSwitch {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum ControlCommand {
    Abort,
    ToggleMute,
    ToggleTts,
}

fn remove_socket_file(path: &Path) -> Result<(), SafetyError> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

async fn handle_control_connection(
    stream: UnixStream,
    kill_switch: KillSwitch,
    cmd_tx: UnboundedSender<ControlCommand>,
) -> Result<(), SafetyError> {
    let mut lines = tokio::io::BufReader::new(stream).lines();
    while let Some(line) = lines.next_line().await? {
        if line.trim().is_empty() {
            continue;
        }
        let command: ControlCommand = serde_json::from_str(&line)?;
        if command == ControlCommand::Abort {
            kill_switch.trigger("control_socket");
        }
        if cmd_tx.send(command).is_err() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "control command receiver closed",
            )
            .into());
        }
    }
    Ok(())
}

pub async fn serve_control_socket(
    path: PathBuf,
    kill_switch: KillSwitch,
    cmd_tx: UnboundedSender<ControlCommand>,
    shutdown: CancellationToken,
) -> Result<(), SafetyError> {
    remove_socket_file(&path)?;
    let listener = UnixListener::bind(&path)?;
    let mut result = Ok(());

    loop {
        tokio::select! {
            _ = shutdown.cancelled() => break,
            accepted = listener.accept() => {
                match accepted {
                    Ok((stream, _)) => {
                        let connection_kill_switch = kill_switch.clone();
                        let connection_cmd_tx = cmd_tx.clone();
                        drop(tokio::spawn(async move {
                            if let Err(error) = handle_control_connection(
                                stream,
                                connection_kill_switch,
                                connection_cmd_tx,
                            ).await {
                                tracing::warn!(error = %error, "control socket connection failed");
                            }
                        }));
                    }
                    Err(error) => {
                        result = Err(error.into());
                        break;
                    }
                }
            }
        }
    }

    let cleanup_result = remove_socket_file(&path);
    match result {
        Ok(()) => cleanup_result,
        Err(error) => Err(error),
    }
}

pub async fn send_control_command(path: &Path, cmd: ControlCommand) -> Result<(), SafetyError> {
    let mut stream = UnixStream::connect(path).await?;
    let encoded = serde_json::to_vec(&cmd)?;
    stream.write_all(&encoded).await?;
    stream.write_all(b"\n").await?;
    stream.flush().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use tokio::sync::mpsc;

    fn gate() -> SafetyGate {
        SafetyGate::new(SafetyConfig::default()).unwrap()
    }

    #[test]
    fn required_gated_click_vectors() {
        let gate = gate();
        let targets = [
            "Send button",
            "PLACE ORDER",
            "Delete folder button",
            "Send link",
            "Delete folder",
            "Pay tab",
            "Buy link",
            "Purchase folder",
            "Discard tab",
            "Subscribe button",
            "Unsubscribe",
            "Publish",
            "Post comment button",
            "Subscribe link",
            "Unsubscribe link",
            "Publish link",
            "Post a comment button",
            "Post your comment",
        ];
        for kind in [ActKind::Click, ActKind::DoubleClick, ActKind::RightClick] {
            for target in targets {
                assert!(
                    gate.check_act(kind, target, None).is_gated(),
                    "{kind:?} should gate {target:?}"
                );
            }
        }
    }

    #[test]
    fn required_gated_devtools_click_vectors() {
        let gate = gate();
        let targets = [
            "Developer Tools",
            "devtools panel",
            "Dev Tools tab",
            "View Source",
            "View Page Source",
            "Inspect Element",
            "developer tools link",
        ];
        for target in targets {
            assert!(
                gate.check_act(ActKind::Click, target, None).is_gated(),
                "should gate developer tools target {target:?}"
            );
        }
    }

    #[test]
    fn required_gated_devtools_hotkeys() {
        let gate = gate();
        for keys in ["F12", "Ctrl+Shift+I", "Ctrl+Shift+J"] {
            assert!(
                gate.check_hotkey(keys, None).is_gated(),
                "should gate {keys}"
            );
        }
    }

    #[test]
    fn required_gated_destructive_typed_text_vectors() {
        let gate = gate();
        for text in ["sudo rm -rf /tmp/foo", "rm -rf ~/Documents"] {
            assert!(
                gate.check_act(ActKind::Type, "terminal", Some(text))
                    .is_gated(),
                "should gate typed text {text:?}"
            );
        }
    }

    #[test]
    fn required_free_click_vectors() {
        let gate = gate();
        let targets = [
            "Order history link",
            "Sent folder",
            "Sender button",
            "Delete search field",
            "Send field",
            "Remove box",
            "Erase search",
            "First blog post",
            "Read the post",
            "Subscribe email field",
            "Comment text box",
            "Newsletter link",
            "Subscriptions tab",
            "Console table",
        ];
        for kind in [ActKind::Click, ActKind::DoubleClick, ActKind::RightClick] {
            for target in targets {
                assert_eq!(
                    gate.check_act(kind, target, None),
                    SafetyVerdict::Allow,
                    "{kind:?} should stay free for {target:?}"
                );
            }
        }
    }

    #[test]
    fn required_free_ordinary_hotkeys() {
        let gate = gate();
        for keys in [
            "Ctrl+C",
            "Ctrl+I",
            "Ctrl+Shift+C",
            "Ctrl+Shift+K",
            "Ctrl+U",
            "Alt+Shift+I",
            "Alt+Shift+C",
            "Shift+F12",
            "F11",
        ] {
            assert_eq!(
                gate.check_hotkey(keys, None),
                SafetyVerdict::Allow,
                "should stay free for {keys}"
            );
        }
    }

    #[test]
    fn required_free_non_destructive_scroll() {
        let gate = gate();
        for kind in [ActKind::ScrollUp, ActKind::ScrollDown] {
            assert_eq!(
                gate.check_act(kind, "Delete account", None),
                SafetyVerdict::Allow
            );
        }
    }

    #[test]
    fn enter_uses_click_target_policy() {
        let gate = gate();
        assert!(gate.check_hotkey("Enter", Some("Delete folder")).is_gated());
        assert_eq!(
            gate.check_hotkey("Enter", Some("Order history link")),
            SafetyVerdict::Allow
        );
        assert!(gate
            .check_hotkey("Return", Some("Developer Tools link"))
            .is_gated());
        assert_eq!(
            gate.check_hotkey("Shift+Enter", Some("Delete folder")),
            SafetyVerdict::Allow
        );
    }

    #[test]
    fn hotkey_aliases_and_exact_modifier_sets() {
        let gate = gate();
        for keys in ["control+shift+i", "Shift+Control+J", "META+RETURN"] {
            if keys == "META+RETURN" {
                assert_eq!(gate.check_hotkey(keys, None), SafetyVerdict::Allow);
            } else {
                assert!(gate.check_hotkey(keys, None).is_gated(), "{keys}");
            }
        }
        for keys in ["Ctrl+I", "Alt+Shift+I", "Ctrl+Shift+I+Alt", "F12+Enter"] {
            assert_eq!(gate.check_hotkey(keys, None), SafetyVerdict::Allow);
        }
    }

    #[test]
    fn configurable_patterns_cover_target_and_text_with_deny_precedence() {
        let config = SafetyConfig {
            deny_patterns: vec!["forbidden".to_string(), "delete".to_string()],
            extra_confirm_patterns: vec!["confirm-me".to_string(), "delete".to_string()],
            ..SafetyConfig::default()
        };
        let gate = SafetyGate::new(config).unwrap();
        assert!(matches!(
            gate.check_act(ActKind::Click, "forbidden", None),
            SafetyVerdict::Deny { .. }
        ));
        assert!(matches!(
            gate.check_act(ActKind::Type, "safe", Some("confirm-me")),
            SafetyVerdict::RequireConfirm { .. }
        ));
        assert!(matches!(
            gate.check_act(ActKind::Click, "delete folder", None),
            SafetyVerdict::Deny { .. }
        ));
        assert!(matches!(
            gate.check_act(ActKind::ScrollDown, "safe", Some("forbidden")),
            SafetyVerdict::Deny { .. }
        ));
    }

    #[test]
    fn invalid_custom_pattern_is_reported() {
        let config = SafetyConfig {
            deny_patterns: vec!["[".to_string()],
            ..SafetyConfig::default()
        };
        assert!(matches!(
            SafetyGate::new(config),
            Err(SafetyError::InvalidPattern { .. })
        ));
    }

    #[test]
    fn all_default_destructive_patterns_gate_typed_text() {
        let gate = gate();
        for text in [
            "sudo ls",
            "rm -rf /tmp/foo",
            "rm -fr /tmp/foo",
            "mkfs.ext4 /dev/sda",
            "dd if=/dev/sda",
            "shutdown now",
            "reboot",
            ":(){ :|:& };:",
        ] {
            assert!(
                gate.check_act(ActKind::Type, "terminal", Some(text))
                    .is_gated(),
                "should gate {text:?}"
            );
        }
    }

    #[test]
    fn kill_switch_trigger_and_reset() {
        let kill_switch = KillSwitch::new();
        let token = kill_switch.token();
        assert!(!kill_switch.is_triggered());
        kill_switch.trigger("unit test");
        assert!(kill_switch.is_triggered());
        assert!(token.is_cancelled());
        kill_switch.reset();
        assert!(!kill_switch.is_triggered());
        assert!(!kill_switch.token().is_cancelled());
    }

    #[test]
    fn control_command_json_uses_snake_case_tag() {
        assert_eq!(
            serde_json::to_string(&ControlCommand::Abort).unwrap(),
            r#"{"cmd":"abort"}"#
        );
        assert_eq!(
            serde_json::to_string(&ControlCommand::ToggleMute).unwrap(),
            r#"{"cmd":"toggle_mute"}"#
        );
        assert_eq!(
            serde_json::to_string(&ControlCommand::ToggleTts).unwrap(),
            r#"{"cmd":"toggle_tts"}"#
        );
    }

    #[tokio::test]
    async fn control_socket_abort_roundtrip() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("control.sock");
        let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel();
        let kill_switch = KillSwitch::new();
        let shutdown = CancellationToken::new();
        let server_path = path.clone();
        let server_kill_switch = kill_switch.clone();
        let server_shutdown = shutdown.clone();
        let server = tokio::spawn(async move {
            serve_control_socket(server_path, server_kill_switch, cmd_tx, server_shutdown).await
        });

        for _ in 0..100 {
            if path.exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(path.exists(), "control socket was not created");

        send_control_command(&path, ControlCommand::Abort)
            .await
            .unwrap();
        let command = tokio::time::timeout(Duration::from_secs(1), cmd_rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(command, ControlCommand::Abort);
        assert!(kill_switch.is_triggered());

        shutdown.cancel();
        tokio::time::timeout(Duration::from_secs(1), server)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert!(!path.exists(), "control socket was not cleaned up");
    }
}
