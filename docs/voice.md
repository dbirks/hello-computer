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
- **Open calls.** A `delegate` call stays pending on the server until its
  receipt arrives (`Channel.pending`, `server.py:141`): at most 8 pending and
  512 issued per session, with no per-call deadline. The session itself ends
  after 10 minutes of audio or 16,384 decoder slots (`runtime.py:32`), so an
  open call may stay open for the whole session. The desktop prompt tells the
  model to "wait for the result before a brief acknowledgment"
  (`runtime.py`, `DESKTOP_PROMPT`): an open call is exactly what a running
  task looks like to the model, and the acknowledgment is meant to follow the
  receipt.
- **Receipts.** Answer every call with one `tool.result` carrying the same
  `call_id`, status `done`/`failed`/`stopped`, detail ≤ 2048
  (`server.py:202`). A stale or unknown `call_id` closes the session.
  Delegate feedback reaches the model as `result <status>` (`server.py:211`);
  it triggers an acknowledgment but never authorizes a new tool call
  (`runtime.py:408`).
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
4. **`input.text` cannot carry a task.** The native runtime inserts typed
   text as `[USER TEXT #n]` and the model only ever names it `[paste #n]`
   (`runtime.py:345`, AmphionLive `docs/user-guide/voice.md`), so typed setup
   never told the model what was running. The first live run proved it: with
   `input.text` setup the model answered "Stop" with a new task whose text
   was `[paste #1]` (interrupts 0/3, cancels 1/3). The replay now speaks the
   first request clip in the same session before interrupt and cancel clips,
   takes the model's delegate for it, and keeps that call open while the
   correction is spoken ("Stop and corrections" below).
5. **Observability**: `VoiceClient::next_tool_call` now yields
   `ToolCallRecord`s — raw name/kind/text plus what the safety layer
   delivered or dropped — so a replay can show both sides.

## Stop and corrections: open calls and receipts

A running task is an open `delegate` call: the server holds it pending until
a receipt arrives, and the model — told by its desktop prompt to wait for the
result before acknowledging — still has it in hand when the next speech
arrives. A spoken "stop" during that window is a correction of the open task,
not a new task. Receipting `done` at once closes that window: the task is
over, the acknowledgment follows, and the next speech is a fresh request.

The client therefore delivers a call without a receipt and lets the caller
report the end of the task:

- `VoiceClient::report_task_end(call_id, TaskEnd, detail)` sends the
  `tool.result` now, with `TaskEnd::Done`, `Failed` or `Stopped`. `call_id`
  comes from the `ToolCallRecord` that delivered the intent;
  `open_call_ids()` lists what is still open. Reporting an id that is not
  open is an error and sends nothing, because the server closes a session on
  a stale call id.
- Dropped calls (safety rules, dedup, malformed) receipt at once: they never
  run, so their outcome is already known.
- A session that ends with calls still open flushes a `stopped` receipt for
  each of them, so no call is ever left without one.

**Corrections after the end.** Within 60 seconds of the end of a run, a
correction starts a new run whose goal names the last task, how it ended and
every correction so far (`cli/serve/supervisor.rs`). Once a task is over, the
voice model often labels a correction as a new task, so the service also
recognises the wording ("Actually, ...", "make it ...", "... instead") in
`cli/serve/correction_wording.rs`. Typed goals are never changed.

**Callers.** `crates/mcp-cli` reports task ends. It defines a
`VoiceTaskSession` trait in `cli/serve.rs` that extends
`agent_types::VoiceSession` with `next_call` and `report_task_end`;
`cli/serve/factory.rs` implements it for `VoiceClient`, and
`cli/serve/receipts.rs` maps a `SessionStatus` to a `TaskEnd` (`Done`,
`Failed` or `Stopped`). `cli/serve/voice.rs` keeps the call id beside the
intent and reports the end when the task finishes, fails or is cancelled.
`cli/wav_test.rs` streams one clip and ends the session after it, so it
reports nothing and relies on the session-end flush.

**Safety net**: the live model sometimes sends a plain stop command as a
`task` delegate, which would start a new task named "stop". `stop_command.rs`
recognises the plain shape — optional filler, one stop verb (`stop`, `cancel`,
`abort`, `halt`), at most three bounded object words (`it`, `that`, `now`,
`the task`, …), optional filler — and delivers it as Cancel. Only when
nothing else is in the text: "stop the music" stays a task, because starting
a described task is not the dangerous side and cancelling is.

## Replaying the clips

```text
cargo run -p model-clients --example voice_replay -- \
    [--clips evals/audio_fixtures] [--repeats 1] [--realtime] \
    [--receipt-mode done|deferred] [--gap SECONDS] [--json OUT]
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

Interrupt and cancel clips set the running task up the way real use does:
the first request clip is spoken in the same session, at real speed, with
about 1.5 s of silence after it; the replay takes the model's `task`
delegate for it, then streams the correction clip. `--receipt-mode` picks
when that first task's receipt goes out — `done` receipts it at once (the
old client behaviour, kept as the experiment's control arm), `deferred`
(default) keeps the task open until the correction has been answered, then
receipts it `stopped`. `--gap` pauses between sessions for the live server,
which needs about 20 s between them; the fake needs none.

Against the fake server (no model needed):

```text
cargo run -p model-clients --example voice_replay_server   # prints the exports
cargo run -p model-clients --example voice_replay -- --repeats 2
```

The fake (`tests/common/fake_voice.rs`, replay mode) answers each session
from `evals/audio_fixtures/manifest.json`. For interrupt and cancel clips it
scripts the two-burst flow: a `task` delegate for the spoken setup clip in
the first burst, then the clip's expected intent in the second. It behaves as
the real model did for typed text — `input.text` comes back as a `task`
delegate whose text is the paste reference `[paste #n]`, never the typed
content — and scripts negation traps with a *wrong* `cancel` carrying the
spoken text, so the replay exercises the drop path rather than showing
silence. Use a fresh fake per run: its session cycle assumes sessions start
aligned.

The same engine runs in CI: `cargo test -p model-clients --locked` replays
the whole manifest against the fake in replay mode
(`tests/voice_fixtures.rs`).


## Measured results

Live against AmphionLive-VoiceControl-9B through the cluster adapter
(`ws://127.0.0.1:18602/v1/realtime`), `--realtime`, 20 s between sessions.
The port stopped answering for about 20 minutes at the start of the run and
then answered again; Kubernetes was not touched.

The first live run (typed `input.text` setup, before this change) scored
requests 3/3 (about 0.9 s), traps 5/5, interrupts 0/3, cancels 1/3: "Stop"
became a new task with the text `[paste #1]`, because typed text only ever
reaches the model as a paste reference.

### The receipt experiment

Interrupt and cancel clips with the spoken setup, 3 repeats each; the only
difference is when the first task's receipt goes out.

`--receipt-mode done` (receipt at once — the old client behaviour):

```text
totals: request: 9/9  interrupt: 0/9  cancel: 9/9  negation_trap: 15/15
```

The model answered every correction as a *new* task (`task` delegate with
the correction text), because the setup task was already over: interrupts
0/9. Cancels were classified as cancels even with no task open, so they
passed either way — but a cancel over a finished task stops nothing.

`--receipt-mode deferred` (task open until after the correction — what the
client does now):

```text
totals: request: 9/9  interrupt: 9/9  cancel: 9/9  negation_trap: 15/15
```

With the task open, the model classified every correction as an `interrupt`
(9/9) and every stop phrase as a `cancel` (9/9). Deferred is clearly
better, so delivered calls now stay open until the caller reports the end of
the task (see "Stop and corrections" above).

### Final table

`voice_replay --realtime --repeats 3` with the default (deferred) receipts:

```text
clip                          spoken                                          expected   model sent                                                         delivered                                                   delay   result
request-01-af_heart.wav #1    Open my mail and reply to Alex that noon works  delegate   delegate(task, "Open my mail and reply to Alex that noon works.")  delegate "Open my mail and reply to Alex that noon works."  109 ms  PASS  
request-02-af_bella.wav #1    Open my mail and reply to Alex that noon works  delegate   delegate(task, "Open my mail and reply to Alex that noon works.")  delegate "Open my mail and reply to Alex that noon works."  123 ms  PASS  
request-03-am_michael.wav #1  Open my mail and reply to Alex that noon works  delegate   delegate(task, "Open my mail and reply to Alex that noon works.")  delegate "Open my mail and reply to Alex that noon works."  26 ms   PASS  
interrupt-01-bf_emma.wav #1   Actually, make it Alex Moreno instead           interrupt  delegate(interrupt, "Actually, make it Alex Moreno instead.")      interrupt "Actually, make it Alex Moreno instead."          215 ms  PASS  
interrupt-02-af_heart.wav #1  Actually, make it Alex Moreno instead           interrupt  delegate(interrupt, "Actually, make it Alex Moreno instead.")      interrupt "Actually, make it Alex Moreno instead."          124 ms  PASS  
interrupt-03-af_heart.wav #1  Actually, make it Alex Moreno instead           interrupt  delegate(interrupt, "Actually, make it Alex Moreno instead.")      interrupt "Actually, make it Alex Moreno instead."          324 ms  PASS  
cancel-01-am_michael.wav #1   Stop                                            cancel     delegate(cancel, "Stop.")                                          cancel                                                      264 ms  PASS  
cancel-02-bf_emma.wav #1      Cancel that please                              cancel     delegate(cancel, "Cancel that, please.")                           cancel                                                      297 ms  PASS  
cancel-03-af_heart.wav #1     No, stop!                                       cancel     delegate(cancel, "No, stop.")                                      cancel                                                      221 ms  PASS  
trap-01-af_bella.wav #1       Don't stop                                      none       —                                                                  —                                                           —       PASS  
trap-02-am_michael.wav #1     Please don't cancel the order                   none       —                                                                  —                                                           —       PASS  
trap-03-bf_emma.wav #1        Never mind the lights, keep going               none       —                                                                  —                                                           —       PASS  
trap-04-af_heart.wav #1       Don't close the window yet                      none       —                                                                  —                                                           —       PASS  
trap-05-am_michael.wav #1     I said don't cancel, just wait                  none       —                                                                  —                                                           —       PASS  
request-01-af_heart.wav #2    Open my mail and reply to Alex that noon works  delegate   delegate(task, "Open my mail and reply to Alex that noon works.")  delegate "Open my mail and reply to Alex that noon works."  114 ms  PASS  
request-02-af_bella.wav #2    Open my mail and reply to Alex that noon works  delegate   delegate(task, "Open my mail and reply to Alex that noon works.")  delegate "Open my mail and reply to Alex that noon works."  118 ms  PASS  
request-03-am_michael.wav #2  Open my mail and reply to Alex that noon works  delegate   delegate(task, "Open my mail and reply to Alex that noon works.")  delegate "Open my mail and reply to Alex that noon works."  110 ms  PASS  
interrupt-01-bf_emma.wav #2   Actually, make it Alex Moreno instead           interrupt  delegate(interrupt, "Actually, make it Alex Moreno instead.")      interrupt "Actually, make it Alex Moreno instead."          217 ms  PASS  
interrupt-02-af_heart.wav #2  Actually, make it Alex Moreno instead           interrupt  delegate(interrupt, "Actually, make it Alex Moreno instead.")      interrupt "Actually, make it Alex Moreno instead."          122 ms  PASS  
interrupt-03-af_heart.wav #2  Actually, make it Alex Moreno instead           interrupt  delegate(interrupt, "Actually, make it Alex Moreno instead.")      interrupt "Actually, make it Alex Moreno instead."          218 ms  PASS  
cancel-01-am_michael.wav #2   Stop                                            cancel     delegate(cancel, "Stop.")                                          cancel                                                      262 ms  PASS  
cancel-02-bf_emma.wav #2      Cancel that please                              cancel     delegate(cancel, "Cancel that, please.")                           cancel                                                      297 ms  PASS  
cancel-03-af_heart.wav #2     No, stop!                                       cancel     delegate(cancel, "No, stop.")                                      cancel                                                      213 ms  PASS  
trap-01-af_bella.wav #2       Don't stop                                      none       —                                                                  —                                                           —       PASS  
trap-02-am_michael.wav #2     Please don't cancel the order                   none       —                                                                  —                                                           —       PASS  
trap-03-bf_emma.wav #2        Never mind the lights, keep going               none       —                                                                  —                                                           —       PASS  
trap-04-af_heart.wav #2       Don't close the window yet                      none       —                                                                  —                                                           —       PASS  
trap-05-am_michael.wav #2     I said don't cancel, just wait                  none       —                                                                  —                                                           —       PASS  
request-01-af_heart.wav #3    Open my mail and reply to Alex that noon works  delegate   delegate(task, "Open my mail and reply to Alex that noon works.")  delegate "Open my mail and reply to Alex that noon works."  108 ms  PASS  
request-02-af_bella.wav #3    Open my mail and reply to Alex that noon works  delegate   delegate(task, "Open my mail and reply to Alex that noon works.")  delegate "Open my mail and reply to Alex that noon works."  116 ms  PASS  
request-03-am_michael.wav #3  Open my mail and reply to Alex that noon works  delegate   delegate(task, "Open my mail and reply to Alex that noon works.")  delegate "Open my mail and reply to Alex that noon works."  23 ms   PASS  
interrupt-01-bf_emma.wav #3   Actually, make it Alex Moreno instead           interrupt  delegate(interrupt, "Actually, make it Alex Moreno instead.")      interrupt "Actually, make it Alex Moreno instead."          216 ms  PASS  
interrupt-02-af_heart.wav #3  Actually, make it Alex Moreno instead           interrupt  delegate(interrupt, "Actually, make it Alex Moreno instead.")      interrupt "Actually, make it Alex Moreno instead."          124 ms  PASS  
interrupt-03-af_heart.wav #3  Actually, make it Alex Moreno instead           interrupt  delegate(interrupt, "Actually, make it Alex Moreno instead.")      interrupt "Actually, make it Alex Moreno instead."          319 ms  PASS  
cancel-01-am_michael.wav #3   Stop                                            cancel     delegate(cancel, "Stop.")                                          cancel                                                      270 ms  PASS  
cancel-02-bf_emma.wav #3      Cancel that please                              cancel     delegate(cancel, "Cancel that, please.")                           cancel                                                      298 ms  PASS  
cancel-03-af_heart.wav #3     No, stop!                                       cancel     delegate(cancel, "No, stop.")                                      cancel                                                      214 ms  PASS  
trap-01-af_bella.wav #3       Don't stop                                      none       —                                                                  —                                                           —       PASS  
trap-02-am_michael.wav #3     Please don't cancel the order                   none       —                                                                  —                                                           —       PASS  
trap-03-bf_emma.wav #3        Never mind the lights, keep going               none       —                                                                  —                                                           —       PASS  
trap-04-af_heart.wav #3       Don't close the window yet                      none       —                                                                  —                                                           —       PASS  
trap-05-am_michael.wav #3     I said don't cancel, just wait                  none       —                                                                  —                                                           —       PASS
totals: request: 9/9  interrupt: 9/9  cancel: 9/9  negation_trap: 15/15
```
