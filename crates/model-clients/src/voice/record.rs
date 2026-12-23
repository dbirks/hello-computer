//! The observable record of one voice tool call: what the model sent and
//! what the client's safety rules decided.

use agent_types::VoiceIntent;
use serde_json::Value;

/// What the client's safety layer decided about one tool call.
#[derive(Debug, Clone)]
pub enum ToolCallOutcome {
    /// Delivered to the engine as this intent.
    Delivered(VoiceIntent),
    /// Dropped by a safety rule; the server received this receipt status.
    Dropped { status: String, reason: String },
}

/// One tool call the server sent, with the client's decision about it. The
/// replay command needs both sides: what the model sent and what the safety
/// rules let through.
#[derive(Debug, Clone)]
pub struct ToolCallRecord {
    /// The server's call id; empty when the event carried none.
    pub call_id: String,
    /// The tool name exactly as the model sent it.
    pub name: String,
    /// `arguments.kind` when present (`task`, `interrupt` or `cancel`).
    pub kind: Option<String>,
    /// `arguments.text` when present, never normalized or trimmed.
    pub text: Option<String>,
    /// Delivered or dropped, and why.
    pub outcome: ToolCallOutcome,
}

/// Builds the record from the raw event and the safety layer's decision.
/// Raw name, kind and text stay exactly as the server sent them.
pub(crate) fn tool_call_record(
    event: &Value,
    decision: &super::protocol::ToolDecision,
) -> ToolCallRecord {
    let arguments = event.get("arguments").and_then(Value::as_object);
    let outcome = match (&decision.intent, &decision.receipt) {
        (Some(intent), _) => ToolCallOutcome::Delivered(intent.clone()),
        (None, Some(receipt)) => ToolCallOutcome::Dropped {
            status: receipt
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or("failed")
                .to_owned(),
            reason: receipt
                .get("detail")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned(),
        },
        (None, None) => ToolCallOutcome::Dropped {
            status: "failed".to_owned(),
            reason: "missing call id".to_owned(),
        },
    };
    ToolCallRecord {
        call_id: event
            .get("call_id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        name: event
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        kind: arguments
            .and_then(|args| args.get("kind"))
            .and_then(Value::as_str)
            .map(str::to_owned),
        text: arguments
            .and_then(|args| args.get("text"))
            .and_then(Value::as_str)
            .map(str::to_owned),
        outcome,
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;
    use agent_types::VoiceIntent;
    use serde_json::json;

    #[test]
    fn records_keep_the_raw_call_and_the_decision() {
        let event = json!({
            "type": "tool_call",
            "name": "delegate",
            "call_id": "abc",
            "arguments": {"kind": "cancel", "text": "stop"}
        });
        let mut dedup = super::super::dedup::IntentDedup::new(Duration::ZERO);
        let decision = super::super::protocol::decide_tool_call(&event, &mut dedup, Instant::now());
        let record = tool_call_record(&event, &decision);
        assert_eq!(record.call_id, "abc");
        assert_eq!(record.name, "delegate");
        assert_eq!(record.kind.as_deref(), Some("cancel"));
        assert_eq!(record.text.as_deref(), Some("stop"));
        assert!(matches!(
            record.outcome,
            ToolCallOutcome::Delivered(VoiceIntent::Cancel)
        ));
    }
}
