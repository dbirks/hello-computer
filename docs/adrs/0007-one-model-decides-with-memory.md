# 7. One model decides every step, with memory, and code checks it

Status: accepted, 2026-12-26. The part about recipes is replaced by [record 8](0008-replaying-saved-steps-stays-out.md).

## Context
The plan was a chain: a small, fast model (Valen, 0.4 s) makes most decisions, and the large one (Mistral, 1.5 to 4 s) steps in only when something is off. Between 24 and 26 December this was built in several ways and measured against asking Mistral at every step.

- Mistral writes a few steps ahead and Valen checks them: fewer passes, or little time saved.
- Valen drives a stretch by itself: 23 to 61% longer.
- Saved steps of an earlier run ("recipes"), Valen finds and checks each target: the closest. In its last form it passes as many tasks (110 of 114 against 109) and takes 10% less time. 15% had been asked before the run. Faster forms passed fewer tasks.

What did help was memory: Mistral keeps its own earlier answers and up to 40 screenshots.

## Decision
The `growing` policy is the default. Mistral decides every step. Code checks before an action runs: a second look right before a click, no mail to a bare name, and a question to the user before a click whose target is named like something risky (send, buy, delete), including the browser's developer tools. Valen is optional and answers one question: is a contact list open?

Recipes are not in the product. The branch `exp/recipes` keeps them.

## Consequences
- More tasks pass: 209 of 219 runs of known tasks (95%), against 164 of 219 (75%) for the form without memory, in the same two test sets. Results on unseen tasks are in `STATUS.md`.
- It takes 12 to 19% longer than the form without memory on tasks both pass, and reads several times as many tokens. About 94% come from the server's cache. On a server without a prefix cache this design would be slow and expensive.
- It is worse when a click gets lost without a trace (49 of 72 against 63 of 72): Mistral looks for a way around instead of clicking again.
- One model fewer is needed to run the agent.
- Anyone who wants speed on repeated tasks should start from `exp/recipes`. Valen stopped most recipes early although the step was right.
