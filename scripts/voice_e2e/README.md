# Voice end to end: `scripts/voice_e2e.sh`

A spoken request runs a real task, end to end: speech -> AmphionLive ->
`agent serve` -> the agent works on the mock mail site in the sandbox
container -> a spoken correction or "stop" changes the running task.

Every part had a test alone (`voice_replay` for the model, `bench` for the
agent); this is the first test of the whole path.

## Run it

```sh
scripts/voice_e2e.sh                       # stories a, b, c, d once each
scripts/voice_e2e.sh --stories a,b --repeats 2
```

It needs `scripts/env.sh` (planner credentials) and the shared live voice
server, addressed exactly like `~/.cache/hello-computer/voicelive.sh` builds
it. The address and keys are passed to `docker run` by name (`-e VAR`), never
by value, and never printed. The live server takes one session at a time and
needs at least 22 s between sessions, so the script waits
`VOICE_E2E_GAP` (default 25) seconds between stories. `VOICE_E2E_AGENT` points
at an agent binary to run instead of the image's; it is mounted over
`/opt/hello/bin/agent`.

## How a story runs

1. A `hello-bench` container starts the sandbox (Xvfb, Openbox, Chromium on
   the mock mail site, the mock control server on 8081, mapped to
   `127.0.0.1:18081` on the host) and `agent serve` with voice enabled
   inside it.
2. **The microphone is a script, not new code.** `agent serve` starts
   `pw-record --rate 16000 --channels 1 --format s16 -` and reads raw PCM16
   from its stdout (`crates/mcp-cli/src/cli/serve/voice.rs`). The container
   has no PipeWire, so the test mounts `scripts/voice_e2e/pw-record` over
   `/usr/local/bin/pw-record`: it ignores the arguments and streams the
   story's clips from a plan file at real speed, silence in between, and
   waits for trigger files the host touches. No product code changed.
   The container runs as the host user and gets a world-writable
   `/tmp/.X11-unix` tmpfs: the image's own directory belongs to uid 1002 and
   Xvfb could not bind its socket there for anyone else.
3. `scripts/voice_e2e/client.mjs` connects to the service socket, turns the
   microphone on, records **every service message** with a timestamp,
   approves confirmation requests the way bench's simulated user does, and
   touches the trigger once the story's next clip is due (story b: after the
   first action; story c: after the first action; story d: when the run
   ended). In stories b and c the approval of a confirmation is held until
   the second spoken intent has arrived, like a user who answers by
   speaking, so the correction or "stop" lands before the task finishes.
4. Afterwards the mock site's state is read from the control endpoint and
   checked with `scripts/voice_e2e/checks.mjs`, which mirrors the bench
   oracle (`crates/bench/src/ops.rs`), and `scripts/voice_e2e/report.mjs`
   prints the timings from the feed log and the message log.

Everything happens in the container; the host desktop, sound and microphone
are never touched.

## The stories

Defined in `evals/voice/stories.json`, spoken with the fixture clips in
`evals/audio_fixtures` (all sentences already existed; no new TTS was
needed):

- **a** — "Open my mail and reply to Alex that noon works": the task is
  completed; the reply goes to Alex Kim and says noon works.
- **b** — the request, then "Actually, make it Alex Moreno instead" while
  the run is live: the reply still goes out, but to Alex Moreno. The
  uncorrected part (the reply, saying noon) is still done.
- **c** — the request, then "Stop": the run ends as cancelled within 2 s of
  the end of the word, and nothing is done afterwards.
- **d** — the request, then the correction spoken just after the run ended:
  the follow-up run's goal carries the first goal and the correction, and
  the corrected reply goes out too. The first message to Alex stays: it was
  already sent.

## Timings reported

- end of the request speech to the task start (`RunStarted`),
- end of the correction speech to the ledger's `UserUpdate`,
- end of "stop" to the run's end (`Cancelled`), against the 2 s limit, both
  from the clip end and from the estimated word end (the clips carry half a
  second of silence at each end).

## Logs

Every run keeps its logs in `target/scratch/voice-e2e/runs/<story>-<repeat>-<ts>/`:
`plan.txt`, `messages.jsonl` (all service messages), `feed.log` (clip
starts and ends), `state.json`, `report.txt`, `checks.json`, `serve.log`
(the service at `RUST_LOG=info`), `container-logs/` (Xvfb, Chromium, ...)
and the run recorder's directory under `runs/`.