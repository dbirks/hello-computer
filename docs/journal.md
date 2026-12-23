# Journal

Notes on how the work went: which workers ran, how the models did, what broke. Newest entries at the bottom.

## Totals

| | Mistral 5 Nano | Qwen4 35B |
|---|---|---|
| Workers dispatched | 0 | 0 |
| Accepted first time | 0 | 0 |
| Needed a fix or resume | 0 | 0 |
| Failed | 0 | 0 |

## Worker log

| Task | Model | Time | Result | Notes |
|---|---|---|---|---|

## Entries

### 2026-12-23, phase 0
- Planning only so far. Gemini Neon reviewed the plan. Its best point was to build a single-model baseline before the two-model split. It also suggested prototyping in Python, which we rejected.
- The orchestrator wrote the shared types crate by hand. Ten workers will build against it, so a mistake there would cost ten times over.
