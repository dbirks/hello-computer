We have everything locked in—no blocking questions left. Below is a self-contained, copy-pasteable **`HANDOFF.md`** you can drop directly into an empty repo for a 1–2 day autonomous coding-agent run.

One subtle detail baked in for **GNOME Wayland**: Mutter deliberately rejects `wlr-layer-shell` and unprivileged global input sniffing, so the spec puts **`gtk4-rs`** as the primary UI path, pairs it with **`ashpd` (`ScreenCast` + `RemoteDesktop` + `PersistMode`) + PipeWire + `reis` (`libei`)** for native Wayland control, adds an optional **`evdev`** listener for instant physical mouse/double-`Esc` takeover, and specifies a tiny **GNOME Shell Extension bridge** (plus `iced` / `egui` fallbacks) so the agent has one clear build path and clean escape hatches if Mutter fights it.

---

```markdown
# Autonomous Coding-Agent Handoff: Dual-Model Linux Computer-Use Agent (Rust)

## 0. Mission & Operating Principles
Build an open-source, Linux-first, dual-model computer-use agent in **Rust** whose **real desktop UI** and **autonomous E2E test runner** share the exact same `core-engine` brain.

**Core execution philosophy:**
- A fast multimodal decision model (**Valen-Decision-1.5-9B**) executes click/type/verify loops rapidly in single-pass batched queries.
- A powerful multimodal reasoning LLM (**Mistral 5 "NemoChonk"**) is invoked **only** to generate short intent-level mini-plans (4–6 waypoints + exit/escalation rules) and to recover when Valen escalates (`stuck`, `need_text`, `read_page`, `ambiguous`, `risky`).
- A silent, tool-first full-duplex voice frontend (**AmphionLive-VoiceControl-9B**) listens continuously on 80 ms PCM16 frames and emits text-only `delegate` / `cancel` / `interrupt` calls without blocking the user.
- **Tokens are local and abundant.** Prioritize correctness, observability, and aggressive agent-driven hill-climbing over penny-pinching local tokens—while engineering clean **KV prefix caching** so Planner calls stay fast.

**Host environment & boundaries:**
- You are running on a dedicated Linux server with local/LAN inference endpoints already hosted and accessible over OpenAI-compatible HTTP/WebSocket URLs.
- You are **not** restricted to running inside Docker: you may edit code, compile Rust, manage Docker containers, fetch web pages to study tricky UI patterns for new mock sites, and commit to a feature branch (`git checkout -b agent/bootstrap`).
- **Hard hygiene rules:**
  1. Never inject mouse/keyboard events into the host desktop during unattended hill-climbing—all autonomous GUI runs must target the Dockerized desktop sandbox.
  2. Never commit regressions. Only commit hill-climbing iterations when the regression scorecard improves or maintains pass rate while improving speed/simplicity.
  3. Run the mandatory **Record Scratch (Sanity & Anti-Bloat Audit)** every 5 hill-climbing iterations (Section 7.4).

---

## 1. Expected Live Model Endpoints & Wire Contracts

All endpoints must be configured via `config.toml` + env overrides (no hardcoded IPs or model IDs). Before running Phase 3+, implement `cargo run --bin agent -- --probe` to verify live connectivity and exact JSON schemas against the running servers.

### 1.1 Planner LLM — Mistral 5 NemoChonk (OpenAI-Compatible)
- **Config:** `PLANNER_BASE_URL` (e.g. `http://127.0.0.1:8000/v1`), `PLANNER_MODEL` (e.g. `mistralai/NemoChonk-Nano-95B-A7B-Preview` or configured alias), `PLANNER_API_KEY` (optional).
- **Protocol:** `POST /v1/chat/completions` with multimodal image content (`image_url` base64 PNG/JPEG) and structured JSON output (`response_format: { type: "json_schema", ... }` with strict fallback JSON extractor if the serving backend ignores `json_schema`).
- **Model-specific defaults:**
  - Sampling: `temperature = 1.0`, `top_p = 1.0`, `min_p = 0.005` (make configurable; pass `min_p` only when enabled in config).
  - Reasoning effort: `reasoning_effort = "low"` for standard mini-plan generation; escalate to `"high"` automatically if the same goal hits 2+ consecutive escalations or a repeated mistake.
  - Record `usage.prompt_tokens`, `usage.completion_tokens`, and `usage.prompt_tokens_details.cached_tokens` (if returned) on every call.

### 1.2 Fast Decision & Grounding Model — Valen-Decision-1.5-9B
- **Config:** `VALEN_BASE_URL` (e.g. `http://127.0.0.1:30000`), `VALEN_MODEL`, `VALEN_API_MODE` (`"decisions"` default | `"systemone"`).
- **Dual-protocol support:** Valen-Decision-1.5 serves both:
  - **`POST /v1/decisions`** (preferred Valen format): `{"model": ..., "input": [...], "questions": [{"name": ..., "type": "predicate"|"choice"|"score"|"bbox", "instructions": ..., "options": [...]}]}` -> returns `answers[]` with `probability`, `choice`, `score`, `bbox`, `point`.
  - **`POST /v1/systemone`** (Jev/SystemOne legacy format): `{"model": ..., "state": ..., "questions": {"q1": {"type": "noul"|"choice"|"score"|"bbox", ...}}}`.
- **Single-pass batching:** Pack all per-tick questions over the **same** screenshot into **one** HTTP call:
  1. `step_done` (`predicate`/`noul`): Did the previous action visibly succeed?
  2. `blocker_present` (`predicate`/`noul`): Is an unexpected modal, cookie banner, login wall, or error blocking progress?
  3. `next_action` (`choice`): `["click", "double_click", "type_preset", "scroll_down", "scroll_up", "press_enter", "wait", "waypoint_done", "ESCALATE"]`
  4. `target_box` (`bbox`): Grounding box + point for the target UI element of the active waypoint.
  5. `confidence_or_risk` (`score`): Is this action destructive (send, delete, pay, submit credentials)?
- **Closed-set safety:** Every `choice` must include `"ESCALATE"` (never silently default to option 0). If `target_box` confidence drops below threshold or `blocker_present` probability exceeds threshold, escalate immediately.
- **Startup `--probe`:** Verify whether `bbox` returns normalized `[0..1]` or `[0..1000]` or pixel coordinates from the live server and normalize cleanly inside `ValenClient`.

### 1.3 Voice Frontend — AmphionLive-VoiceControl-9B
- **Config:** `VOICE_WS_URL` (e.g. `ws://127.0.0.1:8765/v1/realtime`), `VOICE_ENABLED` (`bool`).
- **Behavior:** Text-only, tool-first, zero TTS synthesis. Streams 16 kHz mono PCM16 audio in **80 ms frames** (1,280 samples / 2,560 bytes per frame). When muted or idle with session open, continue sending 80 ms silence frames so the model's clock stays alive.
- **Reference:** Inspect `AmphionTeam/AmphionLive` (`harness/` Rust audio engine and `model_serving/` VoiceControl server) if needed to match exact WebSocket handshake and tool-call XML framing.
- **Strict safety whitelist:** The voice model card documents false-positive close commands under negation. Expose **only** three tools to VoiceControl:
  - `delegate(instruction: string)` — verbatim user intent forwarded to `core-engine`.
  - `interrupt(correction: string)` — steer/update the active run mid-flight.
  - `cancel()` — immediately halt the active run.
  - **Never** expose raw click, close-window, shell, or destructive tools directly to the voice model.
- **Deduplication:** Drop identical tool payloads emitted within a configurable window (default 30 s) unless preceded by a new speech turn.
- **Automated testing:** Include a `wav-replay` test mode that streams pre-recorded 16 kHz PCM16 `.wav` clips (normal requests, negations like *"don't close the window"*, and mid-run interruptions) in 80 ms chunks against the live VoiceControl server.

---

## 2. Rust Workspace Layout

Create a clean Cargo workspace (`edition = "2024"` or latest installed stable):

```text
Cargo.toml
config.example.toml
crates/
  core-engine/      # Shared brain: state machine, prefix-cached Planner, Valen loop, safety policy
  model-clients/    # PlannerClient (OpenAI), ValenClient (/v1/decisions & /v1/systemone), VoiceClient (WS)
  os-backend/       # DesktopBackend trait + X11 impl (x11rb/XTest/xcap) + GNOME Wayland impl (ashpd/PipeWire/reis/evdev)
  flight-recorder/  # Structured trace.jsonl, annotated screenshot renderer, metrics aggregator, replay viewer
  desktop-ui/       # Floating pill + click-through overlay + expandable chat/trace drawer
  mcp-cli/          # Single CLI binary (`agent`) + stdio MCP server (`agent-mcp`)
  bench/            # Regression bench runner + mock-site launcher + scorecard calculator
sandbox/
  Dockerfile        # Xvfb + Openbox + Chromium + x11vnc + noVNC + mock-sites
  docker-compose.yml
  entrypoint.sh
mocks/              # Fast local HTML/JS clones with hidden `/__state` ground-truth oracle endpoints
  server.py         # Lightweight local server (or Rust axum binary) serving all mock apps + `/__state` + `/__reset`
  mail/             # Gmail-like inbox, search, compose modal, spam/archive confirmation dialogs
  music/            # Spotify-like hover-reveal play buttons, dynamic playlists, sticky player bar
  news/             # CNN-like cookie consent banners, sticky navbars, breaking-news popups, infinite scroll
  shop/             # Checkout forms, dropdowns, validation errors, price/quantity edge cases
evals/
  scenarios/        # TOML/JSON regression tasks (train set + held-out generalization set)
  audio_fixtures/   # Recorded/synthesized 16 kHz WAV clips for VoiceControl testing
  hillclimb/        # Outer-agent runner scripts, prompt versions, scorecard history, audit reports

```

---

## 3. Shared Brain (`core-engine`) & Prefix-Cache Engineering

Both `desktop-ui` and `bench` instantiate the exact same `Engine<B: DesktopBackend>` struct.

### 3.1 Mini-Plan Schema (Planner -> Executor)

The Planner LLM never emits brittle raw pixel scripts. It returns a structured JSON object:

```json
{
  "kind": "plan | reply | ask_user | done",
  "user_message": "Short status text for the pill/drawer",
  "waypoints": [
    {
      "id": "wp_1",
      "intent": "Click the Compose button in the left sidebar",
      "target_hint": "Compose button with pencil icon",
      "expected_outcome": "A New Message compose modal appears",
      "preset_text": null,
      "max_ticks": 4,
      "branches": [
        { "condition": "cookie_or_popup_blocking", "action": "dismiss_modal_then_retry" },
        { "condition": "login_required", "action": "escalate" }
      ]
    }
  ],
  "replan_on": ["unexpected_modal", "no_visual_change_after_2_ticks", "low_bbox_confidence"]
}

```

### 3.2 Deterministic Execution Loop

1. **OS Fast-Path (0 ms model cost):** Before calling any model, read active window title/class/geometry from `DesktopBackend`. Trivial deterministic intents (e.g., launch browser if closed, focus window) execute immediately if configured.
2. **Initial Plan:** On a new user goal, capture screenshot + window state -> call Planner LLM once -> receive `waypoints[]`.
3. **Valen Loop (Fast Path):**
* Capture fresh screenshot (downscale/encode fast; record capture ms).
* Send one batched Valen request over the screenshot + active waypoint intent/hint.
* Check deterministic guards:
* **Takeover/Kill:** Abort immediately on double-`Esc` or physical pointer movement (if enabled).
* **No-progress detector:** Hash/diff screen region after click; if 2 consecutive ticks produce no visual delta, escalate with `reason = "no_visual_change"`.
* **Destructive gate:** If Valen's `confidence_or_risk` score or deterministic keyword rule flags send/delete/pay/submit, pause and prompt the user in the UI pill (or fail/confirm per test scenario policy in `bench`).


* Execute click/type/scroll via `DesktopBackend`, log annotated frame, advance waypoint if `step_done` passes threshold.


4. **Escalation (Slow Path):**
* Triggered by `next_action == "ESCALATE"`, low confidence, `need_text`, `blocker_present`, `max_ticks` exceeded, or mid-run `interrupt(correction)` from voice/UI.
* Append a crisp 1–2 line outcome or explicit mistake entry to the ledger, then call Planner LLM with the fresh screenshot and exact escalation reason.



### 3.3 Prefix-Cached Context Layout (Critical for Speed)

Structure every Planner LLM `messages[]` array strictly into **three zones** so vLLM/SGLang/llama.cpp automatic prefix caching hits on every escalation within a task:

1. **Zone A — Immutable System Prefix (NEVER mutated mid-run):**
* Static system prompt + JSON schema + compact few-shot example.
* **No timestamps, no run IDs, no dynamic window titles in Zone A** (any dynamic byte at the top busts the KV cache).


2. **Zone B — Append-Only Compact Ledger (text-only, stable history):**
* `Goal: <verbatim user goal>` (never rewritten; mid-run corrections append as `UserUpdate[t=N]: ...`).
* Append 1–2 factual lines per completed phase or escalation:
* `OK[wp_1]: Opened Firefox and navigated to mock-mail inbox.`
* `MISTAKE[wp_2, tick=4]: Clicked top search bar instead of "Compose" button (bbox conf 0.61); screen stayed on inbox. Avoid header search area.`


* **Auto-compaction:** Only compact Zone B when ledger tokens exceed `ledger_compact_threshold` (e.g., 1,500 tokens). When compacting, summarize the oldest entries into a single `SUMMARY[steps 1..k]` block and log a `compaction` event to `trace.jsonl`.


3. **Zone C — Volatile Tail (swapped fresh every call, never retained in history):**
* Current window title, resolution, active waypoint index, structured `escalation_reason`, last Valen probabilities, and the **single latest screenshot**. Old screenshots are **never** left in Zone B.



---

## 4. Linux Desktop Control (`os-backend`) & GNOME Wayland Parity

Define an async `DesktopBackend` trait covering: `capture_frame()`, `screen_size()`, `active_window()`, `move_and_click(x, y, btn)`, `type_text(text)`, `key_combo(keys)`, `scroll(dx, dy)`, `subscribe_takeover_events()`.

### 4.1 X11 Backend (Primary for Docker Sandbox + X11 Hosts)

* Screen capture: `xcap` or direct `x11rb` (`MIT-SHM` `GetImage` for sub-10 ms captures).
* Input injection: `x11rb` `XTest` extension (fast, zero external `xdotool` process spawning).
* Window metadata: EWMH (`_NET_ACTIVE_WINDOW`, `_NET_WM_NAME`, `_NET_CLIENT_LIST`).
* Takeover hook: `XInput2` raw pointer/keyboard events to detect physical input or double-`Esc`.

### 4.2 GNOME Wayland Backend (Primary for User's Real Desktop)

* **Screen capture + Input injection:** Use **`ashpd`** (XDG Desktop Portal `ScreenCast` + `RemoteDesktop` combined session) with `PersistMode::Application` and a persisted `restore_token` in `~/.config/<app>/portal_token` so GNOME only shows the permission dialog once.
* Video frames: PipeWire stream via `pipewire` crate from the portal FD (keep latest frame in a lock-free/watch channel for instant zero-wait reads).
* Input: Portal `RemoteDesktop::connect_to_eis` paired with the **`reis`** (`libei`) crate for low-latency input, falling back cleanly to `RemoteDesktop::notify_pointer_motion_absolute` / `notify_pointer_button` / `notify_keyboard_keycode` if EIS is unavailable.
* *(Note: `lamco_portal` is also available as a reference/wrapper for `ashpd` portal session management.)*


* **Takeover / Kill Switch on GNOME Wayland:** Because Wayland blocks unprivileged global input sniffing:
1. Register a global abort shortcut via `ashpd::desktop::global_shortcuts` (if supported by the GNOME version) + UI pill Stop button.
2. Support an optional **`evdev` physical-input listener** (enabled automatically if user has read access to `/dev/input/event*` via the `input` group) for sub-5 ms double-`Esc` kill and physical mouse-touch pause.


* **Wayland Parity Check (Mandatory CI / Dev Gate):**
* Never let X11-only assumptions leak into `core-engine` (e.g. coordinate scaling / HiDPI logical vs physical pixels, missing active-window titles on strict Wayland, async portal startup).
* Include a `scripts/check_wayland_parity.sh` script that:
1. Compiles the full workspace with Wayland features enabled (`--features wayland,x11`).
2. Runs a headless Wayland smoke test (using `weston --backend=headless` or `sway` / `mutter --headless` if available in the environment) or mock-portal integration test verifying coordinate normalization (1x and 2x HiDPI), PipeWire frame ingestion, and graceful degradation when active-window metadata is unavailable.





---

## 5. Desktop UI (`desktop-ui`) — Primary Path & Fallbacks

Target UX (inspired by OpenAI Skydive, silent text-first):

* **Top-center floating pill:** Compact bar with status indicator dot, text input box, mic toggle (AmphionLive), Stop/Pause button, and an expand chevron.
* **Expandable drawer:** Live step ledger, Valen probabilities, Planner messages, and inline **Confirm / Reject** bar for destructive actions.
* **On-screen visual overlay:** Draws Valen's predicted `bbox`, target crosshair, and Guide-mode highlights without stealing focus or clicks.

### Primary Recommendation (Build This First)

* **`gtk4-rs` (`gtk4`)**
* **On GNOME Wayland (Mutter):** Mutter does **not** implement `wlr-layer-shell`. Build the pill as an undecorated, compact GTK4 window (`set_decorated(false)`), and provide a minimal optional **companion GNOME Shell Extension** (~100–150 lines of JS under `gnome-extension/` speaking over a local Unix socket / D-Bus to the Rust daemon) that pins the pill top-center always-on-top and renders native click-through `St.DrawingArea` bounding-box annotations directly in the compositor!
* **On wlroots / KDE Wayland:** Feature-gate **`gtk4-layer-shell`** so the exact same GTK4 UI anchors natively as a layer-shell overlay on Hyprland/Sway/niri/KDE.
* **On X11:** Uses native GTK4 X11 with override-redirect / input-shape click-through mask.



### Documented Fallbacks (If Primary Hits Friction)

Only switch if the primary path hits a concrete build, Wayland-compositor, or click-through blocker—document why in `DECISIONS.md` before switching:

1. **Fallback A — `iced` (+ `iced_layershell` for non-GNOME):** Pure Rust (no GTK4 C toolchain/pkg-config friction), clean Elm-style reactive state for the pill + expandable chat drawer. Still needs the GNOME Shell Extension bridge for true always-on-top click-through overlays on Mutter.
2. **Fallback B — `egui` / `eframe`:** Fastest path if rich developer diagnostics (live scrolling trace tables, probability sparklines, clickable frame scrubbers) matter more than native GTK aesthetics.
3. **Fallback C — Decoupled Daemon + Local Web/HUD Client:** Because `desktop-ui` talks to `core-engine` over an internal event/IPC channel, if compositor quirks stall UI work, ship a clean local WebSocket HUD immediately while iterating on the native GNOME extension separately.

---

## 6. Flight Recorder (`flight-recorder`) & MCP/CLI

Every run (both real desktop and sandbox) writes to `runs/<YYYYMMDD-HHMMSS>_<slug>/`:

* `trace.jsonl`: One JSON line per event (`voice_event`, `planner_request`, `planner_response`, `valen_tick`, `action_exec`, `screen_diff`, `escalation`, `compaction`, `takeover`, `oracle_result`), including wall-clock ms, token counts, `cached_tokens`, Valen probabilities, and normalized + pixel `bbox`.
* `frames/`: `tick_004_raw.png` and `tick_004_annotated.png` (draws Valen's `bbox` in green, click point crosshair in red, and top banner with waypoint + action + confidence).
* `summary.json`: Final pass/fail, total duration, tick count, p50/p95 Valen latency, escalation count & breakdown by reason, prefix cache hit ratio, system prompt token count, peak ledger tokens.

**Interfaces (`mcp-cli`):**

* CLI: `agent --probe`, `agent run "<goal>"`, `agent ui`, `agent replay <run_dir>`, `agent wav-test <file.wav>`.
* Stdio MCP server (`agent-mcp`): Exposes `run_task`, `get_status`, `cancel_task`, `inspect_last_trace`, and `list_runs` so external coding agents can both drive the desktop agent and diagnose failures directly.

---

## 7. Sandbox & Two-Loop Autonomous Hill-Climbing Machinery

### 7.1 Dockerized Linux Desktop Sandbox (`sandbox/`)

* Container running: `Xvfb` (`1280x800x24`, plus configurable HiDPI test mode), `openbox`, `chromium` (launched cleanly without first-run nags), `x11vnc` + **`noVNC`** (exposed on port `6080` so the human can watch live runs in a browser anytime), and the local `mocks/` web server.
* Fast reset endpoint (`POST /__reset` + kill/reopen Chromium tab) brings the sandbox back to a deterministic clean state in under 2 seconds between tests.

### 7.2 Local Mock Web App Suite (`mocks/`)

Build fast, zero-external-network, bare-bones HTML/CSS/JS clones of notoriously tricky UI patterns—each exposing a hidden **`GET /__state`** JSON oracle so scoring is 100% deterministic:

1. **`mock-mail`:** Inbox list, search bar, compose modal, recipient autocomplete, trash/send confirmation dialogs, dynamic unread badge.
2. **`mock-music`:** Hover-only play/queue buttons, playlist sidebar, sticky bottom player bar, search filter, dynamic track list.
3. **`mock-news`:** Full-screen cookie consent banner, sticky header, delayed newsletter popup (triggers 2 s after load to test mid-plan blocker handling), article navigation.
4. **`mock-shop`:** Multi-field form, custom CSS dropdowns (non-native `<select>`), inline validation error messages, cart quantity updates.
5. **Continuous expansion:** Whenever the Explorer loop encounters a painful UI pattern on a real website (e.g., CNN, Spotify, Gmail, GitHub), it synthesizes a minimal standalone mock clone under `mocks/<name>/` with a `/__state` oracle and adds it to the test pool.

### 7.3 Two-Loop Outer Agent Architecture (`evals/hillclimb/`)

Maintain **two scenario splits**:

* `evals/scenarios/regression/` (fixed regression suite — ~12–20 tasks across all mocks, including multi-step goals and injected mid-run user interruptions).
* `evals/scenarios/holdout/` (generalization set — **never** read by the hill-climber during prompt tuning; evaluated only during audits to catch overfitting).

**Loop 1 — Regression Bench (`cargo run --bin bench`):**

* Runs `evals/scenarios/regression/` against the **live** Mistral 5 NemoChonk + Valen-Decision-1.5-9B endpoints inside the Docker sandbox.
* Outputs a machine-readable scorecard (`evals/hillclimb/scores.jsonl`):
* `pass_rate` (oracle-verified)
* `p50_valen_tick_ms` & `p50_planner_ms`
* `valen_to_planner_ratio` (higher = more autonomous fast clicking)
* `escalations_per_task` & `repeated_mistake_count`
* `prefix_cache_hit_pct`
* `system_prompt_tokens` & `max_ledger_tokens`



**Loop 2 — Outer Explorer & Hill-Climber:**

* **User Simulator:** Plays a messy real user—issues underspecified multi-step tasks, injects mid-run changes (*"actually send that to Alex instead"*), tests cancellations, and periodically browses real sites (or dreams up new desktop/browser workflows) to harvest failure modes into new minimal mock sites.
* **Hill-Climber:** Reads `trace.jsonl` + `tick_*_annotated.png` from failed or slow runs, diagnoses root causes (e.g., bbox offset, missing escalation trigger, unclear `MISTAKE[...]` ledger wording, broken prefix cache, poor compaction), proposes a targeted change (code, prompt, confidence threshold, or ledger format), re-runs `bench`, and **keeps the change only if the scorecard improves**.

### 7.4 Mandatory "Record Scratch" Gate (Anti-Bloat & Sanity Check)

Autonomous hill-climbers reliably suffer from **prompt creep, special-case band-aids, and benchmark overfitting**. Enforce a hard **Record Scratch Pause** automatically every **5 hill-climbing iterations** (and whenever any threshold trips):

**Hard Automated Ceilings (fail `bench` immediately if violated):**

* `system_prompt_tokens` must stay under **900 tokens** (hard ceiling: 1,200).
* `ledger_compact_threshold` must stay under **1,500 tokens**.
* `prefix_cache_hit_pct` across multi-escalation tasks must stay above **70%**.
* Zero mock-specific names or CSS selectors allowed inside system prompts (grep-enforced lint check).

**Agentic Record Scratch Checklist (written to `evals/hillclimb/audits/iter_N.md` before continuing):**

1. *Prompt Bloat Check:* Inspect the full Planner system prompt and Valen question templates. Are rules piling up or contradicting each other? Run a dedicated **delete-and-simplify pass**—remove redundant instructions and verify `bench` pass rate doesn't drop.
2. *Overfitting Check:* Run `evals/scenarios/holdout/`. If regression score rose while holdout score dropped or stalled, revert the last overfitting prompt edits.
3. *Architecture Smell Check:* Are we patching a deterministic OS/engine bug (e.g., HiDPI scaling, screenshot staleness, focus race) with prompt wording? Fix it in Rust code instead of adding prompt lines.
4. *Wayland Parity Check:* Run `scripts/check_wayland_parity.sh` to confirm recent changes didn't break Wayland compilation or abstractions.

---

## 8. Phased Execution Plan (1–2 Day Autonomous Run)

Work sequentially; do not jump ahead until each phase's exit gate is green.

| Phase | Deliverables | Exit Gate |
| --- | --- | --- |
| **Phase 1: Skeleton & Live Probes** | Cargo workspace, `config.toml` loader, `model-clients` (`PlannerClient`, `ValenClient` supporting both `/v1/decisions` & `/v1/systemone`, `VoiceClient`), `agent --probe`. | `--probe` succeeds against live Mistral 5 NemoChonk & Valen-9B endpoints; bbox coordinate scale verified and logged. |
| **Phase 2: Sandbox & Mocks** | `sandbox/Dockerfile` (`Xvfb` + Openbox + Chromium + `noVNC`), `mocks/` (`mail`, `music`, `news`, `shop` with `/__state` & `/__reset`), `os-backend` X11 implementation. | Container boots, `noVNC` reachable, Rust X11 backend captures frames in under 15 ms and clicks a mock button to flip `/__state`. |
| **Phase 3: Core Brain & Flight Recorder** | `core-engine` (Zone A/B/C prefix-cached Planner, batched Valen loop, safety/no-progress guards, auto-compaction), `flight-recorder` (`trace.jsonl` + annotated bbox PNGs), `bench` binary. | End-to-end tasks pass on all 4 mock sites with real models; `trace.jsonl` and annotated PNGs cleanly show every decision and cache hit rate. |
| **Phase 4: VoiceControl & Mid-Run Interrupts** | `AmphionLive-VoiceControl-9B` 80 ms PCM16 WebSocket client, `delegate`/`interrupt`/`cancel` whitelist, dedup window, `wav-test` harness (including negation safety clips). | Live WAV replay triggers `delegate`, mid-run `interrupt`, and `cancel`, and safely ignores negation traps. |
| **Phase 5: GNOME Wayland & Desktop UI** | `os-backend` Wayland impl (`ashpd` ScreenCast + RemoteDesktop + PipeWire + `reis` + optional `evdev` takeover), `desktop-ui` (`gtk4-rs` floating pill + drawer + companion `gnome-extension/` click-through overlay), `agent-mcp`, `scripts/check_wayland_parity.sh`. | Full workspace builds cleanly with X11 + Wayland features; parity check passes; UI pill launches, accepts typed/voice input, renders trace drawer, and handles confirm/stop. |
| **Phase 6: Autonomous Hill-Climbing + Record Scratch** | Outer Explorer + User Simulator + Hill-Climber loop (`evals/hillclimb/`), train/holdout scenario split, automated Record Scratch ceilings & periodic audit reports. | Run at least 10+ hill-climbing iterations with 2+ completed Record Scratch audits, measurable improvement on `scores.jsonl`, new mock fixtures added from real failure modes, and clean git history. |

---

## 9. Definition of Done (Handoff Back to Human)

When pausing for human review, leave a concise `STATUS.md` at repo root containing:

1. Latest `bench` scorecard (regression + holdout) vs. baseline.
2. Exact commands to start the sandbox (`noVNC` URL), run `bench`, and launch the real GNOME Wayland UI (`agent ui`) + install the optional GNOME Shell extension.
3. Top 3 remaining failure modes with direct links to their `runs/<id>/frames/tick_*_annotated.png` and `trace.jsonl` lines.
4. Summary of the latest Record Scratch audit (current system prompt token count, prefix cache hit %, and any simplifications made).

```

---

<ElicitationsGroup message="Ready to kick off the repo or refine any piece before handing it to your coding agent:">
  <Elicitation label="Generate the starter config.example.toml and Dockerfile" query="Generate a ready-to-use config.example.toml (for Mistral 5 NemoChonk, Valen-Decision-1.5-9B, and AmphionLive-VoiceControl-9B) plus the sandbox/Dockerfile and docker-compose.yml (Xvfb + Openbox + Chromium + noVNC) to drop straight into the repo."/>
  <Elicitation label="Draft the initial Zone A Planner prompt and Valen questions" query="Draft the initial lean (under 500 tokens) Zone A Planner system prompt with the mini-plan JSON schema and the exact batched Valen-Decision-1.5 question template for Phase 3."/>
  <Elicitation label="Design the minimal GNOME Shell Extension bridge" query="Write the minimal GNOME Shell Extension (metadata.json + extension.js) and D-Bus/Unix socket protocol so the Rust daemon can render always-on-top click-through bounding boxes and pin the floating pill on GNOME Wayland."/>
</ElicitationsGroup>

```
