//! VoiceController trait + MiniCPM-o 5.5 dual-dialect 4-tool foreground contract.

pub mod minicpm;
pub mod ptt_stt;

use anyhow::Result;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::bus::AppEvent;

pub const MAX_TOOL_RESULT_CHARS: usize = 3000;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum MiniCpmDialect {
    /// Verified live against `minicpm-o-5-5` (see `docs/wire_sample.jsonl`).
    #[default]
    OpenbmbFcDuplex,
    /// OpenAI Realtime / vLLM-Omni style (`conversation.item.create`).
    OpenaiCompat,
}

#[async_trait]
pub trait VoiceController: Send + Sync {
    async fn start(&mut self) -> Result<()>;
    async fn stop(&mut self) -> Result<()>;
    /// Called when background SkyCUA finishes, pauses on takeover, or requests
    /// confirmation so full-duplex MiniCPM-o 5.5 can narrate naturally.
    async fn notify_cua_event(&mut self, event: &AppEvent) -> Result<()>;
}

/// Compact 4-tool schema sized for MiniCPM-o 5.5's 25-45 token non-spoken budget.
pub fn minicpm_cua_tools_schema(dialect: MiniCpmDialect) -> Vec<Value> {
    let raw_defs = [
        (
            "start_cua_task",
            "Start a desktop computer-use task in the background.",
            json!({
                "type": "object",
                "properties": {
                    "goal": { "type": "string", "description": "Clear instruction for what to do on screen." },
                    "mode": { "type": "string", "enum": ["dual", "fast", "think"] }
                },
                "required": ["goal"]
            }),
        ),
        (
            "update_cua_goal",
            "Refine or redirect the currently running desktop task without resetting.",
            json!({
                "type": "object",
                "properties": {
                    "goal": { "type": "string" }
                },
                "required": ["goal"]
            }),
        ),
        (
            "pause_or_stop_cua",
            "Pause, resume, or stop the background desktop task.",
            json!({
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["pause", "resume", "stop"] }
                },
                "required": ["action"]
            }),
        ),
        (
            "get_cua_status",
            "Get the current state, step, and short plan of the desktop task.",
            json!({ "type": "object", "properties": {} }),
        ),
    ];

    raw_defs
        .into_iter()
        .map(|(name, description, parameters)| match dialect {
            MiniCpmDialect::OpenbmbFcDuplex => json!({
                "type": "function",
                "function": {
                    "name": name,
                    "description": description,
                    "parameters": parameters
                }
            }),
            MiniCpmDialect::OpenaiCompat => json!({
                "type": "function",
                "name": name,
                "description": description,
                "parameters": parameters
            }),
        })
        .collect()
}

/// Sanitizes a tool output string to strictly satisfy MiniCPM-o 5.5's protocol
/// invariant: non-blank and <= 3000 characters (UTF-8 char boundary safe).
pub fn clamp_tool_output(payload: &Value) -> String {
    let mut text = serde_json::to_string(payload).unwrap_or_else(|_| r#"{"ok":false}"#.to_string());
    if text.trim().is_empty() {
        return r#"{"ok":true}"#.to_string();
    }
    if text.chars().count() > MAX_TOOL_RESULT_CHARS {
        let mut truncated: String = text.chars().take(MAX_TOOL_RESULT_CHARS - 3).collect();
        truncated.push_str("...");
        text = truncated;
    }
    text
}

/// Formats the wire tool result frame for either `openbmb_fc_duplex` or `openai_compat`.
pub fn format_tool_result(dialect: MiniCpmDialect, call_id: &str, payload: &Value) -> Value {
    let output = clamp_tool_output(payload);
    match dialect {
        MiniCpmDialect::OpenbmbFcDuplex => json!({
            "type": "input.tool_result",
            "tool_call_id": call_id,
            "content": output
        }),
        MiniCpmDialect::OpenaiCompat => json!({
            "type": "conversation.item.create",
            "item": {
                "type": "function_call_output",
                "call_id": call_id,
                "output": output
            }
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enforces_tool_result_length_and_non_blank_invariants() {
        let huge = json!({"text": "x".repeat(5000)});
        let out = clamp_tool_output(&huge);
        assert!(out.chars().count() <= MAX_TOOL_RESULT_CHARS);
        assert!(out.ends_with("..."));

        let openbmb = format_tool_result(
            MiniCpmDialect::OpenbmbFcDuplex,
            "call-1",
            &json!({"ok": true}),
        );
        assert_eq!(openbmb["type"], "input.tool_result");
        assert_eq!(openbmb["tool_call_id"], "call-1");

        let openai =
            format_tool_result(MiniCpmDialect::OpenaiCompat, "call-2", &json!({"ok": true}));
        assert_eq!(openai["type"], "conversation.item.create");
        assert_eq!(openai["item"]["call_id"], "call-2");
    }

    #[test]
    fn registers_exactly_four_foreground_tools_for_both_dialects() {
        assert_eq!(
            minicpm_cua_tools_schema(MiniCpmDialect::OpenbmbFcDuplex).len(),
            4
        );
        assert_eq!(
            minicpm_cua_tools_schema(MiniCpmDialect::OpenaiCompat).len(),
            4
        );
    }
}
