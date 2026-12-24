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
  --model <model> [--decider valen] --sample 1000 --concurrency 1 \
  --out evals/grounding/results/<model>.json
cargo run --locked -p bench --bin grounding -- table \
  evals/grounding/results/*.json
```

Valen is scored with `--decider valen` and the model name
`valen-decision-1-5-9b`; the other two are chat backends and need no flag.

The screenshots and `targets.jsonl` live in `evals/grounding/data/` (not tracked
in git); `evals/grounding/capture.mjs` regenerates them.

## Table

| Metric | mistral-5-nano-95b-a7b | qwen4-35b-a3b | valen-decision-1-5-9b |
|---|---:|---:|---:|
| Scored targets | 374 | 374 | 374 |
| Hit rate | 98.4% | 78.1% | 98.7% |
| Hit rate 95% CI (Wilson) | [96.5%, 99.3%] | [73.6%, 82.0%] | [96.9%, 99.4%] |
| small hit rate | 98.9% | 79.1% | 97.8% |
| medium hit rate | 98.2% | 77.0% | 98.9% |
| large hit rate | 100.0% | 100.0% | 100.0% |
| Median miss distance (px) | 241.7 | 92.0 | 247.9 |
| Latency p50 (ms) | 749 | 1426 | 226 |
| Latency p95 (ms) | 1713 | 4951 | 420 |
| Errors | 0 | 1 | 0 |
| Misses | 6 | 62 | 5 |
| No answers | 0 | 19 | 0 |
| Tokens per target | 1668 | 1213 | 1048 |
| Run date | 2026-12-23 | 2026-12-23 | 2026-12-23 |

Tokens per target is (prompt + completion) tokens divided by scored targets.
The qwen error is a server-side 502 ("the selected contributor is unavailable")
on one music page, not a model failure; only 429s are retried.

**The latencies are not comparable between models.** The test asks many questions about the same picture, and Mistral's server had 86% of its prompt tokens cached. Qwen4's had none.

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

**valen-decision-1-5-9b** hit 369 of 374 targets and gave up on none; three of
its five misses are small controls — the To field missed by 54 px, a 28 px play
icon missed by 4 px, and a per-row Delete button pinned at the right screen
edge. The other two are a wrong-control pick: it clicked the browser's own Back
arrow instead of the app's Back button, and the header Newsletter button
instead of the newsletter popup's Subscribe button.

Both model servers are shared with other traffic, and the Valen server runs
two sequences on a dedicated laptop GPU, so the latency numbers above are
indicative only.