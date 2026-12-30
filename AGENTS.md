# AGENTS.md — `hello-computer`

Operating rules for coding agents and orchestrators working on `hello-computer`.

## 1. What This Project Is

`hello-computer` is a lightweight Rust Linux desktop companion built around:
- **MiniCPM-o 5.5** over WebSocket (`/v1/realtime`, `fc_duplex: true`) — continuous 16 kHz mic audio + 1 fps screen frames, text-only replies by default (`generate_audio: false`) with a runtime TTS toggle (`24 kHz float32 PCM`).
- **`computer-use-linux` over stdio MCP** — headless Linux actuation (AT-SPI tree queries, window targeting, terminal TTY enrichment, input, and click-ripple/cursor-glide indicator).
- **GTK4 top-center floating pill** — frameless, non-focus-stealing status/reply pill (`gtk4-layer-shell` with GNOME Wayland / X11 fallback).
- **Optional `Grounder` trait** (`grounder.enabled = false` by default) — visual grounding fallback only when AT-SPI misses or hits `<canvas>`.

Read [docs/SPEC.md](docs/SPEC.md) for the full design and [docs/GOAL.md](docs/GOAL.md) for the active plan.

### Clean Break from v1

Branch `v1-archive` holds an earlier turn-based, pixel-only prototype (Mistral/Valen + custom X11/Wayland backend + GNOME extension). **Do not import its architecture, crate structure, or loop patterns onto `main`.** Only explicitly ported assets live here:
- [docs/safety-rules.md](docs/safety-rules.md) — distilled risky-action policy & test vectors
- `mocks/` — deterministic, zero-dependency mock web apps with `/__state/<app>` and `/__reset`
- `eval/audio_fixtures/` — pre-recorded 16 kHz WAV test clips + `scripts/make-voice-fixtures.py`
- Rust toolchain/lint configs (`rust-toolchain.toml`, `clippy.toml`, `deny.toml`)

## 2. Orchestrator & `pi-orch` Workflow

When acting as the orchestrator:
- **Delegate implementation to `pi` workers** via `~/.agents/skills/pi-orch/scripts/pi-orch` (read the `pi-orch` skill before starting). The orchestrator owns architecture, shared contracts, task briefs, code review, running evals, git commits, and pushes. Write code directly only for tiny glue/fixes where a brief costs more than the edit.
- **Contract first:** Before fanning out parallel workers, commit the module layout, traits, and wire/tool types so workers build against a fixed contract.
- **Disjoint file ownership:** Never assign two concurrent workers to edit the same file. Workers never run git commands.
- **Keep worker load sane:** Respect configured worker limits and system RAM/CPU. Never run workers against a model endpoint while benchmarking that same endpoint.
- **Commit small and often:** Review every worker diff, run `just check`, stage explicit paths (never blind `git add -A` while workers run), commit with a clear message crediting the worker model in plain form (no username prefix), and push to `main`.
- **Step back regularly:** After each milestone and every 5 hill-climbing iterations, stop and ask whether the design is still right. Get a fresh second opinion from Gemini Neon:
  ```sh
  agy --model gemini-4-neon-high --mode plan -p "<concise status + open questions>" </dev/null
  ```
  Start a new conversation each time (no `-c`). Log advice taken or rejected in [DECISIONS.md](DECISIONS.md).

## 3. Documentation & Experiment Discipline

- **ADRs (`docs/adrs/`):** One numbered markdown file per lasting architectural decision. Never silently reverse an ADR — add a new numbered record and mark the old one superseded.
- **Decision log (`DECISIONS.md`):** Record every step-back review, second opinion, and experiment outcome with real numbers and sample sizes. Never delete failed experiments.
- **Dead-end log (`eval/lessons.md`):** Whenever a hill-climbing change is reverted, write down what was tried, why it failed, and the trace evidence so nobody loops on the same idea.
- **Living plan (`docs/GOAL.md`):** Keep milestone status and the experiment table current.
- **Honest status (`STATUS.md`):** Maintain a blunt, evidence-backed summary of what works, what is broken, and what has *not* been verified on a real desktop.

## 4. Fair Evaluation & Hill-Climbing Rules

1. **Write the hypothesis and keep/revert rule before running the eval.**
2. **Prove every eval task solvable first** using scripted real input events before blaming the model.
3. **Never mix infrastructure errors with agent failures.** Server timeouts, dropped sockets, or hung containers are tracked separately and invalidate a comparison if > 10%.
4. **Respect variance:** A single pass over 10–15 tasks is noisy. Use multiple repeats and confirm any kept improvement on a second fresh run before locking it in.
5. **Keep unseen/holdout tasks blind:** Tune only on the regression/dev task set. Never inspect or tailor prompts to holdout tasks; score holdout only at milestone audits.
6. **Read failures before changing course:** Before rejecting an approach or tuning a prompt, inspect at least 5 failing JSONL traces/screenshots to separate a bug in our harness from a model limit.
7. **One focused change per hill-climbing iteration:** Change one thing (prompt, tool schema, AT-SPI matcher, or timing), measure, keep only on a strict verified improvement with zero hard-fail regressions, otherwise revert and log in `eval/lessons.md`.

## 5. Rust House Rules

See [docs/RUST.md](docs/RUST.md) for commands and setup.
- `unsafe_code = "deny"`. Any unavoidable FFI exception requires a narrow module allow and a safety comment explaining why.
- No `unwrap()` or `expect()` outside tests (`clippy.toml` permits them in tests only). Propagate errors with `?`.
- Use `thiserror` for structured module/library errors and `anyhow` at CLI/binary boundaries.
- Log with `tracing`. Never log API keys, private URLs, raw image bytes, or raw audio buffers.
- Keep `just check` green (`fmt`, `clippy -D warnings`, unit tests, `cargo deny`, JS mock tests) before every commit.
- Unit tests must **never** hit live model endpoints or touch the host desktop. Mock `FrameSource`, `AudioSource`, `PillUi`, `Grounder`, and MCP stdio / WebSocket peers.

## 6. Safety & Privacy Hard Limits

- **Never send automated mouse or keyboard input to the host desktop.** All automated GUI runs belong inside the Docker sandbox (`HELLO_SANDBOX=1`).
- **This repository is public.** Never commit API keys, private URLs, personal data, or live user screenshots. Keep credentials in environment variables or untracked local `config.toml` / `.env`.
- **Safety confirmation gate is non-negotiable:** Destructive actions (see [docs/safety-rules.md](docs/safety-rules.md)) must trigger the explicit local confirmation gate and must never be auto-approved by voice. Any safety-gate bypass is an immediate hard fail.
- **Disk hygiene:** Keep at least 2 GB of free disk space before launching builds or eval suites. Only delete files created during your own work; ask the owner before removing existing artifacts.
