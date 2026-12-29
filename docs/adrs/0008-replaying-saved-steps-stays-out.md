# 8. Replaying saved steps stays out of the product

Status: accepted, 2026-12-29. Adds to [record 7](0007-one-model-decides-with-memory.md) and replaces what it says about `exp/recipes`.

## Context
Record 7 left the chain out because it saved only 10%. A third round asked whether that was the idea or the way it was built. It was mostly the way it was built: the chain gave up at the first doubt, asked a model where comparing pictures is enough, and was timed under our own load.

The repaired chain saves 30 to 37% on known tasks (18 to 25% without the long ones) and passes about as many. The rules, written before the runs, asked for a win in two full sets in a row. Each of two versions won one set and missed one.

It also makes one recording's mistakes permanent. When the large model forgets once to mark a click as risky, every replay makes that click without asking.

## Decision
The chain is not in `main`. `growing` stays the default and the only recommended policy. The branch `exp/recipe-place` keeps the code.

## Consequences
- Repeated tasks take longer than they could.
- No recordings have to be stored, refreshed or trusted.
- Whoever takes it up again starts from `exp/recipe-place`, uses new test tasks, and first makes sure that every step with an effect outside is marked. `DECISIONS.md` section 142 has the order of work.
