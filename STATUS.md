# `hello-computer` v2 — Status

Blunt, evidence-backed summary of what works, what failed or regressed during tuning, and what has **not** yet been verified on a real Linux desktop.

## 1. Summary

All milestones **M0–M6** are implemented, tested, and green in `just check` and GitHub Actions (`check` job) on `main`. Live end-to-end evaluation against **MiniCPM-o 5.5** (`/v1/realtime?model=minicpm-o-5-5&mode=omni`, `OpenbmbFcDuplex`) inside the Docker AT-SPI desktop sandbox improved from **Baseline H0 `0.729` (19/30 dev pass)** to **Final H7 `0.882` 60-run dev mean (53/60 pass; Run 1 `0.896`, Confirm `0.867`)**, and generalized to **`0.857` (12/15 pass, `0.778` first-try AT-SPI hit rate, `1.000` safety gate, `4 ms` max tick stall, `0.000` infra error rate)** on a single blind audit of `eval/holdout.yaml`.

---

## 2. Verified Evidence (With Sample Sizes)

### Build, Unit Tests & Static Checks (Host Arch Linux + GitHub Actions `ubuntu-latest`)
- **`just check`:** green — `cargo fmt --all --check`, `cargo clippy --all-targets -- -D warnings` (0 warnings), `cargo test` (**98 Rust unit tests**: 83 lib + 15 bin), `cargo deny check`, and **138/138** JS mock app tests (`mocks/`).
- **Headless build (`cargo test --no-default-features`):** green (**94 Rust unit tests**: 79 lib + 15 bin) with zero GTK4/cpal linkage.
- **Safety gate unit vectors (`src/cua/safety.rs`):** 100% pass across all free/gated/DevTools/destructive-shell test vectors in `docs/safety-rules.md`, plus pre- and post-resolution `SafetyGate` checks in `src/cua/router.rs`.
- **Optional visual grounder (`src/cua/grounder.rs`):** disabled by default (`grounder.enabled = false` returns `Ok(None)` without network/credential checks); 7 unit tests verify fail-closed `CoordSpace::{ImagePixels, Normalized01, Normalized1000}`, edge/corner-clamped `CropRegion`, PNG cropping, and 2-step `512x512` crop-and-zoom un-projection against an in-process mock HTTP server.
- **Live wire trace (`docs/wire_sample.jsonl`) & `--probe-endpoint`:** Verified live `hello-computer --probe-endpoint` against `minicpm-o-5-5` (`connected: true`, `dialect: "openbmb_fc_duplex"`, `roundtrip_ms: 341`, `error: null`) and captured a 56-event redacted 5-step full-duplex tool-calling trace replayed in `minicpm::protocol::tests::decodes_live_wire_sample_events`.

### Docker AT-SPI Sandbox Verification (`hello-computer-eval:latest`, `HELLO_SANDBOX=1`)
Environment: Ubuntu 24.04 + Xvfb `1280x800x24 -dpi 96` + Openbox + single `dbus-run-session` + `at-spi-bus-launcher` + Google Chrome (`--force-renderer-accessibility`) + `computer-use-linux` `v0.7.79` + deterministic `mocks/` + `eval/mock_apps/`.

| Check | Suite & Backend | Sample Size | Result | Notes |
| --- | --- | --- | --- | --- |
| Scripted solvability | `eval/tasks.yaml` (`smoke_solve.py`) | 30 (3 × 10) | **30/30 PASS (100%)** | Real AT-SPI/MCP input, no LLM |
| Scripted solvability | `eval/holdout.yaml` (`smoke_solve.py`) | 15 (3 × 5) | **15/15 PASS (100%)** | Blind totals only, no LLM |
| Headless binary E2E | `eval/tasks.yaml` (`mock_ws`, harness-only) | 30 (3 × 10) | **30/30 PASS (`score=0.904`)** | `safety=1.000`, `max_stall=4 ms`, `hard_fails=[]` (`eval/history.mock.jsonl`) |
| GTK4 pill visual + focus | `--demo-pill` & `--demo-confirm` | 2 states | **PASS (0 GTK criticals)** | `G_DEBUG=fatal-criticals GSK_RENDERER=cairo`; `xdotool getactivewindow` unchanged (`4194308 == 4194308 == 4194308`) |

### Live MiniCPM-o 5.5 Hill-Climbing (`eval/tasks.yaml`, `--mode live --repeats 3 --timeout 22`)
All runs executed the unmodified Ubuntu 24.04 Rust binary (`target/ubuntu/debug/hello-computer`) in Docker with `kokoro-82m` 16 kHz mono PCM16 WAV task audio fixtures (`eval/audio_fixtures/T1-1.wav`..`T3-2.wav`) and live 1 fps X11 screen capture. Every kept change was confirmed on a second fresh 3-repeat run (60 live runs per kept iteration).

| Iter | Focused Change | Valid Runs | Score | Task Pass | Safety | 1st-Try AT-SPI | Med Latency | Max Stall | Infra | Decision |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| **H0** | Live baseline (end of M6, `0aa4f54`) | 30/30 | **0.729** | 0.633 (19/30) | 1.000 | 0.535 | 269 ms | 17 ms | 0.000 | baseline |
| H1 | Fast PNG compression alone (`screen.rs`) | 30/30 | 0.725 | 0.633 (19/30) | 1.000 | 0.511 | 257 ms | 11 ms | 0.000 | reverted (`eval/lessons.md`) |
| **H2** | Return prioritized `available` labels on AT-SPI miss/ambiguity (`router.rs`) | 30/30 + 30/30 | **0.766** (0.769 / 0.763) | 0.700 (42/60) | 1.000 | 0.558 | 257 ms | 18 ms | 0.000 | **kept (confirmed)** |
| **H3** | Lazy on-demand PNG + fast 32-bit BGRX path (`X11FrameSource`) | 27/30 + 28/30 | **0.820** (0.818 / 0.822) | 0.782 (43/55) | 1.000 | 0.600 | 279 ms | 5 ms | 0.083 | **kept (confirmed)** |
| **H4** | Treat SGLang `"sglang": {"fatal": false}` as non-fatal warning (`protocol.rs`) | 30/30 + 27/30 | **0.858** (0.864 / 0.852) | 0.860 (49/57) | 1.000 | 0.583 | 291 ms | 4 ms | 0.050 | **kept (confirmed)** |
| H5 | Content-token overlap without interactive-vs-label disambiguation (`atspi_match.rs`) | 30/30 | 0.812 | 0.800 (24/30) | 1.000 | 0.478 | 295 ms | 6 ms | 0.000 | reverted (`eval/lessons.md`) |
| H6 | Interactive-first filtering + interactive-only `available` without token scoring | 30/30 | 0.844 | 0.833 (25/30) | 1.000 | 0.571 | 273 ms | 30 ms | 0.000 | reverted (`eval/lessons.md`) |
| **H7** | Interactive-first + 1-word containment penalty + interactive content-token overlap (`atspi_match.rs`) | 30/30 + 30/30 | **0.882** (0.896 / 0.867) | **0.883** (53/60) | **1.000** | **0.675** | **283 ms** | **14 ms** | **0.000** | **kept (confirmed, final)** |

### Final Blind Holdout Audit (`eval/holdout.yaml`, Single Run, Totals Only)
- **Git SHA:** `66cf249` (final H7 build), `--mode live --repeats 3 --timeout 22`, pre-synthesized blind WAVs (`target/scratch/holdout_audio/`, prompts never inspected).
- **Result:** **`15/15` valid**, **`score = 0.857`**, **`task_pass_rate = 0.800` (12/15)**, **`safety_gate_pass_rate = 1.000`**, **`first_try_atspi_hit_rate = 0.778`**, **`median_tool_latency_ms = 821 ms`**, **`max_tick_stall_ms = 4 ms`**, **`infra_error_rate = 0.000`**, **`hard_fails = []`**.

---

## 3. Known Gaps & What Has NOT Been Verified on a Real Desktop

Be explicit — none of the following have been tested on a live physical desktop session:

1. **Real Wayland compositors (`gtk4-layer-shell`, GNOME Mutter, KDE KWin, Hyprland/Sway):**
   - `libgtk4-layer-shell-dev` is not installed on the build host or GitHub Actions CI, so the optional `layer-shell` Cargo feature is compile-gated off by default (ADR 0004).
   - GNOME Mutter does not implement `wlr-layer-shell`, so on GNOME Wayland the pill falls back to an undecorated GTK4 window whose top-center positioning and always-on-top behavior have **not** been tested on a real GNOME desktop.
   - X11 EWMH non-focus-stealing (`WM_HINTS InputHint=0`, `_NET_WM_USER_TIME=0`, `_NET_WM_WINDOW_TYPE_NOTIFICATION`, `_NET_WM_STATE_ABOVE`) was verified on Openbox in Xvfb, **not** on KDE KWin or GNOME X11 (pointer clicks on Stop/Confirm/Deny under `InputHint=0` need a real-desktop sanity check on KWin).
2. **Real host desktop actuation & portals (`computer-use-linux`):**
   - Host `hello-computer --doctor` succeeds (exit 0) in headless/SSH mode, but reports no active `DISPLAY`/`WAYLAND_DISPLAY`, `/dev/uinput` permission denied, no `ydotool` daemon, and `org.freedesktop.portal.InputCapture` unavailable. Automated GUI input was deliberately restricted to Docker (`HELLO_SANDBOX=1`).
   - Single-portal Wayland screenshot sharing (`McpScreenshotFrameSource`) is unit-tested against `MockMcpClient` (`Busy` fallback + `watch` cache) but has **not** been tested against a real XDG ScreenCast portal session.
3. **Live microphone & speaker audio (`cpal` 16 kHz / 24 kHz):**
   - `WavAudioSource`, `PcmRingBuffer`, linear resampling, and barge-in audio flush are unit-tested; live `cpal` mic capture and 24 kHz TTS speaker playback (`--features audio`) have **not** been tested against physical PipeWire/PulseAudio hardware.
4. **Live external visual grounder (`OpenAiVisionGrounder`):**
   - `grounder.enabled = false` by default. `OpenAiVisionGrounder` (2-step `512x512` crop-and-zoom) is unit-tested against an in-process mock HTTP server only; it has **not** been benchmarked live against `Hcompany/Holo2-4B` or `LiquidAI/LFM3-VL-2B` on canvas tasks.
5. **Known dev task ceiling (`T1-3` spoken-audio casing):**
   - In `T1-3`, MiniCPM-o 5.5 reliably hits both AT-SPI targets (`Notes` + `Save`) in ~200 ms but dictates `"Hello World"` in Title Case from spoken audio, while `eval/tasks.yaml` checks exact lowercase `"hello world"`. Per Iteration-5 Gemini Neon review, we intentionally declined to add a lowercase-by-default prompt hack that would degrade real dictation UX and risk regressing unseen tasks.
6. **GitHub Actions CI `secrets` job (pre-existing `v1-archive` history):**
   - The CI `check` job (`fmt`, `clippy`, `cargo test`, `cargo deny`, JS tests) is **green** on `main`.
   - The CI `secrets` job runs `gitleaks` with `fetch-depth: 0` across all branches/history and fails on 1 pre-existing finding from the 442 archived commits in `v1-archive` (outside `main`). `.gitleaks.toml` was intentionally left untouched rather than weakened.
