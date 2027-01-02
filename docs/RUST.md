# Rust in `hello-computer` v3

A short guide to the v3 Rust workspace, everyday commands, and house rules enforced by CI.

## Workspace Layout

- **`crates/hello-core`**: Pure-Rust core engine, upstream SkyCUA v1 HTTP client, MiniCPM-o 5.5 realtime client, routing/stall tracker, safety gate, flight recorder, platform traits/Linux headless backends, and `hello-computer-cli`. Builds and runs `cargo test` natively on any Linux box with **zero WebKit2GTK dependency**.
- **`src-tauri`** (Phase 0+): Thin Tauri v2 3-window desktop shell (`pill`, `overlay`, `debug`) calling into `hello-core`. Requires `webkit2gtk-4.1` + `gtk3` on Linux (built and E2E-tested inside `harness/Dockerfile` or natively on hosts with `webkit2gtk-4.1` installed).

## Everyday Commands

| Command | What it does |
| --- | --- |
| `just` | Lists available shortcuts |
| `just check` | Everything fast CI checks (`fmt-check`, `lint`, `test`, `deny`, `js-test`, `py-check`) |
| `just fmt` | Formats all Rust code |
| `just lint` | Runs `cargo clippy --workspace --all-targets --locked -- -D warnings` |
| `just test` | Runs all Rust unit tests (`cargo test --workspace --locked`) |
| `just deny` | Checks advisories, licenses, bans, and sources (`cargo-deny`) |
| `just js-test` | Runs tests for deterministic mock web apps in `mocks/` |
| `just py-check` | Syntax-checks Python harness scripts (`harness/*.py`) |

Install `just` and `cargo-deny` with checksum verification via `scripts/ci-tools.sh`.

## Pinned Toolchain

`rust-toolchain.toml` pins the exact Rust toolchain (`1.100.1`, `rustfmt`, `clippy`) so local machines, Docker sandboxes, and CI always build with the same compiler.

## House Rules

- **`unsafe_code = "deny"`** in `Cargo.toml`. Any unavoidable FFI boundary requires a narrow `#[allow(unsafe_code)]` and a `// SAFETY:` comment.
- **No `unwrap()` or `expect()` outside tests.** `clippy.toml` allows them inside `#[cfg(test)]` only; propagate errors with `?`.
- **`thiserror` for structured library errors (`hello-core`); `anyhow` at CLI/Tauri boundaries.**
- **Warnings fail CI** (`-D warnings`).
- **Log with `tracing`.** Never log API keys, private URLs, raw image bytes, or raw audio buffers.
- **No live network calls or host GUI input in unit tests.** Mock `ScreenCapture`, `InputActuator`, `TakeoverWatcher`, HTTP/WebSocket peers, and audio I/O.
