# `hello-computer` (v3)

A lightweight, **SkyCUA-native** Rust + Tauri v2 desktop assistant pairing **SkyCUA-27B** (`POST /v1/cua/act`, dual-speed fast/slow visual motor cortex) with optional full-duplex **MiniCPM-o 5.5** (`WS /v1/realtime`) voice/vision conversation.

- **Linux first**, with all OS APIs isolated behind Rust traits in `crates/hello-core/src/platform/` so macOS and Windows backends drop in without core rewrites.
- **Previous prototypes:** Archived on branches `v1-archive` (turn-based pixel prototype) and `v2-archive` (MiniCPM-o 5.5 + AT-SPI + GTK4 companion).

## Documentation

- [docs/SPEC.md](docs/SPEC.md) — Engineering specification & architecture
- [docs/PROTOCOL_NOTES.md](docs/PROTOCOL_NOTES.md) — Verified upstream `Accio-org/SkyCUA` v1 & live `minicpm-o-5-5` wire contracts
- [docs/DESIGN.md](docs/DESIGN.md) — 3-window glassmorphic UI design (`pill`, `overlay`, `debug`)
- [docs/OVERNIGHT_TEST_HARNESS.md](docs/OVERNIGHT_TEST_HARNESS.md) — 4-layer verification pyramid (unit → mock servers → Docker Xvfb E2E → live endpoints)
- [docs/GOAL.md](docs/GOAL.md) — Active build phases and exit gates
- [docs/safety-rules.md](docs/safety-rules.md) — Deterministic local safety confirmation rules
- [STATUS.md](STATUS.md) — Honest, evidence-backed status

## Quick Start

```sh
# Run fast core checks (fmt, clippy, unit tests, cargo deny, mock web app tests)
just check

# Copy example config (never commit config.toml or API keys)
cp config.example.toml config.toml
```

See [docs/RUST.md](docs/RUST.md) for toolchain and build details.
