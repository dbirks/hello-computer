// Mirrors crates/hello-core/src/core/bus.rs and crates/hello-core/src/core/skycua.rs
// (serde rename_all = "snake_case", internally tagged on "type").

export type SkyCuaMode = "skycua_fast" | "skycua_dual" | "native_think" | "native_no_think";

export type RouteName = "fast" | "native";

export type EpisodeState =
  | "idle"
  | "fast_acting"
  | "slow_thinking"
  | "confirm_required"
  | "paused_takeover"
  | "completed"
  | "error";

export interface AtomicAction {
  kind: string;
  point?: [number, number] | null;
  end_point?: [number, number] | null;
  text?: string | null;
  key?: string | null;
  keys?: string[];
  direction?: string | null;
  amount?: number | null;
  repeat?: number;
  duration_ms?: number | null;
  enter?: boolean;
  clear?: boolean;
  select?: boolean;
  app?: string | null;
  url?: string | null;
  index?: number | null;
  button?: string | null;
  raw_args?: Record<string, unknown>;
}

export interface RoutingState {
  escalations_used: number;
  sticky_remaining: number;
  stall_detected: boolean;
  stall_count: number;
  repeat_action_count: number;
  same_frame_count: number;
  verify_before_finish: boolean;
  max_slow_steps_per_ep?: number;
}

export type AppEvent =
  | {
      type: "episode_state_changed";
      episode_id: string | null;
      state: EpisodeState | string;
      mode: SkyCuaMode;
      detail?: string | null;
    }
  | {
      type: "step_telemetry";
      episode_id: string;
      step: number;
      route: RouteName;
      rtt_ms: number;
      diff_ratio: number;
      routing: RoutingState;
      short_plan?: string | null;
      actions: AtomicAction[];
    }
  | {
      type: "overlay_action";
      from_x?: number | null;
      from_y?: number | null;
      action: AtomicAction;
      route: RouteName;
      watch_only: boolean;
    }
  | { type: "overlay_clear" }
  | { type: "takeover_detected"; reason: string; delta_px: number }
  | {
      type: "safety_confirm_requested";
      reason: string;
      action_summary: string;
      timeout_secs: number;
    }
  | {
      type: "voice_event";
      kind: "listening" | "speaking" | "transcript" | "tool_call" | "barge_in" | string;
      text?: string | null;
    };

export type AppCommand =
  | { type: "start_task"; goal: string; mode?: SkyCuaMode | null }
  | { type: "update_goal"; goal: string }
  | { type: "set_mode"; mode: SkyCuaMode }
  | { type: "pause" }
  | { type: "resume" }
  | { type: "stop" }
  | { type: "confirm_decision"; approved: boolean }
  | { type: "set_watch_only"; enabled: boolean }
  | { type: "toggle_voice_live"; enabled: boolean }
  | { type: "toggle_tts"; enabled: boolean };

export interface RuntimeFlags {
  skycua_ready: boolean;
  minicpm_ready: boolean;
  watch_only: boolean;
  tts_enabled: boolean;
  voice_live: boolean;
  mode: SkyCuaMode;
  sentinel: boolean;
  skycua_url: string;
  minicpm_dialect: string;
}

export const DEFAULT_RUNTIME_FLAGS: RuntimeFlags = {
  skycua_ready: false,
  minicpm_ready: false,
  watch_only: false,
  tts_enabled: false,
  voice_live: false,
  mode: "skycua_dual",
  sentinel: false,
  skycua_url: "",
  minicpm_dialect: "openbmb_fc_duplex",
};

export function isSentinelMode(): boolean {
  if (typeof window === "undefined") return false;
  const params = new URLSearchParams(window.location.search);
  if (params.get("sentinel") === "1") return true;
  return (window as unknown as { __HELLO_SENTINEL__?: boolean }).__HELLO_SENTINEL__ === true;
}