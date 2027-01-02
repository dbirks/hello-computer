# Run `just` to list available tasks.

default:
    @just --list

# Everything fast CI checks. Run before each commit.
check: fmt-check lint test deny js-test py-check

# Fix Rust formatting.
fmt:
    cargo fmt --all

fmt-check:
    cargo fmt --all --check

lint:
    cargo clippy --workspace --all-targets --locked -- -D warnings

test:
    cargo test --workspace --locked

# Security advisories, licenses, banned and duplicate crates.
deny:
    cargo deny --locked check

# Deterministic mock web app tests.
js-test:
    node --test "mocks/**/*.test.mjs"

# Syntax-check Python harness scripts.
py-check:
    python3 -m py_compile harness/*.py

# Scan the active branch git history for leaked secrets (gitleaks 8.30.1).
secrets:
    docker run --rm -v "$PWD:/repo:ro" ghcr.io/gitleaks/gitleaks@sha256:c00b6bd0aeb3071cbcb79009cb16a60dd9e0a7c60e2be9ab65d25e6bc8abbb7f git /repo --log-opts="HEAD" --config /repo/.gitleaks.toml --redact --no-banner
