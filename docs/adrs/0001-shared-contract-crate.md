# 1. Put shared types and traits in one small crate

Status: accepted, 2026-12-23

## Context
The spec lists seven crates. Several need the same types: screen positions, frames, model requests, trace events. If those lived in `core-engine`, the model clients would depend on the engine while the engine depends on them.

## Decision
Add an eighth crate, `agent-types`, holding only shared types, traits and config. Every other crate depends on it, and it depends on none of them.

## Consequences
- Crates can be built and tested apart, so several workers can work at once.
- A change to `agent-types` affects everyone, so only the orchestrator edits it.
