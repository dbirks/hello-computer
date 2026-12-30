# Run `just` to list available tasks.

default:
    @just --list

# Everything CI checks. Run before each commit.
check: fmt-check lint test deny js-test

# Fix Rust formatting.
fmt:
    @if [ -f Cargo.toml ]; then cargo fmt --all; else echo "No Cargo.toml yet; skipping fmt."; fi

fmt-check:
    @if [ -f Cargo.toml ]; then cargo fmt --all --check; else echo "No Cargo.toml yet; skipping fmt-check."; fi

lint:
    @if [ -f Cargo.toml ]; then cargo clippy --all-targets --locked -- -D warnings; else echo "No Cargo.toml yet; skipping clippy."; fi

test:
    @if [ -f Cargo.toml ]; then cargo test --locked; else echo "No Cargo.toml yet; skipping cargo test."; fi

# Security advisories, licenses, banned and duplicate crates.
deny:
    @if [ -f Cargo.toml ]; then cargo deny --locked check; else echo "No Cargo.toml yet; skipping cargo-deny."; fi

# Deterministic mock web app tests.
js-test:
    node --test "mocks/**/*.test.mjs"

# Scan the whole git history for leaked secrets (gitleaks 8.30.1).
secrets:
    docker run --rm -v "$PWD:/repo:ro" ghcr.io/gitleaks/gitleaks@sha256:c00b6bd0aeb3071cbcb79009cb16a60dd9e0a7c60e2be9ab65d25e6bc8abbb7f git /repo --config /repo/.gitleaks.toml --redact --no-banner
