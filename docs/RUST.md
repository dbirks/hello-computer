# Rust in `hello-computer`

A short guide to how Rust is set up, everyday commands, and the house rules enforced by CI.

## Everyday Commands

| Command | What it does |
| --- | --- |
| `just` | Lists available shortcuts |
| `just check` | Everything CI checks — run before every commit |
| `just fmt` | Formats all Rust code |
| `just lint` | Runs `cargo clippy --all-targets -- -D warnings` |
| `just test` | Runs all Rust unit tests |
| `just deny` | Checks advisories, licenses, bans, and sources (`cargo-deny`) |
| `just js-test` | Runs tests for the deterministic mock web apps in `mocks/` |

Install `just` and `cargo-deny` with checksum verification via `scripts/ci-tools.sh`.

## Pinned Toolchain

`rust-toolchain.toml` pins the exact Rust toolchain (`1.100.1`, `rustfmt`, `clippy`) so local machines and CI always build with the same compiler.

To update: edit `rust-toolchain.toml`, update `rust-version` in `Cargo.toml` to match, run `just check`, fix any new lints, and commit that change alone.

## Dependencies & Features

- Commit `Cargo.lock` and pass `--locked` in CI and verification scripts.
- Check new crates with `just deny` (see `deny.toml` for allowed licenses).
- Keep GUI (`gtk4` / `gtk4-layer-shell`) and live desktop capture/audio cleanly separable via Cargo features (e.g. default or `gui` feature vs `--no-default-features` headless build) so the Docker eval container compiles fast without pulling desktop-only system libraries unless needed.

## House Rules

- **`unsafe_code = "deny"`** in `Cargo.toml`. Any unavoidable FFI boundary requires a narrow `#[allow(unsafe_code)]` and a `// SAFETY:` comment.
- **No `unwrap()` or `expect()` outside tests.** `clippy.toml` allows them inside `#[cfg(test)]` only; propagate errors with `?`.
- **`thiserror` for structured internal errors; `anyhow` at the binary/CLI boundary.**
- **Warnings fail CI** (`-D warnings`).
- **Log with `tracing`.** Never log API keys, private URLs, raw frames, or raw audio buffers.
- **No live network calls in unit tests.** Mock `FrameSource`, `AudioSource`, `PillUi`, `Grounder`, and WebSocket/MCP peers.
