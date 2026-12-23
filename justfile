# Run `just` to list these.
musl := "x86_64-unknown-linux-musl"

default:
    @just --list

# Everything CI checks. Run before each commit.
check: fmt-check lint test deny js-test

# Fix formatting.
fmt:
    cargo fmt --all

fmt-check:
    cargo fmt --all --check

lint:
    cargo clippy --workspace --all-targets --locked -- -D warnings

test:
    cargo test --workspace --locked

# Security advisories, licences, banned and duplicate crates.
deny:
    cargo deny --locked check

js-test:
    node --test "mocks/**/*.test.mjs" "gnome-extension/**/*.test.mjs"

# Quick type check of one crate.
c crate:
    cargo clippy -p {{crate}} --all-targets --locked -- -D warnings

# Static binaries that run inside the sandbox.
sandbox-bins:
    cargo build --release --locked --target {{musl}} -p bench -p mcp-cli

# Check that each model we use answers. Reads settings from the environment.
probe:
    . scripts/env.sh && cargo run --locked -q -p mcp-cli --bin agent -- --probe

# Build the agent binary with the GNOME Wayland backend compiled in.
# The default build leaves the feature off; see docs/RUST.md.
agent-wayland:
    cargo build -p mcp-cli --features mcp-cli/wayland --locked

# Look for secrets in the whole git history (gitleaks 8.30.1).
secrets:
    docker run --rm -v "$PWD:/repo:ro" ghcr.io/gitleaks/gitleaks@sha256:c00b6bd0aeb3071cbcb79009cb16a60dd9e0a7c60e2be9ab65d25e6bc8abbb7f git /repo --config /repo/.gitleaks.toml --redact --no-banner
