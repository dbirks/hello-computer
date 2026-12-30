# Architecture & Module Contracts (`hello-computer` v2)

This document is the single source of truth for module boundaries, shared traits, data types, wire formats, and MCP tool mappings. Workers must adhere strictly to the signatures defined here.

---

## 1. Crate & Module Map

Single crate `hello-computer` (`edition = "2021"`, `rust-version = "1.100.1"`):

```text
src/
├── lib.rs                 # Public module exports
├── main.rs                # CLI (--config, --headless, --doctor, --probe-endpoint, --replay, abort)
├── config.rs              # Config structs, TOML loader, env overrides, validation
├── trace.rs               # JSONL flight recorder (TraceEvent, TraceRecorder)
├── capture/
│   ├── mod.rs             # Traits FrameSource, AudioSource, AudioSink, CapturedFrame + mock impls
│   ├── screen.rs          # Screen capture backends (x11rb, grim, mcp screenshot, full-res RAM cache)
│   └── audio.rs           # cpal 16 kHz mono capture + 24 kHz playback ring buffer + WAV replay source
├── minicpm/
│   ├── mod.rs             # Re-exports protocol + client
│   ├── protocol.rs        # WireDialect, ClientFrame, ServerEvent, 5-tool schema builder
│   └── client.rs          # DuplexClient: 1s input.append ticker, non-blocking tool dispatch, reconnect
├── cua/
│   ├── mod.rs             # Re-exports safety, mcp_client, router, grounder
│   ├── safety.rs          # Deterministic safety gate (docs/safety-rules.md) + KillSwitch + ControlSocket
│   ├── mcp_client.rs      # Stdio JSON-RPC 2.0 MCP client for `computer-use-linux mcp` + McpTransport trait
│   ├── router.rs          # 5-tool CuaRouter: AT-SPI matching -> optional Grounder fallback -> compact JSON
│   └── grounder.rs        # Trait Grounder + OpenAiVisionGrounder (disabled by default) + crop-and-zoom
└── ui/
    ├── mod.rs             # Trait PillUi, PillState, ConfirmPrompt, ConfirmDecision, HeadlessPillUi
    └── gtk_pill.rs        # GTK4 top-center floating pill (optional layer-shell, GNOME/X11 fallback)
```

Cargo features:
- `default = ["gui", "audio"]`
- `gui = ["dep:gtk4"]`
- `layer-shell = ["gui", "dep:gtk4-layer-shell"]`
- `audio = ["dep:cpal"]`

---

## 2. Shared Traits & Core Data Types

### 2.1 Capture (`src/capture/mod.rs`)

```rust
#[derive(Debug, Clone)]
pub struct CapturedFrame {
    /// JPEG bytes encoded for the 1 fps MiniCPM stream.
    pub jpeg_bytes: Vec<u8>,
    /// Optional uncompressed RGBA or PNG full-res frame cached in RAM for optional Grounder.
    pub full_res_png: Option<Vec<u8>>,
    /// Coordinate-space width & height matching desktop pixels.
    pub width: u32,
    pub height: u32,
    pub captured_at_ms: u64,
}

#[async_trait::async_trait]
pub trait FrameSource: Send + Sync {
    async fn next_frame(&self) -> Result<CapturedFrame, CaptureError>;
    /// Returns the most recently cached full-res frame without waiting for a new tick.
    async fn latest_full_res(&self) -> Option<CapturedFrame>;
}

#[async_trait::async_trait]
pub trait AudioSource: Send + Sync {
    /// Returns exactly 16_000 mono f32 samples (1.0 s at 16 kHz); zeros when muted.
    async fn next_chunk_16k(&self) -> Result<Vec<f32>, CaptureError>;
    fn set_muted(&self, muted: bool);
    fn is_muted(&self) -> bool;
}

pub trait AudioSink: Send + Sync {
    /// Push 24 kHz mono f32 PCM samples for playback.
    fn push_pcm_24k(&self, samples: &[f32]);
    /// Immediately flush buffered audio (barge-in or kill switch).
    fn flush(&self);
}
```

### 2.2 Pill UI (`src/ui/mod.rs`)

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PillStatus {
    Idle,
    Listening,
    Acting,
    Confirm,
    Error,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConfirmPrompt {
    pub action_summary: String,
    pub reason: String,
    pub timeout_secs: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConfirmDecision {
    Approved,
    Denied,
    TimedOut,
}

#[async_trait::async_trait]
pub trait PillUi: Send + Sync {
    async fn set_status(&self, status: PillStatus);
    async fn set_reply_text(&self, text: String);
    async fn append_reply_delta(&self, delta: &str);
    async fn set_muted(&self, muted: bool);
    async fn set_tts_enabled(&self, enabled: bool);
    /// Blocks until the user clicks Confirm/Deny or timeout expires. NEVER auto-approved by voice.
    async fn request_confirmation(&self, prompt: ConfirmPrompt) -> ConfirmDecision;
}
```

### 2.3 Grounder (`src/cua/grounder.rs`)

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroundedPoint {
    pub x: i32,
    pub y: i32,
}

#[async_trait::async_trait]
pub trait Grounder: Send + Sync {
    async fn locate(&self, frame: &CapturedFrame, target: &str) -> Result<Option<GroundedPoint>, GrounderError>;
}
```

---

## 3. Verified `computer-use-linux` v0.7.79 MCP Surface

Verified via `computer-use-linux mcp` `tools/list` on 2026-12-30 (21 tools).
Transport: newline-delimited JSON-RPC 2.0 over stdio (`initialize` → `notifications/initialized` → `tools/call`).

Key tools consumed by `src/cua/router.rs`:

| MCP Tool | Key Arguments | Purpose |
| --- | --- | --- |
| `doctor` | `{}` | Readiness report (`readiness.*`, `accessibility.*`, `input.*`) |
| `focused_window` | `{}` | Returns focused window `{window_id, title, app_id, wm_class, pid, ...}` |
| `list_windows` | `{}` | Lists compositor windows (title, app_id, wm_class, pid, terminal metadata) |
| `list_apps` | `{}` | Lists AT-SPI accessible app candidates |
| `activate_window` | `{window_id?, title?, app_id?, wm_class?, pid?, terminal_command?, include_tree?}` | Focus a window |
| `get_app_state` | `{app_name_or_bundle_identifier?, window_id?, title?, include_screenshot: false, interactive_only?, tree_detail: "minimal"\|"compact", max_tree_bytes?, wake_page?}` | Returns `{snapshot_id, accessibility_tree: {nodes: [...]}, window, ...}` |
| `get_tree_page` | `{snapshot_id?, query?, role?, interactive_only?, offset?, tree_detail?}` | Paginate/search cached AT-SPI snapshot |
| `click` | `{element_index?, snapshot_id?, button?, click_count?, x?, y?, name?, role?, window_id?, app_id?}` | Click AT-SPI node or desktop pixels |
| `perform_action` | `{element_index?, snapshot_id?, action?, element_identifier?, window_id?}` | Invoke AT-SPI action (`click`, `press`, `toggle`) |
| `set_value` | `{value, element_index?, snapshot_id?, element_identifier?, window_id?}` | Set editable text / slider value |
| `type_text` | `{text, element_index?, snapshot_id?, paste_fallback?, window_id?}` | Type text via keyboard |
| `press_key` | `{key, window_id?, element_index?, snapshot_id?}` | Key / combo (`"Ctrl+L"`, `"Escape"`, `"Alt+Tab"`) |
| `scroll` | `{direction: "up"\|"down", pages?, element_index?, snapshot_id?, window_id?, x?, y?}` | Scroll element or window |
| `screenshot` | `{format: "jpeg"\|"png", quality?, max_width?, max_height?, max_bytes?, full_screen?}` | Bounded screen capture (reuses Wayland portal session) |

Minimal AT-SPI node shape (`tree_detail: "minimal"`):
```json
{
  "index": 12,
  "role": "push button",
  "name": "Submit",
  "text": null,
  "states": ["focused"],
  "value": null
}
```
Compact AT-SPI node shape (`tree_detail: "compact"`):
Adds `depth`, `object_ref`, `parent_index`, `child_count`, `description`, `supports_editable_text`, `actions` (`["click"]`), `bounds`.

---

## 4. MiniCPM-o 5.5 5-Tool Contract

Registered in `session.init` (`payload.tools`):

1. `act(target: string, action: "click"|"double_click"|"right_click"|"type"|"scroll_up"|"scroll_down", text?: string, app?: string)`
2. `hotkey(keys: string)`
3. `focus_window(query: string)`
4. `read_screen(scope: "focused_window"|"active_text"|"elements", filter?: string)`
5. `stop_actions()`

Every tool returns terse JSON (`<= 400` chars for `read_screen`, `< 240` chars / `< 60` tokens for `act`/`hotkey`/`focus_window`/`stop_actions`).

---

## 5. Safety Policy Contract (`src/cua/safety.rs`)

- Runs deterministically before every `act`, `hotkey`, or `focus_window` MCP execution.
- Implements every rule & required unit test vector in `docs/safety-rules.md`:
  - Devtools key combos (`F12`, `Ctrl+Shift+I`, `Ctrl+Shift+J`) and devtools target phrases (`developer tools`, `devtools`, `dev tools`, `view source`, `view page source`, `inspect element`) — unconditional, no descriptor exemptions.
  - Risky target words (`RISKY_WORDS`) with `DESCRIPTORS`, `ALWAYS_EXEMPT_DESCRIPTORS`, and `GATED_FIRST_WORDS`.
  - Configurable regex/keyword patterns checked on both targets and typed text (default destructive shell patterns: `sudo `, `rm -rf`, `mkfs`, `dd if=`, `shutdown`, `reboot`, `:(){`).
- Returns `SafetyVerdict::Allow` or `SafetyVerdict::RequireConfirm { reason: String }` or `SafetyVerdict::Deny { reason: String }`.

---

## 6. CLI Contract (`src/main.rs`)

- `hello-computer [--config <path>]` — run interactive companion (GTK4 pill + live capture unless `--headless`).
- `hello-computer --headless [--config <path>]` — run without GUI (`HeadlessPillUi`).
- `hello-computer --doctor [--config <path>]` — check `computer-use-linux doctor` and local readiness, print JSON summary.
- `hello-computer --probe-endpoint [--config <path>] [--save-wire-sample <path>]` — test WebSocket `session.init` → 1 silent `input.append` → `session.close` against configured MiniCPM endpoint.
- `hello-computer --replay <wav_path> [--frame <image_path>] [--headless] [--config <path>]` — feed pre-recorded 16 kHz WAV audio + optional frame through the duplex loop for deterministic testing/eval.
- `hello-computer abort [--socket <path>]` — send `{"cmd":"abort"}` over the local UNIX control socket to trigger the kill switch immediately.
