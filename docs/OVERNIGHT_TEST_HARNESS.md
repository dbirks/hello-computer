# hello-computer v3 — Overnight Autonomous Verification & Self-Test Loop

This harness lets the orchestrator and `pi` workers build, run, exercise, debug, and verify `hello-computer` v3 **unattended overnight** inside Docker/Xvfb—acting like a real user clicking around a real desktop—without ever sending automated input to the host desktop.

---

## 4-Layer Verification Pyramid

### Layer 1: Deterministic Rust & JS Unit/Contract Tests (`just check`)
Fast (< 10 s), zero GUI/GPU needed, runs natively on the host without WebKit2GTK:
1. **`RoutingState` math (`crates/hello-core/src/core/routing.rs`):**
   - Identical frames (`diff < 0.002`) → `same_frame_count` increments, `stall_detected == true`.
   - Changed frames (`diff >= 0.002`) → `same_frame_count` resets to `0`.
   - Repeated clicks within Euclidean distance `<= 0.025` → `repeat_action_count` increments, `stall_detected == true`.
   - Clicks farther than `0.025` → `repeat_action_count` resets to `0`.
2. **9-Frame Ring Buffer invariant:**
   - Never exceeds 9 history entries (`history_0..8`), always `history_frames.len() <= history.len()`.
   - Aborted, safety-denied, or `watch_only` turns do NOT mutate history.
3. **Upstream SkyCUA v1 Multipart Wire Encoding:**
   - Serializes `metadata` (`ActRequest`, `version: 1`, `task`, `observation.image = "current"`, `history`, `history_frames`, `routing`) + `current` + `history_0..N` PNGs.
   - Validates `ActResult` (`version`, `request_id`, `plan.actions`, `plan.terminal`, `route.accepted = "fast"|"native"`).
   - Verifies `max_slow_steps_per_ep` is omitted when `0` or in `native_*` modes.
4. **Coordinate & HiDPI Mapping:**
   - Normalized `(0.0, 0.0)`, `(0.5, 0.5)`, `(1.0, 1.0)` map accurately across 1080p, 1440p, 4K, 150% DPI, and offset secondary monitors.
5. **Deterministic Safety Gate (`docs/safety-rules.md`):**
   - 100% pass across all DevTools, risky target word, descriptor exemption, and destructive typed-text vectors.
6. **MiniCPM-o 5.5 Dual-Dialect Protocol (`openbmb_fc_duplex` + `openai_compat`):**
   - Replays all 56 real events in `docs/wire_sample.jsonl`.
   - Parses all 4 foreground CUA tools (`start_cua_task`, `update_cua_goal`, `pause_or_stop_cua`, `get_cua_status`).
   - Enforces non-blank `<= 3000` char tool results, ignores non-fatal SGLang errors, flushes 24 kHz audio buffer on barge-in.
7. **Deterministic Mock Web Apps (`node --test "mocks/**/*.test.mjs"`):**
   - 138/138 tests green (`mail`, `music`, `news`, `shop`, `desktop`).

### Layer 2: Zero-GPU Upstream-Faithful Mock Inference Servers (`harness/`)
- **`harness/mock_skycua_server.py`** (upstream `Accio-org/SkyCUA` v1 wire schema):
  - Serves `GET /readyz`, `POST /v1/cua/act`, `GET /debug/stats`, `POST /debug/reset`.
  - Validates exact upstream v1 `ActRequest` structure (`version == 1`, `task`, `observation.image == "current"`, `history_frames` alignment, PNG magic bytes + dimensions) and inspects uploaded PNGs for sentinel UI bleed (`#FF00FF`, capture-exclusion check!).
  - Supports deterministic scripted scenarios keyed by `task`:
    - `arena_click_grid`: 12 target centers on `target_arena.html`.
    - `arena_drag_type`: drag card → dropzone, click input, type `"hello skycua"`, finish.
    - `arena_stall_trap`: clicks decoy twice, waits for client `routing.stall_detected == true && same_frame_count >= 1`, then switches to `route.accepted = "native"` (1.1 s simulated slow delay + `<think>` plan) and clicks Real Unlock.
    - `arena_takeover`: loops slow clicks while harness injects an external `xdotool mousemove_relative 80 0` jump.
- **`harness/mock_minicpm_ws.py`**:
  - Supports BOTH `openbmb_fc_duplex` and `openai_compat` on `/v1/realtime`.
  - Accepts 1 s PCM + video units, fires `start_cua_task` → mid-run `update_cua_goal` → `pause_or_stop_cua`, asserts valid tool results (`<= 3000` chars) arrive in `< 250 ms`.

### Layer 3: Headless Real-Desktop "Act Like a User" Docker Sandbox (`harness/Dockerfile`)
Runs inside **Ubuntu 24.04 Docker (`HELLO_SANDBOX=1`)** with `libwebkit2gtk-4.1-dev`, `libgtk-3-dev`, `Xvfb :99 -screen 0 1280x720x24`, `openbox`, `xdotool`, `scrot`, `google-chrome-stable`, `mocks/`, and the real compiled Tauri v2 + `hello-core` binaries:

1. **S1 — Click Grid Precision (`target_arena.html`):** 12/12 hits, mean pixel error `<= 3 px`.
2. **S2 — Drag, Input & Hotkey (`target_arena.html`):** Drag card into dropzone, focus text box, type `"hello skycua"`, 100% completion.
3. **S3 — Stall Detection & Slow Escalation (`target_arena.html`):** Server logs confirm `stall_detected: true` and `same_frame_count >= 1`, pill transitions to amber slow-thinking shimmer, slow plan renders in subtitle, Real Unlock clicked.
4. **S4 — Capture Exclusion Proof (`HELLO_COMPUTER_TEST_SENTINEL=1`):** Pill paints `#FF00FF` sentinel border → mock server proves **0 sentinel pixels** in any uploaded `current` or `history_*` PNG.
5. **S5 — Physical Takeover Abort:** During `arena_takeover`, external `xdotool mousemove_relative 80 0` aborts/pauses episode in `< 100 ms` with zero further synthetic clicks.
6. **S6 — Full-Duplex Voice Delegation:** `mock_minicpm_ws.py` fires `start_cua_task` and mid-run `update_cua_goal` → arena receives updated clicks and WS receives valid tool results for every `call_id`.
7. **S7 — Real Web App Smoke (`mocks/mail` or `mocks/news`):** Deterministic check against `mocks/` `/__state/<app>` proving non-arena real DOM interaction + safety gate confirmation block on `"Send"` / `"Delete"`.

### Layer 4: Live Cluster Smoke Tests (Auto-Run When Env Vars Are Set)
- **Live MiniCPM-o 5.5 (`MINICPM_WS_URL` + `LLMC_API_KEY`):**
  - Run `--probe-minicpm` and a 12-second live full-duplex replay using `eval/audio_fixtures/request-01-af_heart.wav` against live `minicpm-o-5-5` verifying `session.created`, 1 s TDM pacing (`max_tick_stall_ms < 2500`), real tool call delegation (`start_cua_task`), and valid `input.tool_result` roundtrip!
- **Live SkyCUA-27B (`SKYCUA_URL` — optional if provided):**
  - Verify `GET $SKYCUA_URL/readyz` returns HTTP 200.
  - Run S1 (Click Grid), S2 (Drag & Type), and a `mocks/mail` task against the **real SkyCUA-27B** model in `skycua_dual` mode, logging real `fast` / `native` p50/p95 latency, pixel error, and screenshots to `test-artifacts/live/`.

---

## Overnight Self-Healing Loop Protocol

```text
for round in 1..MAX_ROUNDS:
    1. Run Layer 1 (`just check`)
       -> If fail: fix compile/lint/unit issues, repeat step 1
    2. Build & run Layer 3 inside Docker (`harness/Dockerfile`, S1..S7)
       -> Inspect JSONL flight recorder + arena scorecard + pill/overlay screenshots
       -> If ANY scenario fails: diagnose root cause, fix code, repeat from step 1
    3. Stability check: execute Layer 3 three consecutive times (3/3 zero flakes)
       -> If any flake occurs: fix race condition / timing bug, repeat
    4. Run Layer 4 live smoke tests for every reachable live endpoint (MiniCPM-o 5.5, and SkyCUA-27B if SKYCUA_URL is set)
    5. Generate OVERNIGHT_REPORT.md + update STATUS.md and docs/GOAL.md
    6. Exit 0 ONLY when Layers 1–3 pass 3/3 consecutive runs cleanly.
```
