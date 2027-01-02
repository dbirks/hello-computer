# `hello-computer` v3 — Status

Blunt, evidence-backed summary of what works, what is scaffolded, what is missing, and what has **not** been verified on a real Linux desktop.

## 1. Current State (Pre-Overnight Kickoff)

- **Archive & Clean Break:** `hello-computer` v2 (`6e1bb58`) is archived on `origin/v2-archive` (v1 remains on `origin/v1-archive`). Fresh orphan `main` branch is initialized for v3.
- **Phase 0 Protocol Freeze:** Upstream `Accio-org/SkyCUA` v1 `/v1/cua/act` wire contract and live `minicpm-o-5-5` `/v1/realtime` wire contract are verified and documented in [docs/PROTOCOL_NOTES.md](docs/PROTOCOL_NOTES.md).
- **Frozen Core Contract (`crates/hello-core`):** Compiles cleanly and passes `just check` (`cargo fmt`, `cargo clippy -D warnings`, `cargo test`, `cargo deny`, 138 JS `mocks/` tests, Python harness syntax check). Includes exact upstream SkyCUA v1 types/client, `RoutingTracker` (9-frame ring buffer + luma diff + stall escalation), `EventBus`, `VoiceController` trait + 4-tool schema, and `Platform` traits.
- **Harness Starters (`harness/`):** `target_arena.html` and upstream-faithful `mock_skycua_server.py` (with `#FF00FF` capture-exclusion sentinel pixel detector) are in place.

## 2. Live Endpoint & Host Environment Readiness

| Dependency | Status | Notes |
| --- | --- | --- |
| Local `pi-orch` worker models (`llm-collective`) | **Ready** | `mistral-5-nano-95b-a7b`, `qwen4-35b-a3b`, `muse-glimmer-1-5-30b` live via `LLMC_API_KEY` |
| Live **MiniCPM-o 5.5** (`minicpm-o-5-5`) | **Ready** | Listed live on `llm-collective.e-gineering.com`; wire trace verified in `docs/wire_sample.jsonl` |
| Live **ASR / TTS** (`qwen3-asr-1-7b`, `kitten-asr-medium`, `kokoro-82m`) | **Ready** | Listed live on `llm-collective.e-gineering.com` for v3.0 PTT/STT testing |
| Live **SkyCUA-27B** (`SKYCUA_URL`) | **Not configured yet** | Not listed on `llm-collective` and `SKYCUA_URL` env var is unset; Layers 1–3 run against upstream-faithful `harness/mock_skycua_server.py` until `SKYCUA_URL` is supplied |
| Host Arch Linux Tauri v2 libs (`webkit2gtk-4.1`, `cargo-tauri`) | **Not installed on host** | `crates/hello-core` builds & tests natively; full Tauri v2 desktop build & Xvfb E2E run inside Ubuntu 24.04 Docker (`harness/Dockerfile`) unless `webkit2gtk-4.1` is installed on host |

## 3. Not Yet Implemented / Not Yet Verified

- Phases 0–5 implementation (`harness/Dockerfile`, Tauri v2 `src-tauri` + `ui/` 3-window app, `loop_runner.rs`, `safety.rs`, `recorder.rs`, Linux X11/Wayland platform backends, `ptt_stt.rs`, `minicpm.rs`, `mock_minicpm_ws.py`, automated S1–S7 E2E suite).
- Real physical desktop verification on GNOME Wayland, KDE KWin, macOS, and Windows.
