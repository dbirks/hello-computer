# Grounding results

Every (image, label) pair in `evals/grounding/data/targets.jsonl` was scored once
per model. A point inside ANY box carrying that label in that image counts as a
hit (a sidebar entry and the large tile share labels on the music pages). An
answer of (0, 0) is reported as "no answer" — the model giving up — and is
neither a hit nor a distance-scored miss. Hit rates carry 95% Wilson intervals
so small differences are not over-read. One request at a time
(`--concurrency 1`) so latency is comparable between models.

Regenerate the JSON files and this table with:

```sh
. scripts/env.sh
cargo run --locked -p bench --bin grounding -- --data evals/grounding/data \
  --model <model> --sample 1000 --concurrency 1 \
  --out evals/grounding/results/<model>.json
cargo run --locked -p bench --bin grounding -- table \
  evals/grounding/results/*.json
```

The screenshots and `targets.jsonl` live in `evals/grounding/data/` (not tracked
in git); `evals/grounding/capture.mjs` regenerates them.

## Table

| Metric | mistral-5-nano-95b-a7b | qwen4-35b-a3b |
|---|---:|---:|
| Scored targets | 374 | 374 |
| Hit rate | 98.4% | 78.1% |
| Hit rate 95% CI (Wilson) | [96.5%, 99.3%] | [73.6%, 82.0%] |
| small hit rate | 98.9% | 79.1% |
| medium hit rate | 98.2% | 77.0% |
| large hit rate | 100.0% | 100.0% |
| Median miss distance (px) | 241.7 | 92.0 |
| Latency p50 (ms) | 749 | 1426 |
| Latency p95 (ms) | 1713 | 4951 |
| Errors | 0 | 1 |
| Misses | 6 | 62 |
| No answers | 0 | 19 |
| Tokens per target | 1668 | 1213 |
| Run date | 2026-12-23 | 2026-12-23 |

Tokens per target is (prompt + completion) tokens divided by scored targets.
The qwen error is a server-side 502 ("the selected contributor is unavailable")
on one music page, not a model failure; only 429s are retried.

## What each model gets wrong

**mistral-5-nano-95b-a7b** located 368 of 374 targets and its six misses are
narrow: twice it clicked the browser's own Back arrow instead of the app's Back
button, twice it landed just above the message row it should have opened, and
the rest are two small icon controls (the like heart on a hovered track row and
the + quantity stepper in the cart). It reads large targets reliably and fails
mostly on tiny controls and on the browser-chrome/app boundary.

**qwen4-35b-a3b** hit 292 of 374. It gave up (answered (0, 0)) on 19 targets,
mostly small per-row controls such as message checkboxes and row buttons, and it
pinned 14 of its 62 misses at a screen edge or corner instead of a small icon.
It never found the per-row Archive/Delete buttons, dropdown options (state,
category) or the news cookie/newsletter controls, so its errors are spread
across all four apps rather than concentrated like mistral's.

Both model servers are shared with other traffic, so the latency numbers above
are indicative only.