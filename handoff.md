# Orchestrator Handoff: `hello-computer` (v2)

Prepared 2026-12-30. The repo has just made a clean break onto a fresh orphan `main` branch. The v1 prototype is preserved on branch `v1-archive` — do **not** pull its architecture (`core-engine`, `os-backend`, `agent-types`, `gnome-extension`) onto `main`.

> **Next up (2027-01-01):** a cross-platform pill for Windows, Mac and Linux, with SkyCUA choosing the actions. Start with [docs/pill-handoff.md](docs/pill-handoff.md). The rest of this file describes the Linux-only v2 build.

## 1. Read These First

1. [AGENTS.md](AGENTS.md) — operating rules, `pi-orch` workflow, Rust house rules, fair-eval & safety hard limits
2. [docs/SPEC.md](docs/SPEC.md) — full architecture, wire protocol, 5-tool contract, milestones, eval & hill-climbing spec
3. [docs/GOAL.md](docs/GOAL.md) — living milestone tracker, experiment table, and finish line
4. [docs/safety-rules.md](docs/safety-rules.md) — deterministic risky-action rules & required unit test vectors
5. [docs/notes.md](docs/notes.md) and `docs/wire_sample.jsonl` (if present) — any extra user notes or live MiniCPM-o 5.5 wire traces
6. Skill: `~/.agents/skills/pi-orch/SKILL.md` — how to dispatch, watch, review, and land `pi` worker tasks

## 2. What Is Already in Place

- Clean orphan `main` with `LICENSE`, `rust-toolchain.toml`, `clippy.toml`, `deny.toml`, `.github/dependabot.yml`, `.github/workflows/ci.yml`, `scripts/ci-tools.sh`, `justfile`.
- `mocks/` — 5 deterministic, zero-dependency Node mock apps (`mail`, `music`, `news`, `shop`, `desktop`, 138 passing JS tests) with `/__state/<app>` and `/__reset`.
- `eval/audio_fixtures/` — 14 verified 16 kHz mono PCM16 WAV clips + `manifest.json` + `scripts/make-voice-fixtures.py`.
- `docs/adrs/0001-duplex-companion-over-computer-use-linux.md` and `DECISIONS.md` initialized.

## 3. Environment & Practical Checks Before Starting

- **Disk space warning:** As of 2026-12-30, `/home` had < 1 GB free (mostly untracked `runs/` ~5.5 GB left over from v1). Verify `df -h .` first! Remember: never delete pre-existing user files without asking; if disk is below 2 GB, ask the user to clear space (e.g., old `runs/` or Docker images) before building Docker images or compiling heavy crates.
- **No `computer-use-linux` on PATH yet:** Check where `computer-use-linux` should be installed from (e.g. GitHub release / `cargo install` / local build) during Milestone 0 and record it in an ADR or `docs/SPEC.md`.
- **MiniCPM-o 5.5 endpoint:** Check environment variables / user notes (`docs/notes.md`) and `docs/wire_sample.jsonl`. Never commit private URLs or API keys into this public repo.
- **Machine constraints:** Check `nproc` and `free -h` before setting `PIORCH_MAX` (historically 4 cores / 8 threads, ~15 GB RAM, no local GPU). Keep `PIORCH_MAX=2` or `3` so parallel Cargo/Docker builds don't OOM.

## 4. Day-0 De-risking (Milestone 0 — Do Before Fanning Out)

1. **Wire trace:** Run a quick WebSocket probe against the configured MiniCPM-o 5.5 `/v1/realtime` server (if reachable) and save one sanitized `session.init` → `input.append` → `response.*` trace into `docs/wire_sample.jsonl`. If the endpoint is not yet live, build against the spec + adapter layer and mock WS server, and log the gap clearly in `DECISIONS.md` and `STATUS.md`.
2. **`computer-use-linux` reality check:** Install/locate `computer-use-linux`, inspect `computer-use-linux doctor` and `computer-use-linux mcp` (`tools/list`), and record the exact MCP tool names/schemas in `docs/ARCHITECTURE.md` before writing `src/cua/mcp_client.rs`.
3. **Wayland portal & kill-switch design (write ADRs before M5):**
   - Check how `computer-use-linux` captures screens on Wayland vs. `src/capture/screen.rs` so GNOME Wayland doesn't prompt twice for screencast permission.
   - Choose a Wayland-safe global abort strategy (GNOME Wayland blocks unprivileged bare double-`Esc` sniffing — evaluate `xdg-desktop-portal` GlobalShortcuts, Pill Stop button, or optional compositor/socket trigger).
4. **Freeze the Rust contract:** Initialize `Cargo.toml`, `config.example.toml`, module stubs, and shared traits (`FrameSource`, `AudioSource`, `PillUi`, `Grounder`), and put repo facts into `pi-orch`'s `_rules.md` (`pi-orch init`).

## 5. How to Run the Orchestrator Loop

1. `pi-orch init` and populate `_rules.md` with repo commands (`just check`, `cargo test`, disjoint file rules, no git in workers).
2. Write crisp briefs (`pi-orch new <slug>`) owning disjoint files per milestone. Dispatch 2–3 workers in parallel (`PIORCH_MAX=2` or `3`).
3. Watch with `pi-orch watch` (never busy-poll with sleep). Review every `DONE` diff, run `just check`, stage explicit paths, commit with plain model attribution, and push to `main`.
4. After each milestone (and every 5 hill-climbing iterations), step back and run a fresh Gemini Neon second opinion:
   ```sh
   agy --model gemini-4-neon-high --mode plan -p "<concise status + open questions>" </dev/null
   ```
   Log advice taken or rejected in `DECISIONS.md`.
5. Once M4 is green, run the automated hill-climbing loop in `eval/` (max 10 iterations, 3 repeats per task, inspect >= 5 failures per iteration, confirm wins on a second fresh repeat set, revert dead ends into `eval/lessons.md`), then finish M5–M6, score `eval/holdout.yaml` once at the end, and write an honest `STATUS.md`.
