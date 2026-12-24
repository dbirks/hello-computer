# r2-fast: making each step faster

Question: speculative actions, speculative execution while a slow model thinks, small models acting with a large model stepping in when needed (cascades, routing, escalation by confidence), several actions per call, and parallel candidates with a fast checker. How is the decision to escalate made, and how good is it?

Baseline: planner (95B, 1.2-1.6 s/call) passed 88/96 asked before every step; planner-written 4-step plans checked by Valen (9B, 0.2-0.4 s/call) passed 77/96 and were no faster: 60% of plans empty, calls 29% longer. Every number below comes from a page I opened; nearly all are arXiv abstracts (noted), plus one GitHub README.

## 1. Speculative decoding: make the slow call itself faster

What: a small drafter proposes several tokens, the big model verifies them in one pass, so decoding is faster with identical output distribution. SpecGUI applies this to GUI agents: structured action output is easy to draft, long reasoning is hard.

Gain: 2-3x on T5-XXL with identical outputs (https://arxiv.org/abs/2211.17192, abstract). SpecGUI: up to 3.35x decoding speedup across three GUI agents, training-free; pruning 90% of historical visual tokens kept 96.8% of baseline accuracy (https://arxiv.org/abs/2611.36290, abstract).

Needs: planner served by an engine supporting draft models (SGLang/vLLM); no agent-code change. Kill-test: serve the planner with speculation on sampled screenshots; if speedup is under ~1.3x, drop it (structured output is the easy case, so failure would mean our format is harder than it looks).

## 2. Speculative actions: predict, execute in parallel, commit on match

What: a fast model guesses the next action (or chain), the environment runs it in parallel while the slow model thinks, and it commits only if it matches the slow model's decision. Lossless by construction.

Gain: Speculative Actions: up to 55% next-action prediction accuracy giving up to 20% latency reduction (https://arxiv.org/abs/2510.04371, abstract). Eidolon (OS agents): overlaps desktop execution with policy thinking, up to 1.44x faster steps at 89-93% of the zero-overhead bound, no success loss; needs a desktop-fork primitive (62 ms forks, 8.8-48.2x faster than sandbox cloning) (https://arxiv.org/abs/2612.21689, abstract). SMC (27B actor + 4B drafter, macro action chains): -18.6% latency vs sequential on tau2-Bench Telecom, -44.9% on AppWorld with a small completion drop (https://arxiv.org/abs/2609.03236, abstract).

Needs: environment snapshot/rollback (an Eidolon-style dfork for our Wayland backend), a predicted-vs-actual verifier, Valen as drafter. Kill-test: replay flight-recorder traces, have Valen predict the planner's actual next action; if match rate is under ~20% (SpecAct got 20% savings at ~55%), discard before building rollback machinery.

## 3. Speculative execution while the model thinks / pre-computed responses

What: hide non-model work (tool execution, desktop changes) behind model generation, or pre-compute answers during idle time so events fire without decoding. AOSpec co-speculates actions and observations; PASTE runs predicted tool calls on idle resources; AAPT builds a policy tree during idle screen time and a light observer fires prepared actions on events.

Gain: AOSpec: mean end-to-end latency -9.1 to -22.0%, p99 up to -25.6% (https://arxiv.org/abs/2608.00881, abstract). PASTE: mean task time -19% to -46% over vLLM (https://arxiv.org/abs/2603.18897, abstract). QueueSpec: -43.5% to -58.2% mean latency trace-driven, 13.23 s to 7.38 s on real hardware (https://arxiv.org/abs/2612.01152, abstract). AAPT: success 0.50 to 0.79 inside a contested decision window (McNemar p=1.8e-3), best when candidates are enumerable (https://arxiv.org/abs/2607.28399, abstract). Chronotope: -85.5% median latency for a 27B model, 100% Live success at an 8 s deadline vs 0% (https://arxiv.org/abs/2611.31522, abstract).

Needs: the engine already lets takeovers land while the model thinks (ARCHITECTURE.md, "One turn of the engine"); the gap is starting action execution before the planner finishes and preparing answers for known event classes. Kill-test: from trace.jsonl, measure non-model time (capture + action execution) per step; under ~15% there is little to hide. Also check how often the screen changes between Decide and Act: AAPT/Chronotope only pay off when drift during deliberation is common.

## 4. Cascades and escalation: how the decision is made, and how good it is

What: the small model answers first; a rule decides when to escalate. Rules in the literature: trained router on the query (RouteLLM), self-verification (AutoMix), calibrated confidence thresholds with conformal guarantees (Conformal Cascade, C3PO at https://arxiv.org/abs/2511.07396, screen2tex), a value-of-information probe of the big model (Glance), user actions as the signal (MCCom), subgoal-boundary delegation (ScopeAct, section 5).

Gain: FrugalGPT matches GPT-4 with up to 98% cost reduction, or +4% accuracy at the same cost (https://arxiv.org/abs/2305.05176, abstract). RouteLLM: up to 85% cost cut at 95% of GPT-4 performance on MT-Bench; the router outputs a strong-model win rate, a cost threshold sets the tradeoff (https://arxiv.org/abs/2406.18665 plus its GitHub README). AutoMix: over 50% cost cut at comparable performance via few-shot self-verification plus a POMDP router (https://arxiv.org/abs/2310.12963, abstract). Conformal Cascade: distribution-free coverage guarantee (1-K*alpha per tier), beating the best calibration-tuned heuristic cascade on most of 18 benchmark-family pairs (https://arxiv.org/abs/2607.25018, abstract). MCCom: user actions trigger the LLM; -47.9% latency, -46.3% LLM usage, +8.9% exact match (https://arxiv.org/abs/2603.05974, abstract).

How good is the escalation decision: Glance is the clearest answer. A router reading only the small model's output guesses worst near the decision boundary; Glance adds a cheap teacher-forced probe of the big model and escalates only when the expected improvement of the decision exceeds the probe's cost. With Qwen2.5-3B/14B at half the cost of always escalating: 77.3 vs 75.9 for a gain-only router across four tasks, probing 21.4% of requests, post-escalation regressions on AlpacaEval 2 cut from 13.8% to 10.4% (https://arxiv.org/abs/2612.21516, abstract). Read plainly: confidence-threshold escalation works but is noisy; state of the art buys quality with extra probes and calibrated data.

Needs: a calibration set of steps where we know what the planner would have done (the 96 runs supply some), a threshold on Valen's probability, monitoring. Kill-test: on recorded steps, plot Valen's probability against whether the planner agreed; if the distributions overlap (AUC near 0.5), no threshold separates them and any cascade either escalates constantly or misses failures.

## 5. Delegation contract: small model acts, planner returns at subgoal boundaries

What: instead of asking the planner every step (our 88/96 baseline) or writing free-form plans (our 77/96 negative result), the planner sets a subgoal with completion criteria and failure rules; the fast decision model picks actions inside it and returns control only when execution stalls or the subgoal completes. ScopeAct is this pattern on AndroidWorld.

Gain: ScopeAct: 1.7-4.8x faster and 3.7-8.3x cheaper than six API-based baselines with only 5.3 and 4.6 VLM calls per task, at 96.3% / 81.0% success, +3.4 / +1.7 points over the strongest baselines (https://arxiv.org/abs/2609.30186, abstract). GUI-JEV pairs a 3B-active single-pass policy with an on-demand writer for text: 1.65 s/step, +5.44 points over Qwen-CUA on its 129-task benchmark at 4.30x speedup, 62.33 on OSWorld-Verified (https://arxiv.org/abs/2611.35786, abstract).

Needs: a subgoal contract in the policy interface (planner emits goal + stop condition, Valen option-picks among candidate actions each step), stall detection, planner re-entry on stall. Kill-test: run the 96 tests with planner calls limited to task start plus stalls; if passes drop below 88/96 or stalls fire constantly, the contract is too loose.

## 6. Several actions per call

What: emit or execute more than one action per call: action chunking (ACT, from robotics: predict a sequence, execute it open-loop), compiled programs (ExecDroid compiles a trajectory into a state-guarded program replayed on-device), or macro libraries matched against a drafter (SMC, section 2).

Gain: ACT: 80-90% success on six manipulation tasks from 10 minutes of demonstrations (https://arxiv.org/abs/2304.13705, abstract). ExecDroid: AEP reuse cut latency by over 83% and tokens by over 99% vs ReAct on AndroidWorld, 81.3% success with a 2B model for retrieval (https://arxiv.org/abs/2612.36465, abstract).

Needs: recurring action patterns. ExecDroid mines them from many trajectories per app; we have ~96 runs, and our own 4-step-plan experiment (60% empty, +29% call time) is direct evidence against free-form multi-action output. Kill-test: count repeated action n-grams (lengths 2-4) across traces; if most steps are unique there is nothing to compile or chunk.

## 7. Parallel candidates with a fast checker

What: generate K candidate actions (templates, accessibility tree, planner, or a fast policy), score them with a cheap verifier, execute the winner. V-Droid uses the LLM as verifier over a discretized action space with prefill-only scoring; GUI-JEPA scores candidates in latent space with no decoding; JevAgent replaces the LM head with a decision head (one forward pass); GUI-PRISM predicts action type and arguments directly.

Gain: V-Droid: 59.5% AndroidWorld (+5.2), 38.3% AndroidLab (+2.1), 49% MobileAgentBench (+9) at 4.3 s/step, 6.1x faster than comparable agents (https://arxiv.org/abs/2503.15937, abstract). GUI-JEPA: 2.8-4.0x faster than a fine-tuned Qwen2.5-VL-7B agent at 86-92% of its accuracy with 6% of the parameters (https://arxiv.org/abs/2610.36877, abstract). JevAgent: first in four of six BALROG games, ahead of leading mobile GUI agents on AndroidControl step accuracy and AndroidWorld success (https://arxiv.org/abs/2612.26255, abstract). GUI-PRISM: 3.8x speedup, 95.1% ScreenSpot-v2 (https://arxiv.org/abs/2611.32097, abstract). Compute-optimal test-time compute beats best-of-N by over 4x in efficiency; a small model with verifier search outperforms a 14x larger model at matched FLOPs (https://arxiv.org/abs/2408.03314, abstract).

Needs: a candidate generator (Valen's named-element finding plus planner-proposed options give two sources) and Valen as scorer, which it already does for options; no training to try. Kill-test: offline on failed steps, check whether the action the planner would have taken was in Valen's candidate set and whether Valen ranked it first; if recall at K is low or Valen's top-1 disagrees even on agreeing steps, the checker is the bottleneck.

## Ranking by expected gain (speed or passes) against effort

| # | Technique | Reported gain | Effort | Why |
|---|---|---|---|---|
| 1 | Delegation contract (5) | 1.7-4.8x faster, 3.7-8.3x cheaper, +1.7-3.4 pts (ScopeAct) | Medium | Matches our failure mode: free-form plans failed; structured subgoal delegation reuses both current models |
| 2 | Candidates + Valen checker (7) | +2.1-9 pts and 6.1x faster (V-Droid) | Medium | Valen already scores options; main risk is candidate recall, cheap to measure offline |
| 3 | Speculative decoding (1) | 2-3.35x on the call (Leviathan, SpecGUI) | Low-med | Server-side only if we control planner serving; structured output is the easy case |
| 4 | Overlap / pre-computed trees (3) | up to -85% latency; 0.50 to 0.79 in contested windows (Chronotope, AAPT) | Med-high | Pays off only if screen drift during Decide is common; measure from traces first |
| 5 | Speculative actions (2) | up to -20% latency at 55% accuracy (SpecAct); 1.44x (Eidolon) | High | Needs desktop snapshot/rollback; the accuracy ceiling is the open question |
| 6 | Several actions / compilation (6) | -83% latency, -99% tokens (ExecDroid) | High | Our plan experiment was negative; needs a per-app trajectory corpus we lack |
| 7 | Trained router / VoI escalation (4) | 85-98% cost cuts at near-parity quality (RouteLLM, FrugalGPT) | High | Mostly a cost lever, not speed; escalation quality needs calibration data and probes (Glance) |

## Gaps I could not fill

- No public numbers for token-level speculative decoding on a 95B-class planner in a deployment like ours; Leviathan and SpecGUI report their own setups (abstracts).
- No computer-use paper reports calibrated confidence-threshold escalation driven by a small decision model's probability; closest are ScopeAct (contract), MCCom (user-action signal) and screen2tex (confidence router under a latency deadline, https://arxiv.org/abs/2612.32425, abstract).
- Glance's value-of-information result is on text tasks only; whether probing transfers to GUI steps is untested.
- Nearly everything above was read from abstract pages, not full text; full-text verification of the top-ranked items is the follow-up.
