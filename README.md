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

Optional: a small decision model (Valen) checks whether a contact list is open before a mail goes to a name. Set `DECIDER_KIND=valen` with `VALEN_BASE_URL` and `VALEN_API_KEY`.

`./scripts/sandbox.sh down` stops it. See [sandbox/README.md](sandbox/README.md) for the details.

## How it works

At every step the planner model sees the screen, its own earlier answers and up to 40 earlier screenshots, and picks one action. The Rust engine carries it out, looks at what changed and asks again.

Before an action runs, code steps in:

- It asks before it clicks something named send, buy, delete and the like, and before it opens the browser's developer tools. This goes by the name of the button, so one that only says "OK" gets no question.
- One more look right before a click. If the screen has moved, the click is skipped.
- A mail does not go to a bare name without an address.

You can correct the goal, pause or stop at any time during a run.

What was measured, and what it is bad at: [STATUS.md](STATUS.md).

## Where to read on

- [Architecture](docs/ARCHITECTURE.md): how the parts fit together, and one turn of the engine
- [Rust guide](docs/RUST.md): commands and conventions, for people new to Rust
- [Voice front end](docs/voice.md): the speech protocol and how to replay the test clips
- [Decision records](docs/adrs/): why things are the way they are
- [Decisions log](DECISIONS.md): what was measured and kept
- [Journal](docs/journal.md): how the work went

Early work in progress. See [the plan](docs/PLAN.md).

Licensed under [Apache-2.0](LICENSE).
