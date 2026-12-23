# 6. The engine runs as a service, and interfaces are clients

Status: accepted, 2026-12-23

## Context
The spec wants a GTK window, a GNOME extension that draws over the screen, and tools that other agents can drive. The extension is JavaScript inside GNOME Shell and can't link to Rust. GTK also needs system libraries that the static `agent` binary can't use.

## Decision
`agent serve` owns the engine and listens on a private Unix socket. Everything else sends and receives one JSON message per line, using the types in `agent-types`.

## Consequences
- An interface can crash or restart without ending a run, and several can be open at once.
- GTK stays out of the main binary.
- There is one more process to start. The window starts the service itself when it isn't running.
