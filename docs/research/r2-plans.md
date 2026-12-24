# r2-plans: Reusing work instead of planning again

Question: can we reuse saved workflows, skill libraries, recorded traces and cached
plans instead of asking the planner (Mistral 5 Nano 95B, 1.2-1.6 s/call) before every
step, and how do existing systems decide a saved plan fits, fill in new values, and
notice the screen has drifted? Every number below comes from a page I opened;
arXiv abstract pages and HTML full text are linked per claim.

Our baseline: planner-before-every-step passed 88/96; planner-written 4-step plans
checked by the decision model (Valen 9B: yes/no + probability, option picks, scores,
named-element finding) passed 77/96, with 60% of plans empty and calls 29% longer.
The flight-recorder already writes `trace.jsonl` per run, so recorded traces exist.

## The three questions, answered across the papers

- **Does the saved plan fit?** Nobody checks this well at match time. AWM puts
  workflows in context and lets the model use or ignore them (no fit check,
  https://arxiv.org/abs/2409.07429). APC matches on exact keywords extracted from the
  new task and says embedding similarity causes too many false hits
  (https://arxiv.org/abs/2506.14852). ActionEngine fits by construction: the planner
  can only emit a program if the state machine has the needed operations, and a
  disconnected plan is sent back for a local edit
  (https://arxiv.org/abs/2602.20502). REMEDY-RAG is the only paper that verifies a
  workflow actually helps before applying it, and it found reuse often hurts
  (https://arxiv.org/abs/2612.11788).
- **Filling in new values.** AWM abstracts example-specific values into placeholders
  like `{product-name}` at induction time and the model fills them at use time
  (2409.07429). SkillWeaver skills are Python functions with typed parameters; the
  agent fills arguments from the task text (https://arxiv.org/abs/2504.07079).
  ActionEngine operations store access paths and output schemas bound to variables,
  never concrete data (2602.20502). APC uses a small planner LM to adapt the cached
  template to the new context (2506.14852).
- **Noticing drift.** Almost nobody detects drift proactively. WebArena-Drift found
  ~25% of memory entries stale after UI changes, and their fix (MemoryRepair) only
  fires after a failed execution: a tracer marks the memories used in the failing
  run, the source task is re-explored, the memory is rewritten
  (https://arxiv.org/abs/2612.11614). ActionEngine notices drift as execution
  failures (stale locator timeouts) and patches the memory on the spot (2602.20502).
  Our decision model checking each step against a fresh screenshot is already the
  cheapest drift detector in this list.

## Techniques

### 1. Agent Workflow Memory (AWM), arXiv 2409.07429
An LM induces short reusable sub-routines ("workflows") from past trajectories, with
example-specific values replaced by placeholders; workflows are added to the agent's
context and the model follows or deviates from them. Offline and online modes; online
induces from test queries as they stream in.
Gain: 24.6% and 51.1% relative success-rate improvement on Mind2Web and WebArena;
online AWM beats baselines by 8.9-14.0 absolute points as task distribution gaps
widen (abstract, opened).
Here: we would induce workflows from our own `trace.jsonl` of passed runs and paste
the top few into the planner prompt for the same app. No new model needed.
Cheapest kill test: run the same goal twice in a row on one app; feed run 1's trace
to the planner as guidance for run 2. If pass rate and latency do not improve over
88/96-style direct mode, replay-in-context does not help us.

### 2. Skill libraries: SkillWeaver (2504.07079) and SKILL-DISCO (2606.26669)
SkillWeaver has the agent explore a site, distil repeated action sequences into
tested Python APIs with docstrings and parameters, then hone failed ones with
auto-generated test cases; at use time the agent picks an API and fills arguments.
Gain: 31.8% relative on WebArena and 39.8% on real websites; skills made by a strong
agent lifted a weak agent by up to 54.3% (abstract, opened). SKILL-DISCO (abstract
only, no numbers read) distils parameterised control-flow subgraphs from successful
traces and reports better success and fewer turns on ALFWorld/WebArena.
Here: Valen cannot write code, so skills must be authored and tested offline once
per app; at runtime Valen only picks the skill and fills parameters.
Cheapest kill test: hand-write 3 skills for our most-tested app (e.g. open editor,
save file, send message) as fixed action lists; run 10 goals that need them with the
planner skipped. If Valen's pick-or-score cannot route goals to the right skill
better than the planner's 98% click accuracy, the library adds risk, not speed.

### 3. Recorded-trace replay: ActionEngine (2602.20502) and Automata from Traces (2608.23670)
ActionEngine crawls an app offline into a state-machine memory (states, operations,
transitions), then synthesises a whole program in one planning step and executes it
without further planner calls; a Patcher falls back to reactive reasoning on failure
and writes repairs back into the memory. Gain: 91.2% success on 655 WebArena tasks,
+8.5 points over the strongest reactive baseline, 3.2x lower latency, 8x lower cost
(abstract, opened). Automata from Agent Traces collapses a trace corpus into a small
FSM (7-43 states, replay fitness >=0.997, built in milliseconds) and uses it for
next-step prediction (beats AWM on every matched dataset) and failure prediction
(held-out AUROC up to 0.94, early stopping from partial traces) (abstract, opened).
Here: full ActionEngine is too heavy (crawler, program synthesis). The cheap version
is replay: record one passing trace per goal template, replay with Valen checks
between steps, fall back to the planner when a check fails.
Cheapest kill test: take 10 passed runs' traces, replay them verbatim on fresh
sessions with Valen checks. If checks fail on step 1 or 2 because the desktop state
differs (windows, focus, notifications), deterministic replay is dead for us and we
should stop here.

### 4. Agentic Plan Caching (APC), arXiv 2506.14852
APC extracts plan templates from completed agent runs, stores (keyword, template)
pairs, matches new requests by exact keywords from a cheap LM's keyword extraction,
and adapts a hit with a small planner LM. Gain: 50.31% cost and 27.28% latency
reduction on average while keeping 96.61% of optimal accuracy; zero-hit worst-case
overhead is 1.31% (abstract and full text, opened). They report embedding-similarity
matching produces more false hits and misses than exact keyword matching.
Here: cache the planner's plan text keyed by goal keywords; on a hit, skip the
planner and let Valen check the cached steps one by one (this is exactly our failed
SplitPolicy shape, but the plan comes from cache instead of being written live,
which removes the 29% longer-call problem).
Cheapest kill test: offline, take our 96-run corpus, extract keywords per goal, and
measure how many goal pairs share an exact keyword. If hit rate is near zero on our
task mix (goals are too diverse), APC cannot fire and we skip it.

### 5. Compile-to-specialist: "Muscle Memory for Agents" (2608.08995)
Compiles recurring user intent into purpose-built specialist agents with two-stage
trigger matching instead of retrieving experience at inference. Gain: on 90 held-out
scenarios the compiled specialist wins 32/36 cases where it fires (88.9%), +2.05
personalization, -0.28 accuracy on a 1-4 scale (abstract, opened).
Here: conversation personalization, not screen replay; the transferable idea is
trigger matching + compiled routine, which our goal-keyed cache already is.
Cheapest kill test: none; we only borrow the trigger-matching idea from item 4.

### 6. Verifying reuse before applying: REMEDY-RAG (2612.11788)
Finds that reusing past workflows can backfire (Workflow Reversal, Success Mismatch,
Noise Amplification Loop) and verifies each workflow's benefit under the current
evidence conditions before admitting it. Gain: evidence-conditioned admission raises
macro F1 from 47.0 to 50.3; frozen Qwen3-8B executor reaches 50.8 with 80.1% less
offline adaptation compute than the strongest baseline (abstract, opened).
Here: the lesson is to gate reuse on a measured benefit, not on similarity. Our
Valen checks per step are already such a gate; the paper says to also record whether
a reused plan actually beat the planner on that goal.
Cheapest kill test: covered by items 1-4; if any reuse path loses to direct mode on
our bench, this paper says drop that path rather than tune it.

## Ranking by expected gain against effort

| Rank | Technique | Expected gain for us | Effort | Why |
|---|---|---|---|---|
| 1 | Trace replay + Valen checks (ActionEngine-lite) | Latency: skip planner on known goals; passes may hold | Low: traces exist, checks exist | Directly attacks the 88/96 vs 77/96 gap; kill test is one afternoon |
| 2 | Plan cache keyed by goal keywords (APC) | Latency on repeated goals; no plan-writing tax | Low-Med: keyword extract + cache | APC reports 27% latency cut; our failed experiment lacked cached plans |
| 3 | Workflows in context (AWM) | Passes on repeated apps | Med: induction prompt + prompt space | 51% relative gain reported but our planner already writes weak plans |
| 4 | FSM next-step prediction (Automata) | Monitoring/early stop, not passes | Med: needs a trace corpus first | AUROC 0.94 reported; helps safety more than speed |
| 5 | Skill library (SkillWeaver-style) | Speed on scripted apps | High: offline authoring, testing, honing | Biggest reported gains but needs code-writing we do not have at runtime |
| 6 | State-machine memory (full ActionEngine) | 3.2x latency, 8x cost on crawled apps | Very high: crawler + program synthesis | Out of scope for a 15 GB host and current stage |
| 7 | Compile-to-specialist (Muscle Memory) | None for GUI | n/a | Wrong domain; borrow trigger matching only |

## What the literature says about drift, for us

No paper in this set detects screen drift before a failure. The two that study it
(2612.11614, 2602.20502) both react: a failed step or run marks knowledge stale and
repair re-explores. Our Valen decider checking each replayed step against a fresh
screenshot is exactly this pattern, already built, at 0.2-0.4 s per check. The open
risk it does not solve: a check that passes on a drifted screen (wrong element at
the right position). REMEDY-RAG's answer: measure benefit per reuse, not per step.

STATUS: done
FILES: docs/research/r2-plans.md (created)
CHECKS: arXiv API queries (AWM, SkillWeaver, ActionEngine, muscle memory, plan caching, GUI workflow) -> found 2409.07429, 2504.07079, 2602.20502, 2608.08995, 2506.14852, 2612.11614, 2608.23670, 2606.26669, 2612.11788; opened abs pages + HTML full text for the first six and REMEDY-RAG; gh search repos -> zorazrw/agent-workflow-memory (493 stars), OSU-NLP-Group/SkillWeaver (164 stars); file is 150 lines.
NOTES: SKILL-DISCO read from abstract only (no numbers in abstract). Muscle Memory (2608.08995) is a conversation-personalization position paper, included per task list but ranked last for GUI use. No official APC repo found on GitHub. Nothing in the repo was modified; scratch files are in target/scratch/r2-plans/.