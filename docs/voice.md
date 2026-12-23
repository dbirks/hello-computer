# Voice front end: AmphionLive-VoiceControl-9B

The voice client (`crates/model-clients/src/voice/`) talks the native
VoiceControl WebSocket protocol of
`AmphionTeam/AmphionLive` tag `v1.0.2`
(`model_serving/voice_control/server.py`, commit `7670604`). This page
records what the source says, where our earlier notes disagreed with it,
and how to replay the spoken fixture clips.

## The wire protocol, from the source

- **Door.** The native server serves `ws://127.0.0.1:8768/v1/voice-control`
  (`server.py:19`). It is *not* OpenAI Realtime. The cluster adapter
  (`home-k8s/apps/amphionlive-voice-control.yaml`) bridges the Collective
  gateway's `/v1/realtime` to that loopback door, injecting the bearer
  token, dropping `Origin`, and rewriting `model` in the first
  `session.start`. Point `VOICE_WS_URL` at whichever door you reach.
- **Auth.** Exactly one `Authorization: Bearer <token>` header, token 24–256
  printable ASCII characters (`server.py:219`, `server.py:228`). Any
  `Origin` header is rejected with 403; the client strips it.
- **Audio.** Binary frames of **exactly 640 bytes** — 20 ms of 16 kHz mono
  signed PCM16 little-endian (`server.py:192`, `runtime.py:31`,
  `runtime.py:380`). Anything else closes the session with 1008. `handoff.md`
  §1.3's "80 ms frames of 2,560 bytes" is wrong for the wire: 80 ms is the
  model's internal speech-block grid ("two speech-positive blocks out of
  three 80 ms blocks", README), not the packet size. Keep the clock alive
  with silence when idle.
- **`session.start`.** `model` is optional and must equal
  `AmphionLive-VoiceControl-9B` when present (`server.py:80`); `lang` is
  optional, `en` or `zh`; `session_tools` is required, 1–24 tools, each
  exactly `{name, description, parameters}` with a strict object schema,
  `delegate` and `memory` reserved (`server.py:85`), ≤ 8 KiB compact JSON
  (`server.py:93`). We send one inert `noop` tool plus `model` and `lang`.
- **Tool calls.** The model sends
  `{type: "tool_call", name, arguments, call_id, frame}` (`server.py:175`).
  `delegate` arguments are exactly `{text, kind}` with kind
  `task`/`interrupt`/`cancel` and non-blank text ≤ 2048 (`server.py:102`).
  Calls that fail the server's own checks arrive as `tool_call.rejected`.
- **Receipts.** Answer every call with one `tool.result` carrying the same
  `call_id`, status `done`/`failed`/`stopped`, detail ≤ 2048
  (`server.py:202`). A stale or unknown `call_id` closes the session.
  Delegate feedback reaches the model as `result <status>` (`server.py:211`).
- **End of a turn.** There is no client message for it. The model's speech
  detector and yield head end the turn; typed `input.text` (role `user`,
  `server.py:197`, `runtime.py:345`) also creates a fresh opportunity. A
  receipt can trigger an acknowledgment but never authorizes a new tool
  call (`runtime.py:408`).
- **Limits.** One session owns the model at a time (busy closes 1013);
  max frame 32 KiB (`server.py:302`); reconnect before 10 minutes of audio
  or 16,384 decoder slots (`runtime.py:32`). The first connection to a cold
  server can take minutes (README) — the replay retries.

## Differences found and fixed

1. **Frame size**: handoff §1.3 said 80 ms / 2,560-byte frames; the source
   accepts only 640-byte / 20 ms frames. The client already packetized at
   640 bytes; the docs and comments now say so.
2. **`session.start`**: we omitted `model` and `lang` (both optional). They
   are now sent, as the README documents; the adapter rewrites `model`
   anyway.
3. **Safety gap**: a wrongly sent `cancel` over "Never mind the lights, keep
   going" used to be delivered. `is_negated_cancel`
   (`src/voice/negation.rs`) now also drops a cancel when the text pairs
   "never mind" with an explicit continue phrase ("keep going", "carry on",
   "continue", "keep it going", or a governed "don't stop"). Real cancels
   stay delivered: "never mind", "never mind, stop",
   "stop, never mind the lights", "cancel that". When in doubt, the cancel
   is delivered — stopping is the safe side.
4. **No task state exists.** The protocol has no running-task message; the
   only client-side context channels are `input.text` and `tool.result`
   receipts. The replay therefore sets up interrupt and cancel clips with an
   `input.text` carrying the request text (the first request clip's), and
   waits briefly for the model to answer it before streaming the clip.
5. **Observability**: `VoiceClient::next_tool_call` now yields
   `ToolCallRecord`s — raw name/kind/text plus what the safety layer
   delivered or dropped — so a replay can show both sides.

## Replaying the clips

```text
cargo run -p model-clients --example voice_replay -- \
    [--clips evals/audio_fixtures] [--repeats 1] [--realtime] [--json OUT]
```

`VOICE_WS_URL` and `VOICE_API_KEY` select the server exactly as they do for
the client; neither is ever printed. Each clip (and each repeat) gets a
fresh session; the clip streams at real speed with `--realtime`, then the
replay keeps the server's clock alive with silence while polling for the
answer, up to 10 s. The delay column measures from the end of speech to
when the answer is picked up off the socket's queue: against the real model
it is the model's latency; the fake answers mid-clip, so its delays read
near zero. The table shows clip, spoken text, expected kind, what the model
sent, what the client delivered after its safety rules, the delay, and
pass/fail; totals come per kind. Exit code 1 when any clip fails. Requests
pass when every content word of the spoken text appears in a delivered
delegate; traps fail only when a cancel was delivered.

Against the fake server (no model needed):

```text
cargo run -p model-clients --example voice_replay_server   # prints the exports
cargo run -p model-clients --example voice_replay -- --repeats 2
```

The fake (`tests/common/fake_voice.rs`, replay mode) answers each session
from `evals/audio_fixtures/manifest.json`, answers typed task state with a
`task` delegate, and scripts negation traps with a *wrong* `cancel` carrying
the spoken text, so the replay exercises the drop path rather than showing
silence. Use a fresh fake per run: its session cycle assumes sessions start
aligned.

The same engine runs in CI: `cargo test -p model-clients --locked` replays
the whole manifest against the fake in replay mode
(`tests/voice_fixtures.rs`).