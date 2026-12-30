//! Stdio JSON-RPC 2.0 MCP client for `computer-use-linux mcp`.

use std::{
    collections::{HashMap, VecDeque},
    process::Stdio,
    sync::{Mutex as StdMutex, MutexGuard as StdMutexGuard},
    time::Duration,
};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStderr, ChildStdin, ChildStdout, Command},
    sync::Mutex,
};
use tokio_util::sync::CancellationToken;

#[derive(Debug, thiserror::Error)]
pub enum McpError {
    #[error("failed to spawn MCP process: {0}")]
    Spawn(#[source] std::io::Error),
    #[error("MCP I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("MCP JSON error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("MCP protocol error: {0}")]
    Protocol(String),
    #[error("MCP tool `{tool}` failed: {message}")]
    ToolError { tool: String, message: String },
    #[error("MCP tool `{tool}` timed out after {timeout_ms} ms")]
    Timeout { tool: String, timeout_ms: u64 },
    #[error("MCP call was cancelled")]
    Cancelled,
    #[error("MCP stdio transport is busy")]
    Busy,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpImageBlock {
    #[serde(alias = "data")]
    pub data_base64: String,
    #[serde(alias = "mimeType")]
    pub mime_type: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct McpToolResult {
    pub text_blocks: Vec<String>,
    pub images: Vec<McpImageBlock>,
    #[serde(alias = "isError")]
    pub is_error: bool,
}

impl McpToolResult {
    pub fn combined_text(&self) -> String {
        self.text_blocks.join("\n")
    }

    pub fn parsed_json(&self) -> Option<Value> {
        serde_json::from_str(&self.combined_text()).ok()
    }
}

#[async_trait::async_trait]
pub trait McpTransport: Send + Sync {
    async fn call_tool(
        &self,
        name: &str,
        args: serde_json::Value,
    ) -> Result<McpToolResult, McpError>;

    /// Low-priority background call (for example, a 1 fps screenshot).
    /// Implementations may return `Busy` instead of waiting for stdio.
    async fn try_call_background_tool(
        &self,
        name: &str,
        args: serde_json::Value,
    ) -> Result<McpToolResult, McpError> {
        self.call_tool(name, args).await
    }
}

struct StdioTransport {
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next_id: u64,
}

impl StdioTransport {
    fn new(stdin: ChildStdin, stdout: ChildStdout) -> Self {
        Self {
            stdin,
            stdout: BufReader::new(stdout),
            next_id: 1,
        }
    }

    fn allocate_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    async fn send(&mut self, message: &Value) -> Result<(), McpError> {
        let mut encoded = serde_json::to_vec(message)?;
        encoded.push(b'\n');
        self.stdin.write_all(&encoded).await?;
        self.stdin.flush().await?;
        Ok(())
    }

    async fn read_response(&mut self, id: u64) -> Result<Value, McpError> {
        loop {
            let mut line = String::new();
            if self.stdout.read_line(&mut line).await? == 0 {
                return Err(McpError::Protocol("MCP peer closed stdout".to_owned()));
            }
            let message: Value = serde_json::from_str(line.trim_end())?;
            // Notifications and responses to older, timed-out calls are not ours.
            if message.get("id").and_then(Value::as_u64) == Some(id) {
                return Ok(message);
            }
        }
    }

    async fn initialize(&mut self) -> Result<(), McpError> {
        let id = self.allocate_id();
        self.send(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "initialize",
            "params": {
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": {
                    "name": "hello-computer",
                    "version": "0.2.0"
                }
            }
        }))
        .await?;
        let response = self.read_response(id).await?;
        if let Some(error) = response.get("error") {
            return Err(json_rpc_error("initialize", error));
        }
        if response.get("result").is_none() {
            return Err(McpError::Protocol(
                "initialize response has no result".to_owned(),
            ));
        }
        self.send(&json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized"
        }))
        .await
    }
}

pub struct StdioMcpClient {
    transport: Mutex<StdioTransport>,
    tool_timeout_ms: u64,
    // Keep the child alive for the lifetime of the client. kill_on_drop is set
    // when the process is spawned.
    _child: Child,
    _stderr_task: tokio::task::JoinHandle<()>,
}

impl StdioMcpClient {
    pub async fn spawn(binary: &str, tool_timeout_ms: u64) -> Result<Self, McpError> {
        let mut cmd = Command::new(binary);
        cmd.arg("mcp");
        Self::spawn_command(cmd, tool_timeout_ms).await
    }

    pub async fn spawn_command(mut cmd: Command, tool_timeout_ms: u64) -> Result<Self, McpError> {
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = cmd.spawn().map_err(McpError::Spawn)?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| McpError::Protocol("MCP child stdin was not piped".to_owned()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| McpError::Protocol("MCP child stdout was not piped".to_owned()))?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| McpError::Protocol("MCP child stderr was not piped".to_owned()))?;
        let stderr_task = tokio::spawn(drain_stderr(stderr));

        let mut transport = StdioTransport::new(stdin, stdout);
        transport.initialize().await?;
        Ok(Self {
            transport: Mutex::new(transport),
            tool_timeout_ms,
            _child: child,
            _stderr_task: stderr_task,
        })
    }

    pub async fn call_tool_cancellable(
        &self,
        name: &str,
        args: Value,
        cancel: &CancellationToken,
    ) -> Result<McpToolResult, McpError> {
        if cancel.is_cancelled() {
            return Err(McpError::Cancelled);
        }
        let mut transport = tokio::select! {
            _ = cancel.cancelled() => return Err(McpError::Cancelled),
            guard = self.transport.lock() => guard,
        };
        if cancel.is_cancelled() {
            return Err(McpError::Cancelled);
        }
        // Complete the JSON-RPC request write atomically so cancellation never
        // leaves a half-written frame on stdio; only the response wait is
        // cancellable (and read_response skips stale IDs on later calls).
        let id = transport.allocate_id();
        transport
            .send(&json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "tools/call",
                "params": {
                    "name": name,
                    "arguments": args
                }
            }))
            .await?;
        let response = tokio::select! {
            _ = cancel.cancelled() => return Err(McpError::Cancelled),
            res = tokio::time::timeout(
                Duration::from_millis(self.tool_timeout_ms),
                transport.read_response(id),
            ) => res.map_err(|_| McpError::Timeout {
                tool: name.to_owned(),
                timeout_ms: self.tool_timeout_ms,
            })??,
        };
        parse_tool_response(response, name)
    }

    async fn call_with_guard(
        &self,
        transport: &mut StdioTransport,
        name: &str,
        args: Value,
        timeout_ms: u64,
    ) -> Result<McpToolResult, McpError> {
        let id = transport.allocate_id();
        transport
            .send(&json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "tools/call",
                "params": {
                    "name": name,
                    "arguments": args
                }
            }))
            .await?;
        let response = tokio::time::timeout(
            Duration::from_millis(timeout_ms),
            transport.read_response(id),
        )
        .await
        .map_err(|_| McpError::Timeout {
            tool: name.to_owned(),
            timeout_ms,
        })??;
        parse_tool_response(response, name)
    }
}

#[async_trait::async_trait]
impl McpTransport for StdioMcpClient {
    async fn call_tool(&self, name: &str, args: Value) -> Result<McpToolResult, McpError> {
        let cancel = CancellationToken::new();
        self.call_tool_cancellable(name, args, &cancel).await
    }

    async fn try_call_background_tool(
        &self,
        name: &str,
        args: Value,
    ) -> Result<McpToolResult, McpError> {
        let mut transport = match self.transport.try_lock() {
            Ok(transport) => transport,
            Err(_) => return Err(McpError::Busy),
        };
        let timeout_ms = self.tool_timeout_ms.min(800);
        self.call_with_guard(&mut transport, name, args, timeout_ms)
            .await
    }
}

async fn drain_stderr(stderr: ChildStderr) {
    let mut reader = BufReader::new(stderr);
    let mut line = String::new();
    loop {
        line.clear();
        match reader.read_line(&mut line).await {
            Ok(0) => break,
            Ok(_) => {
                tracing::debug!(target: "hello_computer::mcp", "MCP peer stderr: {}", line.trim_end());
            }
            Err(error) => {
                tracing::debug!(target: "hello_computer::mcp", "MCP stderr read failed: {error}");
                break;
            }
        }
    }
}

pub async fn run_doctor(binary: &str) -> Result<Value, McpError> {
    let output = Command::new(binary)
        .arg("doctor")
        .output()
        .await
        .map_err(McpError::Spawn)?;
    serde_json::from_slice(&output.stdout).map_err(McpError::Json)
}

fn json_rpc_error(tool: &str, error: &Value) -> McpError {
    let message = error
        .get("message")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| error.to_string());
    McpError::ToolError {
        tool: tool.to_owned(),
        message,
    }
}

fn parse_tool_response(response: Value, tool: &str) -> Result<McpToolResult, McpError> {
    if let Some(error) = response.get("error") {
        return Err(json_rpc_error(tool, error));
    }
    let result = response.get("result").ok_or_else(|| {
        McpError::Protocol(format!("tools/call response for `{tool}` has no result"))
    })?;
    parse_tool_result(result, tool)
}

fn parse_tool_result(result: &Value, tool: &str) -> Result<McpToolResult, McpError> {
    let mut parsed = McpToolResult {
        is_error: result
            .get("isError")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        ..McpToolResult::default()
    };
    let Some(content) = result.get("content") else {
        return Ok(parsed);
    };
    let blocks = content.as_array().ok_or_else(|| {
        McpError::Protocol(format!(
            "tools/call result for `{tool}` has invalid content"
        ))
    })?;
    for block in blocks {
        match block.get("type").and_then(Value::as_str) {
            Some("text") => {
                let text = block.get("text").and_then(Value::as_str).ok_or_else(|| {
                    McpError::Protocol(format!("text block for `{tool}` has no text"))
                })?;
                parsed.text_blocks.push(text.to_owned());
            }
            Some("image") => {
                let data = block.get("data").and_then(Value::as_str).ok_or_else(|| {
                    McpError::Protocol(format!("image block for `{tool}` has no data"))
                })?;
                let mime_type = block
                    .get("mimeType")
                    .or_else(|| block.get("mime_type"))
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        McpError::Protocol(format!("image block for `{tool}` has no mimeType"))
                    })?;
                parsed.images.push(McpImageBlock {
                    data_base64: data.to_owned(),
                    mime_type: mime_type.to_owned(),
                });
            }
            _ => {
                // Unknown content block types are deliberately ignored.
            }
        }
    }
    Ok(parsed)
}

#[derive(Default)]
struct MockState {
    calls: Vec<(String, Value)>,
    responses: HashMap<String, VecDeque<Result<McpToolResult, McpError>>>,
    busy: bool,
}

#[derive(Default)]
pub struct MockMcpClient {
    state: StdMutex<MockState>,
}

impl MockMcpClient {
    pub fn new() -> Self {
        Self::default()
    }

    fn state(&self) -> StdMutexGuard<'_, MockState> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn calls(&self) -> Vec<(String, Value)> {
        self.state().calls.clone()
    }

    pub fn push_json_response(&self, tool: &str, body: Value) {
        let is_json_rpc_response = body.get("jsonrpc").is_some()
            || (body.get("id").is_some()
                && (body.get("result").is_some() || body.get("error").is_some()));
        let is_serialized_result = body.get("text_blocks").is_some()
            || body.get("images").is_some()
            || body.get("is_error").is_some();
        let response = if is_json_rpc_response {
            parse_tool_response(body, tool)
        } else if body.get("content").is_some() || body.get("isError").is_some() {
            parse_tool_result(&body, tool)
        } else if is_serialized_result {
            serde_json::from_value(body).map_err(McpError::Json)
        } else {
            // Router tests commonly want to queue an arbitrary JSON value as
            // the tool's text response.
            Ok(McpToolResult {
                text_blocks: vec![body.to_string()],
                ..McpToolResult::default()
            })
        };
        self.push_result(tool, response);
    }

    pub fn push_result(&self, tool: &str, res: Result<McpToolResult, McpError>) {
        self.state()
            .responses
            .entry(tool.to_owned())
            .or_default()
            .push_back(res);
    }

    pub fn set_busy(&self, busy: bool) {
        self.state().busy = busy;
    }

    fn respond(
        &self,
        tool: &str,
        args: Value,
        background: bool,
    ) -> Result<McpToolResult, McpError> {
        let mut state = self.state();
        state.calls.push((tool.to_owned(), args));
        if background && state.busy {
            return Err(McpError::Busy);
        }
        match state.responses.get_mut(tool).and_then(VecDeque::pop_front) {
            Some(response) => response,
            None => Err(McpError::Protocol(format!(
                "no mock response queued for `{tool}`"
            ))),
        }
    }
}

#[async_trait::async_trait]
impl McpTransport for MockMcpClient {
    async fn call_tool(&self, name: &str, args: Value) -> Result<McpToolResult, McpError> {
        self.respond(name, args, false)
    }

    async fn try_call_background_tool(
        &self,
        name: &str,
        args: Value,
    ) -> Result<McpToolResult, McpError> {
        self.respond(name, args, true)
    }
}

#[cfg(test)]
mod tests {
    use std::{sync::Arc, time::Instant};

    use super::*;

    const FAKE_PEER: &str = r#"
import json
import os
import sys
import time
from pathlib import Path

def send(message):
    sys.stdout.write(json.dumps(message) + "\n")
    sys.stdout.flush()

for line in sys.stdin:
    request = json.loads(line)
    method = request.get("method")
    if method == "initialize":
        send({
            "jsonrpc": "2.0",
            "id": request["id"],
            "result": {"protocolVersion": "2024-11-05", "capabilities": {}},
        })
        # This notification must be skipped while waiting for the next response.
        send({
            "jsonrpc": "2.0",
            "method": "notifications/message",
            "params": {"text": "skip me"},
        })
    elif method == "notifications/initialized":
        pass
    elif method == "tools/call":
        name = request["params"]["name"]
        if name == "slow":
            marker = os.environ.get("MCP_TEST_MARKER")
            if marker:
                Path(marker).write_text("started")
            time.sleep(0.3)
        elif name == "timeout":
            time.sleep(0.3)
        if name == "fail":
            send({
                "jsonrpc": "2.0",
                "id": request["id"],
                "error": {"code": -32000, "message": "boom"},
            })
        else:
            send({
                "jsonrpc": "2.0",
                "id": request["id"],
                "result": {
                    "content": [
                        {"type": "text", "text": "{\"ok\":true}"},
                        {
                            "type": "image",
                            "data": "aGVsbG8=",
                            "mimeType": "image/png",
                        },
                    ],
                    "isError": False,
                },
            })
"#;

    fn python_peer(script: &str) -> Command {
        let mut command = Command::new("python3");
        command.arg("-u").arg("-c").arg(script);
        command
    }

    #[tokio::test]
    async fn stdio_handshake_blocks_and_json_rpc_errors() {
        let client = StdioMcpClient::spawn_command(python_peer(FAKE_PEER), 1_000)
            .await
            .unwrap();
        let result = client
            .call_tool("capture", json!({"format": "png"}))
            .await
            .unwrap();
        assert_eq!(result.combined_text(), "{\"ok\":true}");
        assert_eq!(result.parsed_json(), Some(json!({"ok": true})));
        assert_eq!(result.images.len(), 1);
        assert_eq!(result.images[0].data_base64, "aGVsbG8=");
        assert_eq!(result.images[0].mime_type, "image/png");
        assert!(!result.is_error);

        let error = client.call_tool("fail", json!({})).await.unwrap_err();
        match error {
            McpError::ToolError { tool, message } => {
                assert_eq!(tool, "fail");
                assert_eq!(message, "boom");
            }
            other => panic!("expected ToolError, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn stdio_call_times_out() {
        let client = StdioMcpClient::spawn_command(python_peer(FAKE_PEER), 25)
            .await
            .unwrap();
        let error = client.call_tool("timeout", json!({})).await.unwrap_err();
        match error {
            McpError::Timeout { tool, timeout_ms } => {
                assert_eq!(tool, "timeout");
                assert_eq!(timeout_ms, 25);
            }
            other => panic!("expected Timeout, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn background_call_is_busy_while_slow_call_holds_stdio() {
        let directory = tempfile::tempdir().unwrap();
        let marker = directory.path().join("slow-started");
        let mut command = python_peer(FAKE_PEER);
        command.env("MCP_TEST_MARKER", &marker);
        let client = Arc::new(StdioMcpClient::spawn_command(command, 1_000).await.unwrap());
        let slow_client = Arc::clone(&client);
        let slow_task = tokio::spawn(async move { slow_client.call_tool("slow", json!({})).await });
        tokio::time::timeout(Duration::from_secs(1), async {
            while !marker.exists() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();

        let started = Instant::now();
        let error = client
            .try_call_background_tool("background", json!({}))
            .await
            .unwrap_err();
        assert!(matches!(error, McpError::Busy));
        assert!(
            started.elapsed() < Duration::from_millis(50),
            "busy background call waited for stdio"
        );
        slow_task.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn mock_records_calls_and_returns_queued_responses() {
        let mock = MockMcpClient::new();
        mock.push_json_response("capture", json!({"mock": true}));
        let result = mock
            .call_tool("capture", json!({"format": "png"}))
            .await
            .unwrap();
        assert_eq!(result.parsed_json(), Some(json!({"mock": true})));

        mock.push_result("failure", Err(McpError::Busy));
        let error = mock.call_tool("failure", json!({})).await.unwrap_err();
        assert!(matches!(error, McpError::Busy));
        assert_eq!(mock.calls().len(), 2);
        assert_eq!(mock.calls()[0].0, "capture");
        assert_eq!(mock.calls()[0].1, json!({"format": "png"}));

        mock.set_busy(true);
        let error = mock
            .try_call_background_tool("capture", json!({}))
            .await
            .unwrap_err();
        assert!(matches!(error, McpError::Busy));
        assert_eq!(mock.calls().len(), 3);
    }
}
