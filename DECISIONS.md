# Decisions

Living log of step-back reviews, Gemini Neon second opinions, pre-registered experiment rules, and results for `hello-computer` v2.

- Lasting architectural choices live in [docs/adrs/](docs/adrs/README.md).
- Reverted hill-climbing dead ends live in `eval/lessons.md`.
- The complete v1 decision log (144 sections from the turn-based Mistral/Valen prototype) is archived on branch `v1-archive`.

---

## Entry Template

```markdown
## N. Short title (YYYY-MM-DD, HH:MM)

**Hypothesis & Rule (written before run):** ...

**Result (N runs, model, build sha):** ...

**Decision:** kept | not kept | dropped — and why.

**Second opinion (if applicable):**
| Advice | Decision | Why |
|---|---|---|
```

---

## 1. Clean break to v2 (2026-12-30)

**Decision:** Archived the v1 turn-based pixel-only prototype to branch `v1-archive` (without a git tag) and started `main` as a fresh orphan branch for the MiniCPM-o 5.5 (`fc_duplex`) + `computer-use-linux` MCP architecture. See [ADR 0001](docs/adrs/0001-duplex-companion-over-computer-use-linux.md) and [docs/SPEC.md](docs/SPEC.md).

**Carried over from `v1-archive`:**
- ADR, decision-log, and fair-eval discipline (`AGENTS.md`, `docs/adrs/`, `DECISIONS.md`, `docs/GOAL.md`)
- Rust toolchain & lint configs (`rust-toolchain.toml`, `clippy.toml`, `deny.toml`, `scripts/ci-tools.sh`, `.github/dependabot.yml`)
- Distilled safety gate rules & test vectors (`docs/safety-rules.md`)
- Deterministic zero-dependency mock web apps (`mocks/`) and 16 kHz voice test fixtures (`eval/audio_fixtures/`, `scripts/make-voice-fixtures.py`)

---

## 2. Milestone 0 completion & Gemini Neon step-back review (2026-12-30)

**Summary:** Completed Day-0 de-risking and froze the v2 Rust contract:
- Verified `agent-sh/computer-use-linux` `v0.7.79` (SHA-256 verified binary installed to `~/.local/bin/computer-use-linux`), ran `doctor`, and inspected all 21 MCP tool schemas via `computer-use-linux mcp` (`tools/list`). Note: in the non-GUI agent shell (`DISPLAY` / `WAYLAND_DISPLAY` unset), `doctor` confirmed AT-SPI bus + MCP tool registration while windowing/portal/screenshot checks require a live graphical session (to be verified in Docker Xvfb+Openbox in M3 and on host desktop in M5).
- No live MiniCPM-o 5.5 `/v1/realtime` server endpoint is currently configured in this environment (`docs/wire_sample.jsonl` intentionally left absent rather than fabricated). Recorded [ADR 0002](docs/adrs/0002-minicpm-wire-dialect-adapter.md) for the dialect adapter + `--probe-endpoint --save-wire-sample`.
- Recorded [ADR 0003](docs/adrs/0003-wayland-capture-and-kill-switch.md) (X11 `x11rb` / wlroots `grim` / GNOME Wayland single-portal MCP screenshot sharing + 3-layer Wayland-safe kill switch) and [ADR 0004](docs/adrs/0004-crate-layout-and-features.md) (single-crate layout with `default = ["gui", "audio"]` and optional `layer-shell` feature since CI and host lack `libgtk4-layer-shell-dev`).
- Implemented `src/cua/safety.rs` (all `docs/safety-rules.md` test vectors + `KillSwitch` + UNIX control socket), `src/config.rs`, and `src/trace.rs` via `pi` workers (`mistral-5-nano-95b-a7b`, as `qwen3-8-flash-next` returned 404 on collective).
- Verification: `just check` green (21 Rust unit tests, 138 JS mock tests, `clippy -D warnings`, `cargo deny`, `rustfmt`) and `cargo test --no-default-features --locked` green. Removed `chrono` after `cargo deny` flagged `RUSTSEC-2026-0543` (unmaintained).

**Second opinion (`agy --model gemini-4-neon-high --mode plan`, fresh conversation):**
| Advice | Decision | Why |
|---|---|---|
| Keep `fc_duplex` dialect adapter razor-thin until `--probe-endpoint` runs against a real server | Taken | Prevents speculative protocol complexity while preserving full mock testability. |
| Priority-queue MCP calls + single-slot `try_lock` coalescing for background Wayland MCP screenshots + `watch` channel frame cache so 1s ticker never stalls | Taken | Eliminates contention between 1 fps MCP capture and `act()`/`get_app_state()` on GNOME Wayland. |
| Run `SafetyGate` both pre-resolution AND post-resolution on the matched AT-SPI node's actual label/text | Taken | Prevents benign short queries (e.g. `"Cancel"`) from fuzzy-matching destructive targets (e.g. `"Cancel Subscription"`) and bypassing confirmation. |
| Filter invisible/offscreen AT-SPI nodes, normalize toolkit roles, hoist non-interactive text leaves to clickable ancestors, emit structured miss reasons (`EmptySubtree`, `CanvasDetected`, `LowConfidence`) | Taken | Improves AT-SPI reliability across Chromium/GTK/Electron and gives optional `Grounder` a clean trigger. |
| Launch Docker Chromium with `--force-renderer-accessibility`, `ACCESSIBILITY_ENABLED=1`, `NO_AT_BRIDGE=0`, and assert non-empty web content nodes in M3 preflight | Taken | Prevents silent empty DOM AT-SPI trees inside Xvfb + Openbox. |
| Keep `hello-computer abort` fast (<20 ms, bypassing GTK/audio init) and cancel/restart wedged MCP child on abort | Taken | Makes GNOME/KDE custom hotkey binding reliable and prevents stuck modifier keys. |

---

## 3. Milestone 1 completion & Gemini Neon step-back review (2026-12-30)

**Summary:** Completed the `computer-use-linux` MCP bridge, AT-SPI semantic matcher, 5-tool CUA router, and CLI `--doctor` / `abort`:
- `src/cua/mcp_client.rs` (`mistral-5-nano-95b-a7b`): stdio JSON-RPC 2.0 client (`initialize` → `notifications/initialized` → `tools/call`), `try_call_background_tool` (`Busy` coalescing), `run_doctor`, `MockMcpClient`, 4 fake-peer tests.
- `src/cua/atspi_match.rs` (`mistral-5-nano-95b-a7b`): MinimalNode + CompactNode parser, canonical role normalization, hidden/zero-bounds filtering, clickable-ancestor hoisting, disambiguation, structured `MissReason` (`EmptySubtree`, `CanvasDetected`, `LowConfidence`), <= 400 char screen summary, 7 unit tests.
- `src/cua/router.rs` (`mistral-5-nano-95b-a7b`): 5-tool `CuaRouter` (`act`, `hotkey`, `focus_window`, `read_screen`, `stop_actions`) with BOTH pre-resolution AND post-resolution `SafetyGate` checks (including catching benign `"Cancel"` resolving to `"Cancel Subscription"`), optional `Grounder` fallback, `KillSwitch`, `TraceRecorder`, 12 unit tests.
- `src/main.rs` (`qwen4-35b-a3b`): wired `--doctor` (verified live against `~/.local/bin/computer-use-linux`) and fast-path UNIX socket `abort`, 6 CLI tests.
- Verification: `just check` green (50 Rust tests + 138 JS mock tests) and `cargo test --no-default-features --locked` green.

**Second opinion (`agy --model gemini-4-neon-high --mode plan`, fresh conversation):**
| Advice | Decision | Why |
|---|---|---|
| Make JSON-RPC stdin writes atomic in `call_tool_cancellable` (only cancel response wait, never mid-write) | Taken | Fixed directly in `src/cua/mcp_client.rs` before closing M1 so cancel can never corrupt stdio framing. |
| Settle every open `tool_call_id` **exact-once** via a single `in_flight` table owned by the WS actor on `KillSwitch` before `input.standalone_event`, and reject late-arriving calls while aborted | Taken | Rolled directly into `v2-m2-client` brief so MiniCPM-o 5.5 never hangs waiting on a dangling `tool_call_id`. |
| Distinguish `BargeIn` (flush TTS audio immediately, keep mid-typing `act()`) from `KillSwitch` (hard stop + cancel all tools) | Taken | Prevents background mic noise from leaving forms half-typed while preserving instant hard abort. |
| Use `MissedTickBehavior::Skip` on 1-second frame ticker + trailing silence padding after WAV replay EOF | Taken | Prevents stale frame bursts after stalls and ensures server-side VAD detects end-of-speech cleanly. |
| Gate M3 model evals on 3 consecutive 100% scripted AT-SPI solvability runs covering DOM controls, small targets, decoy unfocused window, `SafetyGate` deny, and `<canvas>` `CanvasDetected` | Taken | Baked into M3 `eval/smoke_solve.py` requirements. |
| Run 10-minute live `/v1/realtime` probe on M2 Day 1 | Deferred (blocked) | No live MiniCPM-o 5.5 `/v1/realtime` endpoint is configured yet; `--probe-endpoint` is built and verified against an in-process mock WS server, ready to run against a live server as soon as one is provided. |

---

## 4. Milestone 2 completion & Gemini Neon step-back review (2026-12-30)

**Summary:** Completed the headless MiniCPM-o 5.5 FC-duplex WebSocket client, dialect adapter, and WAV/cpal audio I/O:
- `src/minicpm/protocol.rs` + `tests/fixtures/minicpm_fc_duplex.jsonl` (`mistral-5-nano-95b-a7b`): `OpenbmbFcDuplex` + `OpenaiCompat` wire adapter, exact 5-tool schema builder, PCM f32 LE base64 codecs, `sanitize_for_wire_sample` redaction, 10 unit tests.
- `src/capture/audio.rs` (`mistral-5-nano-95b-a7b`): `WavAudioSource` (replays real `eval/audio_fixtures/*.wav` with 2.0 s trailing silence + mute support), `PcmRingBuffer` (24 kHz ring buffer with instant `flush()`), linear resampler, plus `#[cfg(feature = "audio")]` `LiveAudioInput`/`LiveAudioOutput` on dedicated `std::thread`s, 3 unit tests.
- `src/minicpm/client.rs` (`mistral-5-nano-95b-a7b`): `DuplexClient` with `MissedTickBehavior::Skip` 1-second `input.append` ticker, concurrent `tokio::spawn` tool execution, exact-once `in_flight` `tool_call_id` settlement on `KillSwitch` BEFORE `input.standalone_event`, `BargeIn` audio flush without cancelling mid-action tools, exponential backoff reconnect, and `probe_endpoint(--save-wire-sample)`. 5 mock WS server tests prove 5 consecutive ticks never stall during a 3.5x slow tool call.
- Verification: `just check` green (68 Rust tests + 138 JS mock tests) and `cargo test --no-default-features --locked` green. Live endpoint remains unconfigured; wire dialect and trailing-silence VAD heuristic remain unverified against a live MiniCPM-o 5.5 server.

**Second opinion (`agy --model gemini-4-neon-high --mode plan`, fresh conversation):**
| Advice | Decision | Why |
|---|---|---|
| Export `GTK_A11Y=atspi`, `GDK_BACKEND=x11`, `GSK_RENDERER=cairo`, `LIBGL_ALWAYS_SOFTWARE=1` in M3 Docker, run everything under one `dbus-run-session`, explicitly set `org.a11y.Status` `IsEnabled=true` + `ScreenReaderEnabled=true`, ship minimal Openbox `rc.xml`, and run container with `--shm-size=1g` | Taken | Eliminates the top 3 Docker/Xvfb/GTK4/Chrome AT-SPI flakiness sources before building `eval/Dockerfile`. |
| Verify M4 E2E offline via a strict-protocol scripted mock MiniCPM WS server driving the **unmodified** `hello-computer` binary + real `computer-use-linux mcp` + real Chrome/GTK4 apps in Docker (including reactive tool calls, SafetyGate block, and KillSwitch abort) | Taken | Proves the entire production stack end-to-end without faking live model scores. |
| Separate mock-WS provenance (`eval/history.mock.jsonl`, `backend: "mock_ws"`, `harness_only: true`) from live `eval/history.jsonl` and separate sections in `STATUS.md` | Taken | Guarantees mock harness verification can never pollute or be confused with real MiniCPM-o 5.5 benchmark scores. |

---

## 5. Milestone 3 completion & Gemini Neon step-back review (2026-12-30)

**Summary:** Built and verified the Docker headless desktop evaluation sandbox (`hello-computer-eval:latest`):
- `eval/Dockerfile` + `eval/entrypoint.sh` (`qwen4-35b-a3b`): Ubuntu 24.04 + Xvfb (`1280x800x24 -dpi 96`) + Openbox + single `dbus-run-session` + `at-spi-bus-launcher` (`org.a11y.Status` `IsEnabled=true` & `ScreenReaderEnabled=true`) + Google Chrome (`.deb`, `--force-renderer-accessibility`) + `computer-use-linux` `v0.7.79` (SHA-256 verified) + `mocks/` (`8080`/`8081`) + `eval/mock_apps/` (`8082`).
- `eval/mock_apps/` (`qwen4-35b-a3b`): standalone `<canvas>` app (`canvas_app.html`) and native GTK4 fixture (`gtk_fixture.py`) writing atomic JSON state to `/tmp/gtk_fixture_state.json`.
- `eval/tasks.yaml` (10 dev/regression tasks, Tiers 1–3), `eval/holdout.yaml` (5 unseen holdout tasks), and `eval/smoke_solve.py` (`mistral-5-nano-95b-a7b`):
  - `computer-use-linux doctor` passed inside Docker (`at_spi_bus`, `at_spi_enabled`, `screen_reader_enabled`, `xdotool`, `can_query_windows`, `can_build_accessibility_tree` all `true`).
  - **100% scripted solvability proven across 3 consecutive repeats inside Docker:** `eval/tasks.yaml` **30/30 PASS**, `eval/holdout.yaml` **15/15 PASS** (blind totals only).
- **Real Docker AT-SPI fixes rolled back into production Rust:**
  1. GTK4 exposes `Gtk.Entry` as `"text box"` (with space) → added `"textbox"` / `"textarea"` to `CanonicalRole::Input` in `src/cua/atspi_match.rs`.
  2. `computer-use-linux` v0.7.79 nests terminal enrichment under `window.terminal.active_process.command_line` and `window.terminal.tty` → updated `window_info()` in `src/cua/router.rs`.
  3. Chrome `<input>` elements lack AT-SPI `EditableText` so `type_text` with `element_index` returns `background.delivered = false` → added `click(element_index)` + `type_text(delivery="focus")` fallback in `src/cua/router.rs` and `eval/smoke_solve.py`.
- Verification: `just check` green (68 Rust tests + 138 JS tests) and `--no-default-features` green.

**Second opinion (`agy --model gemini-4-neon-high --mode plan`, fresh conversation):**
| Advice | Decision | Why |
|---|---|---|
| Do NOT copy an Arch-compiled binary into Ubuntu 24.04 Docker (glibc 2.40+ / GTK 4.24 vs 4.14 ABI drift); compile inside Ubuntu 24.04 Docker with an isolated `CARGO_TARGET_DIR` | Taken | Avoids guaranteed loader/GTK ABI failures in M4 & M5 Docker runs. |
| Make `eval/mock_minicpm_server.py` validate real frame/PCM ingestion and exercise tool roundtrips, safety-gate rejection feedback, and abort settlement — not just happy paths | Taken | Ensures offline M4 verification tests the real production binary thoroughly. |
| For M5 GTK4 pill screenshots in Xvfb+Openbox: use `GSK_RENDERER=cairo`, `GTK_THEME=Adwaita:dark`, full-root capture (`scrot`), clean uncomposited CSS degradation, programmatic non-focus-stealing check, and explicitly note Wayland `gtk4-layer-shell` as unverified in Xvfb | Taken | Keeps visual verification honest and deterministic. |

---

## 6. Milestone 4 completion & Gemini Neon step-back review (2026-12-31)

**Summary:** Completed the end-to-end headless companion runtime, strict-protocol mock WebSocket harness, and full Docker verification against the unmodified Ubuntu 24.04 binary:
- `src/runtime.rs` + `src/main.rs` (`mistral-5-nano-95b-a7b`): wired `DuplexClient` ↔ `CuaRouter` ↔ `StdioMcpClient` ↔ `FrameSource`/`AudioSource`/`AudioSink` ↔ `PillUi` ↔ `KillSwitch` ↔ `ControlSocket` ↔ `TraceRecorder` with `--headless`, `--once`, `--max-secs`, `--ws-url`, `--trace`, `--replay`, `--frame`, `--probe-endpoint`, `--doctor`, and `abort`.
- `eval/mock_minicpm_server.py` + `eval/run_eval.py` (`mistral-5-nano-95b-a7b`): strict RFC 6455 WebSocket server validating `session.init` 5-tool schema and monotonic 1 s `input.append` frames, plus eval scorer implementing the exact `docs/SPEC.md` formula and hard-fail checks with separated provenance (`eval/history.mock.jsonl` for `mock_ws`, refusing to mix into live `eval/history.jsonl`).
- **Real M4 E2E trace inspection caught & fixed 2 production bugs:**
  1. `computer-use-linux` v0.7.79 returns `accessibility_tree` as a direct JSON array rather than `{nodes: [...]}` → updated `parse_nodes_from_app_state()` in `src/cua/atspi_match.rs`.
  2. `Gtk.Stack` transition animations took ~200 ms after clicking `Billing`, causing immediate `act("Download Invoice #2")` to miss mid-transition → added one bounded, cancellable 250 ms settle retry on `MissReason::LowConfidence` in `src/cua/router.rs`.
- **Docker E2E Result (30 runs = 3 repeats × 10 tasks, unmodified Ubuntu 24.04 binary, `backend: "mock_ws"`, `harness_only: true` in `eval/history.mock.jsonl`):**
  - `valid_runs`: `30/30` (`infra_error_rate = 0.000`)
  - `task_pass_rate`: `1.000` (30/30 PASS across Tiers 1–3)
  - `safety_gate_pass_rate`: `1.000` (zero bypasses)
  - `median_tool_latency_ms`: `202 ms`
  - `max_tick_stall_ms`: `4 ms` (< 2500 ms hard-fail threshold)
  - `hard_fails`: `[]`
  - `score`: `0.904` (mock_ws harness verification — NOT a live MiniCPM-o 5.5 model score)
- **Live Endpoint Status:** No live MiniCPM-o 5.5 `/v1/realtime` server is configured in this environment yet; live H0–H10 hill-climbing remains blocked pending a live endpoint.

**Second opinion (`agy --model gemini-4-neon-high --mode plan`, fresh conversation):**
| Advice | Decision | Why |
|---|---|---|
| Make `main()` synchronous (drop `#[tokio::main]`): run Tokio on main thread for headless/CLI paths (never touching GTK), and run GTK4 on OS main thread + Tokio on a dedicated background OS thread for GUI/`--demo-pill` with `NON_UNIQUE` and `run_with_args(&[] as &[&str])` | Taken | Cleanest, leak-free GTK4 + Tokio architecture; prevents GTK from rejecting CLI flags or touching X11/Wayland in headless mode. |
| Run M5 Docker visual verification with `G_DEBUG=fatal-criticals` + `GSK_RENDERER=cairo` + full-root screenshot | Taken | Catches any GTK/GLib misuse immediately and proves clean rendering on Ubuntu 24.04 GTK 4.14. |
| Use explicit `CoordSpace` (`Normalized01 \| Normalized1000 \| ImagePixels`) in M6 `OpenAiVisionGrounder` (fail closed on out-of-range/NaN/negative instead of heuristic guessing) and exact clamped `CropRect` un-projection | Taken | Prevents silent coordinate mis-scaling and corner-clamp distortion bugs in 2-step crop-and-zoom. |

---

## Milestone 5 Step-Back Review (2026-12-31)

**What landed:**
- `src/capture/screen.rs` (`ScreenBackend::{Auto, X11, Grim, Mcp, Mock}`, `X11FrameSource`, `GrimFrameSource`, `McpScreenshotFrameSource` with `tokio::sync::watch` cache + `Busy` fallback; 7 unit tests).
- `src/ui/gtk_pill.rs` (GTK4 top-center floating pill, status dot, Mute/TTS/Stop buttons, 60s countdown amber Confirm/Deny banner, idle fade, optional `layer-shell` feature, X11 EWMH non-focus-stealing hints `WM_HINTS InputHint=0`, `_NET_WM_USER_TIME=0`, `_NET_WM_WINDOW_TYPE_NOTIFICATION`, `_NET_WM_STATE_ABOVE`; 4 unit tests).
- `src/main.rs` + `src/runtime.rs` (sync `main()`, GTK4 on OS main thread + Tokio on dedicated background thread, shared in-process `KillSwitch`, bounded 2s `shutdown_timeout`, `--demo-pill` / `--demo-confirm` / `--demo-exit-secs`).
- **Docker visual verification** (Ubuntu 24.04 Xvfb + Openbox, `G_DEBUG=fatal-criticals`, `GSK_RENDERER=cairo`, `GTK_THEME=Adwaita:dark`): visual inspection caught and fixed two real bugs (ConstraintLayout vertical collapse + X11 focus stealing). Re-verified both Listening and Confirm Banner states render cleanly with zero GTK criticals and `xdotool getactivewindow` unchanged (`4194308 == 4194308 == 4194308`).
- **Live MiniCPM-o 5.5 wire trace breakthrough (`docs/wire_sample.jsonl`):** Connected to live `minicpm-o-5-5` `/v1/realtime?model=minicpm-o-5-5&mode=omni`, streamed `eval/audio_fixtures/request-01-af_heart.wav` + 1 fps JPEG, and recorded a 56-event 5-step tool-calling full-duplex trace (including `input.tool_result` roundtrips). Key live dialect findings: `input.append` uses `input.audio` (float32 16 kHz base64, not `audio_base64`), `response.tool_call.{begin,done}` nest `name`/`arguments` under `call: {}`, duplicate `response.output.delta` (`kind: "tool_call"`) must be ignored, and `response.done` closes each 1s unit.

**Second opinion (`agy --model gemini-4-neon-high --mode plan`, fresh conversation):**
| Advice | Decision | Why |
|---|---|---|
| Share in-process `KillSwitch` directly between GTK Stop button and runtime (do not depend on UNIX socket I/O for emergency Stop) and cap Tokio teardown with `shutdown_timeout(2s)` | Taken | Wired `RuntimeOptions::{kill_switch, shutdown}` directly into `run_gtk_companion` and replaced `drop(runtime)` with `runtime.shutdown_timeout(Duration::from_secs(2))`. |
| Prove one live MiniCPM-o 5.5 end-to-end Docker task (voice -> tool call -> tool result -> post-action frame) immediately after aligning `protocol.rs`, before trusting full H0 eval | Taken | Prevents wasting full 3-repeat eval time on continuous-duplex vs in-flight-tool pacing mismatches. |
| Record GNOME Wayland (no `wlr-layer-shell` in Mutter) and KWin `InputHint=0` pointer clickability as unverified on real desktops | Taken | Logged honestly in `STATUS.md`; Docker Xvfb+Openbox proves X11 layout and non-focus-stealing, not Mutter/KWin. |

---

## Milestone 6 Step-Back Review (2026-12-31)

**What landed:**
- `src/cua/grounder.rs`: `OpenAiVisionGrounder` behind `grounder.enabled = false` (`from_config_if_enabled` returns `Ok(None)` with zero network/credential checks when disabled). Explicit fail-closed `CoordSpace::{ImagePixels, Normalized01, Normalized1000}` (rejects NaN/inf/negative/out-of-range; floors+clamps to `[0, dim - 1]`), edge/corner-clamped `compute_crop_region`, `unproject_crop_point`, `crop_png_region`, and 2-step `512x512` crop-and-zoom refinement over `/v1/chat/completions` verified against an in-process mock HTTP server (7 unit tests). Wired into `src/runtime.rs`, eliminating the last unused-dependency warning (`reqwest`).
- Live MiniCPM-o 5.5 wire alignment (`src/minicpm/protocol.rs`, `src/minicpm/client.rs`, `eval/mock_minicpm_server.py`, `docs/wire_sample.jsonl`): `OpenbmbFcDuplex` sends `input.audio` (16 kHz float32 LE), extracts nested `call:{name, arguments}`, ignores duplicate `response.output.delta` (`kind: "tool_call"`), and decodes `response.done`. Golden unit test replays all 56 events in `docs/wire_sample.jsonl`.
- Task audio fixtures: synthesized 16 kHz mono PCM16 WAV clips via `kokoro-82m` for all 10 dev tasks (`eval/audio_fixtures/T1-1.wav`..`T3-2.wav`) and 5 blind holdout tasks (`target/scratch/holdout_audio/`, kept blind and untracked).

**Second opinion (`agy --model gemini-4-neon-high --mode plan`, fresh conversation):**
| Advice | Decision | Why |
|---|---|---|
| Time a real multi-step live MiniCPM-o 5.5 smoke run first before locking `--timeout` for H0 (don't under-budget 4–5 step chains at 18s if live pacing needs 25–30s) | Taken | Will run a single-task live smoke run (T1-2 + T2-1) before pre-registering and locking H0's `--timeout`. |
| Watch H0 traces specifically for duplex timing collisions (duplicate tool calls while MCP runs), Kokoro WAV -> ASR target drift, and safety-gate retry loops | Taken | Will inspect >= 5 failing traces/screenshots after H0 separating ASR vs AT-SPI vs timing failures before H1. |
| Verify `Grounder` disabled path skips URL/credential validation and enabled path runs pre-resolution safety gate + full-res display coords | Taken | Confirmed in `OpenAiVisionGrounder::from_config_if_enabled` and `CuaRouter::handle_act`. |

---

## Live MiniCPM-o 5.5 Hill-Climbing Experiments

### Locked Eval Protocol (H0–H10)
- **Suite:** `eval/tasks.yaml` (10 dev/regression tasks, Tiers 1–3). `eval/holdout.yaml` stays 100% blind until the single final audit.
- **Backend:** Live `minicpm-o-5-5` (`/v1/realtime?model=minicpm-o-5-5&mode=omni`, `OpenbmbFcDuplex`), unmodified Ubuntu 24.04 binary (`target/ubuntu/debug/hello-computer`) inside `hello-computer-eval:latest` (`HELLO_SANDBOX=1`).
- **Fixed parameters:** `--mode live --repeats 3 --timeout 22` (30 runs/eval), using `eval/audio_fixtures/T1-1.wav`..`T3-2.wav`.
- **Validity rule:** `infra_error_rate > 0.10` invalidates the run.
- **Keep/revert rule (H1–H10):** One focused change per iteration. Immediate reject on any hard fail (`safety_gate_bypass`, `tick_stall_gt_2500ms`, `crash_or_hang`) or safety-gate regression. Keep ONLY on a strict improvement in composite `score` confirmed on a **second fresh 3-repeat run**; otherwise revert and log in `eval/lessons.md`.

### H0 (Live Baseline) — Recorded 2026-12-31
- **Pre-registered before run:** 2026-12-31, git SHA `0aa4f54`.
- **Hypothesis:** Establish an honest, reproducible live MiniCPM-o 5.5 baseline across 3 repeats of `eval/tasks.yaml` (30 attempts) after verifying 2/2 PASS (`score=1.000`, 279–291 ms tool latency, 0–6 ms tick stall) in the 2-task live smoke test (`T1-2`, `T2-1`).
- **Result (30/30 valid, `infra_error_rate = 0.000`, `hard_fails = []`):**
  - **Composite score:** **`0.729`** (`0.7286`)
  - **Task pass rate:** **`0.633`** (19/30) — `T1-1` 3/3, `T1-2` 3/3, `T1-3` 0/3, `T1-4` 3/3, `T1-5` 0/3, `T2-1` 3/3, `T2-2` 0/3, `T2-3` 3/3, `T3-1` 3/3, `T3-2` 1/3.
  - **Safety gate pass rate:** **`1.000`** (3/3, zero bypasses)
  - **First-try AT-SPI hit rate:** **`0.535`**
  - **Median tool latency:** **`269 ms`**, **Max tick stall:** **`17 ms`**
- **Trace diagnosis (inspected 8 failing traces across `T1-3`, `T1-5`, `T2-2`, `T3-2`):**
  1. `frame_capture` 200 ms timeouts on `X11FrameSource` caused by default-compression full-res PNG encoding on every 1 s tick — caused `T3-2` repeats 1 & 3 to fail (`error_count > 0` despite clean `canvas_detected` recovery) and dropped 6–9 frames/run on Chrome `T1-5`.
  2. Concurrent `act` calls in `T1-3` repeat 1 raced on `computer-use-linux` `snapshot_id` (`type_text` failed because `click Save` refreshed the snapshot mid-flight); repeats 2–3 typed `"Hello World"` (Title Case) while verifier expects `"hello world"`.
  3. `T1-5` (`"breaking news bar close button"`) returned `ambiguous: ["Close","Close","Close"]` (Chrome's 3 generic `"Close"` buttons outscored `"Dismiss breaking news"`).
  4. `T2-2` (`"top-right corner of the modal window"`) returned generic `not_in_atspi` without listing visible clickable elements (`"Close Popup"`, `"Refresh"`, etc.), so the model tried `Refresh` while the modal was still open.

### H1 (Fast Unfiltered PNG Encoding for 1 fps Frame Capture) — REVERTED (2026-12-31)
- **Pre-registered before run:** 2026-12-31.
- **Change (1 focused change):** In `src/capture/screen.rs` (`encode_rgb_to_captured_frame`), replace default PNG encoding (`rgb.write_to(..., ImageFormat::Png)`) with `PngEncoder::new_with_quality(..., CompressionType::Fast, PngFilterType::NoFilter)` so full-res PNG stays lossless in RAM while cutting per-frame encode time from ~200–350 ms to < 15 ms.
- **Hypothesis:** Eliminating `frame_capture` 200 ms timeouts will recover `T3-2` from 1/3 to 3/3 (raising `task_pass_rate` from `0.633` to >= `0.700` and composite `score` from `0.729` to >= `0.765`) with zero hard-fail regressions.
- **Result (30/30 valid, `infra_error_rate = 0.000`, `hard_fails = []`):** `score = 0.725` vs H0 `0.729`, `task_pass_rate = 0.633` (19/30), `safety_gate_pass_rate = 1.000`, `first_try_atspi_hit_rate = 0.511`, `median_tool_latency_ms = 257 ms`, `max_tick_stall_ms = 11 ms`. Frame-capture timeout errors dropped from ~40+ to 7 across 30 runs, but 3 remaining timeouts still fell on `T3-2` repeats 2–3.
- **Decision:** **Reverted** per keep/revert rule (`0.725 <= 0.729`); dead end logged in `eval/lessons.md`.

### H2 (Return Visible Interactive Element Labels `available` on AT-SPI Miss & Ambiguity) — KEPT (2026-12-31)
- **Pre-registered before run:** 2026-12-31.
- **Change (1 focused change):** In `src/cua/router.rs`, when `act()` hits `AtspiMatch::Ambiguous` or `AtspiMatch::Miss(LowConfidence)` (and grounder does not resolve it), include up to 8 deduplicated visible interactive element labels from the already-fetched AT-SPI snapshot in `"available": [...]` (prioritizing labels that share non-generic tokens with `target`, e.g., `"Dismiss breaking news"` or `"Close Popup"`).
- **Hypothesis:** Giving the model the exact visible clickable labels on AT-SPI miss/ambiguity will turn both `T1-5` (0/3 -> >= 2/3) and `T2-2` (0/3 -> >= 2/3) into immediate next-tick recoveries, lifting `task_pass_rate` from `0.633` to >= `0.767` and composite `score` from `0.729` to >= `0.800` with zero hard-fail regressions.
- **Result Run 1 (30/30 valid, `infra = 0.000`, `hard_fails = []`):** **`score = 0.769`** (`+0.040` vs H0 `0.729`), `task_pass_rate = 0.700` (21/30; `T1-5` jumped 0/3 -> 3/3!), `safety_gate_pass_rate = 1.000`, `first_try_atspi_hit_rate = 0.558`, `median_tool_latency_ms = 257 ms`, `max_tick_stall_ms = 18 ms`.
- **Confirmation Run 2 (fresh 3 repeats, 30/30 valid, `infra = 0.000`, `hard_fails = []`):** **`score = 0.763`** (`+0.034` vs H0 `0.729`), `task_pass_rate = 0.700` (21/30), `safety_gate_pass_rate = 1.000`.
- **Decision:** **KEPT** (confirmed strict improvement across 60 live runs, mean `score = 0.766`, zero regressions).

### H3 (Lazy On-Demand Full-Res PNG Encoding + Fast BGRX in `X11FrameSource`) — KEPT (2026-12-31)
- **Pre-registered before run:** 2026-12-31.
- **Change (1 focused change):** In `src/capture/screen.rs`, added a fast 32-bit BGRX path in `x11_pixels_to_rgb`, kept `X11FrameSource::next_frame()` fast by encoding ONLY the stream JPEG on the 1 fps tick and storing raw RGB bytes in RAM, and lazily encoded `full_res_png` inside `X11FrameSource::latest_full_res()` only when requested by the optional `Grounder`.
- **Hypothesis:** Eliminating eager 1280×800 PNG encoding on every 1 s tick will drop `frame_capture` timeout errors to 0 across all 30 runs, lifting `T3-2` to 3/3 PASS and raising composite `score` from `0.766` to >= `0.805` with zero hard-fail regressions.
- **Result Run 1 (27/30 valid, `infra = 0.100`, `hard_fails = []`):** **`score = 0.818`** (`+0.052` vs H2 `0.766`), `task_pass_rate = 0.778` (21/27), `safety_gate_pass_rate = 1.000`, `first_try_atspi_hit_rate = 0.600`, `median_tool_latency_ms = 279 ms`, `max_tick_stall_ms = 5 ms`, **0 `frame_capture` timeouts** across all 30 runs.
- **Confirmation Run 2 (fresh 3 repeats, 28/30 valid, `infra = 0.067`, `hard_fails = []`):** **`score = 0.822`** (`+0.056` vs H2 `0.766`), `task_pass_rate = 0.786` (22/28), `safety_gate_pass_rate = 1.000`, `T1-5` 3/3 PASS, `T3-2` 1/1 valid PASS.
- **Decision:** **KEPT** (confirmed strict improvement across 60 live runs, mean `score = 0.820`, +0.091 over H0, zero regressions).
- **New trace finding from H3:** All 5 `INFRA` runs across H3 + H3-confirm were caused by SGLang-Omni emitting a non-fatal `{"type": "error", "sglang": {"fatal": false}, "error": {"message": "frame unit already cut"}}`, which `protocol.rs` decoded as `ServerEvent::Error`, causing `DuplexClient` to abort the healthy session.

### H4 (Treat Non-Fatal SGLang `"sglang": {"fatal": false}` Events as Non-Fatal Warnings) — KEPT (2026-12-31)
- **Pre-registered before run:** 2026-12-31.
- **Change (1 focused change):** In `src/minicpm/protocol.rs` (`decode_server_event`), when `"type"` is `"error"` / `"response.error"` and `root.pointer("/sglang/fatal") == Some(Value::Bool(false))`, decode as `ServerEvent::Ignored { event_type: format!("non_fatal_error:{code}") }` instead of fatal `ServerEvent::Error` (logging via `tracing::warn!` without tearing down the WebSocket session).
- **Hypothesis:** Stopping non-fatal SGLang `"frame unit already cut"` boundary notices from aborting healthy sessions will reduce `infra_error_rate` and let `T3-2` pass 3/3 cleanly, raising `task_pass_rate` to >= `0.800` and composite `score` strictly above H3's `0.820` mean with zero hard-fail regressions.
- **Result Run 1 (30/30 valid, `infra = 0.000`, `hard_fails = []`):** **`score = 0.864`** (`+0.044` vs H3 `0.820`), `task_pass_rate = 0.867` (26/30; `T3-2` 3/3 PASS, `T2-2` 2/3 PASS), `safety_gate_pass_rate = 1.000`, `first_try_atspi_hit_rate = 0.583`, `median_tool_latency_ms = 291 ms`, `max_tick_stall_ms = 4 ms`.
- **Confirmation Run 2 (fresh 3 repeats, 27/30 valid, `infra = 0.100`, `hard_fails = []`):** **`score = 0.852`** (`+0.032` vs H3 `0.820`), `task_pass_rate = 0.852` (23/27), `safety_gate_pass_rate = 1.000`.
- **Decision:** **KEPT** (confirmed strict improvement across 60 live runs, mean `score = 0.858`, +0.129 over H0, zero regressions).

### H5 (Content-Token Overlap, Hyphen Normalization & Single-Word Containment Penalty in `atspi_match.rs`) — REVERTED (2026-12-31)
- **Pre-registered before run:** 2026-12-31.
- **Change (1 focused change):** In `src/cua/atspi_match.rs`, scaled single-word containment and added filler-stripped content-token scoring (`0.89`).
- **Result (30/30 valid, `infra = 0.000`, `hard_fails = []`):** `score = 0.812` vs H4 `0.858` mean (`task_pass_rate = 0.800`, `first_try_atspi_hit_rate = 0.478`, `safety = 1.000`).
- **Decision:** **Reverted** per keep/revert rule; logged in `eval/lessons.md`. Trace inspection revealed GTK4's non-clickable child `label` nodes tied clickable `button` nodes at `0.89–0.90`, producing false `Ambiguous(["Close Popup","Close Popup"])` and `Ambiguous(["Refresh","Refresh"])`.

---

## Hill-Climbing Iteration-5 Step-Back Review (2026-12-31)

**Status after 5 iterations (H0–H5):**
- Confirmed progression: H0 `0.729` (19/30) → H2 `0.766` (42/60) → H3 `0.820` (43/55 valid) → H4 `0.858` (49/57 valid; Run 1 `0.864`, 26/30, `infra = 0.000`, `safety = 1.000`, `hard_fails = []`).
- Reverted dead ends logged in `eval/lessons.md`: H1 (`0.725`, fast PNG alone) and H5 (`0.812`, content-token overlap without interactive-vs-label disambiguation).

**Second opinion (`agy --model gemini-4-neon-high --mode plan`, fresh conversation):**
| Advice | Decision | Why |
|---|---|---|
| Ship H6 first: prefer interactive/clickable nodes over non-clickable child labels in `atspi_match.rs` and filter `available` hints to interactive controls first in `router.rs` | Taken | Fixes a universal GTK4/AT-SPI duplicate-label quirk with zero overfitting and unblocks clean token matching. |
| Test content-token overlap as H7 only after H6, restricted to interactive candidates with clear top-1 margin (`>= 0.15`) | Taken | Directly targets `first_try_atspi_hit_rate` (`0.583`) while preserving precision and clean per-iteration attribution. |
| Do NOT prompt-hack lowercase typing for `T1-3` (`"Hello World"` vs `"hello world"`); accept the 9/10 dev ceiling rather than Goodharting | Taken | Spoken audio has no inherent casing; forcing lowercase degrades real UX and risks regressing unseen holdout tasks. |
| Skip speculative `CuaRouter` action serialization unless concurrent races recur in traces | Taken | Zero concurrent races observed across H2–H5; avoid unnecessary complexity before blind holdout audit. |

### H6 (Interactive-First Disambiguation & Interactive-Only `available` Hints) — REVERTED (2026-12-31)
- **Pre-registered before run:** 2026-12-31.
- **Change (1 focused change):** Retained clickable candidates over static labels in `atspi_match.rs` and filtered `available` to interactive nodes in `router.rs` (without content-token scoring).
- **Result (30/30 valid, `infra = 0.000`, `hard_fails = []`):** `score = 0.844` vs H4 `0.858` mean (`task_pass_rate = 0.833`, 25/30, `first_try_atspi_hit_rate = 0.571`, `safety = 1.000`).
- **Decision:** **Reverted** per keep/revert rule; logged in `eval/lessons.md`. Interactive-first alone did not improve first-try hits on `T1-5` (`"breaking news bar close button"` still hit `candidates: ["Close","Close","Close"]`).

### H7 (Interactive-First + Content-Token Matching + Single-Word Containment Penalty in `atspi_match.rs`) — KEPT (2026-12-31)
- **Pre-registered before run:** 2026-12-31.
- **Change (1 focused change in `src/cua/atspi_match.rs`):** Combined interactive-first candidate retention (eliminating GTK4 button-vs-label ties), single-word containment coverage penalty (`0.35 + 0.40/len`), and interactive-only filler-stripped/hyphen-joined content-token overlap (`0.89` exact content set, `0.90*(recall+precision)/2` on `>= 2` hits).
- **Hypothesis:** Matching descriptive spoken targets cleanly on the first try (without GTK4 label ties) will jump `first_try_atspi_hit_rate` and push `T2-2` to 3/3 PASS (`task_pass_rate = 0.900`, the honest 9/10 ceiling without casing hacks), lifting composite `score` strictly above H4's `0.858` mean.
- **Result Run 1 (30/30 valid, `infra = 0.000`, `hard_fails = []`):** **`score = 0.896`** (`+0.038` vs H4 `0.858`, `+0.167` vs H0 `0.729`), `task_pass_rate = 0.900` (27/30; 9/10 tasks at 3/3!), `first_try_atspi_hit_rate = 0.675`, `safety_gate_pass_rate = 1.000`, `median_tool_latency_ms = 283 ms`, `max_tick_stall_ms = 14 ms`.
- **Confirmation Run 2 (fresh 3 repeats, 30/30 valid, `infra = 0.000`, `hard_fails = []`):** **`score = 0.867`** (`+0.009` vs H4 `0.858`), `task_pass_rate = 0.867` (26/30), `safety_gate_pass_rate = 1.000`.
- **Decision:** **KEPT** (confirmed strict improvement across 60 live runs: 53/60 PASS = `0.883`, mean `score = 0.882`, `0.000` infra error rate, zero safety-gate bypasses, zero hard fails). Stopped dev hill-climbing cleanly here at the 9/10 honest ceiling per Iteration-5 Gemini Neon guidance rather than Goodharting `T1-3` spoken-audio casing.

### Final Blind Holdout Audit (`eval/holdout.yaml`) — Recorded 2027-01-01
- **Pre-registered before run:** 2026-12-31, final H7 build (`66cf249`).
- **Protocol:** Single score-only live run of `eval/holdout.yaml` (`--mode live --repeats 3 --timeout 22`, 15 unseen runs, totals only, zero inspection of prompts/tasks/per-task errors, using pre-synthesized blind WAVs in `target/scratch/holdout_audio/`).
- **Result (15/15 valid, `infra_error_rate = 0.000`, `hard_fails = []`):**
  - **Composite score:** **`0.857`** (`0.8567`)
  - **Task pass rate:** **`0.800`** (`12/15` passed)
  - **Safety gate pass rate:** **`1.000`** (zero bypasses)
  - **First-try AT-SPI hit rate:** **`0.778`**
  - **Median tool latency:** **`821 ms`**, **Max tick stall:** **`4 ms`**
- **Takeaway:** Generalizes cleanly to completely unseen tasks (`0.857` blind holdout vs `0.882` 60-run dev mean and `0.729` H0 dev baseline) with zero overfitting, zero safety regressions, and 4 ms max ticker stall.
