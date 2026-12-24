# Audit 2, after seventeen experiments (23 December 2026, 20:11)

Covers experiments 8 to 17. The checklist is from `handoff.md` 7.4.

## 1. Are we fitting the test? Partly, yes

The holdout tasks were never used for tuning and only totals were read. Both versions ran at the same time, on identical tasks and mock sites (checked by checksum), 6 repeats:

| Version | Holdout passed |
|---|---:|
| First audit (`7d385f9`) | 52 of 72 (72%) |
| Now (`3f933fa`) | 52 of 72 (72%) |

In the same period the tuned tasks improved: experiment 12b by 4 of 96 and experiment 8 by 8 of 96. **None of that shows on unseen tasks.** With 72 runs each, a true difference of up to about 15 points either way would not be visible, so this does not prove that the changes are useless. It does mean we may not claim that they help in general.

What we can claim: the changes before the first audit did help on unseen tasks. The untuned version passed 21 of 36 (58%). The versions since then passed 27 of 36, 25 of 36, 52 of 72 and 52 of 72.

**What we do about it**

- Experiments 12b and 8 stay. They contain nothing about these sites, add no prompt rules and do no harm on the holdout. They are not counted as a general gain.
- Restating the goal and undoing (14, 16) only act after a user correction. The holdout totals cannot confirm them; their evidence is the correction tasks.
- **No more small prompt experiments on these 16 tasks.** The unchanged main version scored 44, 44, 41, 45, 42 and 46 of 48 in six sets, so sets of this size cannot show gains of one or two runs, and the tasks are close to used up. Further work needs new, harder tasks first.

## 2. Is the prompt getting bloated?

No. The system prompt is 316 tokens, the same as at the first audit (target 900, limit 1,200). The longest action history on the current version was 1,034 tokens (limit 1,500). `bench lint` passes: no names or selectors from the mock sites.

The delete-and-simplify pass is experiment 10. Its first version was rejected (35 of 48 against 41): notes became optional and the model stopped writing them. The corrected version was rejected too (84 of 96 against 88, and no faster).

## 3. Are we patching bugs with prompt wording?

No new prompt rules since the first audit. Two attempts to stop repeated actions with a note in the history failed (experiments 4 and 17): the agent reads the note and repeats anyway. A third attempt must be a different mechanism, not other words.

`engine.rs` went from 1,084 to 251 lines without a change in behaviour.

## 4. Does Wayland still work?

13 of 13 checks passed at 15:01. The Wayland code has not changed since, but the engine has. The script runs again on the final version.

## Prompt cache

About 2 to 5% reused, against more than 70% in the spec. **Not met**, for the reason given in the first audit: this server reuses a prompt only when the new one continues it in full, and we send only the newest screenshot.

## Second opinion (Gemini 4 Neon)

| Advice | Decision |
|---|---|
| Probably overfitting; compare on the holdout | Accepted, and it was right: see section 1 |
| Delete the chain option (about 1,700 lines) | Rejected for now. The owner asked for it, it is measured, and it is faster on long forms. It is off by default. To be decided by the owner |
| Fix repeated actions first, with a repeat flag in the history | Tried as experiment 17. It did not work |
| Undo and faster calls are side issues | Partly accepted. Undo left no unwanted results in 10 runs against 4 without it, which matters to a user |
| "88 of 96" sounds closer to finished than it is | Accepted. `STATUS.md` leads with the holdout figure |

## Verdict

The agent is sound on simple tasks, and tuning on these tasks has run its course. The loop stops here and the work turns to the final checks.
