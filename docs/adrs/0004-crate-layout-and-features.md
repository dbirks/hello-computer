# 4. Single-Crate Layout with Optional `gui`, `audio`, and `layer-shell` Features

Status: accepted, 2026-12-30

## Context

`hello-computer` v2 is designed to be a thin, cohesive Rust companion rather than a multi-crate workspace (unlike v1's 4-crate split). At the same time:
- Headless Docker evaluation builds (`eval/Dockerfile`) should compile quickly without requiring ALSA/PipeWire audio devices or GTK4 desktop libraries unless testing the pill UI.
- Both GitHub Actions CI (`.github/workflows/ci.yml`) and our local workstation ship `libgtk-4-dev` and `libasound2-dev`, but neither installs `libgtk4-layer-shell-dev` by default.

## Decision

1. Use a single Rust crate (`hello-computer`) exposing both `src/lib.rs` (for unit/integration tests and clean modularity) and `src/main.rs` (the CLI binary).
2. Gate desktop-only dependencies cleanly with Cargo features:
   - `default = ["gui", "audio"]` — compiles GTK4 floating pill (`gtk4`) and live audio capture/playback (`cpal`) in standard `cargo build` and `just check` (matching CI's `libgtk-4-dev` + `libasound2-dev`).
   - `gui` — enables `gtk4` and `src/ui/gtk_pill.rs`.
   - `layer-shell` — optional feature (`["gui", "dep:gtk4-layer-shell"]`) for wlroots/KDE/COSMIC overlay anchoring when `libgtk4-layer-shell-dev` is installed; without it (or when layer-shell is unsupported at runtime on GNOME Wayland / X11), `GtkPillUi` cleanly falls back to an undecorated top-center GTK4 window without crashing.
   - `audio` — enables `cpal` in `src/capture/audio.rs`.
3. Building with `--no-default-features` yields a fast, fully functional headless binary (`--headless`, `--doctor`, `--probe-endpoint`, `--replay`, MCP client, MiniCPM duplex client, AT-SPI router, safety gate, trace recorder, optional grounder).

## Consequences

- `just check` verifies GTK4 pill compilation, audio compilation, and all unit tests in both local dev and GitHub Actions CI without needing `libgtk4-layer-shell-dev`.
- Docker builds can compile headless (`--no-default-features`) or full (`--features gui`) for GTK4 pill visual verification inside Xvfb + Openbox.
