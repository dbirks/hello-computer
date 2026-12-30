# 2. MiniCPM-o 5.5 FC-Duplex Wire Dialect & Adapter

Status: accepted, 2026-12-30

## Context

`hello-computer` connects over WebSocket to a self-hosted **MiniCPM-o 5.5** `/v1/realtime` endpoint in `fc_duplex: true` mode. OpenBMB's reference realtime server (`minicpmo-serve`), `vLLM-Omni`, and `SGLang-Omni` share the same conceptual time-division-multiplexing (TDM) loop (`session.init` → 1-second `input.append` → streaming `response.*` + `input.tool_result` + `input.standalone_event`), but field nesting can vary slightly across server builds (e.g. `payload` vs top-level init fields, `response.spoken.delta` vs `response.output.delta` vs `response.text.delta`, `response.tool_call.done` vs `response.function_call_arguments.done`).

On Day 0 (2026-12-30), no live MiniCPM-o 5.5 `/v1/realtime` endpoint was configured or reachable in this development environment (`MINICPM_*` / `.env` / `config.toml` absent; collective endpoint exposes text/vision HTTP models only). Rather than fabricating a fake `docs/wire_sample.jsonl` capture, we keep `docs/wire_sample.jsonl` reserved exclusively for a sanitized capture from a real live server, and define a typed, dialect-adaptive wire layer tested against deterministic mock WebSocket peers.

## Decision

1. Implement `src/minicpm/protocol.rs` around a canonical internal event enum (`ClientFrame` / `ServerEvent`) paired with a `WireDialect` enum:
   - `OpenBmbFcDuplex` (default): matches OpenBMB MiniCPM-o 5.5 `/v1/realtime` `fc_duplex: true`:
     - Outbound `session.init` (`payload.fc_duplex = true`, `payload.generate_audio`, `payload.system.segments`, `payload.tools`, optional `payload.tts_prompt_audio` when `generate_audio = true`).
     - Outbound `input.append` (`input.input_id = "unit_000000"`, `input.audio_base64` 16 kHz mono float32 PCM 1 s chunk, `input.video_frames = [<base64 JPEG>]`).
     - Outbound `input.tool_result` (`tool_call_id`, `content`).
     - Outbound `input.standalone_event` (`event_type`, `content`).
     - Outbound `session.close`.
     - Inbound parser accepts both FC-duplex lifecycle events (`response.unit.started`, `response.unit.committed`, `response.think.begin|delta|end`, `response.spoken.delta|end`, `response.audio.delta`, `response.tool_call.begin|delta|done`) and `response.output.delta` (`kind: "listen" | "text" | "audio"`) plus error frames (`error` / `response.error`).
   - `OpenAiRealtimeCompat`: tolerates OpenAI-style Realtime aliases (`session.update`, `response.text.delta`, `response.function_call_arguments.done`) on inbound parsing so `vLLM-Omni` / `SGLang-Omni` builds work with zero code changes or via `minicpm.dialect = "openai_compat"`.
2. Expose `hello-computer --probe-endpoint` to execute a minimal live `session.init` → 1 silent `input.append` → `session.close` handshake against any configured endpoint and optionally write a sanitized JSONL trace to `--save-wire-sample <path>` (redacting audio/video base64 payloads and auth headers).
3. Keep `docs/wire_sample.jsonl` absent until captured from a real MiniCPM-o 5.5 server; keep synthetic wire fixtures in `tests/fixtures/` clearly marked as synthetic.

## Consequences

- Full unit and integration testing of duplex pacing, barge-in, non-blocking tool execution, and reconnect logic runs offline against an in-process mock WebSocket server with zero network dependencies.
- As soon as a live MiniCPM-o 5.5 endpoint is provided, `--probe-endpoint --save-wire-sample docs/wire_sample.jsonl` verifies dialect compatibility in one command and catches any field-name drift immediately.
