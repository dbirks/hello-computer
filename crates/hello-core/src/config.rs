//! Configuration schema for `hello-computer` v3 (`~/.config/hello-computer/config.toml`).
//! Contract types locked here; full TOML loader, env overrides, and tests owned by `v3-p1-config-safety`.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::core::skycua::{SkyCuaDomain, SkyCuaMode};
use crate::core::voice::MiniCpmDialect;

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("failed to read config file {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("failed to parse config TOML: {0}")]
    Parse(#[from] toml::de::Error),
    #[error("invalid configuration: {0}")]
    Validation(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SkyCuaConfig {
    pub base_url: String,
    pub api_key_env: String,
    pub default_mode: SkyCuaMode,
    pub default_domain: SkyCuaDomain,
    pub verify_before_finish: bool,
    pub max_steps: u32,
    pub max_escalations: u32,
    pub frame_diff_threshold: f32,
    pub repeat_coord_epsilon: f32,
    pub slow_plan_handoff: bool,
}

impl Default for SkyCuaConfig {
    fn default() -> Self {
        Self {
            base_url: "http://127.0.0.1:18000".to_string(),
            api_key_env: "SKYCUA_API_KEY".to_string(),
            default_mode: SkyCuaMode::SkycuaDual,
            default_domain: SkyCuaDomain::Desktop,
            verify_before_finish: true,
            max_steps: 40,
            max_escalations: 12,
            frame_diff_threshold: 0.002,
            repeat_coord_epsilon: 0.025,
            slow_plan_handoff: true,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum VoiceBackend {
    #[default]
    Disabled,
    PttStt,
    MinicpmRealtime,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct VoiceConfig {
    pub backend: VoiceBackend,
    pub stt_url: String,
    pub stt_model: String,
    pub stt_api_key_env: String,
    pub minicpm_ws_url: String,
    pub minicpm_api_key_env: String,
    pub minicpm_dialect: MiniCpmDialect,
    pub tts_enabled: bool,
    pub send_screen_video: bool,
}

impl Default for VoiceConfig {
    fn default() -> Self {
        Self {
            backend: VoiceBackend::Disabled,
            stt_url: String::new(),
            stt_model: "qwen3-asr-1-7b".to_string(),
            stt_api_key_env: "LLMC_API_KEY".to_string(),
            minicpm_ws_url: "ws://127.0.0.1:18001/v1/realtime?model=minicpm-o-5-5&mode=omni"
                .to_string(),
            minicpm_api_key_env: "LLMC_API_KEY".to_string(),
            minicpm_dialect: MiniCpmDialect::OpenbmbFcDuplex,
            tts_enabled: false,
            send_screen_video: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SafetyConfig {
    pub watch_only: bool,
    pub takeover_mouse_px: u32,
    pub double_esc_abort: bool,
    pub capture_hide_ui_ms: u64,
    pub confirm_gate_enabled: bool,
    pub confirm_timeout_secs: u64,
    pub extra_confirm_patterns: Vec<String>,
    pub deny_patterns: Vec<String>,
}

impl Default for SafetyConfig {
    fn default() -> Self {
        Self {
            watch_only: false,
            takeover_mouse_px: 40,
            double_esc_abort: true,
            capture_hide_ui_ms: 16,
            confirm_gate_enabled: true,
            confirm_timeout_secs: 60,
            extra_confirm_patterns: Vec::new(),
            deny_patterns: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct UiConfig {
    pub show_reticles: bool,
    pub debug_enabled: bool,
    pub persistent_markers: bool,
}

impl Default for UiConfig {
    fn default() -> Self {
        Self {
            show_reticles: true,
            debug_enabled: false,
            persistent_markers: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct RecorderConfig {
    pub output_path: String,
    pub save_thumbnails: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct AppConfig {
    pub skycua: SkyCuaConfig,
    pub voice: VoiceConfig,
    pub safety: SafetyConfig,
    pub ui: UiConfig,
    pub recorder: RecorderConfig,
}

impl AppConfig {
    pub fn load_from_path(_path: &Path) -> Result<Self, ConfigError> {
        Ok(Self::default())
    }

    pub fn load_default() -> Result<Self, ConfigError> {
        Ok(Self::default())
    }
}
