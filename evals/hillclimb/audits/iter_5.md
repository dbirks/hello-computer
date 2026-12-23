# Audit 1, after five experiments (23 December 2026, 10:00)

Covers experiments 1 to 7 except the results still running for 4, 5 and 6. The checklist is from `handoff.md` 7.4.

## 1. Is the prompt getting bloated?

No. It is about 316 tokens, against a target of 900 and a limit of 1,200. It started at 222. Three changes added to it: scroll distance (+43), filling a field in one action (+17), and never guessing details (+34).

Two lines overlap: "ask only for what the user alone can know" and "ask only if you cannot find it". A delete-and-simplify pass is experiment 10, once the current tests are in.

## 2. Are we fitting the test?

**No sign of it.** The 12 holdout tasks had never been run before this audit. Three repeats each, both versions side by side:

| Version | Passed | Rate |
|---|---:|---:|
| Before any tuning (`0d3bcca`) | 21 of 36 | 58% |
| Now (`7d385f9`) | 27 of 36 | 75% |

The tasks and mock sites are the same in both. Only totals were read; the benchmark hides the task names. This is one set, so the size of the gain is uncertain, but the changes did not help the tuned tasks at the cost of the others.

Known weak spots:

- Two checks were removed after the first comparison because they failed correct work. Scores before and after that are not compared.
- The orchestrator saw 5 of the 12 holdout file names early on, but not their contents.
- No names or selectors from the mock sites appear in the prompt (`bench lint`).

## 3. Are we patching bugs with prompt wording?

Mostly not. Changes 1, 3 and 4 are in the engine. Change 6 adds one prompt line, but the protection is in code: the confirmation now shows what will be sent and which details did not come from the user.

`engine.rs` is over 1,000 lines and does too much. It will be split up when the open experiments no longer touch it.

## 4. Does Wayland still work?

The parity script last passed at 07:38 (11 checks, none skipped). The Wayland code on `main` has not changed since. It runs again when pasting lands.

## The prompt cache limit cannot be met as written

The spec wants more than 70% of prompt tokens reused. We measure about 3%. Requests sent one at a time to the planner show why:

| What was sent | Reused |
|---|---|
| The same request again | 2,473 of 2,474 |
| The same long text with one line added | 0 of 2,477 |
| The same system text, a different question | 0 of 910 |
| A conversation that only grows, text only | 1,808 of 2,178 by the fourth turn |
| A conversation that only grows, one screenshot a turn | 4,879 of 6,249 by the fourth turn |

This server reuses a prompt only when the new request continues the whole previous one. The spec also says to send only the latest screenshot, and that changes the end of the prompt every turn. The two rules cannot both be met on this server.

Keeping every screenshot would reach the 70%, but it is slower: calls went from 1.1 s on the first turn to 2.0 s on the fourth. We keep the single screenshot and report this limit as **not met**. Each case was measured once, on a server with little other load.

## Second opinion (Gemini 4 Neon)

| Advice | Decision |
|---|---|
| Compare per task, not by raw totals | Already done (bootstrap by task). More repeats for close calls: accepted |
| A targeted gain also needs a full run with no loss | Accepted; it was already the rule |
| Run the holdout every few kept changes | Accepted; it was late |
| Force a question to the user after 2 or 3 views without the detail | Rejected as a hard rule: the engine cannot tell what is missing. Experiment 8 shows the agent how many turns remain instead |
| Break repeated failed attempts | Under test as experiment 4 |
| Tell the agent what changed after an action | Accepted as experiment 9 |
| Remove changes that do not earn their place | Accepted as experiment 10 |
| The low cache figure comes from load or a changing ledger | Tested and wrong; see above |

## Verdict

Carry on with the single model. The holdout totals came in at 10:50 and support the changes kept so far.
