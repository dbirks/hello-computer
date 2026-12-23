use std::time::Instant;

use agent_types::VoiceIntent;
use serde_json::{Value, json};

use super::dedup::IntentDedup;
use super::negation::is_negated_cancel;
use super::stop_command::is_plain_stop_command;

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
    /// The receipt to send right away. Only dropped calls get one: a dropped
    /// call never runs, so its outcome is already known. A delivered call
    /// carries no receipt here; it stays open until the caller reports the
    /// end of the task (`VoiceClient::report_task_end`), which is when the
    /// real server's counterpart wants the `result` feedback.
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

    // Safety net: the live model sometimes sends a plain stop command as a
    // `task` delegate, which would start a new task named "stop". When the
    // whole text is such a command, deliver it as a cancel instead. Only the
    // plain shape qualifies; "stop the music" stays a task.
    let plain_stop_task = kind == Some("task") && text.is_some_and(is_plain_stop_command);
    let intent = match kind {
        Some("task") if plain_stop_task => VoiceIntent::Cancel,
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

    // No receipt yet: the call stays open until the caller reports the end of
    // the task. The server feeds the `result` back to the model only then.
    ToolDecision {
        intent: Some(intent),
        receipt: None,
        verbatim,
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;
    use crate::voice::dedup::IntentDedup;
    use serde_json::json;

    fn delegate_event(kind: &str, text: &str) -> serde_json::Value {
        json!({
            "type": "tool_call",
            "name": "delegate",
            "call_id": "call-1",
            "arguments": {"kind": kind, "text": text}
        })
    }

    /// The safety net's task side: a plain stop command mislabelled as a task
    /// is delivered as Cancel, and no receipt goes out yet (the caller reports
    /// the end of the task).
    #[test]
    fn plain_stop_command_sent_as_a_task_is_delivered_as_cancel() {
        for text in [
            "stop",
            "no, stop",
            "stop it",
            "cancel",
            "cancel that please",
            "abort",
        ] {
            let mut dedup = IntentDedup::with_window_secs(30);
            let decision =
                decide_tool_call(&delegate_event("task", text), &mut dedup, Instant::now());
            assert_eq!(
                decision.intent,
                Some(VoiceIntent::Cancel),
                "{text:?} sent as a task must be delivered as Cancel"
            );
            assert!(
                decision.receipt.is_none(),
                "{text:?}: receipt must stay open"
            );
            assert_eq!(decision.verbatim.as_deref(), Some(text));
        }
    }

    /// The safety net's other side: a stop command with anything else in it
    /// stays a task delegate, because starting a described task is not the
    /// dangerous side.
    #[test]
    fn stop_word_with_more_text_stays_a_task() {
        for text in [
            "stop the music",
            "cancel the order",
            "don't stop",
            "never mind",
            "stop sending emails",
        ] {
            let mut dedup = IntentDedup::with_window_secs(30);
            let decision =
                decide_tool_call(&delegate_event("task", text), &mut dedup, Instant::now());
            assert_eq!(
                decision.intent,
                Some(VoiceIntent::Delegate {
                    instruction: text.to_owned()
                }),
                "{text:?} must stay a task delegate"
            );
            assert!(
                decision.receipt.is_none(),
                "{text:?}: receipt must stay open"
            );
        }
    }

    /// A delivered call never carries a receipt; only dropped calls do. This
    /// is what lets the caller keep a task open and report its end later.
    #[test]
    fn delivered_calls_carry_no_receipt_and_dropped_calls_do() {
        let mut dedup = IntentDedup::with_window_secs(30);
        let delivered = decide_tool_call(
            &delegate_event("task", "open the editor"),
            &mut dedup,
            Instant::now(),
        );
        assert!(matches!(
            delivered.intent,
            Some(VoiceIntent::Delegate { .. })
        ));
        assert!(delivered.receipt.is_none());

        // A negated cancel is dropped, so it carries its receipt immediately.
        let mut dedup = IntentDedup::with_window_secs(30);
        let dropped = decide_tool_call(
            &delegate_event("cancel", "don't stop"),
            &mut dedup,
            Instant::now(),
        );
        assert!(dropped.intent.is_none());
        let receipt = dropped.receipt.expect("a dropped call must receipt");
        assert_eq!(receipt["status"], "stopped");
    }

    /// A repeated plain stop command is still delivered: Cancel is exempt from
    /// deduplication, and the safety net must not hide a second "stop".
    #[test]
    fn repeated_plain_stop_is_never_deduplicated() {
        let mut dedup = IntentDedup::with_window_secs(30);
        let now = Instant::now();
        let first = decide_tool_call(&delegate_event("task", "stop"), &mut dedup, now);
        assert_eq!(first.intent, Some(VoiceIntent::Cancel));
        let second = decide_tool_call(&delegate_event("task", "stop"), &mut dedup, now);
        assert_eq!(
            second.intent,
            Some(VoiceIntent::Cancel),
            "a second stop must not be deduplicated"
        );
    }

    /// Duplicate tasks are dropped with a receipt, unchanged by the safety net.
    #[test]
    fn duplicate_task_is_dropped_with_a_receipt() {
        let mut dedup = IntentDedup::with_window_secs(30);
        let now = Instant::now();
        let first = decide_tool_call(&delegate_event("task", "open the editor"), &mut dedup, now);
        assert!(matches!(first.intent, Some(VoiceIntent::Delegate { .. })));
        let second = decide_tool_call(&delegate_event("task", "open the editor"), &mut dedup, now);
        assert!(second.intent.is_none());
        assert_eq!(second.receipt.expect("drop receipts")["status"], "stopped");
    }
}
