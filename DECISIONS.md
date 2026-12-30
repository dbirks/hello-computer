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
