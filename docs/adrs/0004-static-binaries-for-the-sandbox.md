# 4. Build sandbox binaries against musl

Status: accepted, 2026-12-23

## Context
`bench` runs inside the sandbox container, next to the X server it controls. A binary built on a rolling-release host needs a newer glibc than the container has.

## Decision
Build `agent` and `bench` for `x86_64-unknown-linux-musl`. The binaries are static and run in any image.

## Consequences
- The same binary works locally, in the sandbox and on the cluster.
- Crates used by these two binaries can't link to system C libraries. PipeWire and GTK stay behind features and in `desktop-ui`.
