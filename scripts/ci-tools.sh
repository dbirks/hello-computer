#!/usr/bin/env bash
# Installs just and cargo-deny from their official releases, checking each against a pinned checksum.
# To update one, change its version and its checksum together.
set -euo pipefail

bin="${1:-$HOME/.cargo/bin}"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
mkdir -p "$bin"

fetch() { # url sha256 file
    curl --fail --silent --show-error --location --retry 3 --output "$tmp/$3" "$1"
    echo "$2  $tmp/$3" | sha256sum --check --quiet
}

just=1.59.0
fetch "https://github.com/casey/just/releases/download/$just/just-$just-x86_64-unknown-linux-musl.tar.gz" \
    409044617b6f06517c1035e55ca38c8c856ff8b650e41bc2aa1ef82d5903a23e just.tar.gz
tar -xzf "$tmp/just.tar.gz" -C "$bin" just

deny=0.22.3
fetch "https://github.com/EmbarkStudios/cargo-deny/releases/download/$deny/cargo-deny-$deny-x86_64-unknown-linux-musl.tar.gz" \
    f035cdae94653ba549241b4ef9e442b35649e9f7f5c1ee462381571763a9ff8c deny.tar.gz
tar -xzf "$tmp/deny.tar.gz" -C "$bin" --strip-components=1 "cargo-deny-$deny-x86_64-unknown-linux-musl/cargo-deny"
