# Status

As of 25 December 2026. All work is on `main`. The next round of experiments is planned in [docs/GOAL.md](docs/GOAL.md).

hello-computer controls a Linux desktop from a goal in words, typed or spoken. It works well on simple tasks in the test sandbox, and less well on tasks it has not been tuned on. **It has never run on a real desktop.** It is not ready to be left alone with real email or real money.

## Second round, so far (25 December, still running)

The question: can a chain of fast Valen decisions, run by code, beat asking Mistral at every step without passing fewer tasks?

**So far: yes for short tasks the agent has done before. No for a new task, and not yet for long ones.** The chain that wins repeats the saved steps of an earlier run. Valen finds and checks every target on the screen, and Mistral, with its memory of the conversation, steps in when something is off and says when the task is finished.

**Newest result, 25 December: everything that proved itself, put together.** 114 runs each at the same time, among them the first long tasks (25 to 60 steps). Lost runs are not counted.

| | All | Of these, long tasks | Time |
|---|---:|---:|---:|
| Original form (`direct`) | 82 of 109 | 14 of 21 | 16% shorter |
| Mistral every step, with memory | 98 of 110 | 20 of 24 | |
| **The same with all improvements, no saved steps** | **106 of 111** | 20 of 24 | the same |
| The same with saved steps and Valen (the chain) | 96 of 111 | 16 of 23 | **40% shorter** |

- **The improvements hold up. The chain does not yet.** It is much faster but lost 10 runs to its own form without saved steps. Most of the losses on long tasks come from a fault of ours: when Valen did not see a step's button, the code went on to a later step. That is being repaired, and then everything runs again (DECISIONS.md, sections 93 to 98).
- One set is not proof. The second one is next.

Before that, on shorter tasks:

| 24 known tasks, four rounds of 3 on 24 and 25 December | Mistral every step, with memory | Saved steps, Valen checks (E41) |
|---|---:|---:|
| Passed | 273 of 285 | **284 of 288** |
| The same without one task that punished fast clicks | 266 of 273 | 272 of 276 |
| Wrongly reported as done | 11 | 2 |
| Calls to Mistral | 2,443 | **1,197** |
| Time on tasks both pass | | **27% shorter** (25, 25, 27 and 31%); for other tasks like these probably between 12 and 40% |

- **So it does not pass clearly more tasks, it is faster.** In one task a bar slides in and a quick click lands on it. That cost Mistral alone 5 of its 12 failures (DECISIONS.md, section 87).
- **The same task again: 31% shorter (12 to 47%). A similar task: 8% shorter, but anything from 26% shorter to 19% longer is possible, so nothing is shown.** With slow pages, moved buttons and surprise panels it passed 36 of 36 and was 32% shorter.
- **With nothing else on the server: 29% shorter** on the same task (46 of 48 passed against 47). Simple tasks take 40 to 60% of the time. Tasks where the user changes their mind, or where pages differ each time, gain nothing. For similar tasks it was 4%, so nothing certain.
- **When a click gets lost** without a sign, the chain passed 41 of 48 and Mistral alone 34 of 47. Shown the pictures from before and after its last step and asked to compare them, Mistral takes over better: 45 of 48.
- **A recipe is only as good as the run it was saved from.** One saved run with detours used up the turns and the task failed twice.
- **Not known yet:** how it does on tasks nobody tuned on. That comes last.

All designs tried, each measured side by side on the same build:

| Design | Passed | Mistral every step, same time | Time | Verdict |
|---|---:|---:|---|---|
| Saved steps, but Mistral without memory steps in | 157 of 168 | 150 of 166 | about 30% shorter on the same task, 20% on a similar one | replaced by E41: it lost 6 of 72 against Mistral with memory |
| Small loops for forms | 64 of 72 | 68 of 72 | about the same | no |
| Valen drives a stretch by itself | 22 of 24 | trial runs only | 23 to 61% longer | no |
| Qwen4 instead of Mistral | 60 of 72 | 67 of 72 | 8% shorter | no |
| Head start: ask Mistral while the screen settles | 66 of 72 | 69 of 72 | 1% shorter | no |
| **Growing conversation:** Mistral keeps its own last answers and pictures | 329 of 359 | 301 of 359 | 3 to 14% shorter by day, **20 to 49% longer** in the evening of 24 December | passes more hard and long tasks, confirmed twice. Its time depends on the server, see below |

- The growing conversation is no chain. It helps on hard and long tasks (117 of 132 against 90). On ordinary tasks it has no lead. Its time is not settled: when the server is busy, a call gets slower with every picture in the conversation (from 3 to 13 seconds), although nearly all of it comes from the cache. With 40 pictures instead of 8 it passed 125 of 132 hard and long runs against 114, at 3% more time. A version that drops old pictures and keeps the text passed about as many and is an option for a busy server.
- Why the chains without saved steps lose: Valen sees well and fast, but does not know where the goal is going. Letting Mistral write more in advance makes its answers longer, and that eats the gain.
- Two small helpers did hold up. **A second look before a click:** with a bar that slides in late, 1 wrong click instead of 14. **Valen's aim for Qwen4:** 67 of 72 instead of 55. It still does not beat Mistral: 65 of 72 against 68, and 65% longer on the morning of 25 December, when Qwen4's server was slow and Mistral's fast.
- What only the owner of the model server can try: switching off Mistral's hidden thinking. It is more than half of each answer, and the server ignores every switch we send.
- With real desktop programs (a text editor and a file manager) the first trial passed 20 of 24.
- None of this is on `main` as a default yet. Open experiments: [docs/GOAL.md](docs/GOAL.md). All numbers: [DECISIONS.md](DECISIONS.md), from section 24 on.

The rest of this page describes the first round.

## Results

Every task runs three times. A run passes only if the site ends up in exactly the right state.

| | First version | Final version |
|---|---:|---:|
| Regression, 16 tasks on four sites | 22 and 27 of 48 (51%) | **44 of 48 (92%)** |
| **Holdout, 12 tasks never used for tuning** | 21 of 36 (58%) | **27 of 36 (75%)** |

- **The holdout figure is the honest one.** The regression tasks were used for tuning.
- Earlier sets of the same agent agree: 262 of 288 regression runs (91%) and 77 of 108 holdout runs (71%).
- Seventeen experiments are logged. The first ones helped on both task sets. **Those kept since the first audit helped only the tuned tasks**: on the holdout, both versions pass 52 of 72.
- An experiment that held in a second fresh set: the action log that states what was typed and whether the screen changed (31 against 22 of 48, then 33 against 27).

Scorecards: [first](evals/hillclimb/scorecards/baseline-2.json), [final](evals/hillclimb/scorecards/final-regression.json), [final holdout](evals/hillclimb/scorecards/final-holdout.json). All experiments: [scores.jsonl](evals/hillclimb/scores.jsonl), explained in [DECISIONS.md](DECISIONS.md).

## One model or a chain?

You asked which is faster: Mistral planning several steps that Valen checks one by one, or asking Mistral every time.

| 96 runs each | Mistral every step | Mistral plans, Valen checks |
|---|---:|---:|
| Passed | 88 | 77 |
| Time on tasks both pass | 28.3 s | 26.7 s |
| Total time | 2,703 s | 2,747 s |

**Correction, 24 December: this comparison was partly unfair.** In the two tasks where the user changes their mind, the test spoke one action later to the chains in one of them, which may have cost them up to three passes. Without those two tasks it is 80 against 71 of 84, so the order stays the same. The test is fixed and will be repeated. Both arms also shared the server, which made every call slower than it is alone.

**Mistral every step is the default.** A Valen check takes 0.37 s against 2.1 s, but writing the plan costs most of that again. Chains win on long forms (checkout 49 s instead of 60 s). They lose when a new page holds a surprise: Valen can confirm what Mistral expected, not what Mistral did not think of. To use chains, set `policy = "split"` under `[engine]` and `kind = "valen"` under `[decider]` in `config.toml`.

## Models

| Finding a named element (374 targets) | Hits | Typical time |
|---|---:|---:|
| Valen Decision 1.5 9B | 98.7% | 226 ms |
| Mistral 5 Nano | 98.4% | 749 ms |
| Qwen4 35B | 78.1% | 1,426 ms |

The times are not a fair race: 86% of Mistral's prompt was already cached in this test, and none of Qwen4's. On agent-shaped requests with nothing cached, Mistral takes 1.2 to 1.5 s and Qwen4 about 2.0 s.

Voice (AmphionLive) works live from start to finish: spoken request, correction, stop, and ignoring "don't stop" (42 of 42 test clips). Work starts about 0.2 s after you finish speaking, and stops about 0.5 s after the word "stop". A correction spoken just after a task has ended worked in 4 of 5 tries; the fifth sent an empty reply. Details: [docs/voice.md](docs/voice.md).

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

## The three main ways it fails

The final version failed 26 of those 288 regression runs.

1. **It goes in circles (13 runs).** It repeats an approach that does not work until its turns run out. In [this run](evals/failures/goes-in-circles/trace.jsonl#L8) it searches for "Tin Travel Candle in Cedar" six times and never tries fewer words ([frame](evals/failures/goes-in-circles/tick_010_annotated.png)). Two attempts to fix this with notes failed.
2. **It stops too early or mixes up parts of a longer goal (8 runs).** In [this run](evals/failures/stops-too-early/trace.jsonl#L28) it reads one story of three and reports that all three are done ([frame](evals/failures/stops-too-early/tick_005_annotated.png)).
3. **It sends the wrong email (5 runs).** The rarest and the most harmful. In [this run](evals/failures/sends-twice/trace.jsonl#L36) the user switches the recipient to Alex. It sends Alex a message that starts with "Hi Priya" ([frame](evals/failures/sends-twice/tick_005_annotated.png)), notices, and sends a second one. In other runs it typed a bare name instead of an address. The agent asks before it sends, but the benchmark always says yes. **Read that question before you approve it.**

## Latest audit

[Audit 2](evals/hillclimb/audits/iter_17.md), after seventeen experiments:

- **Prompt:** 316 tokens (limit 900). No words from the test sites.
- **Prompt cache: about 2 to 5% reused, against a target of 70%. Not met.** This server reuses a prompt when the next one continues it, and we rebuild ours around a new screenshot every turn. A growing conversation reached over 80% in a trial on 24 December; whether it passes as many tasks is experiment E5.
- **Simplified:** the engine loop went from 1,084 to 251 lines. A shorter answer format was tried twice and rejected.
- **Overfitting:** yes, partly; see Results.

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
- In the first round every task ended within about 30 actions. Tasks with up to 60 steps came in the second round, see above.
- Only one language, English, was tested.

## Checks on the final version

| Check | Result |
|---|---|
| `just check` (format, lints, 467 Rust and 80 JavaScript tests, licences, advisories) | passes |
| CI on `main` | green |
| Secret scan of the whole history | no leaks |
| `agent --probe`: Mistral, Valen, voice | all answer |
| `scripts/check_wayland_parity.sh` (headless GNOME, X11 and Wayland, scale 1 and 2) | 13 passed, 0 failed, 0 skipped |
| `agent-mcp` tools/list | 5 tools |
| The window, in a container | screenshots viewed |

The benchmark ran on commit `6a89cd8`. Later commits change only the voice service (`crates/mcp-cli/src/cli/serve*`), its tests and the docs.

## For you to decide

1. **Try it on a real GNOME desktop.** This is the biggest unknown.
2. **Keep or delete the chain option.** It is about 1,700 lines. Gemini advises deleting it; I would keep it only if you want to try a faster planner.
3. **Write harder tasks before any more tuning.** The current ones are nearly used up.
