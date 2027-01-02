//! Typed HTTP client and upstream v1 wire schema for `Accio-org/SkyCUA`
//! (`GET /readyz`, `POST /v1/cua/act`).
//!
//! Reconciled directly against `Accio-org/SkyCUA` `src/skycua/serving/{types,wire,client,server}.py`.
//! See `docs/PROTOCOL_NOTES.md` for field-by-field verification notes.

use std::collections::BTreeMap;
use std::time::Duration;

use reqwest::multipart::{Form, Part};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

pub const SKYCUA_PROTOCOL_VERSION: u32 = 1;

#[derive(Debug, Error)]
pub enum SkyCuaError {
    #[error("failed to construct HTTP client: {0}")]
    HttpClient(#[source] reqwest::Error),
    #[error("request to {endpoint} failed: {source}")]
    Transport {
        endpoint: &'static str,
        #[source]
        source: reqwest::Error,
    },
    #[error("{endpoint} returned HTTP {status}: {body}")]
    HttpStatus {
        endpoint: &'static str,
        status: u16,
        body: String,
    },
    #[error("JSON serialization error: {0}")]
    Serialize(#[from] serde_json::Error),
    #[error("invalid response from /v1/cua/act: {0}")]
    ProtocolMismatch(String),
    #[error("invalid multipart payload: {0}")]
    Multipart(String),
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SkyCuaMode {
    SkycuaFast,
    SkycuaDual,
    NativeThink,
    NativeNoThink,
}

impl SkyCuaMode {
    pub fn is_native_only(self) -> bool {
        matches!(self, Self::NativeThink | Self::NativeNoThink)
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SkyCuaDomain {
    Grounding,
    Desktop,
    Browser,
    Mobile,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RouteName {
    Fast,
    Native,
}

impl RouteName {
    pub fn is_slow(self) -> bool {
        matches!(self, Self::Native)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Fast => "fast",
            Self::Native => "native",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TerminalKind {
    Finished,
    Infeasible,
    NeedsUser,
    GroundingRefusal,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ImageEncoding {
    Png,
    Jpeg,
    Rgb,
}

/// Wire metadata for a single visual observation frame (`observation` or `history_frames[i]`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ObservationMeta {
    pub width: u32,
    pub height: u32,
    pub encoding: ImageEncoding,
    pub channels: u8,
    pub dtype: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stride: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pixel_sha256: Option<String>,
    /// Multipart field name referencing the binary image part (e.g. `"current"`, `"history_0"`).
    pub image: String,
}

impl ObservationMeta {
    pub fn png(width: u32, height: u32, part_name: impl Into<String>) -> Self {
        Self {
            width,
            height,
            encoding: ImageEncoding::Png,
            channels: 3,
            dtype: "uint8".to_string(),
            stride: None,
            pixel_sha256: None,
            image: part_name.into(),
        }
    }
}

fn default_repeat() -> u32 {
    1
}

fn is_default_repeat(v: &u32) -> bool {
    *v == 1
}

fn is_false(v: &bool) -> bool {
    !*v
}

fn is_zero_u32(v: &u32) -> bool {
    *v == 0
}

fn default_coord_protocol() -> String {
    "normalized_0_1".to_string()
}

/// Lossless atomic GUI action using normalized `[0.0, 1.0]` coordinates.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct AtomicAction {
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub point: Option<[f32; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_point: Option<[f32; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keys: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direction: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub amount: Option<i32>,
    #[serde(default = "default_repeat", skip_serializing_if = "is_default_repeat")]
    pub repeat: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub enter: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub clear: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub select: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub index: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub button: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub raw_args: BTreeMap<String, Value>,
}

/// Lossless ordered action sequence plus explicit terminal semantics.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ActionPlan {
    #[serde(default)]
    pub actions: Vec<AtomicAction>,
    #[serde(default)]
    pub terminal: Option<TerminalKind>,
    #[serde(default)]
    pub terminal_message: String,
    #[serde(default)]
    pub raw_text: Option<String>,
    #[serde(default = "default_coord_protocol")]
    pub coordinate_protocol: String,
}

impl Default for ActionPlan {
    fn default() -> Self {
        Self {
            actions: Vec::new(),
            terminal: None,
            terminal_message: String::new(),
            raw_text: None,
            coordinate_protocol: default_coord_protocol(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct HistoryItem {
    pub step: u32,
    pub accepted_route: RouteName,
    pub plan: ActionPlan,
    #[serde(default)]
    pub feedback: String,
    #[serde(default)]
    pub native_response: Option<String>,
    #[serde(default)]
    pub frame_ref: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct RoutingState {
    pub escalations_used: u32,
    pub sticky_remaining: u32,
    pub stall_detected: bool,
    pub stall_count: u32,
    pub repeat_action_count: u32,
    pub same_frame_count: u32,
    pub verify_before_finish: bool,
    /// Omitted when 0 (or on native-only modes) per upstream `wire.py` validation.
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub max_slow_steps_per_ep: u32,
}

/// Request `metadata` payload for `POST /v1/cua/act`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ActRequest {
    pub version: u32,
    pub task: String,
    pub domain: SkyCuaDomain,
    pub mode: SkyCuaMode,
    pub request_id: String,
    pub episode_id: String,
    pub step: u32,
    pub profile: String,
    pub observation: ObservationMeta,
    #[serde(default)]
    pub history: Vec<HistoryItem>,
    #[serde(default)]
    pub history_frames: Vec<ObservationMeta>,
    #[serde(default)]
    pub context: BTreeMap<String, Value>,
    pub routing: RoutingState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capabilities: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_new_tokens: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RouteInfo {
    #[serde(default)]
    pub attempted: Vec<RouteName>,
    pub accepted: RouteName,
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub fallback: bool,
    #[serde(default)]
    pub entropy: Option<f32>,
    #[serde(default)]
    pub uncertainty: Option<f32>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct UsageInfo {
    #[serde(default)]
    pub input_tokens: Option<u32>,
    #[serde(default)]
    pub prompt_tokens: Option<u32>,
    #[serde(default)]
    pub writer_tokens: u32,
    #[serde(default)]
    pub native_tokens: u32,
    #[serde(default)]
    pub decode_tokens: u32,
    #[serde(default)]
    pub thinking_tokens: u32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct TimingMs {
    #[serde(default)]
    pub queue: Option<f32>,
    #[serde(default)]
    pub preprocess: Option<f32>,
    #[serde(default)]
    pub vision: Option<f32>,
    #[serde(default)]
    pub prefill: Option<f32>,
    #[serde(default)]
    pub head: Option<f32>,
    #[serde(default)]
    pub decode: Option<f32>,
    #[serde(default)]
    pub model_total: Option<f32>,
    #[serde(default)]
    pub server_total: Option<f32>,
}

/// Response payload from `POST /v1/cua/act`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ActResult {
    pub version: u32,
    pub request_id: String,
    pub status: String, // "ok" | "error"
    pub plan: ActionPlan,
    pub route: RouteInfo,
    #[serde(default)]
    pub usage: UsageInfo,
    #[serde(default)]
    pub timing_ms: TimingMs,
    #[serde(default)]
    pub profile_id: String,
    #[serde(default)]
    pub failure_kind: Option<String>,
    #[serde(default)]
    pub error_message: Option<String>,
    #[serde(default)]
    pub raw_model_output: Option<String>,
    #[serde(default)]
    pub finish_reason: Option<String>,
    #[serde(default)]
    pub metadata: BTreeMap<String, Value>,
}

impl ActResult {
    /// Extracts a compact single-line slow-path plan summary from `metadata.short_plan`
    /// or from `<think>...</think>` inside `plan.raw_text`.
    pub fn short_plan(&self) -> Option<String> {
        if let Some(Value::String(s)) = self.metadata.get("short_plan") {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
        let raw = self.plan.raw_text.as_deref()?;
        let body = if let Some(after) = raw.split_once("<think>").map(|(_, rest)| rest) {
            after.split_once("</think>").map_or(after, |(t, _)| t)
        } else {
            raw
        };
        let first_line = body.lines().map(str::trim).find(|line| !line.is_empty())?;
        let mut out = first_line.to_string();
        if out.len() > 160 {
            out.truncate(157);
            out.push_str("...");
        }
        Some(out)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReadyzResponse {
    #[serde(default)]
    pub ready: bool,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub backend: String,
    #[serde(default)]
    pub supported_modes: Vec<SkyCuaMode>,
    #[serde(default)]
    pub protocol_version: Option<u32>,
}

pub struct SkyCuaClient {
    base_url: String,
    bearer_token: Option<String>,
    http: reqwest::Client,
}

impl SkyCuaClient {
    pub fn new(
        base_url: impl Into<String>,
        bearer_token: Option<String>,
    ) -> Result<Self, SkyCuaError> {
        // Install rustls ring CryptoProvider once per process for HTTPS endpoints (e.g. Tailscale MagicDNS).
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(60))
            .build()
            .map_err(SkyCuaError::HttpClient)?;
        Ok(Self {
            base_url: base_url.into().trim_end_matches('/').to_string(),
            bearer_token: bearer_token.filter(|t| !t.trim().is_empty()),
            http,
        })
    }

    pub async fn readyz(&self) -> Result<ReadyzResponse, SkyCuaError> {
        let url = format!("{}/readyz", self.base_url);
        let mut req = self.http.get(&url);
        if let Some(token) = &self.bearer_token {
            req = req.bearer_auth(token);
        }
        let resp = req.send().await.map_err(|source| SkyCuaError::Transport {
            endpoint: "/readyz",
            source,
        })?;
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(SkyCuaError::HttpStatus {
                endpoint: "/readyz",
                status: status.as_u16(),
                body,
            });
        }
        Ok(serde_json::from_str(&body)?)
    }

    /// Sends binary `multipart/form-data` (`metadata` + `current` + `history_0..N`)
    /// matching `Accio-org/SkyCUA` `HttpPolicy.act`.
    pub async fn act(
        &self,
        request: &ActRequest,
        current_png: Vec<u8>,
        history_pngs: &[Vec<u8>],
    ) -> Result<ActResult, SkyCuaError> {
        if request.history_frames.len() != history_pngs.len() {
            return Err(SkyCuaError::Multipart(format!(
                "history_frames len ({}) != history_pngs len ({})",
                request.history_frames.len(),
                history_pngs.len()
            )));
        }

        let meta_json = serde_json::to_string(request)?;
        let meta_part = Part::text(meta_json)
            .mime_str("application/json")
            .map_err(|e| SkyCuaError::Multipart(e.to_string()))?;
        let current_part = Part::bytes(current_png)
            .file_name("current")
            .mime_str("application/octet-stream")
            .map_err(|e| SkyCuaError::Multipart(e.to_string()))?;

        let mut form = Form::new()
            .part("metadata", meta_part)
            .part("current", current_part);

        for (meta, png_bytes) in request.history_frames.iter().zip(history_pngs.iter()) {
            let name = meta.image.clone();
            let part = Part::bytes(png_bytes.clone())
                .file_name(name.clone())
                .mime_str("application/octet-stream")
                .map_err(|e| SkyCuaError::Multipart(e.to_string()))?;
            form = form.part(name, part);
        }

        let url = format!("{}/v1/cua/act", self.base_url);
        let mut req = self.http.post(&url).multipart(form);
        if let Some(token) = &self.bearer_token {
            req = req.bearer_auth(token);
        }
        let resp = req.send().await.map_err(|source| SkyCuaError::Transport {
            endpoint: "/v1/cua/act",
            source,
        })?;

        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(SkyCuaError::HttpStatus {
                endpoint: "/v1/cua/act",
                status: status.as_u16(),
                body,
            });
        }

        let result: ActResult = serde_json::from_str(&body)?;
        if result.version != request.version || result.request_id != request.request_id {
            return Err(SkyCuaError::ProtocolMismatch(format!(
                "expected version={} request_id={}, got version={} request_id={}",
                request.version, request.request_id, result.version, result.request_id
            )));
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serializes_upstream_v1_act_request_contract() {
        let req = ActRequest {
            version: SKYCUA_PROTOCOL_VERSION,
            task: "Click target 1".to_string(),
            domain: SkyCuaDomain::Desktop,
            mode: SkyCuaMode::SkycuaDual,
            request_id: "req-1".to_string(),
            episode_id: "ep-1".to_string(),
            step: 0,
            profile: "default".to_string(),
            observation: ObservationMeta::png(1280, 720, "current"),
            history: Vec::new(),
            history_frames: Vec::new(),
            context: BTreeMap::new(),
            routing: RoutingState {
                verify_before_finish: true,
                max_slow_steps_per_ep: 0,
                ..RoutingState::default()
            },
            capabilities: None,
            max_new_tokens: None,
        };

        let val = serde_json::to_value(&req).unwrap();
        assert_eq!(val["version"], 1);
        assert_eq!(val["task"], "Click target 1");
        assert_eq!(val["mode"], "skycua_dual");
        assert_eq!(val["observation"]["image"], "current");
        assert_eq!(val["observation"]["encoding"], "png");
        assert!(val["routing"].get("max_slow_steps_per_ep").is_none());
    }

    #[test]
    fn deserializes_upstream_v1_act_result_and_extracts_short_plan() {
        let raw = r#"{
            "version": 1,
            "request_id": "req-42",
            "status": "ok",
            "plan": {
                "actions": [{"kind": "click", "point": [0.5, 0.25]}],
                "terminal": null,
                "terminal_message": "",
                "raw_text": "<think>Click the green Unlock button below the decoy.</think>click(0.5, 0.25)",
                "coordinate_protocol": "normalized_0_1"
            },
            "route": {
                "attempted": ["fast", "native"],
                "accepted": "native",
                "reason": "stall_detected",
                "fallback": false,
                "entropy": 0.87
            },
            "timing_ms": {"model_total": 1120.5, "server_total": 1150.0}
        }"#;

        let res: ActResult = serde_json::from_str(raw).unwrap();
        assert_eq!(res.route.accepted, RouteName::Native);
        assert!(res.route.accepted.is_slow());
        assert_eq!(res.plan.actions.len(), 1);
        assert_eq!(res.plan.actions[0].point, Some([0.5, 0.25]));
        assert_eq!(
            res.short_plan().as_deref(),
            Some("Click the green Unlock button below the decoy.")
        );
    }
}
