# hello-computer

A lightweight Rust Linux desktop companion powered by a self-hosted **MiniCPM-o 5.5** full-duplex model (`/v1/realtime`, `fc_duplex: true`) and **`computer-use-linux`** (stdio MCP actuator + AT-SPI + click-ripple indicator).

- **Always-on duplex listening & 1 fps screen watching**, with text-only replies by default (`generate_audio: false`) in a compact top-center GTK4 floating pill — plus a runtime toggle for spoken audio (`24 kHz PCM`).
- **AT-SPI-first actuation** via `computer-use-linux mcp`, with an optional `Grounder` fallback (`grounder.enabled = false` initially) for `<canvas>` and unlabelled UI.
- **Local deterministic safety gates** and a **headless Docker desktop testbench** for reproducible evaluation and hill-climbing.

## Key Documents

- [docs/SPEC.md](docs/SPEC.md) — system architecture, wire protocol, 5-tool contract, milestones, and eval design
- [docs/GOAL.md](docs/GOAL.md) — active milestone & hill-climbing plan
- [docs/safety-rules.md](docs/safety-rules.md) — destructive-action confirmation policy and required test vectors
- [AGENTS.md](AGENTS.md) — engineering, orchestration, and fair-eval rules
- [docs/adrs/](docs/adrs/README.md) — architecture decision records
- [DECISIONS.md](DECISIONS.md) — step-back reviews, second opinions, and experiment log
- [docs/RUST.md](docs/RUST.md) — Rust tooling and house rules

## Previous Prototype

The earlier turn-based, vision-only prototype (Mistral/Valen + custom X11/Wayland backend + GNOME extension) is preserved on branch `v1-archive`.

## License

Apache-2.0 — see [LICENSE](LICENSE).
