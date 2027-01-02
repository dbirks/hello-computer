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
