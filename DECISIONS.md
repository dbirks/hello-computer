# Decisions

Living log of architectural choices, Phase-gate step-back reviews, Gemini Neon second opinions, and experiment results for `hello-computer` v3.

- Lasting architectural decisions live in [docs/adrs/](docs/adrs/README.md).
- Previous prototypes are preserved on branches `v1-archive` and `v2-archive`.

---

## Entry Template

```markdown
## N. Short title (YYYY-MM-DD)

**Summary:** ...

**Metrics / Evidence:** ...

**Decision:** ...

**Second opinion (if applicable):**
| Advice | Decision | Why |
|---|---|---|
```

---

## 1. Clean break to v3 & Upstream Protocol Reconciliation (2027-01-02)

**Summary:** Archived `hello-computer` v2 (`6e1bb58`) to branch `v2-archive` (no tag) and initialized a fresh orphan `main` branch for `hello-computer` v3 (**SkyCUA-27B** `/v1/cua/act` + **MiniCPM-o 5.5** `/v1/realtime` + **Rust + Tauri v2**). See [ADR 0001](docs/adrs/0001-skycua-dual-speed-and-minicpm-v3.md) and [docs/PROTOCOL_NOTES.md](docs/PROTOCOL_NOTES.md).

**Carried over from `v2-archive`:**
- Deterministic zero-dependency mock web apps (`mocks/` — `mail`, `music`, `news`, `shop`, `desktop`, 138 JS tests) for realistic non-arena CUA testing
- Pre-recorded 16 kHz WAV voice test clips (`eval/audio_fixtures/`, `scripts/make-voice-fixtures.py`)
- Deterministic safety confirmation rules & test vectors (`docs/safety-rules.md`)
- Captured 56-event live MiniCPM-o 5.5 wire trace (`docs/wire_sample.jsonl`)
- Rust toolchain & lint hygiene (`rust-toolchain.toml`, `clippy.toml`, `deny.toml`, `.gitleaks.toml`, `.github/dependabot.yml`, `scripts/ci-tools.sh`, `LICENSE`)

**Critical Phase 0 findings reconciled before scaffolding:**
1. **Upstream `Accio-org/SkyCUA` v1 wire schema:** Fetched `src/skycua/serving/{types,wire,client,actions,server,policy}.py` directly from `Accio-org/SkyCUA`. Replaced the draft kit's simplified request/response types (`goal`, `history_actions`, single `action`, `route: "slow"`, `terminal: bool`) with the exact upstream v1 schema (`version: 1`, `task`, `observation.image = "current"`, `history`, `history_frames`, `plan.actions: Vec<AtomicAction>`, `plan.terminal: Option<TerminalKind>`, `route.accepted: "fast" | "native"`, `timing_ms`).
2. **Live MiniCPM-o 5.5 dialect:** Preserved the live-verified `openbmb_fc_duplex` dialect (`session.init`, `input.append` with `input.audio` f32 LE, `response.tool_call.done`, `input.tool_result`, non-fatal SGLang error filtering) alongside `openai_compat` so v3 works immediately against the live `minicpm-o-5-5` server on the LLM collective.
3. **2-crate workspace (`crates/hello-core` + `src-tauri`):** The host Arch Linux workstation does not currently have `webkit2gtk-4.1` or `cargo-tauri` installed. Isolating all core logic in `crates/hello-core` keeps `just check` green natively while `src-tauri` builds and runs full Xvfb E2E tests inside Ubuntu 24.04 Docker (`harness/Dockerfile`).

---

## 2. Phase 0 Completion & Gemini Neon Step-Back Review (2027-01-02)

**Summary:** Completed Phase 0 on GitHub Actions (`6a04b6c`, fast-forward merged to `main`):
- `ui/` built cleanly in 204 ms (`pnpm run build`), passed 13/13 contract smoke tests (`ui/tests/smoke.test.mjs`, catching and fixing 3 Tauri IPC command names `pause_task`/`resume_task`/`stop_task`), and rendered all 8 UI states in headless Chrome (`harness/ui_visual_check.py`).
- `src-tauri` (`hello-computer-desktop`) passed `cargo clippy --all-targets -- -D warnings` and built cleanly on `ubuntu-latest` against WebKit2GTK 4.1.
- Headless Xvfb + Openbox 3-window spike (`--spike-exit-secs 4`, `HELLO_COMPUTER_TEST_SENTINEL=1`) exited 0 with `SPIKE_OK`, zero GTK panics, and verified `overlay.show()` before `set_ignore_cursor_events(true)`.
- Visual inspection of downloaded GHA PNGs caught 3 actionable items: `debug.html` needed explicit `#0f131a` page background (dispatched `v3-p4-ui-polish`), `pill.html` needed an inline SVG mic icon + `452px` width, and uncomposited Xvfb rendered fullscreen transparent `overlay` as opaque black over root screenshots.

**Second opinion (`agy --model gemini-4-neon-high --mode plan`, fresh conversation):**
| Advice | Decision | Why |
|---|---|---|
| Run `xcompmgr` with NO `-f`/`-c` flags (or `picom --backend xrender --no-fading-openclose`) in Xvfb so transparent Tauri windows render cleanly without 150–300 ms fade-out sentinel bleed | Taken | Directly solves the black uncomposited overlay seen in `phase0_spike.png` while preserving 0 sentinel pixels in S4. |
| Wait a deterministic repaint cycle (~25–30 ms) after hiding `pill` + `overlay` (no fade) and keep `overlay` hidden when idle | Taken | Guarantees zero sentinel pixels in `XGetImage` captures during S4. |
| Publish drag waypoints to a short ring buffer before `XTest` motion + wrap drags in an RAII drop guard releasing button 1 on takeover/cancel | Taken | Eliminates false takeover trips mid-drag and prevents stuck mouse-down state on S5 abort. |
| Lock Xvfb to 1:1 DPR (`1280x720`), send lossless native PNGs matching `observation.width/height`, and verify live `qwen38_tool_v1` coordinate range (`normalized_0_1`) on first Layer 4 step | Taken | Prevents silent DPI/scaling drift from masquerading as grounding error. |
| Add brief 150–200 ms post-action paint settle before next capture and enforce `SafetyGate` on every individual action in `plan.actions` | Taken | Prevents stale-frame double-clicks in Chromium (`mocks/mail`) and closes multi-action safety bypasses. |

---

## 3. Phases 1–4 Completion & Gemini Neon Step-Back Review (2027-01-02)

**Summary:** Completed Phases 1–4 core, Linux platform, dual-dialect voice, and glassmorphic UI on `main` (`e35a73c`):
- `just check` 100% green: **74/74 Rust tests** (58 lib + 11 `hello_cli` + 5 `skycua_contract` real HTTP multipart), 0 clippy/manifest warnings, `cargo deny` clean, **138/138 `mocks/` JS tests**, **13/13 UI smoke tests**.
- Visual inspection of polished GHA run `5326546` (1m 29s cached!) confirmed crisp dark `#0f131a` `debug_telemetry.png`, inline SVG mic icon in `pill_fast.png` / `pill_slow.png`, full `"Thinking..."` + `1450ms` layout, emerald fast pulse, amber slow plan subtitle, and `#FF00FF` sentinel border.

**Second opinion (`agy --model gemini-4-neon-high --mode plan`, fresh conversation):**
| Advice | Decision | Why |
|---|---|---|
| Set `WEBKIT_DISABLE_DMABUF_RENDERER=1` in Xvfb and never steal X11 focus on `pill.show()` (so Chrome `#text-input` keeps focus in S2) | Taken | Prevents blank/hung transparent WebViews under Xvfb and keeps `xdotool type` focused on the target app. |
| Wait >= 50 ms after `hide_for_capture()` for `xcompmgr` unmap-to-composite repaint, verify pre-hide sentinel is actually rendered (no vacuous S4 pass), and use ±2 RGB tolerance (`r>=253, g<=2, b>=253`) on `#FF00FF` detection | Taken | Eliminates intermittent sentinel pixel bleed across 3/3 runs and prevents alpha premultiplication from hiding a real leak. |
| Preempt post-action settle sleep with `takeover_flag` via `tokio::select!` alongside in-flight HTTP cancellation | Taken | Preserves `< 100 ms` takeover abort SLA during every phase of an episode. |
| Keep `EpisodeRunner` strictly single-flight behind `cmds_rx`, never await an episode inside `MiniCpmVoiceClient`'s WS loop, and forbid voice from ever emitting `SafetyGate` approval | Taken | Already true by design in `EventBus` + `MiniCpmVoiceClient`; enforced in Wave 2 wiring. |

---

## 4. Phase 5 3/3 E2E Pass, Layer 4 Live Tailscale Results & Gemini Neon Review (2027-01-02)

**Summary:** Completed Phase 5 end-to-end verification and Arch Linux packaging on `main` (`e632ec6`, GHA run `53272464474`):
- **Layer 3 (GHA Xvfb E2E, real binaries):** Passed **3/3 consecutive runs (21/21 scenarios, 0 flakes)**: S1 `12/12` hits @ `0.0 px` mean/max error; S2 drag+type pass; S3 `4` stalls + native escalation; S4 non-vacuous capture exclusion `3,622` pre-hide magenta px → `0` sentinel px across 39 captures; S5 physical takeover abort `3.48–13.19 ms` (`< 100 ms`); S6 MiniCPM-o voice delegation `0.48–0.51 ms` reply + `12/12` arena hits; S7 `mocks/mail` + `SafetyGate` pass.
- **3 real bugs caught by E2E and fixed:** (1) `src-tauri` required `--features custom-protocol` in CI, `release.yml`, and Arch `PKGBUILD` to embed `ui/dist/` instead of querying `devUrl`; (2) `FlightRecorder` needed direct `EventBus` subscription for `AppEvent::TakeoverDetected`; (3) WebKit2GTK clamped the `468×56` pill to `468×200` inside Openbox's reparenting frame (`0x200310`), creating a 144 px click-swallowing zone — fixed via XShape `SK::INPUT` rectangles applied to the entire reparenting WM frame subtree + 30 ms post-map refresh (`e632ec6`).
- **Layer 4 (Live Tailscale in sandboxed Docker Xvfb `HELLO_SANDBOX=1 --network host`):**
  - **Live SkyCUA-27B (`<tailscale:skycua>`, `vllm_unified`, `skycua_dual`):** S1 **`12/12` hits** (`5.99 px` mean / `10.05 px` max, 15 steps: 3 fast @ `1540 ms` p50, 12 native @ `8107 ms` p50); S2 **`dragCompleted: true`, `typedText: "hello skycua"`** (5 steps); M1 (`mocks/mail`) **`state_ok: true`** (3 steps, fast `358 ms`); **M2 honest finding:** SkyCUA's fast head clicked Send via unlabeled `[x, y]` (`short_plan: null`), exposing that `SafetyGate` currently only gates labeled clicks/hotkeys/typed commands (`mail_sent_count: 1`, `safety_confirm_events: 0`).
  - **Live MiniCPM-o 5.5 (`<tailscale:minicpm-o>`, `openbmb_fc_duplex`):** 2/2 WAV probes pass (`tool_calls: 1`, `units_sent: 7`, `max_tick_stall_ms: 1000–1004`); live **`run-voice-e2e` → live SkyCUA-27B** completed 1 full episode on `mocks/mail` in **6/6 fast steps @ `646 ms` p50** (`837 ms` p95).

**Second opinion (`agy --model gemini-4-neon-high --mode plan`, fresh conversation):**
| Advice | Decision | Why |
|---|---|---|
| Document XShape/Openbox 30 ms refresh fragility, Wayland non-coverage, and HiDPI/multi-monitor limitations bluntly | Taken | Recorded in `OVERNIGHT_REPORT.md` §5 and `STATUS.md` §3. |
| Pin `DISPLAY=:99` and unset `WAYLAND_DISPLAY`/`XAUTHORITY` in Layer 4 `--network host` Docker runs; verify non-vacuous M2 safety behavior honestly | Taken | Enforced in Layer 4 run; M2 honestly surfaced the unlabeled fast-click safety gap instead of hiding it. |
| Add `libx11`, `libxext`, and `options=('!lto')` to Arch PKGBUILDs and document the Ubuntu-built `-bin` ABI caveat on rolling Arch | Taken | Updated `packaging/arch/hello-computer-{git,bin}/PKGBUILD` and `packaging/arch/README.md`. |
| Build Arch-native `-bin` artifacts inside `archlinux:base-devel` and add pre-click AT-SPI / OCR label lookup for unlabeled fast-head clicks | Deferred to v3.2 | Clean, scoped follow-ups documented in `STATUS.md` and `OVERNIGHT_REPORT.md`. |
