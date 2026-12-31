//! MiniCPM-o 5.5 FC-duplex WebSocket wire protocol and dialect adapter.

use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde_json::{json, Map, Value};
use thiserror::Error;

pub use crate::config::WireDialect;

#[derive(Debug, Error)]
pub enum ProtocolError {
    #[error("invalid JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("unknown event: {0}")]
    UnknownEvent(String),
    #[error("missing field: {0}")]
    MissingField(&'static str),
}

#[derive(Debug, Clone)]
pub enum ClientFrame {
    SessionInit {
        generate_audio: bool,
        system_prompt: String,
        tools: Vec<Value>,
        tts_prompt_audio: Option<String>,
    },
    InputAppend {
        input_id: String,
        audio_base64: String,
        video_frames: Vec<String>,
    },
    ToolResult {
        tool_call_id: String,
        content: String,
    },
    StandaloneEvent {
        event_type: String,
        content: String,
    },
    SessionClose,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ServerEvent {
    SessionReady {
        session_id: Option<String>,
    },
    UnitStarted {
        input_id: Option<String>,
    },
    UnitCommitted {
        input_id: Option<String>,
    },
    Listen,
    ThinkDelta(String),
    TextDelta(String),
    TextDone,
    AudioDeltaPcm24k(Vec<f32>),
    ToolCallBegin {
        tool_call_id: String,
        name: String,
    },
    ToolCallArgsDelta {
        tool_call_id: String,
        delta: String,
    },
    ToolCallDone {
        tool_call_id: String,
        name: String,
        arguments: Value,
    },
    BargeIn,
    Error {
        code: Option<String>,
        message: String,
    },
    Ignored {
        event_type: String,
    },
}

pub fn companion_system_prompt() -> String {
    "You are a concise Linux desktop companion. Keep replies to 1-2 short sentences. \
     Prefer act, hotkey, focus_window, read_screen, and stop_actions for desktop tasks. \
     Never fabricate success or results when a tool fails; briefly report the failure."
        .to_string()
}

pub fn companion_tools_json() -> Vec<Value> {
    vec![
        json!({
            "type": "function",
            "function": {
                "name": "act",
                "description": "Perform an action on a desktop target.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "target": {"type": "string"},
                        "action": {
                            "type": "string",
                            "enum": ["click", "double_click", "right_click", "type", "scroll_up", "scroll_down"]
                        },
                        "text": {"type": "string"},
                        "app": {"type": "string"}
                    },
                    "required": ["target", "action"],
                    "additionalProperties": false
                }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": "hotkey",
                "description": "Press a keyboard shortcut.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "keys": {"type": "string"}
                    },
                    "required": ["keys"],
                    "additionalProperties": false
                }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": "focus_window",
                "description": "Focus a window by title, app, or process.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "query": {"type": "string"}
                    },
                    "required": ["query"],
                    "additionalProperties": false
                }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": "read_screen",
                "description": "Read text or elements from the screen.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "scope": {
                            "type": "string",
                            "enum": ["focused_window", "active_text", "elements"]
                        },
                        "filter": {"type": "string"}
                    },
                    "required": ["scope"],
                    "additionalProperties": false
                }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": "stop_actions",
                "description": "Cancel queued or in-flight desktop actions.",
                "parameters": {
                    "type": "object",
                    "properties": {},
                    "required": [],
                    "additionalProperties": false
                }
            }
        }),
    ]
}

pub fn encode_client_frame(
    frame: &ClientFrame,
    dialect: WireDialect,
) -> Result<String, ProtocolError> {
    let value = match frame {
        ClientFrame::SessionInit {
            generate_audio,
            system_prompt,
            tools,
            tts_prompt_audio,
        } => match dialect {
            WireDialect::OpenbmbFcDuplex => {
                let mut payload = Map::new();
                payload.insert("fc_duplex".to_string(), Value::Bool(true));
                payload.insert("generate_audio".to_string(), Value::Bool(*generate_audio));
                payload.insert(
                    "system".to_string(),
                    json!({"segments": [{"kind": "text", "text": system_prompt}]}),
                );
                payload.insert("tools".to_string(), Value::Array(tools.clone()));
                if let Some(audio) = tts_prompt_audio {
                    payload.insert("tts_prompt_audio".to_string(), Value::String(audio.clone()));
                }
                json!({"type": "session.init", "payload": Value::Object(payload)})
            }
            WireDialect::OpenaiCompat => json!({
                "type": "session.update",
                "session": {
                    "fc_duplex": true,
                    "generate_audio": generate_audio,
                    "instructions": system_prompt,
                    "tools": tools
                }
            }),
        },
        ClientFrame::InputAppend {
            input_id,
            audio_base64,
            video_frames,
        } => match dialect {
            WireDialect::OpenbmbFcDuplex => json!({
                "type": "input.append",
                "input": {
                    "input_id": input_id,
                    "audio": audio_base64,
                    "video_frames": video_frames
                }
            }),
            WireDialect::OpenaiCompat => json!({
                "type": "input.append",
                "input": {
                    "input_id": input_id,
                    "audio_base64": audio_base64,
                    "video_frames": video_frames
                }
            }),
        },
        ClientFrame::ToolResult {
            tool_call_id,
            content,
        } => json!({
            "type": "input.tool_result",
            "tool_call_id": tool_call_id,
            "content": content
        }),
        ClientFrame::StandaloneEvent {
            event_type,
            content,
        } => json!({
            "type": "input.standalone_event",
            "event_type": event_type,
            "content": content
        }),
        ClientFrame::SessionClose => json!({"type": "session.close"}),
    };
    serde_json::to_string(&value).map_err(ProtocolError::Json)
}

pub fn encode_pcm_f32_le_base64(samples: &[f32]) -> String {
    let mut bytes = Vec::with_capacity(samples.len().saturating_mul(4));
    for sample in samples {
        bytes.extend_from_slice(&sample.to_le_bytes());
    }
    STANDARD.encode(bytes)
}

fn invalid_data(message: impl Into<String>) -> ProtocolError {
    // Keep the public error contract to JSON, unknown-event, and missing-field errors.
    ProtocolError::Json(serde_json::Error::io(std::io::Error::new(
        std::io::ErrorKind::InvalidData,
        message.into(),
    )))
}

pub fn decode_pcm_f32_le_base64(b64: &str) -> Result<Vec<f32>, ProtocolError> {
    let bytes = STANDARD
        .decode(b64)
        .map_err(|error| invalid_data(error.to_string()))?;
    if bytes.len() % 4 != 0 {
        return Err(invalid_data(
            "PCM payload length is not a multiple of four bytes",
        ));
    }
    let mut samples = Vec::with_capacity(bytes.len() / 4);
    for chunk in bytes.as_chunks::<4>().0 {
        samples.push(f32::from_le_bytes(*chunk));
    }
    Ok(samples)
}

fn field<'a>(root: &'a Value, name: &str) -> Option<&'a Value> {
    if let Some(value) = root.get(name) {
        return Some(value);
    }
    for container in [
        "payload",
        "data",
        "response",
        "input",
        "event",
        "error",
        "session",
        "function",
        "function_call",
        "tool_call",
        "call",
        "output",
    ] {
        if let Some(value) = root.get(container) {
            if let Some(value) = value.get(name).or_else(|| field(value, name)) {
                return Some(value);
            }
        }
    }
    None
}

fn string_field(root: &Value, names: &[&str]) -> Option<String> {
    names
        .iter()
        .find_map(|name| field(root, name).and_then(Value::as_str).map(str::to_owned))
}

fn required_string(
    root: &Value,
    names: &[&str],
    missing: &'static str,
) -> Result<String, ProtocolError> {
    string_field(root, names).ok_or(ProtocolError::MissingField(missing))
}

fn required_delta(root: &Value) -> Result<String, ProtocolError> {
    required_string(root, &["delta", "text", "content"], "delta")
}

fn audio_string(root: &Value) -> Option<String> {
    for name in ["audio", "delta", "audio_base64"] {
        if let Some(value) = field(root, name) {
            if let Some(audio) = value.as_str() {
                return Some(audio.to_string());
            }
            if let Some(audio) = value
                .get("base64")
                .or_else(|| value.get("data"))
                .and_then(Value::as_str)
            {
                return Some(audio.to_string());
            }
        }
    }
    None
}

fn required_audio(root: &Value) -> Result<Vec<f32>, ProtocolError> {
    let audio = audio_string(root).ok_or(ProtocolError::MissingField("audio"))?;
    decode_pcm_f32_le_base64(&audio)
}

pub fn decode_server_event(raw: &str, _dialect: WireDialect) -> Result<ServerEvent, ProtocolError> {
    let root: Value = serde_json::from_str(raw)?;
    let event_type = root
        .get("type")
        .and_then(Value::as_str)
        .ok_or(ProtocolError::MissingField("type"))?
        .to_string();

    match event_type.as_str() {
        "session.created" | "session.ready" | "session.initialized" => {
            Ok(ServerEvent::SessionReady {
                session_id: string_field(&root, &["session_id", "id"]),
            })
        }
        "response.unit.started" => Ok(ServerEvent::UnitStarted {
            input_id: string_field(&root, &["input_id", "unit_id"]),
        }),
        "response.unit.committed" => Ok(ServerEvent::UnitCommitted {
            input_id: string_field(&root, &["input_id", "unit_id"]),
        }),
        "response.done" => {
            if root.get("is_listen").and_then(Value::as_bool) == Some(true) {
                Ok(ServerEvent::UnitCommitted {
                    input_id: root.get("unit_index").map(|value| format!("unit_{value}")),
                })
            } else {
                Ok(ServerEvent::TextDone)
            }
        }
        "response.think.delta" => Ok(ServerEvent::ThinkDelta(required_delta(&root)?)),
        "response.spoken.delta" | "response.text.delta" => {
            Ok(ServerEvent::TextDelta(required_delta(&root)?))
        }
        "response.spoken.end" | "response.text.done" => Ok(ServerEvent::TextDone),
        "response.audio.delta" => Ok(ServerEvent::AudioDeltaPcm24k(required_audio(&root)?)),
        "response.output.delta" => match string_field(&root, &["kind"]).as_deref() {
            Some("listen") => Ok(ServerEvent::Listen),
            Some("text") => Ok(ServerEvent::TextDelta(required_delta(&root)?)),
            Some("audio") => Ok(ServerEvent::AudioDeltaPcm24k(required_audio(&root)?)),
            Some("tool_call") => Ok(ServerEvent::Ignored {
                event_type: format!("{event_type}:tool_call"),
            }),
            _ => Ok(ServerEvent::Ignored {
                event_type: event_type.clone(),
            }),
        },
        "response.tool_call.begin" => Ok(ServerEvent::ToolCallBegin {
            tool_call_id: required_string(&root, &["tool_call_id", "call_id"], "tool_call_id")?,
            name: required_string(&root, &["name", "tool_name"], "name")?,
        }),
        "response.tool_call.delta" | "response.function_call_arguments.delta" => {
            Ok(ServerEvent::ToolCallArgsDelta {
                tool_call_id: required_string(&root, &["tool_call_id", "call_id"], "tool_call_id")?,
                delta: required_delta(&root)?,
            })
        }
        "response.tool_call.done" | "response.function_call_arguments.done" => {
            let arguments = field(&root, "arguments")
                .cloned()
                .ok_or(ProtocolError::MissingField("arguments"))?;
            let arguments = match arguments {
                Value::String(arguments) => serde_json::from_str(&arguments)?,
                arguments => arguments,
            };
            Ok(ServerEvent::ToolCallDone {
                tool_call_id: required_string(&root, &["tool_call_id", "call_id"], "tool_call_id")?,
                name: required_string(&root, &["name", "tool_name"], "name")?,
                arguments,
            })
        }
        "input.speech_started" | "response.barge_in" => Ok(ServerEvent::BargeIn),
        "error" | "response.error" => {
            let code = string_field(&root, &["code"]);
            let message = string_field(&root, &["message"])
                .or_else(|| match root.get("error") {
                    Some(Value::String(message)) => Some(message.clone()),
                    _ => None,
                })
                .ok_or(ProtocolError::MissingField("message"))?;
            if root.pointer("/sglang/fatal").and_then(Value::as_bool) == Some(false) {
                tracing::warn!(
                    code = code.as_deref().unwrap_or("non_fatal"),
                    message = %message,
                    "ignoring non-fatal server error"
                );
                return Ok(ServerEvent::Ignored {
                    event_type: format!("non_fatal_error:{}", code.as_deref().unwrap_or("unknown")),
                });
            }
            Ok(ServerEvent::Error { code, message })
        }
        "response.think.begin" | "response.think.end" | "session.closed" => {
            Ok(ServerEvent::Ignored {
                event_type: event_type.clone(),
            })
        }
        _ => Ok(ServerEvent::Ignored {
            event_type: event_type.clone(),
        }),
    }
}

fn base64_byte_len(value: &str) -> usize {
    match STANDARD.decode(value) {
        Ok(decoded) => decoded.len(),
        Err(_) => value.len(),
    }
}

fn sensitive_byte_len(value: &Value) -> usize {
    match value {
        Value::String(value) => base64_byte_len(value),
        Value::Array(values) => values.iter().map(sensitive_byte_len).sum(),
        Value::Object(values) => values.values().map(sensitive_byte_len).sum(),
        _ => 0,
    }
}

fn object_has_audio_context(map: &Map<String, Value>) -> bool {
    let kind = map.get("kind").and_then(Value::as_str).or_else(|| {
        ["payload", "data", "response", "output"]
            .iter()
            .find_map(|container| {
                map.get(*container)
                    .and_then(|value| value.get("kind"))
                    .and_then(Value::as_str)
            })
    });
    map.get("type").and_then(Value::as_str) == Some("response.audio.delta")
        || kind == Some("audio")
        || map.contains_key("audio")
}

fn sanitize_value(value: &mut Value, audio_context: bool) {
    match value {
        Value::Object(map) => {
            let audio_context = audio_context || object_has_audio_context(map);
            for (key, child) in map.iter_mut() {
                match key.as_str() {
                    "audio_base64" | "video_frames" | "tts_prompt_audio" | "audio" => {
                        let byte_len = sensitive_byte_len(child);
                        *child = Value::String(format!("<redacted:{byte_len} bytes>"));
                    }
                    "delta" if audio_context => {
                        let byte_len = sensitive_byte_len(child);
                        *child = Value::String(format!("<redacted:{byte_len} bytes>"));
                    }
                    _ => sanitize_value(child, audio_context),
                }
            }
        }
        Value::Array(values) => {
            for value in values {
                sanitize_value(value, audio_context);
            }
        }
        _ => {}
    }
}

pub fn sanitize_for_wire_sample(raw_json: &str) -> String {
    let mut value = match serde_json::from_str(raw_json) {
        Ok(value) => value,
        Err(_) => return "<redacted:invalid JSON>".to_string(),
    };
    sanitize_value(&mut value, false);
    value.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pcm_f32_le_base64_round_trip() {
        let samples = vec![-1.0, -0.25, 0.0, 0.5, 1.0];
        let encoded = encode_pcm_f32_le_base64(&samples);
        assert_eq!(decode_pcm_f32_le_base64(&encoded).unwrap(), samples);
        assert!(decode_pcm_f32_le_base64("AQID").is_err());
        assert!(decode_pcm_f32_le_base64("not base64!").is_err());
    }

    #[test]
    fn companion_has_exact_five_tool_schemas() {
        let tools = companion_tools_json();
        assert_eq!(tools.len(), 5);
        let names: Vec<&str> = tools
            .iter()
            .map(|tool| tool["function"]["name"].as_str().unwrap())
            .collect();
        assert_eq!(
            names,
            [
                "act",
                "hotkey",
                "focus_window",
                "read_screen",
                "stop_actions"
            ]
        );

        assert_eq!(tools[0]["type"], "function");
        assert_eq!(
            tools[0]["function"]["parameters"]["required"],
            json!(["target", "action"])
        );
        assert_eq!(
            tools[0]["function"]["parameters"]["properties"]["action"]["enum"],
            json!([
                "click",
                "double_click",
                "right_click",
                "type",
                "scroll_up",
                "scroll_down"
            ])
        );
        assert!(tools[0]["function"]["parameters"]["properties"]
            .get("text")
            .is_some());
        assert!(tools[0]["function"]["parameters"]["properties"]
            .get("app")
            .is_some());
        assert_eq!(
            tools[1]["function"]["parameters"]["required"],
            json!(["keys"])
        );
        assert_eq!(
            tools[2]["function"]["parameters"]["required"],
            json!(["query"])
        );
        assert_eq!(
            tools[3]["function"]["parameters"]["properties"]["scope"]["enum"],
            json!(["focused_window", "active_text", "elements"])
        );
        assert_eq!(tools[4]["function"]["parameters"]["properties"], json!({}));
        assert!(companion_system_prompt().contains("1-2 short sentences"));
        assert!(companion_system_prompt().contains("Never fabricate success"));
    }

    fn init_frame() -> ClientFrame {
        ClientFrame::SessionInit {
            generate_audio: false,
            system_prompt: "prompt".to_string(),
            tools: vec![json!({"type": "function", "function": {"name": "act"}})],
            tts_prompt_audio: Some("prompt-audio".to_string()),
        }
    }

    #[test]
    fn session_init_encoding_matches_both_dialects() {
        let openbmb: Value = serde_json::from_str(
            &encode_client_frame(&init_frame(), WireDialect::OpenbmbFcDuplex).unwrap(),
        )
        .unwrap();
        assert_eq!(
            openbmb,
            json!({
                "type": "session.init",
                "payload": {
                    "fc_duplex": true,
                    "generate_audio": false,
                    "system": {"segments": [{"kind": "text", "text": "prompt"}]},
                    "tools": [{"type": "function", "function": {"name": "act"}}],
                    "tts_prompt_audio": "prompt-audio"
                }
            })
        );

        let compat: Value = serde_json::from_str(
            &encode_client_frame(&init_frame(), WireDialect::OpenaiCompat).unwrap(),
        )
        .unwrap();
        assert_eq!(
            compat,
            json!({
                "type": "session.update",
                "session": {
                    "fc_duplex": true,
                    "generate_audio": false,
                    "instructions": "prompt",
                    "tools": [{"type": "function", "function": {"name": "act"}}]
                }
            })
        );

        let without_prompt = ClientFrame::SessionInit {
            generate_audio: false,
            system_prompt: "prompt".to_string(),
            tools: vec![json!({"type": "function", "function": {"name": "act"}})],
            tts_prompt_audio: None,
        };
        let encoded: Value = serde_json::from_str(
            &encode_client_frame(&without_prompt, WireDialect::OpenbmbFcDuplex).unwrap(),
        )
        .unwrap();
        assert!(encoded["payload"].get("tts_prompt_audio").is_none());
    }

    #[test]
    fn non_init_client_frames_have_canonical_shapes_for_both_dialects() {
        for dialect in [WireDialect::OpenbmbFcDuplex, WireDialect::OpenaiCompat] {
            let input = ClientFrame::InputAppend {
                input_id: "unit_000001".to_string(),
                audio_base64: "AAAAAA==".to_string(),
                video_frames: vec!["AAEC".to_string()],
            };
            let encoded: Value =
                serde_json::from_str(&encode_client_frame(&input, dialect).unwrap()).unwrap();
            let expected = match dialect {
                WireDialect::OpenbmbFcDuplex => json!({
                    "type": "input.append",
                    "input": {
                        "input_id": "unit_000001",
                        "audio": "AAAAAA==",
                        "video_frames": ["AAEC"]
                    }
                }),
                WireDialect::OpenaiCompat => json!({
                    "type": "input.append",
                    "input": {
                        "input_id": "unit_000001",
                        "audio_base64": "AAAAAA==",
                        "video_frames": ["AAEC"]
                    }
                }),
            };
            assert_eq!(encoded, expected);

            let result = ClientFrame::ToolResult {
                tool_call_id: "call_1".to_string(),
                content: "{\"ok\":true}".to_string(),
            };
            let encoded: Value =
                serde_json::from_str(&encode_client_frame(&result, dialect).unwrap()).unwrap();
            assert_eq!(
                encoded,
                json!({
                    "type": "input.tool_result",
                    "tool_call_id": "call_1",
                    "content": "{\"ok\":true}"
                })
            );

            let event = ClientFrame::StandaloneEvent {
                event_type: "abort".to_string(),
                content: "stop".to_string(),
            };
            let encoded: Value =
                serde_json::from_str(&encode_client_frame(&event, dialect).unwrap()).unwrap();
            assert_eq!(
                encoded,
                json!({
                    "type": "input.standalone_event",
                    "event_type": "abort",
                    "content": "stop"
                })
            );

            let encoded: Value = serde_json::from_str(
                &encode_client_frame(&ClientFrame::SessionClose, dialect).unwrap(),
            )
            .unwrap();
            assert_eq!(encoded, json!({"type": "session.close"}));
        }
    }

    fn decode(raw: &str) -> ServerEvent {
        decode_server_event(raw, WireDialect::OpenbmbFcDuplex).unwrap()
    }

    #[test]
    fn decodes_lifecycle_text_and_listen_events() {
        assert_eq!(
            decode(r#"{"type":"session.created","payload":{"session_id":"s-1"}}"#),
            ServerEvent::SessionReady {
                session_id: Some("s-1".to_string())
            }
        );
        assert_eq!(
            decode(r#"{"type":"session.ready"}"#),
            ServerEvent::SessionReady { session_id: None }
        );
        assert_eq!(
            decode(r#"{"type":"session.initialized","session_id":"s-2"}"#),
            ServerEvent::SessionReady {
                session_id: Some("s-2".to_string())
            }
        );
        assert_eq!(
            decode(r#"{"type":"response.unit.started","input_id":"u-1"}"#),
            ServerEvent::UnitStarted {
                input_id: Some("u-1".to_string())
            }
        );
        assert_eq!(
            decode(r#"{"type":"response.unit.committed","payload":{"input_id":"u-1"}}"#),
            ServerEvent::UnitCommitted {
                input_id: Some("u-1".to_string())
            }
        );
        assert_eq!(
            decode(r#"{"type":"response.done","unit_index":0,"is_listen":true}"#),
            ServerEvent::UnitCommitted {
                input_id: Some("unit_0".to_string())
            }
        );
        assert_eq!(
            decode(r#"{"type":"response.done","unit_index":3,"is_listen":false}"#),
            ServerEvent::TextDone
        );
        assert_eq!(
            decode(r#"{"type":"response.done","unit_index":4}"#),
            ServerEvent::TextDone
        );
        assert_eq!(
            decode(r#"{"type":"response.think.delta","delta":"thinking"}"#),
            ServerEvent::ThinkDelta("thinking".to_string())
        );
        assert_eq!(
            decode(r#"{"type":"response.spoken.delta","delta":"hello"}"#),
            ServerEvent::TextDelta("hello".to_string())
        );
        assert_eq!(
            decode(r#"{"type":"response.text.delta","text":"compat"}"#),
            ServerEvent::TextDelta("compat".to_string())
        );
        assert_eq!(
            decode(r#"{"type":"response.spoken.end"}"#),
            ServerEvent::TextDone
        );
        assert_eq!(
            decode(r#"{"type":"response.text.done"}"#),
            ServerEvent::TextDone
        );
        assert_eq!(
            decode(r#"{"type":"response.output.delta","kind":"listen"}"#),
            ServerEvent::Listen
        );
        assert_eq!(
            decode(r#"{"type":"response.output.delta","kind":"text","delta":"output"}"#),
            ServerEvent::TextDelta("output".to_string())
        );
    }

    #[test]
    fn decodes_pcm_audio_from_all_audio_event_shapes() {
        let samples = vec![0.0, 0.5, -1.0];
        let audio = encode_pcm_f32_le_base64(&samples);
        let raw = format!(r#"{{"type":"response.audio.delta","audio":"{audio}"}}"#);
        assert_eq!(decode(&raw), ServerEvent::AudioDeltaPcm24k(samples.clone()));

        let raw = format!(r#"{{"type":"response.output.delta","kind":"audio","delta":"{audio}"}}"#);
        assert_eq!(decode(&raw), ServerEvent::AudioDeltaPcm24k(samples));

        let raw = json!({
            "type": "response.audio.delta",
            "payload": {"delta": audio}
        })
        .to_string();
        assert_eq!(
            decode(&raw),
            ServerEvent::AudioDeltaPcm24k(vec![0.0, 0.5, -1.0])
        );
    }

    #[test]
    fn decodes_tool_calls_and_accepts_stringified_arguments() {
        assert_eq!(
            decode(r#"{"type":"response.tool_call.begin","tool_call_id":"c-1","name":"act"}"#),
            ServerEvent::ToolCallBegin {
                tool_call_id: "c-1".to_string(),
                name: "act".to_string(),
            }
        );
        assert_eq!(
            decode(
                r#"{"type":"response.tool_call.delta","tool_call_id":"c-1","delta":"{\"target\":"}"#
            ),
            ServerEvent::ToolCallArgsDelta {
                tool_call_id: "c-1".to_string(),
                delta: "{\"target\":".to_string(),
            }
        );
        assert_eq!(
            decode(
                r#"{"type":"response.function_call_arguments.delta","call_id":"c-2","delta":"{}"}"#
            ),
            ServerEvent::ToolCallArgsDelta {
                tool_call_id: "c-2".to_string(),
                delta: "{}".to_string(),
            }
        );

        let expected = ServerEvent::ToolCallDone {
            tool_call_id: "c-1".to_string(),
            name: "act".to_string(),
            arguments: json!({"target": "Save", "action": "click"}),
        };
        assert_eq!(
            decode(
                r#"{"type":"response.tool_call.done","tool_call_id":"c-1","name":"act","arguments":{"target":"Save","action":"click"}}"#
            ),
            expected.clone()
        );
        assert_eq!(
            decode(
                r#"{"type":"response.tool_call.done","tool_call_id":"c-1","name":"act","arguments":"{\"target\":\"Save\",\"action\":\"click\"}"}"#
            ),
            expected.clone()
        );
        assert_eq!(
            decode(
                r#"{"type":"response.function_call_arguments.done","call_id":"c-1","name":"act","arguments":{"target":"Save","action":"click"}}"#
            ),
            expected
        );
    }

    #[test]
    fn decodes_barge_in_errors_and_ignored_telemetry() {
        assert_eq!(
            decode(r#"{"type":"input.speech_started"}"#),
            ServerEvent::BargeIn
        );
        assert_eq!(
            decode(r#"{"type":"response.barge_in"}"#),
            ServerEvent::BargeIn
        );
        assert_eq!(
            decode(r#"{"type":"response.error","code":"bad","message":"failed"}"#),
            ServerEvent::Error {
                code: Some("bad".to_string()),
                message: "failed".to_string(),
            }
        );
        assert_eq!(
            decode(r#"{"type":"error","error":"failed"}"#),
            ServerEvent::Error {
                code: None,
                message: "failed".to_string(),
            }
        );
        assert_eq!(
            decode(r#"{"type":"response.telemetry","value":42}"#),
            ServerEvent::Ignored {
                event_type: "response.telemetry".to_string()
            }
        );
        assert_eq!(
            decode(r#"{"type":"response.think.begin"}"#),
            ServerEvent::Ignored {
                event_type: "response.think.begin".to_string()
            }
        );
        assert_eq!(
            decode(
                r#"{"type":"response.output.delta","kind":"tool_call","call_id":"c-1","name":"act","arguments":"{}"}"#
            ),
            ServerEvent::Ignored {
                event_type: "response.output.delta:tool_call".to_string()
            }
        );
        assert_eq!(
            decode(r#"{"type":"session.closed","session_id":"s-1"}"#),
            ServerEvent::Ignored {
                event_type: "session.closed".to_string()
            }
        );
        assert_eq!(
            decode(
                r#"{"type":"error","sglang":{"fatal":false},"error":{"code":"invalid_state","message":"frame unit already cut"}}"#
            ),
            ServerEvent::Ignored {
                event_type: "non_fatal_error:invalid_state".to_string()
            }
        );
        assert!(matches!(
            decode_server_event(
                r#"{"type":"response.tool_call.begin"}"#,
                WireDialect::OpenaiCompat
            ),
            Err(ProtocolError::MissingField("tool_call_id"))
        ));
    }

    #[test]
    fn sanitizes_audio_video_and_audio_deltas_without_redacting_text() {
        let raw = json!({
            "type": "input.append",
            "input": {
                "audio_base64": "AQID",
                "video_frames": ["BQYH", "CAk="],
                "tts_prompt_audio": "BwgJ",
                "delta": "keep this text"
            }
        })
        .to_string();
        let sanitized = sanitize_for_wire_sample(&raw);
        let value: Value = serde_json::from_str(&sanitized).unwrap();
        assert_eq!(value["input"]["audio_base64"], "<redacted:3 bytes>");
        assert_eq!(value["input"]["video_frames"], "<redacted:5 bytes>");
        assert_eq!(value["input"]["tts_prompt_audio"], "<redacted:3 bytes>");
        assert_eq!(value["input"]["delta"], "keep this text");
        assert!(!sanitized.contains("AQID"));
        assert!(!sanitized.contains("BQYH"));

        let audio = encode_pcm_f32_le_base64(&[0.0, 1.0]);
        let raw = format!(r#"{{"type":"response.output.delta","kind":"audio","delta":"{audio}"}}"#);
        let value: Value = serde_json::from_str(&sanitize_for_wire_sample(&raw)).unwrap();
        assert_eq!(value["delta"], "<redacted:8 bytes>");

        let raw = r#"{"type":"response.output.delta","kind":"text","delta":"hello"}"#;
        let value: Value = serde_json::from_str(&sanitize_for_wire_sample(raw)).unwrap();
        assert_eq!(value["delta"], "hello");
    }

    #[test]
    fn decodes_live_wire_sample_events() {
        let sample = include_str!("../../docs/wire_sample.jsonl");
        let mut session_ready = 0;
        let mut found_reply = false;
        let mut listens = 0;
        let mut units_committed = 0;
        let mut text_done = 0;
        let mut tool_call_deltas_ignored = 0;
        let mut begins = Vec::new();
        let mut dones = Vec::new();

        for line in sample.lines().map(str::trim) {
            if line.is_empty() {
                continue;
            }
            let capture: Value = serde_json::from_str(line).unwrap();
            if capture["dir"].as_str() != Some("s2c") {
                continue;
            }
            let mut event = capture["ev"].clone();
            if event["audio"]
                .as_str()
                .is_some_and(|audio| audio.starts_with("<redacted:"))
            {
                event["audio"] = Value::String("AAAAAAAAAAA=".to_string());
            }
            let decoded =
                decode_server_event(&event.to_string(), WireDialect::OpenbmbFcDuplex).unwrap();
            match decoded {
                ServerEvent::SessionReady { .. } => session_ready += 1,
                ServerEvent::TextDelta(text)
                    if text.contains("Let me open your mail and reply") =>
                {
                    found_reply = true;
                }
                ServerEvent::Listen => listens += 1,
                ServerEvent::UnitCommitted { .. } => units_committed += 1,
                ServerEvent::TextDone => text_done += 1,
                ServerEvent::ToolCallBegin { tool_call_id, name } => {
                    assert_eq!(name, "act");
                    begins.push(tool_call_id);
                }
                ServerEvent::ToolCallDone {
                    tool_call_id,
                    name,
                    arguments,
                } => {
                    assert_eq!(name, "act");
                    assert!(arguments.is_object());
                    dones.push(tool_call_id);
                }
                ServerEvent::Ignored { event_type }
                    if event_type == "response.output.delta:tool_call" =>
                {
                    tool_call_deltas_ignored += 1;
                }
                _ => {}
            }
        }

        assert_eq!(session_ready, 1);
        assert!(found_reply);
        assert_eq!(begins.len(), 5);
        assert_eq!(dones.len(), 5);
        assert_eq!(tool_call_deltas_ignored, 5);
        assert!(listens >= 1);
        assert!(units_committed >= 1);
        assert!(text_done >= 1);
        for index in 0..5 {
            let suffix = format!("-fc-call-{index}");
            assert!(begins.iter().any(|id| id.ends_with(&suffix)));
            assert!(dones.iter().any(|id| id.ends_with(&suffix)));
        }
    }

    #[test]
    fn synthetic_fixture_replays_all_inbound_lines() {
        let fixture = include_str!("../../tests/fixtures/minicpm_fc_duplex.jsonl");
        assert!(fixture.contains("synthetic: true"));
        let mut inbound_types = Vec::new();
        for line in fixture.lines().map(str::trim) {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let value: Value = serde_json::from_str(line).unwrap();
            let event_type = value["type"].as_str().unwrap().to_string();
            let _event = decode_server_event(line, WireDialect::OpenbmbFcDuplex).unwrap();
            if matches!(
                event_type.as_str(),
                "session.ready"
                    | "response.unit.started"
                    | "response.spoken.delta"
                    | "response.tool_call.done"
                    | "response.unit.committed"
            ) {
                inbound_types.push(event_type);
            }
        }
        assert_eq!(
            inbound_types,
            [
                "session.ready",
                "response.unit.started",
                "response.spoken.delta",
                "response.tool_call.done",
                "response.unit.committed"
            ]
        );
    }
}
