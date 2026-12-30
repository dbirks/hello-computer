# 1. Full-duplex companion over MiniCPM-o 5.5 and `computer-use-linux`

Status: accepted, 2026-12-30

## Context

The v1 prototype (archived on branch `v1-archive`) controlled a Linux desktop through a turn-based, vision-only loop: capture a full screenshot, ask a large VLM (Mistral 5 Nano) for normalized pixel coordinates in a growing 40-screenshot conversation, execute low-level X11/Wayland clicks through a custom ~270 KB `os-backend` plus a GNOME Shell extension, and rely on a separate voice server (AmphionLive) for speech.

While v1 reached 95% on known sandbox tasks and 80% on unseen tasks, it carried structural limits:
- High per-step latency and heavy reliance on server-side prompt caching for 40-image histories.
- Pure pixel actuation missed native accessibility semantics (AT-SPI roles, names, text, terminal TTY state).
- Maintaining a custom Wayland/X11 backend and GNOME extension was expensive and stayed unverified on a real desktop.
- It was architected as a batch task runner rather than an always-on conversational desktop companion.

Meanwhile, **MiniCPM-o 5.5** exposes a native FC full-duplex WebSocket (`/v1/realtime`, `fc_duplex: true`) with continuous 16 kHz mic audio, 1 fps video, barge-in, tool calling, and a `generate_audio: false` mode for zero-TTS-latency text replies. And **`computer-use-linux`** already implements headless Linux actuation over stdio MCP (AT-SPI trees, Wayland portals, GNOME/KDE/wlroots window targeting, terminal enrichment, and a self-hiding click-ripple/cursor-glide overlay).

## Decision

Start `hello-computer` v2 on a clean orphan `main` branch as a thin Rust harness connecting:
1. Self-hosted **MiniCPM-o 5.5** (`/v1/realtime`, `fc_duplex: true`, `generate_audio: false` by default with a runtime TTS toggle).
2. **`computer-use-linux mcp`** over stdio for all desktop actuation, AT-SPI inspection, window management, and action indicators.
3. A compact **GTK4 top-center floating pill** (`gtk4-layer-shell` with GNOME/X11 fallback).
4. An optional **`trait Grounder`** (`grounder.enabled = false` initially) for visual grounding fallback only when AT-SPI misses or hits `<canvas>`.

Keep v1's engineering discipline (ADRs, pre-registered experiments, deterministic mock apps, safety policy rules, audio fixtures), while leaving behind v1's turn-based engine, pixel-only model clients, custom OS actuator, and GNOME extension.

## Consequences

- Much smaller, cleaner Rust codebase focused on real-time duplex I/O, semantic AT-SPI routing, safety gates, and the floating pill UI.
- Real-time conversational Q&A, barge-in, and zero-TTS-latency pill replies work natively without a separate voice frontend.
- New technical risks to verify on Day 0 (Milestone 0):
  - Exact MiniCPM-o 5.5 server WebSocket dialect (`minicpmo-serve` vs. `vLLM-Omni` vs. `SGLang-Omni`) and CUA tool-calling reliability under the 1-second duplex budget.
  - Real-desktop behavior of `computer-use-linux doctor` and Wayland screencast portals (avoiding duplicate GNOME permission dialogs between `hello-computer` frame capture and `computer-use-linux`).
  - Wayland-safe local kill switch (unprivileged apps cannot globally sniff bare `Esc` on GNOME Wayland).
