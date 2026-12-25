# hello-computer

A Linux computer-use agent in Rust. Give it a goal in words; it looks at the screen, decides what to do, and uses the mouse and keyboard.

It drives an X11 desktop through a mock set of web apps in a container. A Wayland backend sits behind the `wayland` feature, with a GNOME Shell extension alongside it; `scripts/check_wayland_parity.sh` exercises both in a headless GNOME container. **It has not been tried on a real GNOME desktop.**

## Try it in the sandbox

```sh
scripts/build-image.sh        # builds the static agent and bench, then the image
./scripts/sandbox.sh up
```

Watch the desktop at <http://localhost:6080>. Then give it a goal, with your model settings in the environment (`PLANNER_BASE_URL`, `PLANNER_API_KEY`):

```sh
./scripts/sandbox.sh do agent run "Go to localhost:8080/music and play Velvet Static"
```

`./scripts/sandbox.sh down` stops it. See [sandbox/README.md](sandbox/README.md) for the details.

## Repeat a task faster

When you run the same or nearly the same task again, save the first run as a recipe and replay it: a small model checks each saved step on the screen, and the big model is asked only when something is off. It needs a decision model (`[decider]` in the config). It helps when the task is the same; for a task that is only similar, do not expect it to be faster.

```sh
agent recipe runs/20260101-120000_play-velvet-static   # prints the steps and writes recipes/play-velvet-static.json
agent run "Play Velvet Static" --recipe recipes/play-velvet-static.json
```

The recipe file keeps every text the agent typed: do not share it if that includes passwords or private data.

## Where to read on

- [Architecture](docs/ARCHITECTURE.md): how the parts fit together, and one turn of the engine
- [Rust guide](docs/RUST.md): commands and conventions, for people new to Rust
- [Voice front end](docs/voice.md): the speech protocol and how to replay the test clips
- [Decision records](docs/adrs/): why things are the way they are
- [Decisions log](DECISIONS.md): what was measured and kept
- [Journal](docs/journal.md): how the work went

Early work in progress. See [the plan](docs/PLAN.md).

Licensed under [Apache-2.0](LICENSE).
