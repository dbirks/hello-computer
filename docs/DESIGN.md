# hello-computer v3 — UI & Interaction Design Spec

## Aesthetic Direction
**"Tactile Telemetry Instrument"**: ultra-clean dark frosted glass (`backdrop-filter: blur(20px)`), crisp 1px hairline borders, high-contrast status indicators that communicate **model speed and brain state at a glance** without reading paragraphs of text. Zero bloat—no coach/dry-run clutter on the main pill (Watch-Only lives neatly inside Settings/Debug).

---

## Window 1: `pill` (Floating Top-Center Command Capsule)

- **Geometry:** Compact pill docked top-center (`~420px × 48px` collapsed; expands smoothly downward to `~420px × 84px` ONLY when an active slow-path short plan subtitle, confirmation banner, or live transcript line is present).
- **Window Flags:** `decorations: false`, `transparent: true`, `alwaysOnTop: true`, `skipTaskbar: true`, `resizable: false`, non-focus-stealing (`focus: false` on show/update so typing into target apps is never interrupted).
- **Visual Tokens:**
  - Surface: `rgba(18, 20, 26, 0.78)` with `backdrop-filter: blur(20px) saturate(140%)`
  - Border: `1px solid rgba(255, 255, 255, 0.12)` + subtle top inner highlight
  - Radius: `9999px` (capsule) / `20px` when subtitle drawer expands
  - Font: `Inter` / system sans for labels; `JetBrains Mono` / monospace for latency & coords
- **Capture Exclusion Test Sentinel:** When `HELLO_COMPUTER_TEST_SENTINEL=1` is set, paint a `4px` sentinel border in `#FF00FF` (`rgb(255, 0, 255)`) around the pill so `harness/mock_skycua_server.py` can prove 0 sentinel pixels leak into uploaded screenshots.

### Pill Layout (Left → Right)
```text
┌──────────────────────────────────────────────────────────────────────┐
│ [ ● Mic/Live ]  [ Dual | Fast | Think ]   [ Status / RTT ]  [■] [⚙] │
└──────────────────────────────────────────────────────────────────────┘
  └─ Optional 1-line subtitle (expands smoothly when active):
     "Plan: Click the Filters button, then select Last 7 Days..."
```

1. **Left — Voice Button (`Mic` / `Live Duplex`):**
   - **v3.0 (PTT/STT):** Click or hold hotkey to dictate task/steer. Animated audio-level bars while recording.
   - **v3.1 (MiniCPM-o 5.5):** Toggle live full-duplex session (cyan breathing ring when listening, crisp waveform when speaking, instant visual flash on barge-in, optional TTS mute toggle).
   - **Quick text fallback:** Clicking the status area (or pressing shortcut `Super+Space` / `Alt+Space`) opens a tiny inline text input inside the pill for silent typing or automated tests.
2. **Center-Left — Segmented Mode Switch (`Dual` | `Fast` | `Think`):**
   - Maps directly to `skycua_dual`, `skycua_fast`, and `native_think`.
   - Switchable live even mid-episode (takes effect on the very next `/v1/cua/act` call).
3. **Center-Right — Brain-State Indicator (The Core Visual Feedback):**
   - **Idle:** Muted slate dot + `"Ready"`
   - **Fast Reflex (`route.accepted == "fast"`, ~500 ms):** Crisp **emerald (`#22C55E`) pulse** on each click + live RTT badge (`576ms`).
   - **Slow Reasoning (`route.accepted == "native"` or request > 1000 ms):** Smooth **amber (`#F59E0B`) sweeping shimmer** across the pill border + animated `...` indicator (`"Thinking..."`). When the slow turn hands down a short plan, display it in the 1-line subtitle below the pill.
   - **Confirmation Required (Safety Gate):** Amber/red confirmation strip (`Confirm | Deny`, 60 s timeout, never auto-approved by voice).
   - **Paused (Human Takeover):** Soft **rose (`#F43F5E`) badge** (`"Paused — you took control"`) with tiny `Resume` / `Dismiss` chips.
   - **Watch-Only Active (Debug setting):** Subtle dashed cyan border + `"DRY"` micro-badge so you never wonder why it's not clicking.
4. **Right — Stop (`■`) & Settings/Debug (`⚙`):**
   - `■` immediately aborts the active episode (highlighted red only while running).
   - `⚙` opens/toggles the `debug` / Settings window.

---

## Window 2: `overlay` (Fullscreen Transparent Click-Through Action Layer)

- **Geometry:** Covers active target monitor (`fullscreen` / monitor bounds), `decorations: false`, `transparent: true`, `alwaysOnTop: true`, `skipTaskbar: true`, `focus: false`.
- **Critical Linux Lifecycle:**
  1. Create and `show()` window first so GTK creates the underlying `gdk_window`.
  2. Immediately call `set_ignore_cursor_events(true)` AFTER map/show.
  3. Include `overlay` in `src-tauri/capabilities/default.json` with `core:window:allow-set-ignore-cursor-events`.
- **Capture Exclusion Rule:** Before every screenshot capture sent to `/v1/cua/act`, hide `pill` and `overlay` (or use compositor capture exclusion where available) and wait one frame settle interval (`capture_hide_ui_ms`) so SkyCUA never sees its own UI or reticle in `current` or `history_0..8`.

### SVG Action Visualizations (Lightweight)
1. **Glide Pointer Arrow:** A sleek vector arrow smoothly glides (180 ms ease-out) from the previous click point to the new target `(x, y)` so your eye tracks what SkyCUA is about to hit.
2. **Click / Double-Click / Right-Click Reticle:**
   - Expanding concentric ring at `(x, y)` — emerald (`#22C55E`) for `fast` route, amber (`#F59E0B`) for `native` (slow) route.
   - Double ring for `double_click`, notched ring for `right_click`.
   - Auto-fades out completely within 550 ms.
3. **Drag Vector:** Dashed directional path from `(from_x, from_y)` to `(to_x, to_y)` with start dot and arrowhead.
4. **Keystroke / Scroll Pill Toast:** Tiny translucent chip near `(x, y)` (e.g. `Ctrl+K`, `Type: "Quarterly report"`, `Scroll ↓`) fading out in 700 ms.

---

## Window 3: `debug` ("Behind the Curtain" Inspector & Settings)

Normal desktop window toggled via the `⚙` icon on the pill (starts hidden). Two tabs: **Live Telemetry** and **Settings**.

### Tab 1: Live Telemetry (Behind the Curtain)
- **Header Bar:** Connection health badges for `SkyCUA (/readyz)` and `MiniCPM-o 5.5 (/v1/realtime)`, active `episode_id`, current step count.
- **Route & Latency Card:**
  - Large live badge: `FAST PATH` (emerald) vs `SLOW REASONING` (amber)
  - Sparkline of recent step RTTs (ms) + `timing_ms` breakdown (`vision`, `prefill`, `decode`, `server_total`).
- **`RoutingState` Live Counters:**
  - `same_frame_count`, `repeat_action_count`, `stall_detected` (illuminates amber when triggered), `stall_count`, `escalations_used / max_slow_steps_per_ep`, `verify_before_finish`.
- **Active Slow-Path Plan:** Full text box showing the latest short plan / `<think>` summary handed down by `native` reasoning.
- **9-Frame Ring Buffer Strip:** Horizontal filmstrip of thumbnails (`history_0` .. `history_8` + `current`) with frame diff ratio (`Δ 0.0014`) stamped on each thumbnail.
- **MiniCPM-o 5.5 Event Stream (when enabled):** Live log of 1s units (`listen` / `speak`, tool calls fired, `input.tool_result` / `function_call_output` returned).
- **Debug Visual Toggles:**
  - `[ ] Keep persistent coordinate markers on overlay` (pins `(0.421, 0.783)` tags on screen for visual debugging—auto-hidden during screenshot capture)
  - `[ ] Watch-Only Dry-Run Mode` (draws reticles & logs actions without injecting OS clicks)

### Tab 2: Settings
- SkyCUA endpoint URL, default mode, `verify_before_finish`, stall thresholds (`diff < 0.002`, `coord_eps <= 0.025`).
- Voice mode (`Disabled` / `Push-to-Talk STT` / `MiniCPM-o 5.5 Full-Duplex`), dialect (`openbmb_fc_duplex` / `openai_compat`), WS/STT URLs, mic device selector, 1 fps screen streaming toggle, TTS toggle.
- Safety settings: mouse takeover threshold (default `40 px`), double-`Esc` abort toggle, deterministic safety confirmation gate toggle.
