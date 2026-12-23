# Run `just` to list these.
musl := "x86_64-unknown-linux-musl"

default:
    @just --list

# Everything CI checks. Run before each commit.
check: fmt-check lint test deny mocks-test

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

mocks-test:
    node --test "mocks/**/*.test.mjs"

# Quick type check of one crate.
c crate:
    cargo clippy -p {{crate}} --all-targets --locked -- -D warnings

# Static binaries that run inside the sandbox.
sandbox-bins:
    cargo build --release --locked --target {{musl}} -p bench -p mcp-cli

# Check that each model we use answers. Reads settings from the environment.
probe:
    . scripts/env.sh && cargo run --locked -q -p mcp-cli --bin agent -- --probe

# Look for secrets in the whole git history.
secrets:
    docker run --rm -v "$PWD:/repo:ro" ghcr.io/gitleaks/gitleaks:v8.30.1 git /repo --config /repo/.gitleaks.toml --redact --no-banner
