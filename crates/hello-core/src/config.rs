//! Configuration schema for `hello-computer` v3 (`~/.config/hello-computer/config.toml`).
//! Contract types locked here; full TOML loader, env overrides, and tests owned by `v3-p1-config-safety`.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::core::skycua::{SkyCuaDomain, SkyCuaMode};
use crate::core::voice::MiniCpmDialect;

/// Resolve a secret from the environment without logging its value.
///
/// Empty variable names and empty values are treated as absent. In particular,
/// this helper never includes a secret in an error message.
pub fn resolve_env_secret(env_var_name: &str) -> Option<String> {
    if env_var_name.is_empty() {
        return None;
    }
    std::env::var(env_var_name)
        .ok()
        .filter(|value| !value.is_empty())
}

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
    /// Load and validate a TOML configuration file, then apply environment overrides.
    pub fn load_from_path(path: &Path) -> Result<Self, ConfigError> {
        let source = std::fs::read_to_string(path).map_err(|source| ConfigError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        let mut config: Self = toml::from_str(&source)?;
        config.apply_env_overrides();
        config.validate()?;
        Ok(config)
    }

    /// Load the explicit config path, the per-user config, or the built-in defaults.
    pub fn load_default() -> Result<Self, ConfigError> {
        if let Some(path) =
            std::env::var_os("HELLO_COMPUTER_CONFIG").filter(|value| !value.is_empty())
        {
            return Self::load_from_path(Path::new(&path));
        }

        let user_config = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(PathBuf::from)
            .map(|home| {
                home.join(".config")
                    .join("hello-computer")
                    .join("config.toml")
            })
            .filter(|path| path.exists());

        if let Some(path) = user_config {
            return Self::load_from_path(&path);
        }

        let mut config = Self::default();
        config.apply_env_overrides();
        config.validate()?;
        Ok(config)
    }

    /// Apply the two supported endpoint overrides. Empty environment values are
    /// ignored so an accidentally empty variable cannot erase a configured URL.
    pub fn apply_env_overrides(&mut self) {
        if let Some(url) = std::env::var("SKYCUA_URL")
            .ok()
            .filter(|value| !value.is_empty())
        {
            self.skycua.base_url = url;
        }
        if let Some(url) = std::env::var("MINICPM_WS_URL")
            .ok()
            .filter(|value| !value.is_empty())
        {
            self.voice.minicpm_ws_url = url;
        }
    }

    /// Validate values which would make an episode or its safety controls unsafe.
    pub fn validate(&self) -> Result<(), ConfigError> {
        if self.skycua.max_steps == 0 {
            return Err(ConfigError::Validation(
                "skycua.max_steps must be greater than 0".to_string(),
            ));
        }
        if !(self.skycua.frame_diff_threshold > 0.0 && self.skycua.frame_diff_threshold < 1.0) {
            return Err(ConfigError::Validation(
                "skycua.frame_diff_threshold must be in (0.0, 1.0)".to_string(),
            ));
        }
        if !(self.skycua.repeat_coord_epsilon > 0.0 && self.skycua.repeat_coord_epsilon < 1.0) {
            return Err(ConfigError::Validation(
                "skycua.repeat_coord_epsilon must be in (0.0, 1.0)".to_string(),
            ));
        }
        if self.safety.takeover_mouse_px == 0 {
            return Err(ConfigError::Validation(
                "safety.takeover_mouse_px must be greater than 0".to_string(),
            ));
        }
        if self.safety.confirm_timeout_secs == 0 {
            return Err(ConfigError::Validation(
                "safety.confirm_timeout_secs must be greater than 0".to_string(),
            ));
        }
        if self.skycua.base_url.trim().is_empty() {
            return Err(ConfigError::Validation(
                "skycua.base_url must not be empty".to_string(),
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;
    use std::sync::Mutex;

    static ENV_LOCK: Mutex<()> = Mutex::new(());

    struct EnvGuard {
        saved: Vec<(&'static str, Option<OsString>)>,
    }

    impl EnvGuard {
        fn new(names: &[&'static str]) -> Self {
            Self {
                saved: names
                    .iter()
                    .map(|name| (*name, std::env::var_os(name)))
                    .collect(),
            }
        }
    }

    impl Drop for EnvGuard {
        fn drop(&mut self) {
            for (name, value) in &self.saved {
                match value {
                    Some(value) => std::env::set_var(name, value),
                    None => std::env::remove_var(name),
                }
            }
        }
    }

    #[test]
    fn repo_example_parses_with_expected_defaults() {
        let _lock = ENV_LOCK.lock().unwrap();
        let _guard = EnvGuard::new(&["SKYCUA_URL", "MINICPM_WS_URL"]);
        std::env::remove_var("SKYCUA_URL");
        std::env::remove_var("MINICPM_WS_URL");

        let path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config.example.toml");
        let config = AppConfig::load_from_path(&path).unwrap();

        assert_eq!(config.skycua.base_url, "http://127.0.0.1:18000");
        assert_eq!(config.skycua.max_steps, 40);
        assert_eq!(config.skycua.max_escalations, 12);
        assert_eq!(config.skycua.frame_diff_threshold, 0.002);
        assert_eq!(config.skycua.repeat_coord_epsilon, 0.025);
        assert_eq!(config.voice.backend, VoiceBackend::Disabled);
        assert_eq!(
            config.voice.minicpm_dialect,
            crate::core::voice::MiniCpmDialect::OpenbmbFcDuplex
        );
        assert!(config.safety.confirm_gate_enabled);
        assert_eq!(config.safety.confirm_timeout_secs, 60);
        assert!(config.ui.show_reticles);
        assert!(!config.recorder.save_thumbnails);
    }

    #[test]
    fn env_overrides_and_secret_resolution_work() {
        let _lock = ENV_LOCK.lock().unwrap();
        let _guard = EnvGuard::new(&["SKYCUA_URL", "MINICPM_WS_URL", "HELLO_COMPUTER_TEST_SECRET"]);
        std::env::set_var("SKYCUA_URL", "http://override.example:19000");
        std::env::set_var("MINICPM_WS_URL", "ws://override.example:19001/v1/realtime");
        std::env::set_var("HELLO_COMPUTER_TEST_SECRET", "test-only-value");

        let mut config = AppConfig::default();
        config.apply_env_overrides();
        assert_eq!(config.skycua.base_url, "http://override.example:19000");
        assert_eq!(
            config.voice.minicpm_ws_url,
            "ws://override.example:19001/v1/realtime"
        );
        assert_eq!(
            resolve_env_secret("HELLO_COMPUTER_TEST_SECRET").as_deref(),
            Some("test-only-value")
        );

        std::env::set_var("HELLO_COMPUTER_TEST_SECRET", "");
        assert_eq!(resolve_env_secret("HELLO_COMPUTER_TEST_SECRET"), None);
        assert_eq!(resolve_env_secret(""), None);
    }

    #[test]
    fn validation_rejects_invalid_values() {
        let mut config = AppConfig::default();
        config.skycua.max_steps = 0;
        assert!(matches!(config.validate(), Err(ConfigError::Validation(_))));

        for threshold in [0.0, 1.0, -0.1, f32::NAN] {
            let mut config = AppConfig::default();
            config.skycua.frame_diff_threshold = threshold;
            assert!(matches!(config.validate(), Err(ConfigError::Validation(_))));
        }
        for epsilon in [0.0, 1.0, -0.1, f32::NAN] {
            let mut config = AppConfig::default();
            config.skycua.repeat_coord_epsilon = epsilon;
            assert!(matches!(config.validate(), Err(ConfigError::Validation(_))));
        }

        let mut config = AppConfig::default();
        config.safety.takeover_mouse_px = 0;
        assert!(matches!(config.validate(), Err(ConfigError::Validation(_))));
        let mut config = AppConfig::default();
        config.safety.confirm_timeout_secs = 0;
        assert!(matches!(config.validate(), Err(ConfigError::Validation(_))));
        let mut config = AppConfig::default();
        config.skycua.base_url = "  ".to_string();
        assert!(matches!(config.validate(), Err(ConfigError::Validation(_))));
    }
}
