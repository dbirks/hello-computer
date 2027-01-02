//! Unified internal event & command bus connecting Voice, SkyCUA Loop,
//! Safety Watcher, and the 3 Tauri v2 windows (`pill`, `overlay`, `debug`).

use serde::{Deserialize, Serialize};
use tokio::sync::{broadcast, mpsc};

use super::skycua::{AtomicAction, RouteName, RoutingState, SkyCuaMode};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AppCommand {
    StartTask {
        goal: String,
        mode: Option<SkyCuaMode>,
    },
    UpdateGoal {
        goal: String,
    },
    SetMode {
        mode: SkyCuaMode,
    },
    Pause,
    Resume,
    Stop,
    ConfirmDecision {
        approved: bool,
    },
    SetWatchOnly {
        enabled: bool,
    },
    ToggleVoiceLive {
        enabled: bool,
    },
    ToggleTts {
        enabled: bool,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AppEvent {
    EpisodeStateChanged {
        episode_id: Option<String>,
        state: String, // idle | fast_acting | slow_thinking | confirm_required | paused_takeover | completed | error
        mode: SkyCuaMode,
        detail: Option<String>,
    },
    StepTelemetry {
        episode_id: String,
        step: u32,
        route: RouteName,
        rtt_ms: u64,
        diff_ratio: f32,
        routing: RoutingState,
        short_plan: Option<String>,
        actions: Vec<AtomicAction>,
    },
    OverlayAction {
        from_x: Option<f32>,
        from_y: Option<f32>,
        action: AtomicAction,
        route: RouteName,
        watch_only: bool,
    },
    OverlayClear,
    TakeoverDetected {
        reason: String,
        delta_px: f32,
    },
    SafetyConfirmRequested {
        reason: String,
        action_summary: String,
        timeout_secs: u64,
    },
    VoiceEvent {
        kind: String, // listening | speaking | transcript | tool_call | barge_in
        text: Option<String>,
    },
}

#[derive(Clone)]
pub struct EventBus {
    pub events_tx: broadcast::Sender<AppEvent>,
    pub cmds_tx: mpsc::Sender<AppCommand>,
}

impl EventBus {
    pub fn new() -> (Self, mpsc::Receiver<AppCommand>) {
        let (events_tx, _) = broadcast::channel(256);
        let (cmds_tx, cmds_rx) = mpsc::channel(64);
        (Self { events_tx, cmds_tx }, cmds_rx)
    }

    pub fn emit(&self, event: AppEvent) {
        let _ = self.events_tx.send(event);
    }

    pub fn subscribe(&self) -> broadcast::Receiver<AppEvent> {
        self.events_tx.subscribe()
    }
}
