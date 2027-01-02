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
| Local `pi-orch` worker models (`llm-collective`) | **Ready** | Unprefixed `mistral-5-nano-95b-a7b`, `qwen4-35b-a3b`, `muse-glimmer-1-5-30b` live via `LLMC_API_KEY` |
| Live **SkyCUA-27B** (`skycua` on Tailscale) | **Ready** | Verified `GET /readyz` HTTP 200 (`vllm_unified`, `protocol_version: 1`, `format_version: qwen38_tool_v1`, all 4 modes) from host & Docker `--network host` (resolve via Tailscale MagicDNS or `SKYCUA_URL`; never commit private tailnet URL) |
| Live **MiniCPM-o 5.5** (`minicpm-o` on Tailscale & `minicpm-o-5-5` on `llm-collective`) | **Ready** | HTTP 200 on Tailscale MagicDNS and live on `llm-collective`; wire trace verified in `docs/wire_sample.jsonl` |
| Live **ASR / TTS** (`qwen3-asr-1-7b`, `kitten-asr-medium`, `kokoro-82m`) | **Ready** | Listed live on `llm-collective.e-gineering.com` for v3.0 PTT/STT testing |
| Host Arch Linux Tauri v2 libs (`webkit2gtk-4.1`, `gtk+-3.0`, `libsoup-3.0`, `librsvg-2.0`) | **Ready** | `webkit2gtk-4.1 2.54.3` and `gtk+-3.0 3.24.52` installed natively on host; Docker Ubuntu 24.04 sandbox used for isolated Xvfb E2E |

## 3. Not Yet Implemented / Not Yet Verified

- Phases 0–5 implementation (`harness/Dockerfile`, Tauri v2 `src-tauri` + `ui/` 3-window app, `loop_runner.rs`, `safety.rs`, `recorder.rs`, Linux X11/Wayland platform backends, `ptt_stt.rs`, `minicpm.rs`, `mock_minicpm_ws.py`, automated S1–S7 E2E suite).
- Real physical desktop verification on GNOME Wayland, KDE KWin, macOS, and Windows.
