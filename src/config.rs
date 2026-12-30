use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use thiserror::Error;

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

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub minicpm: MiniCpmConfig,
    pub cua: CuaConfig,
    pub capture: CaptureConfig,
    pub ui: UiConfig,
    pub safety: SafetyConfig,
    pub grounder: GrounderConfig,
    pub trace: TraceConfig,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum WireDialect {
    #[default]
    OpenbmbFcDuplex,
    OpenaiCompat,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct MiniCpmConfig {
    pub ws_url: String,
    pub api_key_env: String,
    pub dialect: WireDialect,
    pub tts_enabled: bool,
    pub tts_prompt_wav: Option<PathBuf>,
    pub tick_interval_ms: u64,
    pub max_tick_stall_ms: u64,
    pub reconnect_min_ms: u64,
    pub reconnect_max_ms: u64,
}

impl Default for MiniCpmConfig {
    fn default() -> Self {
        Self {
            ws_url: "ws://127.0.0.1:8000/v1/realtime?model=MiniCPM-o-5.5&mode=omni".to_string(),
            api_key_env: "MINICPM_API_KEY".to_string(),
            dialect: WireDialect::OpenbmbFcDuplex,
            tts_enabled: false,
            tts_prompt_wav: None,
            tick_interval_ms: 1000,
            max_tick_stall_ms: 2500,
            reconnect_min_ms: 500,
            reconnect_max_ms: 10_000,
        }
    }
}

impl MiniCpmConfig {
    pub fn api_key(&self) -> Option<String> {
        if self.api_key_env.trim().is_empty() {
            return None;
        }
        std::env::var(&self.api_key_env).ok()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct CuaConfig {
    pub mcp_binary: String,
    pub tool_timeout_ms: u64,
    pub read_screen_max_chars: usize,
    pub atspi_match_threshold: f32,
}

impl Default for CuaConfig {
    fn default() -> Self {
        Self {
            mcp_binary: "computer-use-linux".to_string(),
            tool_timeout_ms: 10_000,
            read_screen_max_chars: 400,
            atspi_match_threshold: 0.55,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ScreenBackend {
    #[default]
    Auto,
    Mcp,
    X11,
    Grim,
    Mock,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct CaptureConfig {
    pub screen_backend: ScreenBackend,
    pub stream_max_width: u32,
    pub stream_jpeg_quality: u8,
    pub start_muted: bool,
}

impl Default for CaptureConfig {
    fn default() -> Self {
        Self {
            screen_backend: ScreenBackend::Auto,
            stream_max_width: 1280,
            stream_jpeg_quality: 75,
            start_muted: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct UiConfig {
    pub idle_fade_secs: u64,
    pub confirm_timeout_secs: u64,
}

impl Default for UiConfig {
    fn default() -> Self {
        Self {
            idle_fade_secs: 8,
            confirm_timeout_secs: 60,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct SafetyConfig {
    pub control_socket: String,
    pub extra_confirm_patterns: Vec<String>,
    pub deny_patterns: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct GrounderConfig {
    pub enabled: bool,
    pub base_url: String,
    pub model: String,
    pub api_key_env: String,
    pub crop_refine: bool,
    pub crop_size: u32,
    pub timeout_ms: u64,
}

impl Default for GrounderConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            base_url: "http://127.0.0.1:8001/v1".to_string(),
            model: "Hcompany/Holo2-4B".to_string(),
            api_key_env: "GROUNDER_API_KEY".to_string(),
            crop_refine: true,
            crop_size: 512,
            timeout_ms: 5000,
        }
    }
}

impl GrounderConfig {
    pub fn api_key(&self) -> Option<String> {
        if self.api_key_env.trim().is_empty() {
            return None;
        }
        std::env::var(&self.api_key_env).ok()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct TraceConfig {
    pub output_path: String,
}

impl AppConfig {
    pub fn load(path: Option<&Path>) -> Result<Self, ConfigError> {
        let mut cfg = match path {
            Some(p) => {
                let raw = std::fs::read_to_string(p).map_err(|source| ConfigError::Io {
                    path: p.to_path_buf(),
                    source,
                })?;
                toml::from_str(&raw)?
            }
            None => Self::default(),
        };
        cfg.apply_env_overrides();
        cfg.validate()?;
        Ok(cfg)
    }

    pub fn apply_env_overrides(&mut self) {
        if let Ok(url) = std::env::var("HELLO_COMPUTER_WS_URL") {
            if !url.trim().is_empty() {
                self.minicpm.ws_url = url;
            }
        }
        if let Ok(bin) = std::env::var("HELLO_COMPUTER_MCP_BINARY") {
            if !bin.trim().is_empty() {
                self.cua.mcp_binary = bin;
            }
        }
    }

    pub fn validate(&self) -> Result<(), ConfigError> {
        if self.minicpm.ws_url.trim().is_empty() {
            return Err(ConfigError::Validation(
                "minicpm.ws_url must not be empty".to_string(),
            ));
        }
        if self.minicpm.tick_interval_ms == 0 {
            return Err(ConfigError::Validation(
                "minicpm.tick_interval_ms must be > 0".to_string(),
            ));
        }
        if self.cua.read_screen_max_chars == 0 {
            return Err(ConfigError::Validation(
                "cua.read_screen_max_chars must be > 0".to_string(),
            ));
        }
        if !(0.0..=1.0).contains(&self.cua.atspi_match_threshold) {
            return Err(ConfigError::Validation(
                "cua.atspi_match_threshold must be between 0.0 and 1.0".to_string(),
            ));
        }
        if !(1..=100).contains(&self.capture.stream_jpeg_quality) {
            return Err(ConfigError::Validation(
                "capture.stream_jpeg_quality must be between 1 and 100".to_string(),
            ));
        }
        if self.grounder.crop_size == 0 {
            return Err(ConfigError::Validation(
                "grounder.crop_size must be > 0".to_string(),
            ));
        }
        if self.minicpm.reconnect_min_ms > self.minicpm.reconnect_max_ms {
            return Err(ConfigError::Validation(
                "minicpm.reconnect_min_ms must be <= minicpm.reconnect_max_ms".to_string(),
            ));
        }
        Ok(())
    }

    pub fn resolved_control_socket(&self) -> PathBuf {
        if !self.safety.control_socket.trim().is_empty() {
            return PathBuf::from(&self.safety.control_socket);
        }
        if let Ok(runtime) = std::env::var("XDG_RUNTIME_DIR") {
            if !runtime.trim().is_empty() {
                return PathBuf::from(runtime).join("hello-computer.sock");
            }
        }
        PathBuf::from("/tmp/hello-computer.sock")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn example_config_loads_with_expected_defaults() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("config.example.toml");
        let config = AppConfig::load(Some(&path)).unwrap();

        assert!(!config.minicpm.tts_enabled);
        assert!(!config.grounder.enabled);
        assert_eq!(config.cua.read_screen_max_chars, 400);
        assert_eq!(config.minicpm.tick_interval_ms, 1000);
    }

    #[test]
    fn validation_rejects_invalid_values() {
        let mut config = AppConfig::default();
        config.minicpm.ws_url = "  ".to_string();
        assert!(config.validate().is_err());

        let mut config = AppConfig::default();
        config.minicpm.tick_interval_ms = 0;
        assert!(config.validate().is_err());

        let mut config = AppConfig::default();
        config.cua.atspi_match_threshold = 1.5;
        assert!(config.validate().is_err());

        let mut config = AppConfig::default();
        config.capture.stream_jpeg_quality = 0;
        assert!(config.validate().is_err());

        let mut config = AppConfig::default();
        config.capture.stream_jpeg_quality = 101;
        assert!(config.validate().is_err());

        let mut config = AppConfig::default();
        config.grounder.crop_size = 0;
        assert!(config.validate().is_err());

        let mut config = AppConfig::default();
        config.minicpm.reconnect_min_ms = 2_000;
        config.minicpm.reconnect_max_ms = 1_000;
        assert!(config.validate().is_err());
    }

    #[test]
    fn explicit_control_socket_is_preferred() {
        let mut config = AppConfig::default();
        config.safety.control_socket = "/tmp/explicit-hello-computer.sock".to_string();

        assert_eq!(
            config.resolved_control_socket(),
            PathBuf::from("/tmp/explicit-hello-computer.sock")
        );
    }

    #[test]
    fn blank_api_key_env_names_are_ignored() {
        let minicpm = MiniCpmConfig {
            api_key_env: " \t ".to_string(),
            ..Default::default()
        };
        assert_eq!(minicpm.api_key(), None);

        let grounder = GrounderConfig {
            api_key_env: String::new(),
            ..Default::default()
        };
        assert_eq!(grounder.api_key(), None);
    }
}
