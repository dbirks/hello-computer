# hello-computer v3 — Engineering Specification

## 1. Product Vision & Scope

`hello-computer` v3 is a lightweight, SkyCUA-native desktop assistant built in **Rust + Tauri v2**. Rather than orchestrating generic vision models with fragile prompt loops, v3 treats **SkyCUA-27B** (`POST /v1/cua/act`) as its dedicated dual-speed motor cortex and pairs it with **MiniCPM-o 5.5** (`WS /v1/realtime`) as an optional full-duplex conversational foreground.

### Core Design Principles
- **SkyCUA-native first (upstream v1 wire contract):** Implement 100% of `Accio-org/SkyCUA`'s `/v1/cua/act` client-side intelligence—binary multipart frame upload (`metadata` + `current` + `history_0..8`), 9-frame history ring buffer aligned to `history` items, client-computed `RoutingState` stall escalation, lossless multi-action `ActionPlan` execution, mode switching (`skycua_dual`, `skycua_fast`, `native_think`, `native_no_think`), and `verify_before_finish`.
- **Dual-brain separation of concerns:**
  - **MiniCPM-o 5.5 (Foreground — Voice & Live Eyes):** Always-on full-duplex audio/video conversation, barge-in, natural narration, and high-level task delegation via 4 tiny tools (`start_cua_task`, `update_cua_goal`, `pause_or_stop_cua`, `get_cua_status`).
  - **SkyCUA-27B (Background — Hands & Fast/Slow Reflex):** Tight `capture → /v1/cua/act → execute` loop (~550–650 ms `fast` route clicks, ~5–7 s `native` slow reasoning escalations).
- **Clean 2-crate Rust workspace:**
  - `crates/hello-core` — Pure-Rust core engine, wire clients, routing tracker, episode loop, voice controllers, safety gate, flight recorder, platform traits/Linux headless backends, and `hello-computer-cli` headless runner. Compiles and passes `cargo test` fast on **any** Linux machine with zero WebKit2GTK dependency.
  - `src-tauri` — Thin Tauri v2 3-window desktop shell (`pill`, `overlay`, `debug`) delegating all logic to `hello-core`. Builds and runs natively on hosts with `webkit2gtk-4.1` and inside the Docker Ubuntu 24.04 Xvfb sandbox.
- **Linux first, cross-platform by architecture:** Implement Linux first (X11 + Wayland), isolating all OS calls behind traits in `crates/hello-core/src/platform/` so macOS and Windows backends drop in later with zero `core/` changes.
- **Fail-closed safety:** The user always wins. Moving the physical mouse `> 40 px` or double-tapping `Esc` immediately halts actuation (`< 100 ms`). Deterministic safety confirmation rules ([docs/safety-rules.md](safety-rules.md)) gate destructive targets/hotkeys/commands and never auto-approve by voice. The pill and overlay are hidden/excluded from screenshots sent to SkyCUA.

---

## 2. System Architecture

```text
                       ┌─────────────────────────────────────────────┐
                       │        Tauri v2 Frontend (ui/ + src-tauri)  │
                       │  [pill]        [overlay]        [debug]     │
                       └────▲───────────────▲───────────────▲────────┘
                            │ Tauri Events  │ Reticle Cmds  │ Telemetry
                       ┌────┴───────────────┴───────────────┴────────┐
                       │     crates/hello-core Event Bus (bus.rs)    │
                       └───▲───────────────────▲──────────────────▲──┘
                           │                   │                  │
        ┌──────────────────┴─────┐   ┌─────────┴──────────┐   ┌───┴─────────────────┐
        │  VoiceController Trait │   │  SkyCUA Loop Core  │   │  Safety & Platform  │
        │                        │   │                    │   │                     │
        │  v3.0: PTT + STT HTTP  │   │  • 9-frame ring    │   │  • ScreenCapture    │
        │  v3.1: MiniCPM-o 5.5   │   │  • Pixel-diff      │   │  • Capture Exclude  │
        │        /v1/realtime    │   │  • RoutingState    │   │  • InputActuator    │
        │        (dual dialect)  │   │  • /v1/cua/act v1  │   │  • TakeoverWatcher  │
        │        (4 CUA tools)   │   │  • SafetyGate      │   │  • AudioIO (cpal)   │
        └────────────────────────┘   └────────────────────┘   └─────────────────────┘
```

### Target Repository Layout

```text
hello-computer/
├── Cargo.toml                         # Workspace: crates/hello-core (+ optional src-tauri)
├── config.example.toml
├── justfile
├── AGENTS.md
├── DECISIONS.md
├── STATUS.md
├── docs/
│   ├── SPEC.md
│   ├── DESIGN.md
│   ├── PROTOCOL_NOTES.md              # Verified upstream SkyCUA v1 & live MiniCPM wire schemas
│   ├── OVERNIGHT_TEST_HARNESS.md
│   ├── GOAL.md
│   ├── RUST.md
│   ├── safety-rules.md
│   ├── wire_sample.jsonl              # Captured live MiniCPM-o 5.5 56-event trace
│   └── adrs/
├── crates/
│   └── hello-core/
│       ├── Cargo.toml
│       └── src/
│           ├── lib.rs
│           ├── config.rs              # Config schema (~/.config/hello-computer/config.toml)
│           ├── core/
│           │   ├── mod.rs
│           │   ├── bus.rs             # Typed AppCommand / AppEvent bus
│           │   ├── skycua.rs          # Upstream Accio-org/SkyCUA v1 /v1/cua/act client
│           │   ├── routing.rs         # 9-frame ring buffer + pixel diff + RoutingState
│           │   ├── loop_runner.rs     # Episode state machine + verify_before_finish + SafetyGate
│           │   ├── safety.rs          # Deterministic safety rules (docs/safety-rules.md)
│           │   ├── recorder.rs        # Append-only JSONL flight recorder
│           │   └── voice/
│           │       ├── mod.rs         # VoiceController trait + 4-tool schema
│           │       ├── ptt_stt.rs     # Push-to-talk / VAD -> OpenAI-compat /v1/audio/transcriptions
│           │       └── minicpm.rs     # MiniCPM-o 5.5 /v1/realtime (openbmb_fc_duplex + openai_compat)
│           ├── platform/
│           │   ├── mod.rs             # ScreenCapture, InputActuator, TakeoverWatcher, WindowControl, AudioIO
│           │   ├── linux/             # X11 (x11rb/XSHM/XTest/XI2) + Wayland (ashpd portals)
│           │   ├── macos/             # Compile-time stub
│           │   └── windows/           # Compile-time stub
│           └── bin/
│               └── hello_cli.rs       # Headless CLI (--probe-skycua, --probe-minicpm, --run-goal, --doctor)
├── src-tauri/                         # Tauri v2 desktop shell (pill, overlay, debug)
│   ├── Cargo.toml
│   ├── tauri.conf.json
│   ├── capabilities/default.json
│   └── src/main.rs
├── ui/                                # Frontend (TypeScript + Vite + Svelte/Solid/React + CSS/SVG)
├── harness/                           # Overnight E2E verification sandbox
│   ├── Dockerfile                     # Ubuntu 24.04 + WebKit2GTK 4.1 + Xvfb + Openbox + Chrome + Rust + pnpm
│   ├── target_arena.html              # 12-target click grid + drag/drop + text input + stall trap
│   ├── mock_skycua_server.py          # Upstream-faithful v1 /v1/cua/act mock server + sentinel pixel check
│   ├── mock_minicpm_ws.py             # Dual-dialect MiniCPM /v1/realtime mock server
│   └── run_e2e.py                     # Automated S1..S6 + stability 3x runner
├── mocks/                             # Carried-over deterministic web apps (mail, music, news, shop, desktop)
├── eval/audio_fixtures/               # Carried-over 16 kHz WAV voice test clips
└── scripts/
```

---

## 3. SkyCUA `/v1/cua/act` Protocol Contract (Verified Upstream v1)

Full schema details and field-level reconciliation live in [docs/PROTOCOL_NOTES.md](PROTOCOL_NOTES.md).

### Endpoint & Transport
- **Health:** `GET /readyz` (returns HTTP 200 JSON `{ ready, status, backend, supported_modes, protocol_version }`).
- **Inference:** `POST /v1/cua/act`
- **Content-Type:** `multipart/form-data` (avoid base64 JSON bloat; lets `skycua-serve` reuse its SHA-256 decoded pixel LRU cache):
  - `metadata` (`application/json`, no filename): serialized `ActRequest` (`version: 1`, `task`, `domain`, `mode`, `request_id`, `episode_id`, `step`, `profile`, `observation`, `history`, `history_frames`, `routing`, `context`).
  - `current` (`image/png` or `application/octet-stream`): PNG bytes matching `observation.image == "current"`.
  - `history_0` .. `history_8`: PNG bytes matching `history_frames[i].image == "history_i"` (`history_frames.len() <= 9` and `history_frames.len() <= history.len()`).
- **Response (`ActResult`):**
  - Client verifies `result.version == 1 && result.request_id == request.request_id`.
  - `status: "ok" | "error"`
  - `plan: ActionPlan` (`actions: Vec<AtomicAction>`, `terminal: Option<"finished" | "infeasible" | "needs_user" | "grounding_refusal">`, `terminal_message`, `raw_text`, `coordinate_protocol: "normalized_0_1"`).
  - `route: RouteInfo` (`attempted`, `accepted: "fast" | "native"`, `reason`, `fallback`, `entropy`, `uncertainty`).
  - `timing_ms: TimingMs` (`queue`, `preprocess`, `vision`, `prefill`, `head`, `decode`, `model_total`, `server_total`).

### Client-Side `RoutingState` (Mandatory for Dual-Speed Intelligence)
- `same_frame_count: u32`: Consecutive steps where normalized luma pixel diff ratio between `current` and last executed frame is `< 0.002` (channel delta > 6). Resets to `0` when screen changes.
- `repeat_action_count: u32`: Consecutive steps whose executed primary action is equivalent to the previous step (same `kind` and Euclidean distance between normalized `point` `<= 0.025`, or identical `text`/`key`/`keys`). Resets to `0` when action differs.
- `stall_detected: bool`: `true` whenever `same_frame_count > 0 || repeat_action_count > 0`.
- `stall_count: u32`: Total stalls observed in this episode.
- `escalations_used: u32`: Count of `route.accepted == "native"` turns used in this episode.
- `sticky_remaining: u32`: Remaining sticky slow turns (0 by default).
- `verify_before_finish: bool`: Default `true` in `skycua_dual`.
- `max_slow_steps_per_ep: u32`: Cap on slow turns in dual mode (default `12`; **omitted on wire when `0` or when mode starts with `native_`** per upstream `wire.py` validation!).

### Coordinate, Multi-Action & Ring-Buffer Invariants
- All `point` / `end_point` coordinates in `AtomicAction` are normalized `[0.0, 1.0]` relative to the captured monitor dimensions:
  - `px = origin_x + (nx.clamp(0.0, 1.0) * width as f32).round() as i32`
  - `py = origin_y + (ny.clamp(0.0, 1.0) * height as f32).round() as i32`
- Execute every `AtomicAction` in `plan.actions` in order (`click`, `double_click`, `right_click`, `middle_click`, `hover`, `move`, `drag`, `scroll`, `type`, `key`, `hotkey`, `wait`, `mouse_down`, `mouse_up`, `open_app`), checking `TakeoverWatcher` and `SafetyGate` before each action.
- **Critical Ring-Buffer Invariant:** Only call `record_executed_turn(...)` **after** the turn actually executed on the OS. Aborted, safety-denied, failed, or `watch_only` turns MUST NOT mutate `history` or `history_frames`.

---

## 4. MiniCPM-o 5.5 `/v1/realtime` Full-Duplex Integration

MiniCPM-o 5.5 runs a continuous **1-second TDM** timeline (`16 kHz` mono PCM + up to `1 fps` `1280×720` JPEG screen frame).

### Dual-Dialect Wire Adapter (Verified Against Live Server)
See [docs/PROTOCOL_NOTES.md](PROTOCOL_NOTES.md) and [docs/wire_sample.jsonl](wire_sample.jsonl):
1. **`openbmb_fc_duplex` (default — verified live on `minicpm-o-5-5`):**
   - `session.init` (`payload: { fc_duplex: true, generate_audio, system.segments, tools }`)
   - `input.append` (`input: { input_id, audio (16 kHz f32 LE base64), video_frames: [jpeg_b64] }`)
   - Receives `session.created`, `response.output.delta` (`kind: "listen"|"text"|"audio"|"tool_call"` — ignore duplicate `kind: "tool_call"`), `response.tool_call.begin`, `response.tool_call.done` (`call: { name, arguments }`), `response.done`; treats `{"type":"error","sglang":{"fatal":false}}` as a non-fatal warning.
   - Replies immediately with `input.tool_result` (`tool_call_id`, `content` non-blank `<= 3000` chars) and injects background SkyCUA updates via `input.standalone_event`.
2. **`openai_compat` (vLLM-Omni / OpenAI Realtime style):**
   - `session.update`, `response.function_call_arguments.done`, replies with `conversation.item.create` (`type: "function_call_output"`, matching `call_id`, non-blank `output <= 3000` chars).

### The 4 Foreground → Background Tools
Sized for MiniCPM-o 5.5's 25–45 token non-spoken budget; all execute in `< 5 ms` over the local Rust `EventBus` without blocking the 1-second TDM ticker:

| Tool Name | Arguments | Returns (Instant, <= 3000 chars) | Effect on SkyCUA Loop |
|---|---|---|---|
| `start_cua_task` | `{ "goal": string, "mode"?: "dual"\|"fast"\|"think" }` | `{ "ok": true, "episode_id": "...", "status": "running" }` | Starts a new SkyCUA episode on the active display. |
| `update_cua_goal` | `{ "goal": string }` | `{ "ok": true, "episode_id": "...", "status": "updated" }` | Updates active episode goal mid-run without wiping frame history. |
| `pause_or_stop_cua` | `{ "action": "pause"\|"resume"\|"stop" }` | `{ "ok": true, "status": "paused"\|"running"\|"stopped" }` | Immediately pauses, resumes, or cancels SkyCUA. |
| `get_cua_status` | `{}` | `{ "state": "...", "step": N, "route": "fast"\|"native", "plan": "...", "last_action": "..." }` | Lets MiniCPM-o check progress and narrate to the user. |

---

## 5. Platform Abstraction Layer (Linux First → macOS & Windows Ready)

All OS-dependent logic lives behind traits in `crates/hello-core/src/platform/mod.rs`:

| Trait | Linux v3.0 Implementation | Planned macOS | Planned Windows |
|---|---|---|---|
| `ScreenCapture` | X11 (`x11rb`/XSHM) + Wayland (`ashpd` ScreenCast portal); fast RGBA→PNG + `160×90` luma thumb | ScreenCaptureKit | DXGI / Windows.Graphics.Capture |
| `InputActuator` | X11 (`x11rb` XTest / `xdotool` fallback) + Wayland (`ashpd` RemoteDesktop / `libei`) | `CGEvent` | `SendInput` |
| `TakeoverWatcher` | X11 pointer/key polling or XI2 + synthetic pointer suppression ring (`< 100 ms` abort on `> 40 px` or double-`Esc`) | `CGEventTap` | `WH_MOUSE_LL` / `WH_KEYBOARD_LL` |
| `WindowControl` | Tauri v2 + GTK/tao click-through (`set_ignore_cursor_events(true)` AFTER map) + brief hide-on-capture exclusion | `NSWindow.sharingType = .none` | `WDA_EXCLUDEFROMCAPTURE` |
| `AudioIO` | `cpal` 16 kHz mono capture + 24 kHz playback ring buffer with instant barge-in flush | `cpal` CoreAudio | `cpal` WASAPI |

---

## 6. Configuration & Persistence

User config lives at `~/.config/hello-computer/config.toml` (overridable via `HELLO_COMPUTER_CONFIG` env var and CLI flags). Never commit secrets or private URLs; store bearer tokens in env vars (`SKYCUA_API_KEY`, `LLMC_API_KEY` / `MINICPM_API_KEY`, `STT_API_KEY`). See [config.example.toml](../config.example.toml).
