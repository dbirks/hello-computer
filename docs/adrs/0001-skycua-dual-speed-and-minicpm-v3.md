# ADR 0001: SkyCUA-27B Dual-Speed Motor Cortex, MiniCPM-o 5.5 Voice Foreground, and 2-Crate Rust Workspace

- **Status:** Accepted
- **Date:** 2027-01-02

## Context

`hello-computer` v2 (now archived on branch `v2-archive`) proved that full-duplex **MiniCPM-o 5.5** (`openbmb_fc_duplex`) + `computer-use-linux` AT-SPI can reliably drive accessible Linux controls (`0.882` dev / `0.857` blind holdout), but it hits structural limits whenever a desktop task leaves the AT-SPI tree (`<canvas>`, games, PDFs, custom-drawn widgets, complex multi-step visual reasoning) or needs cross-platform portability to macOS and Windows.

With **SkyCUA-27B** (`Accio-org/SkyCUA`, `/v1/cua/act`), we now have a dedicated dual-speed visual motor cortex (~550–650 ms `fast` reflex clicks with automatic `native` slow-reasoning escalation and short-plan handoff) that pairs cleanly with MiniCPM-o 5.5 as a conversational voice/vision foreground.

## Decision

1. **Clean break on an orphan `main` branch:** Archive v2 to `v2-archive` (no git tag, matching `v1-archive`) and start `main` fresh for v3, carrying over only deterministic assets (`mocks/`, `eval/audio_fixtures/`, `docs/safety-rules.md`, `docs/wire_sample.jsonl`, and Rust/CI configs).
2. **Dual-brain separation of concerns:**
   - **SkyCUA-27B (`POST /v1/cua/act`)** owns visual desktop perception and fast/slow GUI actuation using the exact upstream `Accio-org/SkyCUA` v1 multipart contract (documented in `docs/PROTOCOL_NOTES.md`).
   - **MiniCPM-o 5.5 (`WS /v1/realtime`)** owns full-duplex voice/vision conversation and delegates to SkyCUA via 4 tiny non-blocking tools (`start_cua_task`, `update_cua_goal`, `pause_or_stop_cua`, `get_cua_status`), supporting both the live-verified `openbmb_fc_duplex` dialect and `openai_compat`.
3. **2-crate Rust workspace (`crates/hello-core` + `src-tauri`):**
   - Put all core logic, wire clients, routing/stall tracking, safety gate, voice controllers, flight recorder, platform traits, and headless CLI in `crates/hello-core` with **zero WebKit2GTK / GTK3 linkage**.
   - Keep `src-tauri` as a thin Tauri v2 3-window desktop shell (`pill`, `overlay`, `debug`) that builds and runs in `harness/Dockerfile` (Ubuntu 24.04 + `libwebkit2gtk-4.1-dev` + Xvfb + Openbox + Chrome) as well as natively on hosts with `webkit2gtk-4.1` installed.
4. **OS isolation for Linux first → macOS & Windows next:** All OS APIs live strictly behind traits in `crates/hello-core/src/platform/`.

## Consequences

- `just check` runs in seconds on any developer machine or CI runner without requiring `webkit2gtk-4.1` for core logic tests.
- Full Tauri v2 GUI + Xvfb E2E verification runs deterministically inside Docker (`HELLO_SANDBOX=1`) with zero risk of sending automated mouse/keyboard events to the host desktop.
- Reconciling the upstream `Accio-org/SkyCUA` v1 schema upfront prevents protocol drift when connecting a live SkyCUA-27B server.
