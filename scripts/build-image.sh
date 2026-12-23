#!/usr/bin/env bash
# Builds the static sandbox binaries and the sandbox image.
#
# Usage: scripts/build-image.sh [TAG]
#
# Builds sandbox/Dockerfile as hello-sandbox:dev, and as TAG too when given.
# CI (.github/workflows/image.yml) pushes the same image to GHCR as
# ghcr.io/dbirks/hello-computer-sandbox:sha-<commit>; it never uses "latest".
set -euo pipefail

ROOT=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
cd "$ROOT"

MUSL_TARGET=x86_64-unknown-linux-musl
BIN_DIR="target/$MUSL_TARGET/release"

command -v just >/dev/null 2>&1 || {
    echo "build-image: 'just' not found; install it with scripts/ci-tools.sh" >&2
    exit 1
}

# Static musl binaries (ADR 0004): bench runs inside the sandbox container,
# whose glibc is older than this host's.
just sandbox-bins

for bin in bench agent; do
    if [[ ! -f "$BIN_DIR/$bin" ]]; then
        echo "build-image: $BIN_DIR/$bin missing after 'just sandbox-bins'" >&2
        exit 1
    fi
    install -m 755 "$BIN_DIR/$bin" "sandbox/bin/$bin"
done

# OCI labels so GHCR and the cluster can trace an image back to a commit.
# CI can override both with OCI_SOURCE / OCI_REVISION.
source_uri=${OCI_SOURCE:-}
if [[ -z "$source_uri" ]]; then
    remote=$(git config --get remote.origin.url || true)
    remote=${remote%.git}
    remote=${remote#git@github.com:}
    if [[ "$remote" == http* ]]; then
        source_uri=$remote
    else
        source_uri=https://github.com/dbirks/hello-computer
    fi
fi
revision=${OCI_REVISION:-$(git rev-parse HEAD)}

tags=(-t hello-sandbox:dev)
if [[ $# -ge 1 ]]; then
    tags+=(-t "$1")
fi

docker build \
    "${tags[@]}" \
    --label "org.opencontainers.image.source=$source_uri" \
    --label "org.opencontainers.image.revision=$revision" \
    -f sandbox/Dockerfile .

if [[ $# -ge 1 ]]; then
    echo "build-image: built hello-sandbox:dev and $1"
else
    echo "build-image: built hello-sandbox:dev"
fi
