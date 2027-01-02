# AGENTS.md — `hello-computer` v3

Operating rules for coding agents and orchestrators working on **`hello-computer` v3** — a native **Rust + Tauri v2** desktop assistant built around **SkyCUA-27B** (`POST /v1/cua/act`, dual-speed fast/slow motor cortex) paired with an optional full-duplex **MiniCPM-o 5.5** (`WS /v1/realtime`) voice/vision foreground.

Read [docs/SPEC.md](docs/SPEC.md), [docs/PROTOCOL_NOTES.md](docs/PROTOCOL_NOTES.md), [docs/DESIGN.md](docs/DESIGN.md), [docs/OVERNIGHT_TEST_HARNESS.md](docs/OVERNIGHT_TEST_HARNESS.md), and [docs/GOAL.md](docs/GOAL.md) before starting.

### Clean Break from v1 & v2

- Branch `v1-archive` holds the original turn-based pixel-only prototype (Mistral/Valen).
- Branch `v2-archive` holds the v2 MiniCPM-o 5.5 + `computer-use-linux` AT-SPI + GTK4 companion.
- **Do not import v1/v2 architecture or loop patterns onto `main`.** Only explicitly ported assets live here:
  - `mocks/` — deterministic, zero-dependency mock web apps (`mail`, `music`, `news`, `shop`, `desktop` with `/__state/<app>` and `/__reset`)
  - `eval/audio_fixtures/` + `scripts/make-voice-fixtures.py` — pre-recorded 16 kHz WAV test clips
  - [docs/safety-rules.md](docs/safety-rules.md) — distilled risky-action policy & test vectors
  - [docs/wire_sample.jsonl](docs/wire_sample.jsonl) — captured real live MiniCPM-o 5.5 56-event wire trace
  - Rust toolchain & lint configs (`rust-toolchain.toml`, `clippy.toml`, `deny.toml`, `scripts/ci-tools.sh`, `.github/dependabot.yml`)

---

## 1. Orchestrator & `pi-orch` Workflow

When acting as the orchestrator:
- **Delegate implementation to `pi` workers** via `~/.agents/skills/pi-orch/scripts/pi-orch` (read the `pi-orch` skill before starting). The orchestrator owns architecture, shared contracts, task briefs, code review, running E2E/live tests, git commits, and pushes. Write code directly only for tiny glue/fixes where a brief costs more than the edit.
- **Recommended active local worker models** (never use `-amd` variants or `david-birks/` prefixes):
  - `collective/mistral-5-nano-95b-a7b` (3–4 parallel slots — Rust/systems, core engine, platform backends, protocol clients)
  - `collective/qwen4-35b-a3b` (3–4 parallel slots — Rust tests, Python harness, Docker, frontend/TS, web research tasks)
  - `collective/muse-glimmer-1-5-30b` (1–2 parallel slots — UI/CSS/SVG, docs, harness/research; ensure unprefixed entry is in `~/.pi/agent/models.json`)
- **Contract first:** Before fanning out parallel workers, commit the module layout, traits, and wire types (`crates/hello-core` + `src-tauri` IPC contract) so workers build against a fixed contract.
- **Disjoint file ownership:** Never assign two concurrent workers to edit the same file. Workers never run git commands.
- **Offload heavy builds & E2E to GitHub Actions (public repo CI-first flow):**
  - Keep **6–10 concurrent `pi` workers** (`PIORCH_MAX=8` to `10`) busy across disjoint modules, frontend, harness, tests, docs, and web-research briefs.
  - **Workers stay lightweight locally:** Workers NEVER run git commands, NEVER run `docker build`, and NEVER compile `src-tauri` locally. Workers only run fast, low-CPU checks (`cargo fmt --check`, `cargo check -p hello-core` or single-module `cargo test -p hello-core <mod>`, `pnpm typecheck`, `node --test`, `python3 -m py_compile`).
  - **Orchestrator offloads heavy builds & Xvfb E2E to GitHub Actions:** After reviewing a worker wave, the orchestrator commits to a feature branch (`ci/<phase>-<slug>`), pushes to GitHub, and watches CI (`gh run watch`, `gh run view --log-failed`, `gh run download`) where free `ubuntu-latest` runners compile `src-tauri` + WebKit2GTK 4.1 + `ui/`, run full `just check`, and run headless `Xvfb` E2E (`S1`–`S7`) with screenshot/trace artifacts. Fast-forward merge green `ci/*` branches into `main` and delete the temp branch.
  - **Reserve the local workstation for:** fast `hello-core` checks + **Layer 4 LIVE Tailscale runs** against `skycua` and `minicpm-o` (which public GHA runners cannot reach). Never run workers against a model endpoint while benchmarking that same endpoint.
- **Commit small and often:** Review every worker diff, run `just check` (and Docker Tauri/E2E checks at phase gates), stage explicit paths (never blind `git add -A` while workers run), commit with a clear message crediting the worker model in plain form (no username prefix), and push to `main`.
- **Step back regularly:** After each milestone/phase gate, stop and ask whether the design is still right. Get a fresh second opinion from Gemini Neon:
  ```sh
  agy --model gemini-4-neon-high --mode plan -p "<concise status + open questions>" </dev/null
  ```
  Start a new conversation each time (no `-c`). Log advice taken or rejected in [DECISIONS.md](DECISIONS.md).

---

## 2. Non-Negotiable Engineering & Verification Ground Rules

1. **Real wire schemas are frozen in [docs/PROTOCOL_NOTES.md](docs/PROTOCOL_NOTES.md):**
   - SkyCUA `/v1/cua/act` follows the exact upstream `Accio-org/SkyCUA` v1 contract (`ActRequest` / `ActResult`, `task`, `observation.image = "current"`, `history`, `history_frames`, `plan.actions`, `route.accepted = "fast" | "native"`).
   - MiniCPM-o 5.5 `/v1/realtime` supports BOTH `openbmb_fc_duplex` (verified live against `minicpm-o-5-5` in `docs/wire_sample.jsonl`) and `openai_compat`.
2. **Never leave verification to the user.** Do not stop after `cargo build` succeeds. You MUST pass all 4 verification layers in [docs/OVERNIGHT_TEST_HARNESS.md](docs/OVERNIGHT_TEST_HARNESS.md)—including headless Docker Xvfb E2E runs where the real app clicks through `harness/target_arena.html` (and `mocks/` apps) like a real user, 3 consecutive times with zero flakes.
3. **Self-healing overnight loop:** When any test, lint, visual check, or E2E assertion fails:
   - Capture the exact error, screenshot, and JSONL flight-recorder slice.
   - Diagnose root cause, fix, and re-run the failing gate plus regression checks.
   - Loop until all gates pass (or record a crisp, reproducible blocker in `STATUS.md` if an external endpoint is unavailable).
4. **Produce honest proof:** Keep [STATUS.md](STATUS.md), [DECISIONS.md](DECISIONS.md), [docs/GOAL.md](docs/GOAL.md), and `OVERNIGHT_REPORT.md` current with exact command outputs, sample sizes, arena pixel accuracy, stall-escalation counts, takeover latency, capture-exclusion proof, and explicit notes on what was NOT verified on a physical desktop.

---

## 3. Documentation & Experiment Discipline

- **ADRs (`docs/adrs/`):** One numbered markdown file per lasting architectural decision. Never silently reverse an ADR — add a new numbered record and mark the old one superseded.
- **Decision log (`DECISIONS.md`):** Record every step-back review, second opinion, and experiment outcome with real numbers and sample sizes. Never delete failed experiments.
- **Living plan (`docs/GOAL.md`):** Keep phase gates and live-endpoint metrics current.
- **Honest status (`STATUS.md`):** Maintain a blunt, evidence-backed summary of what works, what is broken, and what has *not* been verified on a real desktop.

---

## 4. Rust & Frontend House Rules

See [docs/RUST.md](docs/RUST.md) for commands and setup.
- **`unsafe_code = "deny"`** in all Rust crates. Any unavoidable FFI boundary requires a narrow `#[allow(unsafe_code)]` with a `// SAFETY:` comment.
- **No `unwrap()` or `expect()` outside tests** (`clippy.toml` permits them in `#[cfg(test)]` only). Propagate errors with `?`.
- Use `thiserror` for structured library errors (`crates/hello-core`) and `anyhow` at binary/CLI/Tauri command boundaries.
- Log with `tracing`. Never log API keys, private URLs, raw image bytes, or raw audio buffers.
- Keep `just check` green (`fmt`, `clippy -D warnings`, unit tests, `cargo deny`, JS mock tests) before every commit.
- Unit tests must **never** hit live model endpoints or touch the host desktop. Mock `ScreenCapture`, `InputActuator`, `TakeoverWatcher`, HTTP/WebSocket peers, and audio I/O.
- Frontend tooling uses `pnpm` (TypeScript strict mode, zero TS/CSS errors).

---

## 5. Safety & Privacy Hard Limits

- **Never send automated mouse or keyboard input to the host desktop.** All automated GUI runs belong inside the Docker/Xvfb sandbox (`HELLO_SANDBOX=1`).
- **This repository is public.** Never commit API keys, private URLs, personal data, or live user screenshots. Keep credentials in environment variables or untracked local `config.toml` / `.env`.
- **Human always wins (fail-closed safety):**
  - Physical mouse movement `> 40 px` (filtering out our own synthetic moves) or double-tap `Esc` must abort/pause an episode in `< 100 ms`.
  - Deterministic safety confirmation gate ([docs/safety-rules.md](docs/safety-rules.md)) must block risky clicks/hotkeys/typed commands and never auto-approve by voice.
  - Pill and overlay must be excluded/hidden from screenshots sent to SkyCUA.
- **Disk hygiene:** Keep at least 2 GB of free disk space before launching builds or Docker runs. Only delete files created during your own work; ask the owner before removing existing artifacts.
