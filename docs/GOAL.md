# Goal: Build and Verify `hello-computer` v3

Living implementation and verification plan for `hello-computer` v3 (**SkyCUA-27B** `/v1/cua/act` + **MiniCPM-o 5.5** `/v1/realtime` + **Rust + Tauri v2**).

Detailed logs and Gemini Neon step-back reviews go in [DECISIONS.md](../DECISIONS.md). Blunt evidence-backed status goes in [STATUS.md](../STATUS.md).

## Phase Gates

Execute strictly in order, committing at each green gate (`just check` passes, plus Docker E2E checks from Phase 0 onward):

| Phase | Scope | Exit Gate | Status |
| --- | --- | --- | --- |
| **Phase 0** | Repo recon, protocol freeze, Docker Tauri v2 sandbox & 3-window spike | Upstream `Accio-org/SkyCUA` v1 & live `minicpm-o-5-5` schemas locked in `docs/PROTOCOL_NOTES.md`; `harness/Dockerfile` (Ubuntu 24.04 + WebKit2GTK 4.1 + Xvfb + Openbox + Chrome) builds; minimal Tauri v2 `pill` + `overlay` + `debug` launch cleanly inside Xvfb without GTK panics and click-through verified (`set_ignore_cursor_events(true)` after map) | in_progress (protocol frozen & core contract scaffolded; Docker + Tauri spike next) |
| **Phase 1** | Core Engine (`crates/hello-core/src/core/`) | `bus.rs`, `skycua.rs` (upstream v1 multipart), `routing.rs` (9-frame ring + diff + `RoutingState`), `safety.rs` (`docs/safety-rules.md`), `loop_runner.rs` (episode FSM, mode switch, `verify_before_finish`), `recorder.rs` (JSONL); `just check` passes 100% unit + mock-server integration tests | pending |
| **Phase 2** | Platform Abstraction Layer (`crates/hello-core/src/platform/`) | Cross-platform traits + `linux/` X11 (`x11rb`/XSHM/XTest/XI2) & Wayland (`ashpd` portal) backends + capture exclusion + physical takeover watcher (`> 40 px` / double-`Esc` `< 100 ms`), plus `macos/` & `windows/` stubs; Xvfb test confirms `<= 2 px` click accuracy & `< 100 ms` takeover abort | pending |
| **Phase 3** | Voice Layer (`crates/hello-core/src/core/voice/`) | `VoiceController` trait, v3.0 `ptt_stt.rs` (`cpal` + OpenAI-compat `/v1/audio/transcriptions`), v3.1 `minicpm.rs` (dual-dialect `openbmb_fc_duplex` + `openai_compat`, 4 tools, `<= 3000` char output, barge-in flush, background event injection); mock WS tests + live `minicpm-o-5-5` probe pass | pending |
| **Phase 4** | Glassmorphic Tauri v2 UI (`ui/` + `src-tauri/`) | `pill` (`Dual\|Fast\|Think`, Mic/Live, emerald fast / amber slow shimmer, subtitle, safety confirm strip, sentinel flag), `overlay` (click-through SVG glide arrow, ripples, drag vector, keystroke toast), `debug` (live telemetry, sparkline, `RoutingState`, 9-frame filmstrip, MiniCPM feed, Watch-Only toggle, Settings); zero TS/CSS errors + screenshot review in Docker | pending |
| **Phase 5** | Overnight E2E "Act Like a User" & Live Endpoint Verification | Scenarios S1–S7 pass **3× consecutively** in Docker Xvfb (zero flakes, 0 sentinel pixels, `<= 3 px` mean click error, `< 100 ms` takeover abort, safety gate block on `mocks/`); live `minicpm-o-5-5` voice delegation smoke passes (plus live `SkyCUA-27B` Layer 4 smoke if `SKYCUA_URL` is set); `OVERNIGHT_REPORT.md` & `STATUS.md` published | pending |

## Finish Line

1. Phases 0 through 5 are complete and green (`just check` passes locally and in CI on `main`).
2. Docker headless E2E suite (S1–S7) passes **3 consecutive times** with zero flakes, empirical accuracy metrics, and visual screenshots reviewed.
3. Live MiniCPM-o 5.5 full-duplex smoke test (`--probe-minicpm` + audio fixture tool delegation) verified against `minicpm-o-5-5` (and live SkyCUA-27B S1/S2/`mocks/` smoke verified if `SKYCUA_URL` is provided).
4. `OVERNIGHT_REPORT.md` and `STATUS.md` honestly document every verified metric, sample size, and real-desktop caveat (Wayland Mutter/KWin, macOS/Windows readiness checklist).
