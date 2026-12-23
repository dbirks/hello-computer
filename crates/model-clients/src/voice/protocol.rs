use std::time::Instant;

use agent_types::VoiceIntent;
use serde_json::{Value, json};

use super::dedup::IntentDedup;
use super::negation::is_negated_cancel;

/// The native server requires one provider tool even though `delegate` and
/// `memory` are built in. This inert, empty-schema tool satisfies that minimum
/// without registering an executable action.
///
/// `model` and `lang` are optional on the wire (server.py `session_options`
/// defaults both), but the README documents them as part of the start message,
/// so we send them: `model` must equal the checkpoint name when present, and
/// the cluster adapter rewrites it anyway. `lang` stays `en`; the server also
/// accepts `zh`.
pub(crate) fn session_start() -> Value {
    json!({
        "type": "session.start",
        "model": "AmphionLive-VoiceControl-9B",
        "lang": "en",
        "session_tools": [{
            "name": "noop",
            "description": "Inert provider slot required by the native protocol.",
            "parameters": {
                "type": "object",
                "additionalProperties": false,
                "properties": {},
                "required": []
            }
        }]
    })
}

pub(crate) fn tool_result(call_id: &str, status: &str, detail: &str) -> Value {
    json!({
        "type": "tool.result",
        "call_id": call_id,
        "status": status,
        "detail": detail
    })
}

pub(crate) struct ToolDecision {
    pub(crate) intent: Option<VoiceIntent>,
    pub(crate) receipt: Option<Value>,
    pub(crate) verbatim: Option<String>,
}

fn dropped(call_id: Option<&str>, status: &str, detail: &str) -> ToolDecision {
    tracing::warn!("dropping voice tool call outside the client whitelist");
    ToolDecision {
        intent: None,
        receipt: call_id.map(|id| tool_result(id, status, detail)),
        verbatim: None,
    }
}

/// Maps only the native built-in `delegate` envelope. In particular, separate
/// `interrupt` and `cancel` provider tools are not accepted by this client.
pub(crate) fn decide_tool_call(
    event: &Value,
    dedup: &mut IntentDedup,
    now: Instant,
) -> ToolDecision {
    let call_id = event.get("call_id").and_then(Value::as_str);
    let Some(call_id) = call_id.filter(|id| !id.is_empty()) else {
        return dropped(None, "failed", "missing call id");
    };
    let Some(name) = event.get("name").and_then(Value::as_str) else {
        return dropped(Some(call_id), "failed", "missing tool name");
    };
    let Some(arguments) = event.get("arguments").and_then(Value::as_object) else {
        return dropped(Some(call_id), "failed", "invalid tool arguments");
    };
    if name != "delegate" {
        return dropped(Some(call_id), "failed", "tool is not whitelisted");
    }

    let kind = arguments.get("kind").and_then(Value::as_str);
    let text = arguments.get("text").and_then(Value::as_str);
    // The native built-in always has exactly these two arguments, including
    // for cancel; its text is required even though the resulting intent has no
    // text field.
    let valid_shape = arguments.len() == 2
        && arguments.contains_key("kind")
        && arguments.contains_key("text")
        && text.is_some_and(|value| !value.trim().is_empty() && value.chars().count() <= 2_048);
    if kind.is_none() {
        return dropped(Some(call_id), "failed", "unknown delegate kind");
    }
    if !valid_shape {
        return dropped(Some(call_id), "failed", "invalid delegate arguments");
    }

    // Never normalize or strip this string. It is the only audio-independent
    // copy of the model's instruction available to the safety layer.
    let verbatim = text.map(str::to_owned);
    if kind == Some("cancel") && text.is_some_and(is_negated_cancel) {
        return ToolDecision {
            intent: None,
            receipt: Some(tool_result(
                call_id,
                "stopped",
                "negated cancellation dropped",
            )),
            verbatim,
        };
    }

    let intent = match kind {
        Some("task") => VoiceIntent::Delegate {
            instruction: text.map(str::to_owned).unwrap_or_default(),
        },
        Some("interrupt") => VoiceIntent::Interrupt {
            correction: text.map(str::to_owned).unwrap_or_default(),
        },
        Some("cancel") => VoiceIntent::Cancel,
        _ => return dropped(Some(call_id), "failed", "unknown delegate kind"),
    };
    if !dedup.accept(&intent, now, false) {
        return ToolDecision {
            intent: None,
            receipt: Some(tool_result(call_id, "stopped", "duplicate intent dropped")),
            verbatim,
        };
    }

    ToolDecision {
        intent: Some(intent),
        receipt: Some(tool_result(call_id, "done", "accepted")),
        verbatim,
    }
}
