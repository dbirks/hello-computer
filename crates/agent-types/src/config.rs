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
    /// A planner contract that a fast decider executes in short stretches.
    Delegate,
    /// Small planner-selected loops checked one action at a time.
    Loops,
    /// Direct's answer plus queued steps for the same screen and an
    /// announced end checked by the decision model.
    Ahead,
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
            Self::Delegate => "delegate",
            Self::Loops => "loops",
            Self::Ahead => "ahead",
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct EngineConfig {
    /// Which policy runs: "direct", "split", "growing", "replay", "delegate",
    /// "loops" or "ahead".
    pub policy: EnginePolicy,
    /// Maximum number of screenshots in one growing conversation.
    pub max_images: usize,
    /// Hard limit on actions in one run.
    pub max_ticks: u32,
    pub max_run_secs: u64,
    /// Compact the ledger when it grows past this many tokens.
    pub ledger_compact_threshold: u32,
    /// Escalate after this many actions in a row that change nothing on screen.
    pub no_progress_limit: u32,
    /// How long to let the screen settle after an action.
    pub settle_ms: u64,
    /// When true, the settle wait after an action takes its first picture
    /// 80 ms after the action and one every 70 ms, and ends early once the
    /// screen has changed and three pictures in a row agree. A `wait`, an
    /// Enter press and a fill that submits always take the full loop, since
    /// a page load often stands still first. Off by default; with the option
    /// off the captures happen exactly as they do without it.
    pub short_wait: bool,
    /// When true, the engine takes a first picture `head_start_ms` after an
    /// action and starts the planner call for the next turn on it, while
    /// the screen keeps settling. The answer is kept only when the settled
    /// screen agrees with the early one; anything else drops the call. Off
    /// by default; only the direct policy takes part.
    pub head_start: bool,
    /// How long after an action the early picture is taken, in milliseconds.
    pub head_start_ms: u64,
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
    /// When true, the engine takes one fresh picture right before a point
    /// action that did not go through the confirmation step, and skips the
    /// action when the screen moved in the meantime. Off by default.
    pub look_again: bool,
    /// When true, the ahead policy runs up to three further steps queued in
    /// one planner answer without a planner call between them, after code
    /// checks each step against the screen. Only the ahead policy uses it.
    pub ahead_steps: bool,
    /// When true, the ahead policy announces the end in its answer and
    /// checks it with the decision model before ending the run. Part B is
    /// off without a decision model. Only the ahead policy uses it.
    pub ahead_end: bool,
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
    /// When true, the growing policy can carry a recorded recipe as a hint:
    /// the first message of the conversation gets one paragraph with the
    /// steps an earlier run of the task used, and the planner still decides
    /// every step. The bench wires it from `--recipes DIR`; a scenario
    /// without a recipe runs as plain growing. Off by default; with it off
    /// every request is byte-for-byte as before. Only the growing policy
    /// uses it.
    pub recipe_hint: bool,
    /// When true, the growing policy asks once more before a run ends as
    /// done on a goal with several parts: the done answer is not returned
    /// yet, and the policy appends the planner's answer and one user
    /// message to the conversation and asks again, up to two times per run.
    /// The second answer counts: a done ends the run, any other step
    /// carries on. Off by default; with it off every request is
    /// byte-for-byte as before. Only the growing policy uses it.
    pub check_done: bool,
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
            max_ticks: 40,
            max_run_secs: 300,
            ledger_compact_threshold: 1500,
            no_progress_limit: 2,
            settle_ms: 350,
            short_wait: false,
            head_start: false,
            head_start_ms: 120,
            refuse_repeats: false,
            check_recipient: false,
            replay_fast_fit: false,
            replay_look_ahead: false,
            look_again: false,
            ahead_steps: true,
            ahead_end: true,
            valen_aim: false,
            type_at_cursor: false,
            one_step_typing: false,
            recipe_hint: false,
            check_done: false,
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
                "delegate" => EnginePolicy::Delegate,
                "loops" => EnginePolicy::Loops,
                "ahead" => EnginePolicy::Ahead,
                _ => {
                    return Err(ConfigError::Env {
                        name: "ENGINE_POLICY",
                        value,
                    });
                }
            };
        }
        if let Some(value) = get("ENGINE_AHEAD_STEPS") {
            self.engine.ahead_steps = value.parse().map_err(|_| ConfigError::Env {
                name: "ENGINE_AHEAD_STEPS",
                value,
            })?;
        }
        if let Some(value) = get("ENGINE_AHEAD_END") {
            self.engine.ahead_end = value.parse().map_err(|_| ConfigError::Env {
                name: "ENGINE_AHEAD_END",
                value,
            })?;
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
        if let Some(value) = get("ENGINE_RECIPE_HINT") {
            self.engine.recipe_hint = value.parse().map_err(|_| ConfigError::Env {
                name: "ENGINE_RECIPE_HINT",
                value,
            })?;
        }
        if let Some(value) = get("ENGINE_CHECK_DONE") {
            self.engine.check_done = value.parse().map_err(|_| ConfigError::Env {
                name: "ENGINE_CHECK_DONE",
                value,
            })?;
        }
        set("ENGINE_SENIOR_MODEL", &mut self.engine.senior_model);
        if let Some(value) = get("ENGINE_HEAD_START") {
            self.engine.head_start = match value.as_str() {
                "true" => true,
                "false" => false,
                _ => {
                    return Err(ConfigError::Env {
                        name: "ENGINE_HEAD_START",
                        value,
                    });
                }
            };
        }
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
        if let Some(value) = get("ENGINE_LOOK_AGAIN") {
            self.engine.look_again = value.parse().map_err(|_| ConfigError::Env {
                name: "ENGINE_LOOK_AGAIN",
                value,
            })?;
        }
        if let Some(value) = get("ENGINE_SHORT_WAIT") {
            self.engine.short_wait = value.parse().map_err(|_| ConfigError::Env {
                name: "ENGINE_SHORT_WAIT",
                value,
            })?;
        }
        if let Some(value) = get("ENGINE_MAX_IMAGES") {
            self.engine.max_images = value.parse().map_err(|_| ConfigError::Env {
                name: "ENGINE_MAX_IMAGES",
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
                "ENGINE_LOOK_AGAIN" => Some("true".into()),
                "ENGINE_TYPE_AT_CURSOR" => Some("true".into()),
                "ENGINE_ONE_STEP_TYPING" => Some("true".into()),
                _ => None,
            })
            .unwrap();
        assert_eq!(config.planner.model, "from-env");
        assert_eq!(config.decider.kind, DeciderKind::Valen);
        assert_eq!(config.engine.policy, EnginePolicy::Split);
        assert!(config.engine.refuse_repeats);
        assert!(config.engine.replay_fast_fit);
        assert!(config.engine.replay_look_ahead);
        assert!(config.engine.look_again);
        assert!(config.engine.type_at_cursor);
        assert!(config.engine.one_step_typing);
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
    fn the_ahead_switches_default_to_on_and_parse() {
        let default: EngineConfig = toml::from_str("").unwrap();
        assert!(default.ahead_steps);
        assert!(default.ahead_end);
        let off: EngineConfig = toml::from_str("ahead_steps = false\nahead_end = false").unwrap();
        assert!(!off.ahead_steps);
        assert!(!off.ahead_end);
    }

    #[test]
    fn the_ahead_switch_envs_override_and_reject_other_values() {
        let mut config = Config::default();
        config
            .apply_env(|name| match name {
                "ENGINE_AHEAD_STEPS" => Some("false".into()),
                "ENGINE_AHEAD_END" => Some("false".into()),
                _ => None,
            })
            .unwrap();
        assert!(!config.engine.ahead_steps);
        assert!(!config.engine.ahead_end);
        let result = Config::default()
            .apply_env(|n| (n == "ENGINE_AHEAD_STEPS").then(|| "maybe".to_owned()));
        assert!(result.is_err());
        let result =
            Config::default().apply_env(|n| (n == "ENGINE_AHEAD_END").then(|| "1".to_owned()));
        assert!(result.is_err());
        let mut config = Config::default();
        config
            .apply_env(|name| (name == "ENGINE_POLICY").then(|| "ahead".to_owned()))
            .unwrap();
        assert_eq!(config.engine.policy, EnginePolicy::Ahead);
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
    fn recipe_hint_defaults_to_off_and_parses() {
        let default: EngineConfig = toml::from_str("").unwrap();
        assert!(!default.recipe_hint);
        let on: EngineConfig = toml::from_str("recipe_hint = true").unwrap();
        assert!(on.recipe_hint);
    }

    #[test]
    fn recipe_hint_env_overrides_and_rejects_other_values() {
        let mut config = Config::default();
        config
            .apply_env(|name| (name == "ENGINE_RECIPE_HINT").then(|| "true".to_owned()))
            .unwrap();
        assert!(config.engine.recipe_hint);
        let error = Config::default()
            .apply_env(|name| (name == "ENGINE_RECIPE_HINT").then(|| "maybe".to_owned()))
            .unwrap_err();
        assert!(format!("{error}").contains("ENGINE_RECIPE_HINT"), "{error}");
    }

    #[test]
    fn check_done_defaults_to_off_and_parses() {
        let default: EngineConfig = toml::from_str("").unwrap();
        assert!(!default.check_done);
        let on: EngineConfig = toml::from_str("check_done = true").unwrap();
        assert!(on.check_done);
    }

    #[test]
    fn check_done_env_overrides_and_rejects_other_values() {
        let mut config = Config::default();
        config
            .apply_env(|name| (name == "ENGINE_CHECK_DONE").then(|| "true".to_owned()))
            .unwrap();
        assert!(config.engine.check_done);
        let error = Config::default()
            .apply_env(|name| (name == "ENGINE_CHECK_DONE").then(|| "maybe".to_owned()))
            .unwrap_err();
        assert!(format!("{error}").contains("ENGINE_CHECK_DONE"), "{error}");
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
    fn head_start_defaults_to_off_and_parses() {
        let default: EngineConfig = toml::from_str("").unwrap();
        assert!(!default.head_start);
        assert_eq!(default.head_start_ms, 120);
        let on: EngineConfig = toml::from_str("head_start = true\nhead_start_ms = 200").unwrap();
        assert!(on.head_start);
        assert_eq!(on.head_start_ms, 200);
    }

    #[test]
    fn head_start_env_reads_the_way_engine_policy_does() {
        let mut config = Config::default();
        config
            .apply_env(|name| (name == "ENGINE_HEAD_START").then(|| "true".to_owned()))
            .unwrap();
        assert!(config.engine.head_start);
        let mut config = Config::default();
        config
            .apply_env(|name| (name == "ENGINE_HEAD_START").then(|| "false".to_owned()))
            .unwrap();
        assert!(!config.engine.head_start);
        let error = Config::default()
            .apply_env(|name| (name == "ENGINE_HEAD_START").then(|| "maybe".to_owned()))
            .unwrap_err();
        assert!(format!("{error}").contains("ENGINE_HEAD_START"), "{error}");
    }

    #[test]
    fn look_again_defaults_to_off_and_parses() {
        let default: EngineConfig = toml::from_str("").unwrap();
        assert!(!default.look_again);
        let on: EngineConfig = toml::from_str("look_again = true").unwrap();
        assert!(on.look_again);
    }

    #[test]
    fn short_wait_defaults_to_off_and_parses() {
        let default: EngineConfig = toml::from_str("").unwrap();
        assert!(!default.short_wait);
        let on: EngineConfig = toml::from_str("short_wait = true").unwrap();
        assert!(on.short_wait);
    }

    #[test]
    fn short_wait_env_overrides_and_rejects_other_values() {
        let mut config = Config::default();
        config
            .apply_env(|name| (name == "ENGINE_SHORT_WAIT").then(|| "true".to_owned()))
            .unwrap();
        assert!(config.engine.short_wait);
        let error = Config::default()
            .apply_env(|name| (name == "ENGINE_SHORT_WAIT").then(|| "maybe".to_owned()))
            .unwrap_err();
        assert!(format!("{error}").contains("ENGINE_SHORT_WAIT"), "{error}");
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
        assert_eq!(EnginePolicy::Loops.as_str(), "loops");
        assert_eq!(EnginePolicy::Ahead.as_str(), "ahead");
        let ahead: EngineConfig = toml::from_str("policy = 'ahead'").unwrap();
        assert_eq!(ahead.policy, EnginePolicy::Ahead);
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
