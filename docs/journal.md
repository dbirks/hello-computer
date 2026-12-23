# Journal

Notes on how the work went: which workers ran, how the models did, what broke. Newest entries at the bottom.

## Totals

| | Mistral 5 Nano | Qwen4 35B |
|---|---|---|
| Workers dispatched | 8 | 6 |
| Accepted first time | 3 | 0 |
| Needed a fix or resume | 0 | 1 |
| Failed | 0 | 0 |

## Worker log

| Task | Model | Time | Result | Notes |
|---|---|---|---|---|
| planner-client | Mistral | 15 min | accepted | 8 tests, retries and key redaction right first time |
| deciders | Mistral | 16 min | accepted | both image styles, strict validation |
| recorder | Mistral | 28 min | accepted | drew its own text when a library feature was off |
| mock-mail | Qwen4 | 28 min | one fix round | works well; wrapped dates, squeezed subjects, sort order |

## Entries

### 2026-12-23, phase 0
- Planning only so far. Gemini Neon reviewed the plan. Its best point was to build a single-model baseline before the two-model split. It also suggested prototyping in Python, which we rejected.
- The orchestrator wrote the shared types crate by hand. Ten workers will build against it, so a mistake there would cost ten times over.

### Who wrote what
Commits name the model that wrote the code in `Co-Authored-By`. Three early commits wrongly credit Claude, which only reviewed them:

| Commit | Contents | Actually written by |
|---|---|---|
| `5471c00` | planner and decision model clients | Mistral 5 Nano |
| `5a73659` | the flight recorder | Mistral 5 Nano |
| `e3a44e4` | the mail mock site | Qwen4 35B |

### 2026-12-23, wave 1
- Ten workers started together. The model clients took about 15 minutes each and needed no changes. The decision client's worker noticed that JSON objects get sorted by default, which would have reordered the answer choices, and prevented it.
- Qwen4 can't view images through `pi`, although the model itself can. Its worker measured the page with scripts instead and said so plainly. It still missed wrapped dates and cut-off subjects, so visual review needs someone who can look: the orchestrator or a Mistral worker.
- CI's first secret scan failed on the words "API searches" next to a model name. Allowed that one name.
