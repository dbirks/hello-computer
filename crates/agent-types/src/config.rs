//! Settings from `config.toml`, with environment variables on top.
//!
//! Keys and private URLs belong in the environment, never in a committed file.

use std::{env, fmt, path::Path};

use serde::{Deserialize, Serialize};

use crate::chat::Effort;

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("could not read {path}: {source}")]
    Read {
        path: String,
        source: std::io::Error,
    },
    #[error("invalid config: {0}")]
    Parse(#[from] toml::de::Error),
    #[error("{name} has an invalid value: {value:?}")]
    Env { name: &'static str, value: String },
}

/// A value that never shows up in logs.
#[derive(Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(transparent)]
pub struct Secret(String);

impl Secret {
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl From<String> for Secret {
    fn from(s: String) -> Self {
        Self(s)
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(if self.is_empty() {
            "<unset>"
        } else {
            "<hidden>"
        })
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub planner: PlannerConfig,
    pub decider: DeciderConfig,
    pub voice: VoiceConfig,
    pub engine: EngineConfig,
    pub recorder: RecorderConfig,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PlannerConfig {
    /// Includes the `/v1`.
    pub base_url: String,
    pub model: String,
    pub api_key: Secret,
    pub temperature: f64,
    pub top_p: f64,
    /// Left out of the request when unset.
    pub min_p: Option<f64>,
    pub effort: Effort,
    pub timeout_secs: u64,
    /// How large pictures are sent, as a share of their width and height.
    /// 1.0 (the default) sends them as they are; the client refuses values
    /// outside 0.25 to 1.0. Positions are fractions of the screen, so they
    /// mean the same at every size.
    pub image_scale: f64,
}

impl Default for PlannerConfig {
    fn default() -> Self {
        Self {
            base_url: "http://127.0.0.1:8000/v1".into(),
            model: "mistral-5-nano-95b-a7b".into(),
            api_key: Secret::default(),
            temperature: 1.0,
            top_p: 1.0,
            min_p: None,
            effort: Effort::Low,
            timeout_secs: 90,
            image_scale: 1.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DeciderKind {
    /// No separate decision model. The planner picks every action.
    #[default]
    Off,
    /// The planner model answers the decision questions.
    Chat,
    /// Valen, through `/v1/systemone`.
    Valen,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DeciderConfig {
    pub kind: DeciderKind,
    /// Includes the `/v1`.
    pub base_url: String,
    pub model: String,
    pub api_key: Secret,
    pub timeout_secs: u64,
}

impl Default for DeciderConfig {
    fn default() -> Self {
        Self {
            kind: DeciderKind::Off,
            base_url: "http://127.0.0.1:30000/v1".into(),
            model: "valen-decision-1-5-9b".into(),
            api_key: Secret::default(),
            timeout_secs: 20,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct VoiceConfig {
    pub enabled: bool,
    pub ws_url: String,
    pub api_key: Secret,
    /// Identical intents inside this window are dropped.
    pub dedup_secs: u64,
}

impl Default for VoiceConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            ws_url: "ws://127.0.0.1:8768/v1/voice-control".into(),
            api_key: Secret::default(),
            dedup_secs: 30,
        }
    }
}

/// Which policy runs the engine. `bench run --policy` overrides it per run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EnginePolicy {
    /// One planner call per step.
    #[default]
    Direct,
    /// A planner that lays out waypoints, plus a fast decider for questions.
    Split,
    /// A growing conversation that reuses earlier turns for prompt caching.
    Growing,
    /// Saved steps checked by a fast decider, with planner fallback.
    Replay,
}

impl EnginePolicy {
    /// The name the policy goes by in scorecards and on the command line.
    #[must_use]
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Direct => "direct",
            Self::Split => "split",
            Self::Growing => "growing",
            Self::Replay => "replay",
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct EngineConfig {
    /// Which policy runs: "direct", "split", "growing" or "replay".
    pub policy: EnginePolicy,
    /// Maximum number of screenshots in one growing conversation.
    pub max_images: usize,
    /// How many screenshots a growing conversation keeps when it would
    /// otherwise start afresh for the picture limit: 0 (the default) turns
    /// the option off and every request stays byte for byte as before.
    /// With 1 or more, the newest `keep_images - 1` pictures of the
    /// retained conversation stay and every older picture is replaced by
    /// the text `(screenshot removed)`, so with the picture of the new
    /// turn exactly `keep_images` are left. Only the growing policy uses
    /// it. ENGINE_KEEP_IMAGES sets this too.
    pub keep_images: usize,
    /// Hard limit on actions in one run.
    pub max_ticks: u32,
    pub max_run_secs: u64,
    /// Compact the ledger when it grows past this many tokens.
    pub ledger_compact_threshold: u32,
    /// Escalate after this many actions in a row that change nothing on screen.
    pub no_progress_limit: u32,
    /// How long to let the screen settle after an action.
    pub settle_ms: u64,
    /// When true, the direct policy refuses to run an action the planner
    /// proposes for the third time from a screen that looks like the screen
    /// an earlier copy of the action ran on. Off by default.
    pub refuse_repeats: bool,
    /// Refuse sends to a bare recipient name until it is resolved. With
    /// the option on and a `[decider]` configured, the engine also asks
    /// the decider before an Enter or Tab on an open name whether a list
    /// of suggested contacts is open; a name with no list stays open, so
    /// the next send is refused.
    pub check_recipient: bool,
    /// When true, the replay policy fits a saved recipe with a short
    /// change-only planner answer, reuses the recipe as it is when the goal
    /// did not change, and runs neutral leading steps while the call runs.
    /// Off by default.
    pub replay_fast_fit: bool,
    /// When true, the replay policy asks the decider about the next few
    /// recipe steps once when the current one fails its check, and skips
    /// ahead over plain steps to the first one that is clearly on screen.
    /// Off by default.
    pub replay_look_ahead: bool,
    /// When true, the replay policy answers the turns the recipe does not
    /// with a growing conversation instead of the plain direct policy, so
    /// the questions after the handover keep their earlier turns. The hosts
    /// build the inner policy with the same code that builds the growing
    /// policy, so every growing option applies to it as well. Off by
    /// default; with it off every request stays byte for byte as before.
    /// ENGINE_REPLAY_GROWING sets this too.
    pub replay_growing: bool,
    /// When true, the replay policy hands the picture its last recipe step
    /// was decided on to the inner policy, so the first request after the
    /// recipe shows the screen the handover happened on. Needs
    /// `replay_growing` to have an inner policy that can read it; a plain
    /// direct inner policy ignores it. ENGINE_REPLAY_HANDOVER sets this
    /// too. Off by default; with it off every request stays byte for byte
    /// as before.
    pub replay_handover: bool,
    /// When true, the engine takes one fresh picture right before a point
    /// action that did not go through the confirmation step, and skips the
    /// action when the screen moved in the meantime. Off by default.
    pub look_again: bool,
    /// When true, the direct and growing policies ask the decision model
    /// where a named target of a click, fill or hover is on the screen,
    /// and use that point when the target is clearly visible and well
    /// located. While the check runs, the answer schema of the planner
    /// requests describes `target` as the short name of the control on the
    /// screen, never a position, so the check has a name to look for. Off
    /// by default; off without a decision model. Only the direct and
    /// growing policies use it.
    pub valen_aim: bool,
    /// When true, the direct and growing policies can type at the cursor or
    /// over a selection: a "type" answer at x 0, y 0 becomes typing without
    /// a click, and a replace-fill that follows a selection types over it
    /// instead of selecting everything. The engine safety net and the extra
    /// instruction line both belong to this switch. Off by default; with it
    /// off the prompts and actions are exactly as before.
    pub type_at_cursor: bool,
    /// When true, the direct and growing policies add one sentence to the
    /// end of the "type" line of the planner instructions: typing already
    /// clicks the field, so the planner never clicks a text field first
    /// just to type in it. ENGINE_ONE_STEP_TYPING sets this too. Off by
    /// default; with it off every request is byte-for-byte as before.
    pub one_step_typing: bool,
    /// When true, the direct and growing policies replace the planner
    /// instruction line about an action that did not work with the
    /// retry-once line: do the action once more when it had no effect, a
    /// click can get lost; after a second failure try a different way; and
    /// check whether something that sends, orders or pays went through
    /// before repeating it. ENGINE_RETRY_ONCE sets this too. Off by
    /// default; with it off every request is byte-for-byte as before.
    pub retry_once: bool,
    /// The model name the senior takes the decisive turns with: a second
    /// client built from the same `[planner]` config with only the model
    /// name replaced. Empty — the default — turns the senior off, and the
    /// planner drives every turn. ENGINE_SENIOR_MODEL sets this too. Only
    /// the growing policy uses it.
    pub senior_model: String,
    /// The effort every planner request starts with, and the effort the run
    /// returns to after a one-step escalation. The hosts set it from
    /// `[planner] effort`; the engine's own default is Low, so a default
    /// config sends the same requests as before.
    pub effort: Effort,
}

impl Default for EngineConfig {
    fn default() -> Self {
        Self {
            policy: EnginePolicy::Direct,
            max_images: 8,
            keep_images: 0,
            max_ticks: 40,
            max_run_secs: 900,
            ledger_compact_threshold: 1500,
            no_progress_limit: 2,
            settle_ms: 350,
            refuse_repeats: false,
            check_recipient: false,
            replay_fast_fit: false,
            replay_look_ahead: false,
            replay_growing: false,
            replay_handover: false,
            look_again: false,
            valen_aim: false,
            type_at_cursor: false,
            one_step_typing: false,
            retry_once: false,
            senior_model: String::new(),
            effort: Effort::Low,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RecorderConfig {
    pub dir: String,
    pub save_frames: bool,
}

impl Default for RecorderConfig {
    fn default() -> Self {
        Self {
            dir: "runs".into(),
            save_frames: true,
        }
    }
}

impl Config {
    /// Reads `path` if it exists, then applies environment variables.
    ///
    /// # Errors
    /// Fails when the file can't be read or parsed, or a variable has a bad value.
    pub fn load(path: &Path) -> Result<Self, ConfigError> {
        let mut config = match std::fs::read_to_string(path) {
            Ok(text) => toml::from_str(&text)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Self::default(),
            Err(source) => {
                return Err(ConfigError::Read {
                    path: path.display().to_string(),
                    source,
                });
            }
        };
        config.apply_env(|name| env::var(name).ok())?;
        Ok(config)
    }

    fn apply_env(
        &mut self,
        get: impl Fn(&'static str) -> Option<String>,
    ) -> Result<(), ConfigError> {
        let set = |name, target: &mut String| {
            if let Some(v) = get(name) {
                *target = v;
            }
        };
        set("PLANNER_BASE_URL", &mut self.planner.base_url);
        set("PLANNER_MODEL", &mut self.planner.model);
        set("VALEN_BASE_URL", &mut self.decider.base_url);
        set("VALEN_MODEL", &mut self.decider.model);
        set("VOICE_WS_URL", &mut self.voice.ws_url);
        set("RUNS_DIR", &mut self.recorder.dir);
        for (name, target) in [
            ("PLANNER_API_KEY", &mut self.planner.api_key),
            ("VALEN_API_KEY", &mut self.decider.api_key),
            ("VOICE_API_KEY", &mut self.voice.api_key),
        ] {
            if let Some(v) = get(name) {
                *target = v.into();
            }
        }
        if let Some(value) = get("DECIDER_KIND") {
            self.decider.kind = match value.as_str() {
                "off" => DeciderKind::Off,
                "chat" => DeciderKind::Chat,
                "valen" => DeciderKind::Valen,
                _ => {
                    return Err(ConfigError::Env {
                        name: "DECIDER_KIND",
                        value,
                    });
                }
            };
        }
        if let Some(value) = get("ENGINE_POLICY") {
            self.engine.policy = match value.as_str() {
                "direct" => EnginePolicy::Direct,
                "split" => EnginePolicy::Split,
                "growing" => EnginePolicy::Growing,
                "replay" => EnginePolicy::Replay,
                _ => {
                    return Err(ConfigError::Env {
                        name: "ENGINE_POLICY",
                        value,
                    });
                }
            };
        }
        if let Some(value) = get("ENGINE_VALEN_AIM") {
            self.engine.valen_aim = value.parse().map_err(|_| ConfigError::Env {
                name: "ENGINE_VALEN_AIM",
                value,
            })?;
        }
        if let Some(value) = get("ENGINE_TYPE_AT_CURSOR") {
            self.engine.type_at_cursor = value.parse().map_err(|_| ConfigError::Env {
                name: "ENGINE_TYPE_AT_CURSOR",
                value,
            })?;
        }
        if let Some(value) = get("ENGINE_ONE_STEP_TYPING") {
            self.engine.one_step_typing = value.parse().map_err(|_| ConfigError::Env {
                name: "ENGINE_ONE_STEP_TYPING",
                value,
            })?;
        }
        if let Some(value) = get("ENGINE_RETRY_ONCE") {
            self.engine.retry_once = value.parse().map_err(|_| ConfigError::Env {
                name: "ENGINE_RETRY_ONCE",
                value,
            })?;
        }
        set("ENGINE_SENIOR_MODEL", &mut self.engine.senior_model);
        if let Some(value) = get("ENGINE_REFUSE_REPEATS") {
            self.engine.refuse_repeats = value.parse().map_err(|_| ConfigError::Env {
                name: "ENGINE_REFUSE_REPEATS",
                value,
            })?;
        }
        if let Some(value) = get("ENGINE_CHECK_RECIPIENT") {
            self.engine.check_recipient = match value.as_str() {
                "true" => true,
                "false" => false,
                _ => {
                    return Err(ConfigError::Env {
                        name: "ENGINE_CHECK_RECIPIENT",
                        value,
                    });
                }
            };
        }
        if let Some(value) = get("ENGINE_REPLAY_FAST_FIT") {
            self.engine.replay_fast_fit = value.parse().map_err(|_| ConfigError::Env {
                name: "ENGINE_REPLAY_FAST_FIT",
                value,
            })?;
        }
        if let Some(value) = get("ENGINE_REPLAY_LOOK_AHEAD") {
            self.engine.replay_look_ahead = value.parse().map_err(|_| ConfigError::Env {
                name: "ENGINE_REPLAY_LOOK_AHEAD",
                value,
            })?;
        }
        if let Some(value) = get("ENGINE_REPLAY_GROWING") {
            self.engine.replay_growing = value.parse().map_err(|_| ConfigError::Env {
                name: "ENGINE_REPLAY_GROWING",
                value,
            })?;
        }
        if let Some(value) = get("ENGINE_REPLAY_HANDOVER") {
            self.engine.replay_handover = value.parse().map_err(|_| ConfigError::Env {
                name: "ENGINE_REPLAY_HANDOVER",
                value,
            })?;
        }
        if let Some(value) = get("ENGINE_LOOK_AGAIN") {
            self.engine.look_again = value.parse().map_err(|_| ConfigError::Env {
                name: "ENGINE_LOOK_AGAIN",
                value,
            })?;
        }
        if let Some(value) = get("PLANNER_IMAGE_SCALE") {
            self.planner.image_scale = value.parse().map_err(|_| ConfigError::Env {
                name: "PLANNER_IMAGE_SCALE",
                value,
            })?;
        }
        if let Some(value) = get("ENGINE_MAX_IMAGES") {
            self.engine.max_images = value.parse().map_err(|_| ConfigError::Env {
                name: "ENGINE_MAX_IMAGES",
                value,
            })?;
        }
        if let Some(value) = get("ENGINE_KEEP_IMAGES") {
            self.engine.keep_images = value.parse().map_err(|_| ConfigError::Env {
                name: "ENGINE_KEEP_IMAGES",
                value,
            })?;
        }
        if let Some(value) = get("VOICE_ENABLED") {
            self.voice.enabled = value.parse().map_err(|_| ConfigError::Env {
                name: "VOICE_ENABLED",
                value,
            })?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn example_file_matches_the_defaults() {
        let text = include_str!("../../../config.example.toml");
        let config: Config = toml::from_str(text).unwrap();
        assert_eq!(format!("{config:?}"), format!("{:?}", Config::default()));
    }

    #[test]
    fn environment_wins_over_the_file() {
        let mut config: Config = toml::from_str("[planner]\nmodel = 'from-file'").unwrap();
        config
            .apply_env(|name| match name {
                "PLANNER_MODEL" => Some("from-env".into()),
                "DECIDER_KIND" => Some("valen".into()),
                "ENGINE_POLICY" => Some("split".into()),
                "ENGINE_REFUSE_REPEATS" => Some("true".into()),
                "ENGINE_REPLAY_FAST_FIT" => Some("true".into()),
                "ENGINE_REPLAY_LOOK_AHEAD" => Some("true".into()),
                "ENGINE_REPLAY_GROWING" => Some("true".into()),
                "ENGINE_REPLAY_HANDOVER" => Some("true".into()),
                "ENGINE_LOOK_AGAIN" => Some("true".into()),
                "ENGINE_TYPE_AT_CURSOR" => Some("true".into()),
                "ENGINE_ONE_STEP_TYPING" => Some("true".into()),
                "ENGINE_RETRY_ONCE" => Some("true".into()),
                "ENGINE_KEEP_IMAGES" => Some("3".into()),
                _ => None,
            })
            .unwrap();
        assert_eq!(config.planner.model, "from-env");
        assert_eq!(config.decider.kind, DeciderKind::Valen);
        assert_eq!(config.engine.policy, EnginePolicy::Split);
        assert!(config.engine.refuse_repeats);
        assert!(config.engine.replay_fast_fit);
        assert!(config.engine.replay_look_ahead);
        assert!(config.engine.replay_growing);
        assert!(config.engine.replay_handover);
        assert!(config.engine.look_again);
        assert!(config.engine.type_at_cursor);
        assert!(config.engine.one_step_typing);
        assert!(config.engine.retry_once);
        assert_eq!(config.engine.keep_images, 3);
    }

    #[test]
    fn a_bad_replay_fast_fit_env_value_fails_with_the_name() {
        let mut config = Config::default();
        let error = config
            .apply_env(|name| (name == "ENGINE_REPLAY_FAST_FIT").then(|| "maybe".to_owned()))
            .unwrap_err();
        assert!(
            format!("{error}").contains("ENGINE_REPLAY_FAST_FIT"),
            "{error}"
        );
    }

    #[test]
    fn replay_fast_fit_defaults_to_off_and_parses() {
        let default: EngineConfig = toml::from_str("").unwrap();
        assert!(!default.replay_fast_fit);
        let on: EngineConfig = toml::from_str("replay_fast_fit = true").unwrap();
        assert!(on.replay_fast_fit);
    }

    #[test]
    fn replay_look_ahead_defaults_to_off_and_parses() {
        let default: EngineConfig = toml::from_str("").unwrap();
        assert!(!default.replay_look_ahead);
        let on: EngineConfig = toml::from_str("replay_look_ahead = true").unwrap();
        assert!(on.replay_look_ahead);
    }

    #[test]
    fn a_bad_replay_look_ahead_env_value_fails_with_the_name() {
        let mut config = Config::default();
        let error = config
            .apply_env(|name| (name == "ENGINE_REPLAY_LOOK_AHEAD").then(|| "maybe".to_owned()))
            .unwrap_err();
        assert!(
            format!("{error}").contains("ENGINE_REPLAY_LOOK_AHEAD"),
            "{error}"
        );
    }

    #[test]
    fn replay_growing_defaults_to_off_and_parses() {
        let default: EngineConfig = toml::from_str("").unwrap();
        assert!(!default.replay_growing);
        let on: EngineConfig = toml::from_str("replay_growing = true").unwrap();
        assert!(on.replay_growing);
    }

    #[test]
    fn replay_growing_env_overrides_and_rejects_other_values() {
        let mut config = Config::default();
        config
            .apply_env(|name| (name == "ENGINE_REPLAY_GROWING").then(|| "true".to_owned()))
            .unwrap();
        assert!(config.engine.replay_growing);
        let error = Config::default()
            .apply_env(|name| (name == "ENGINE_REPLAY_GROWING").then(|| "maybe".to_owned()))
            .unwrap_err();
        assert!(
            format!("{error}").contains("ENGINE_REPLAY_GROWING"),
            "{error}"
        );
    }

    #[test]
    fn replay_handover_defaults_to_off_and_parses() {
        let default: EngineConfig = toml::from_str("").unwrap();
        assert!(!default.replay_handover);
        let on: EngineConfig = toml::from_str("replay_handover = true").unwrap();
        assert!(on.replay_handover);
    }

    #[test]
    fn replay_handover_env_overrides_and_rejects_other_values() {
        let mut config = Config::default();
        config
            .apply_env(|name| (name == "ENGINE_REPLAY_HANDOVER").then(|| "true".to_owned()))
            .unwrap();
        assert!(config.engine.replay_handover);
        let error = Config::default()
            .apply_env(|name| (name == "ENGINE_REPLAY_HANDOVER").then(|| "maybe".to_owned()))
            .unwrap_err();
        assert!(
            format!("{error}").contains("ENGINE_REPLAY_HANDOVER"),
            "{error}"
        );
    }

    #[test]
    fn valen_aim_defaults_to_off_and_parses() {
        let default: EngineConfig = toml::from_str("").unwrap();
        assert!(!default.valen_aim);
        let on: EngineConfig = toml::from_str("valen_aim = true").unwrap();
        assert!(on.valen_aim);
    }

    #[test]
    fn valen_aim_env_overrides_and_rejects_other_values() {
        let mut config = Config::default();
        config
            .apply_env(|name| (name == "ENGINE_VALEN_AIM").then(|| "true".to_owned()))
            .unwrap();
        assert!(config.engine.valen_aim);
        let error = Config::default()
            .apply_env(|name| (name == "ENGINE_VALEN_AIM").then(|| "maybe".to_owned()))
            .unwrap_err();
        assert!(format!("{error}").contains("ENGINE_VALEN_AIM"), "{error}");
    }

    #[test]
    fn type_at_cursor_defaults_to_off_and_parses() {
        let default: EngineConfig = toml::from_str("").unwrap();
        assert!(!default.type_at_cursor);
        let on: EngineConfig = toml::from_str("type_at_cursor = true").unwrap();
        assert!(on.type_at_cursor);
    }

    #[test]
    fn type_at_cursor_env_overrides_and_rejects_other_values() {
        let mut config = Config::default();
        config
            .apply_env(|name| (name == "ENGINE_TYPE_AT_CURSOR").then(|| "true".to_owned()))
            .unwrap();
        assert!(config.engine.type_at_cursor);
        let error = Config::default()
            .apply_env(|name| (name == "ENGINE_TYPE_AT_CURSOR").then(|| "maybe".to_owned()))
            .unwrap_err();
        assert!(
            format!("{error}").contains("ENGINE_TYPE_AT_CURSOR"),
            "{error}"
        );
    }

    #[test]
    fn one_step_typing_defaults_to_off_and_parses() {
        let default: EngineConfig = toml::from_str("").unwrap();
        assert!(!default.one_step_typing);
        let on: EngineConfig = toml::from_str("one_step_typing = true").unwrap();
        assert!(on.one_step_typing);
    }

    #[test]
    fn one_step_typing_env_overrides_and_rejects_other_values() {
        let mut config = Config::default();
        config
            .apply_env(|name| (name == "ENGINE_ONE_STEP_TYPING").then(|| "true".to_owned()))
            .unwrap();
        assert!(config.engine.one_step_typing);
        let error = Config::default()
            .apply_env(|name| (name == "ENGINE_ONE_STEP_TYPING").then(|| "maybe".to_owned()))
            .unwrap_err();
        assert!(
            format!("{error}").contains("ENGINE_ONE_STEP_TYPING"),
            "{error}"
        );
    }

    #[test]
    fn retry_once_defaults_to_off_and_parses() {
        let default: EngineConfig = toml::from_str("").unwrap();
        assert!(!default.retry_once);
        let on: EngineConfig = toml::from_str("retry_once = true").unwrap();
        assert!(on.retry_once);
    }

    #[test]
    fn retry_once_env_overrides_and_rejects_other_values() {
        let mut config = Config::default();
        config
            .apply_env(|name| (name == "ENGINE_RETRY_ONCE").then(|| "true".to_owned()))
            .unwrap();
        assert!(config.engine.retry_once);
        let error = Config::default()
            .apply_env(|name| (name == "ENGINE_RETRY_ONCE").then(|| "maybe".to_owned()))
            .unwrap_err();
        assert!(format!("{error}").contains("ENGINE_RETRY_ONCE"), "{error}");
    }

    #[test]
    fn keep_images_defaults_to_zero_and_parses() {
        let default: EngineConfig = toml::from_str("").unwrap();
        assert_eq!(default.keep_images, 0);
        let on: EngineConfig = toml::from_str("keep_images = 2").unwrap();
        assert_eq!(on.keep_images, 2);
        assert_eq!(Config::default().engine.keep_images, 0);
    }

    #[test]
    fn image_scale_defaults_to_full_size_and_the_env_overrides_it() {
        assert_eq!(Config::default().planner.image_scale, 1.0);
        let env = |value: &'static str| {
            let mut config = Config::default();
            config
                .apply_env(|name| (name == "PLANNER_IMAGE_SCALE").then(|| value.to_owned()))
                .map(|()| config.planner.image_scale)
        };
        assert_eq!(env("0.5").unwrap(), 0.5);
        assert!(env("half").is_err());
    }

    #[test]
    fn keep_images_env_overrides_and_rejects_other_values() {
        let mut config = Config::default();
        config
            .apply_env(|name| (name == "ENGINE_KEEP_IMAGES").then(|| "4".to_owned()))
            .unwrap();
        assert_eq!(config.engine.keep_images, 4);
        let error = Config::default()
            .apply_env(|name| (name == "ENGINE_KEEP_IMAGES").then(|| "many".to_owned()))
            .unwrap_err();
        assert!(format!("{error}").contains("ENGINE_KEEP_IMAGES"), "{error}");
    }

    #[test]
    fn senior_model_defaults_to_empty_and_parses() {
        let default: EngineConfig = toml::from_str("").unwrap();
        assert!(default.senior_model.is_empty());
        let named: EngineConfig = toml::from_str("senior_model = 'big-slow-model'").unwrap();
        assert_eq!(named.senior_model, "big-slow-model");
    }

    #[test]
    fn senior_model_env_overrides_the_file() {
        let mut config: Config = toml::from_str("[engine]\nsenior_model = 'from-file'").unwrap();
        config
            .apply_env(|name| (name == "ENGINE_SENIOR_MODEL").then(|| "from-env".to_owned()))
            .unwrap();
        assert_eq!(config.engine.senior_model, "from-env");
        // Without the variable, the default stays: empty, senior off.
        let mut plain = Config::default();
        plain.apply_env(|_name| None).unwrap();
        assert!(plain.engine.senior_model.is_empty());
    }

    #[test]
    fn a_bad_refuse_repeats_env_value_fails_with_the_name() {
        let mut config = Config::default();
        let error = config
            .apply_env(|name| (name == "ENGINE_REFUSE_REPEATS").then(|| "maybe".to_owned()))
            .unwrap_err();
        assert!(
            format!("{error}").contains("ENGINE_REFUSE_REPEATS"),
            "{error}"
        );
    }

    #[test]
    fn refuse_repeats_defaults_to_off_and_parses() {
        let default: EngineConfig = toml::from_str("").unwrap();
        assert!(!default.refuse_repeats);
        let on: EngineConfig = toml::from_str("refuse_repeats = true").unwrap();
        assert!(on.refuse_repeats);
    }

    #[test]
    fn engine_check_recipient_env_overrides_and_rejects_other_values() {
        let mut config = Config::default();
        assert!(!config.engine.check_recipient);
        config
            .apply_env(|name| match name {
                "ENGINE_CHECK_RECIPIENT" => Some("true".into()),
                _ => None,
            })
            .unwrap();
        assert!(config.engine.check_recipient);
        config
            .apply_env(|name| match name {
                "ENGINE_CHECK_RECIPIENT" => Some("false".into()),
                _ => None,
            })
            .unwrap();
        assert!(!config.engine.check_recipient);
        let result = Config::default().apply_env(|n| match n {
            "ENGINE_CHECK_RECIPIENT" => Some("yes".into()),
            _ => None,
        });
        assert!(result.is_err());
    }

    #[test]
    fn look_again_defaults_to_off_and_parses() {
        let default: EngineConfig = toml::from_str("").unwrap();
        assert!(!default.look_again);
        let on: EngineConfig = toml::from_str("look_again = true").unwrap();
        assert!(on.look_again);
    }

    #[test]
    fn a_bad_look_again_env_value_fails_with_the_name() {
        let mut config = Config::default();
        let error = config
            .apply_env(|name| (name == "ENGINE_LOOK_AGAIN").then(|| "maybe".to_owned()))
            .unwrap_err();
        assert!(format!("{error}").contains("ENGINE_LOOK_AGAIN"), "{error}");
    }

    #[test]
    fn engine_policy_names_match_the_config_file() {
        assert_eq!(EnginePolicy::Direct.as_str(), "direct");
        assert_eq!(EnginePolicy::Split.as_str(), "split");
        assert_eq!(EnginePolicy::Growing.as_str(), "growing");
        assert_eq!(EnginePolicy::Replay.as_str(), "replay");
        let cfg: EngineConfig = toml::from_str("policy = 'split'").unwrap();
        assert_eq!(cfg.policy, EnginePolicy::Split);
        let growing: EngineConfig = toml::from_str("policy = 'growing'").unwrap();
        assert_eq!(growing.policy, EnginePolicy::Growing);
        assert_eq!(growing.max_images, 8);
        let replay: EngineConfig = toml::from_str("policy = 'replay'").unwrap();
        assert_eq!(replay.policy, EnginePolicy::Replay);
        let default: EngineConfig = toml::from_str("").unwrap();
        assert_eq!(default.policy, EnginePolicy::Direct);
        assert_eq!(default.max_images, 8);
        // A dropped policy is rejected like any other unknown one.
        assert!(toml::from_str::<EngineConfig>("policy = 'loops'").is_err());
    }

    #[test]
    fn bad_values_and_unknown_keys_are_errors() {
        assert!(toml::from_str::<Config>("[planner]\nmodle = 'typo'").is_err());
        assert!(toml::from_str::<Config>("[engine]\npolicy = 'hybrid'").is_err());
        let result = Config::default().apply_env(|n| match n {
            "DECIDER_KIND" => Some("fast".into()),
            "ENGINE_POLICY" => Some("hybrid".into()),
            _ => None,
        });
        assert!(result.is_err());
    }

    #[test]
    fn secrets_are_hidden_in_debug_output() {
        let secret = Secret::from("hunter2".to_owned());
        assert!(!format!("{secret:?}").contains("hunter2"));
    }
}
