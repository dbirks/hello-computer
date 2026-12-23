# Agent handoff: hello-computer

Written 2026-12-23 for the next agent session. `handoff.md` is the user's spec and the source of truth for the design. This file adds what the user asked for in conversation, what was measured, and where the spec's API details are wrong.

## Where things stand

- No code exists yet. Only exploration is done.
- The next step is to plan the work, then give the user a good `/goal` command **before** starting the build.
- On `main`; `docs/` and this file are uncommitted. The spec says to work on a branch, `agent/bootstrap`.

## What the user asked for

- Build what `handoff.md` describes: a Linux computer-use agent in Rust, with a planner model, a fast decision model, a voice front end, a Docker sandbox and a benchmark to hill-climb against.
- Work autonomously, for a few days if needed. Hill-climb hard.
- Step back regularly and ask whether this is the right approach or whether there is a better one.
- As part of that, get second opinions from Antigravity (`agy`) with the Gemini Neon model. Give it a short rundown of where things are.
- **Be the orchestrator.** Pi workers write the code and do the web searches. Use the `pi-orch` skill and keep the workers busy.
- Worker limits: up to six on Mistral 5 Nano, and up to three or four on Qwen4.
- Use the plain model names, without the user's name as a prefix.
- Look things up when unsure about syntax or versions.
- Request model deployments through a GitHub issue in `dbirks/home-k8s`. Another agent picks them up.
- After exploring and just before building, output a suggested `/goal` command.

**Stay in this repo for design input.** The design comes from `handoff.md` and the user. Ask before opening any other project on this machine.

## Models on the LLM Collective

The base URL is in `~/.pi/agent/models.json` under provider `collective`. Get the key with `pi auth print-api-key --provider collective`. This repo is public, so keep both out of it.

| Role | Model | Status on 2026-12-23 |
|---|---|---|
| Planner | `mistral-5-nano-95b-a7b` (NemoChonk) | Live. Images, strict `json_schema` output and prefix caching all worked |
| Fast decisions | Valen-Decision-1.5-9B | **Not deployed.** Requested in [home-k8s #196](https://github.com/dbirks/home-k8s/issues/196) |
| Voice | AmphionLive-VoiceControl-9B | **Not deployed.** Same issue, second priority |
| Workers | `qwen4-35b-a3b` | Live |

Also live, but not substitutes for Valen as they stand:
- `nemotron-3-5-decision-8b` is text-only. It rejects `bbox` and reads a base64 image as text.
- `muse-glimmer-1-5-30b` rejects `response_format`.

Check the issue and `GET /v1/models` first; this may have changed.

### Measurements (small samples, treat as hints)

- Planner with a 1280x800 screenshot: 1.15 s cold. Repeating the identical request took 0.43 s with 2,662 of 2,663 tokens cached. A fresh screenshot won't cache that well.
- **Ask the planner for coordinates on a 0-1000 scale.** That was accurate on 4 of 4 easy targets. When asked for pixels, it once answered in 0-1000 anyway.
- Qwen4 missed 1 of the same 4 targets, on both scales.
- These targets were on one synthetic screenshot, so real grounding quality is still unknown.
- With five pi workers running, planner calls took about 1-3 s. Workers share its endpoint, so benchmark only when no Mistral workers are running.

## Corrections to `handoff.md`

**Valen** (details in `docs/research/r-valen.md`)
- There is no `options` field. On `/v1/systemone`, a choice uses a `criteria` object and a score uses a `criteria` array. On `/v1/decisions`, they use `choices` and `levels`.
- The Collective proxies `/v1/systemone` but not `/v1/decisions`, so use `/v1/systemone`.
- Boxes and points come back on a 0-1 scale, origin top left.
- The docs show two ways to send an image on `/v1/systemone`: an `assets` object, or `image_url` parts in `state.messages`. Test which one the deployment accepts.
- No GUI-grounding score is published for the 9B. Test that early.

**AmphionLive VoiceControl** (details in `docs/research/r-amphion.md`)
- Its native path is `/v1/voice-control`, default port 8768, with its own JSON events. It is not the OpenAI Realtime protocol.
- Audio goes in 20 ms packets of 640 bytes. The 80 ms frame is internal to the model.
- `delegate` is built in and takes `text` and `kind` (`task`, `interrupt` or `cancel`). The spec's three separate tools map onto `kind`.
- The report calls it incompatible with our gateway. From reading the gateway code, `/v1/realtime` relays bytes untouched, so a path rewrite may be enough. Untested.
- Its card reports 4 unwanted close commands in 5 negation tests, so keep the spec's strict tool whitelist.

**GNOME Wayland** (details in `docs/research/r-wayland.md`)
- GNOME Shell can run headless in a container with a virtual monitor, so much of this can be tested without a real desktop.
- The portal consent dialog blocks unattended runs. The report lists ways around it in the sandbox.
- The real desktop experience still needs the user to try it.

## This machine

- 4 cores / 8 threads, 15 GB RAM with about 5 GB available, swap full, no GPU.
- About 8.8 GB of disk free, and `/tmp` is nearly full. Other projects share the machine, so ask before deleting anything you didn't create.
- Docker, uv, pnpm, tmux, Xvfb and ffmpeg are installed. Rust and the GTK4 development files are not.
- `mcr.microsoft.com/playwright:v1.66.0-noble` is already pulled and could save disk as a sandbox base.
- Never send mouse or keyboard input to the host desktop. GUI runs belong in the sandbox.

## Tool notes

- `pi-orch` defaults to a model the Collective wasn't serving. Set it for each dispatch:
  `PIORCH_MODEL=collective/mistral-5-nano-95b-a7b:medium` or `PIORCH_MODEL=collective/qwen4-35b-a3b:medium`
- `PIORCH_MAX` counts all workers together, so track the per-model limits yourself. Memory may run out before you reach them.
- Shared worker rules are in `~/.cache/pi-orch/hello-computer/tasks/_rules.md`.
- Worker web search hit rate limits. Fetching primary sources directly (Hugging Face, GitHub, crates.io) worked well.
- Second opinion: `agy --model gemini-4-neon-high --mode plan -p "..." </dev/null`. Start a new conversation each time; don't use `-c`.

## Suggestions, not decisions

These are the last session's ideas. The user hasn't approved them.

1. Until Valen is live, let the planner model stand in behind the same interface, so work isn't blocked. Compare the two once Valen arrives.
2. The spec keeps a change if the scorecard improves. With 12-20 tasks run once, that is mostly noise. Run each task several times and compare against the current best.
3. Consider MiniWoB++ (MIT, runs offline) as an outside check alongside our own mock sites. See `docs/research/r-prior-art.md`.
4. If Valen grounds poorly, `beipo-ai/NorthCUA-Nano` (9B, Apache-2.0) reports 72.87% on ScreenSpot-Pro. See `docs/research/r-grounding.md`.

## For the `/goal` command

Make it checkable from the transcript. Cover the end state, the evidence to show, the worker limits, the regular step-back with a Neon opinion, what to do if Valen or Amphion never gets deployed, and when to stop and report honestly. Section 9 of `handoff.md` has the user's definition of done.
