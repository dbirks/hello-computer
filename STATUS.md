# Status

As of 26 December 2026. All work is on `main`.

hello-computer controls a Linux desktop from a goal in words, typed or spoken. In the test sandbox it passes 95% of the tasks it was tuned on and **80% of the tasks it had never seen**. **It has never run on a real desktop.** It is not ready to be left alone with real email or real money.

## Which design won

**One large model decides every step, and it remembers.** Mistral sees the screen, its own earlier answers and up to 40 earlier screenshots. Code checks each action before it runs. This is now the default.

| Passed | First version | Now |
|---|---:|---:|
| **Unseen tasks** (26 tasks, 104 runs, scored once) | 75 (72%) | **83 (80%)** |
| of these, 14 new ones | 41 of 56 | 42 of 56 |
| of these, 12 older ones | 34 of 48 | 41 of 48 |
| Known tasks (25 tasks, two sets) | 164 of 219 (75%) | 209 of 219 (95%) |

- **The unseen row is the honest one.** The new version is better on 7 of those tasks, worse on 1 and even on 18. For other tasks like these, expect 3 to 13 points more. On the 14 new tasks alone there is no lead.
- **The gain is in hard tasks:** long ones, and those where the user changes their mind. On ordinary tasks both versions pass nearly everything.
- **It is not faster.** On unseen tasks it takes about as long, on known ones 12 to 19% longer. It reads four to seven times as many tokens, about 94% of them from the server's cache. Without such a cache it would be slow and expensive.
- The result held in three full sets, the last one hours later on a fresh build. An independent agent recomputed all of it from the raw files and found the same numbers.

## Can a chain of fast Valen decisions beat it?

**Not by enough.** The best chain repeats the saved steps of an earlier run while Valen (0.4 s a call) finds and checks every target. At the first doubt Mistral takes over.

- It passes as many known tasks: 110 of 114 against 109.
- It takes 10% less time on tasks it has solved before. We had asked for 15% before the run.
- Faster forms, up to 40% shorter, passed fewer tasks.
- It ends early because Valen is too careful: it often turns down a step that Mistral then takes anyway.

It is kept on the branch `exp/recipes`, not in the product. A server where Mistral is slower would change this sum.

Other designs that did not win: Mistral plans ahead and Valen checks, Valen drives a stretch alone, Qwen4 instead of Mistral, smaller pictures. All numbers are in [DECISIONS.md](DECISIONS.md), sections 24 to 115; all 71 experiments in [docs/GOAL.md](docs/GOAL.md).

## What it is bad at

1. **Clicks that get lost.** When a click leaves no trace, it looks for a way around instead of clicking again. It passes 49 of 72 such runs, the first version 63. One repair was tried and did not help.
2. **Saying "done" too early.** 14 of the 21 failures on unseen tasks ended that way. On long tasks it forgets one item of a list.
3. **Misreading an address.** Once in 108 runs a mail went to `amoren0@` instead of `amoreno@`. The checks do not catch that.

## What protects you

- It asks before it clicks something named send, buy, pay, order, delete and the like. **This goes by the name of the button:** one that only says "OK" or "Post" gets no question. It also asks before it opens the browser's developer tools, which it did on its own a few times when an order would not go through.
- One more look right before each click. With a bar that slides in late it passes 24 of 24 runs, 20 without memory and checks.
- A mail does not go to a bare name without an address.
- In the 21 failed runs on unseen tasks, an independent agent found nothing wrong that was sent, ordered or commented.

## Models

| Finding a named element (374 targets) | Hits | Typical time |
|---|---:|---:|
| Valen Decision 1.5 9B | 98.7% | 226 ms |
| Mistral 5 Nano | 98.4% | 749 ms |
| Qwen4 35B | 78.1% | 1,426 ms |

The times are not a fair race: 86% of Mistral's prompt was already cached in this test, and none of Qwen4's. On agent-shaped requests with nothing cached, Mistral takes 1.2 to 1.5 s and Qwen4 about 2.0 s.

Voice (AmphionLive) worked live on 23 December from start to finish: spoken request, correction, stop, and ignoring "don't stop" (42 of 42 test clips). Work starts about 0.2 s after you finish speaking, and stops about 0.5 s after the word "stop". A correction spoken just after a task has ended worked in 4 of 5 tries; the fifth sent an empty reply. Details: [docs/voice.md](docs/voice.md).

## How to run it

Model settings come from the environment. `scripts/env.sh` fills them in from your pi login.

**Watch it work in the sandbox**

```sh
. scripts/env.sh
scripts/build-image.sh
./scripts/sandbox.sh up        # then open http://localhost:6080
./scripts/sandbox.sh do agent run "Go to localhost:8080/music and play Velvet Static"
```

**Run the benchmark**

```sh
./scripts/sandbox.sh run bench run --scenarios /opt/hello/scenarios/regression --repeats 3 --out /runs/scorecard.json
```

For the holdout, use `/opt/hello/scenarios/holdout` and add `--hide-details`.

**On your GNOME desktop** (not tried yet, so stay at the keyboard and close anything important)

```sh
just agent-wayland
cargo build --release -p desktop-ui
scripts/install-extension.sh   # optional overlay; log out and in afterwards
./target/debug/agent serve     # GNOME asks for permission to share and control the screen
./target/release/hello-computer-ui
```

`agent ui` does not open the window. It prints how to build it.

## Not verified

On a real desktop, nothing has been verified. In particular:

- **GNOME's permission dialog and the screen-sharing portal.** The tests talk to GNOME directly inside a container.
- **Taking over with the mouse or keyboard** on a real machine.
- **Several monitors, fractional scaling, real apps** outside the browser.
- **A real microphone.** Voice was tested with recorded clips played in real time.
- **Accented letters and symbols** in real apps. They are pasted through the clipboard, which works in the container.
- **The overlay extension** on a daily GNOME session.

Other gaps:

- One live voice session died without an explanation. It has not happened again.
- Tasks with more than about 60 steps.
- Several faults at once, such as a lost click on a moving page.
- Only one language, English, was tested.

## Checks on this version

| Check | Result |
|---|---|
| `just check` (format, lints, 674 Rust and 145 JavaScript tests, licences, advisories) | passes |
| 99 scripted solutions of the test tasks | pass |
| `agent --probe`: Mistral, Valen | both answer |
| Secret scan of the whole history (382 commits) | no leaks |
| `scripts/check_wayland_parity.sh` (headless GNOME) | 13 passed on 23 December. **Not run again:** the code it covers in the backend, the window and the extension has not changed since, but the engine has |

The third set and the unseen tasks ran on commit `6d03839`. Later commits change comments and documents only.

## For you to decide

1. **Try it on a real GNOME desktop.** Still the biggest unknown.
2. **Mistral's hidden thinking.** It is more than half of each answer, and the server ignores every switch we send. Only the owner of the server can turn it off.
3. **Keep or delete the `split` option** (Mistral plans, Valen checks). It never won.
4. **Voice needs an AmphionLive server.** Without one, everything else works.

## The first round

The first round (23 December) reached 44 of 48 known and 27 of 36 holdout runs with three runs a task. Its results, audits and failures are in [DECISIONS.md](DECISIONS.md), sections 1 to 23, and in [evals/hillclimb](evals/hillclimb).
