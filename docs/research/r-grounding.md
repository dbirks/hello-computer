Answer: **Nemotron 3.5 Decision 8B is text-only; it does not accept a screenshot** (VERIFIED: https://huggingface.co/nvidia/NVIDIA-Nemotron-3.5-Decision-8B-BF16).
For one 1280x800 screenshot, use a vision model for “did it work?”, popup detection, next action, and the target box; use Nemotron only for serialized text/JSON state (VERIFIED: https://huggingface.co/nvidia/NVIDIA-Nemotron-3.5-Decision-8B-BF16).
Notable open-weight results include NorthCUA-Mini 92.41%, Inkling-2-Mini 76.5% original/87.7% with Python, and Muse Glimmer 1.5 72.6%/83.9%; settings differ (VERIFIED: https://huggingface.co/beipo-ai/NorthCUA-Mini, https://huggingface.co/thinkingmachines/Inkling-2-Mini, https://huggingface.co/meta-models/Muse-Glimmer-1.5-30B).
Qwen4 is declared `norm1000` by an integration dialect; no Mistral 5 Nano Preview ScreenSpot-Pro result or native coordinate contract was found (UNVERIFIED for the dialect: https://docs.conductor-mcp.io/grounders/model-families/; NOT FOUND for Mistral: queries below).
A separate decision model is not automatically worthwhile: published batched-verifier and choice-head systems show speed/quality tradeoffs, so measure on the actual screenshot workflow (VERIFIED: https://arxiv.org/html/2503.15937, https://arxiv.org/html/2611.02102).

**Evidence key:** VERIFIED means I opened the cited primary source and it says the claim. UNVERIFIED means the source is secondary or the claim is only reported there. NOT FOUND means no supporting source was found; queries are listed at the end. Scores are percentages unless stated otherwise.

## 1. NVIDIA Nemotron 3.5 Decision 8B / llama.cpp

### Images and endpoint

- **No image input.** The BF16 card says: “This text-only checkpoint uses no sensor input and consumes text representations rather than native image or audio inputs.” Its input is text or JSON, not an image tensor (VERIFIED: https://huggingface.co/nvidia/NVIDIA-Nemotron-3.5-Decision-8B-BF16).
- The llama.cpp PR adds `POST /v1/systemone` for `nvidia/NVIDIA-Nemotron-3.5-Decision-8B-BF16`; it is a decision endpoint, not chat completions (VERIFIED: https://github.com/ggml-org/llama.cpp/pull/33620).
- For this text decision type, top-level `images`/`files` are unsupported and non-empty `assets` is rejected. The server also returns 501 for an image request when the model lacks image support or a multimodal projector (VERIFIED: https://raw.githubusercontent.com/ggml-org/llama.cpp/441c2309d1ba6f28b2d493b23e308e68211c081c/tools/server/server-decision.cpp and https://raw.githubusercontent.com/ggml-org/llama.cpp/441c2309d1ba6f28b2d493b23e308e68211c081c/tools/server/README.md).

### Exact request shape (text state; values are an example, not a live response)

```json
{
  "model": "nvidia/NVIDIA-Nemotron-3.5-Decision-8B-BF16",
  "state": {"last_action": "click Save", "screen_text": "Save disabled; dialog open"},
  "questions": {
    "worked": {"type": "noul", "instructions": "Did the last action work?"},
    "popup": {"type": "noul", "instructions": "Is a popup blocking the next action?"},
    "next": {"type": "choice", "instructions": "What next?", "criteria": {"wait": "Wait and re-screenshot", "click": "Click Save", "stop": "Stop"}},
    "severity": {"type": "score", "instructions": "How blocking is the popup?", "criteria": ["none", "minor", "severe"]}
  }
}
```

The accepted top-level fields are `model`, `state`, `questions`, and `assets` (the last must be `{}` for this text model). `state` may be a string, object, or array. `questions` is a non-empty object keyed by question id; Nemotron requires a non-empty question name and `instructions`, and permits only `type`, `instructions`, and `criteria` within a question (VERIFIED: https://raw.githubusercontent.com/ggml-org/llama.cpp/441c2309d1ba6f28b2d493b23e308e68211c081c/tools/server/README.md and server-decision.cpp at the commit above).

### Exact response shape (field names verified; numbers illustrative)

```json
{
  "model": "nvidia/NVIDIA-Nemotron-3.5-Decision-8B-BF16",
  "answers": {
    "worked": {"type": "noul", "noul": 0.91},
    "popup": {"type": "noul", "noul": 0.08},
    "next": {"type": "choice", "choice": "wait", "probabilities": {"wait": 0.7, "click": 0.2, "stop": 0.1}, "confidence": 0.7},
    "severity": {"type": "score", "score": 0.4, "legend": {"0": "none", "1": "minor", "2": "severe"}, "probabilities": {"0": 0.6, "1": 0.3, "2": 0.1}, "confidence": 0.6}
  },
  "usage": {"input_tokens": 123, "output_tokens": 0}
}
```

- `answers` is keyed by the request’s question ids. `choice` returns `choice`, `probabilities`, and `confidence`; `score` returns zero-based expected `score`, `legend`, `probabilities`, and `confidence`; `noul` returns the probability of true in `noul` (llama.cpp does not add `probabilities` or `confidence` to a `noul` answer). `usage.input_tokens` sums prompt tokens across questions and `usage.output_tokens` is always 0 (VERIFIED: https://raw.githubusercontent.com/ggml-org/llama.cpp/441c2309d1ba6f28b2d493b23e308e68211c081c/tools/server/server-decision.cpp and https://raw.githubusercontent.com/ggml-org/llama.cpp/441c2309d1ba6f28b2d493b23e308e68211c081c/tools/server/README.md).
- There is no generated answer text or streaming; the model scores candidate labels at a readout token. Confidence is not a calibrated probability of correctness (VERIFIED: https://huggingface.co/nvidia/NVIDIA-Nemotron-3.5-Decision-8B-BF16 and https://github.com/ggml-org/llama.cpp/pull/33620).

### Supported question types and limits

| Item | Verified behavior |
|---|---|
| `choice` | `criteria` is an object mapping option keys to descriptions; at least 2 options. The checkpoint has 256 `choice` labels, and the server rejects more than `n_options_max` (VERIFIED: https://huggingface.co/nvidia/NVIDIA-Nemotron-3.5-Decision-8B-BF16/raw/main/decision.json and server-decision.cpp). |
| `noul` | Boolean question; spelling is exactly `noul`. Optional `criteria` may contain only `false` and `true`; omitted descriptions default to “No, the condition does not hold.” / “Yes, the condition holds.” (VERIFIED: server-decision.cpp). |
| `score` | `criteria` is an array of 2–256 ordered level descriptions; response `score` is the expected zero-based level index (VERIFIED: decision.json and server-decision.cpp). |
| Questions/request | At most 512 questions; the server rejects more. Default layout reads each question separately, one bidirectional forward pass per question (VERIFIED: https://github.com/ggml-org/llama.cpp/pull/33620 and decision.json). |
| Input length | 131,072 tokens per model read; longer rendered prompts are rejected rather than truncated. The checkpoint also declares `max_candidates_per_read: 1024` for shared-state reads; do not confuse that with the 256 labels per individual question (VERIFIED: https://huggingface.co/nvidia/NVIDIA-Nemotron-3.5-Decision-8B-BF16 and decision.json). |
| Runtime examples | The model card describes shared-state `state_sees_no_questions` and lower runtime limits: Transformers 5.23.0 HTTP caps choice/score at 26 options and requests at 64 questions; the vLLM example sets `max-model-len`/`max-num-batched-tokens` to 32768 and allows 32,767 input tokens after its readout reserve; the SGLang example sets context/prefill to 32768. PR #33620 itself implements per-question reads (VERIFIED for the card: https://huggingface.co/nvidia/NVIDIA-Nemotron-3.5-Decision-8B-BF16). |

## 2. Open-weight GUI grounding under about 35B

The ScreenSpot-Pro paper describes 1,581 instructions in unique screenshots (VERIFIED: https://arxiv.org/html/2504.07981), while the dataset’s `eval.yaml` says 1,585 annotated images from 26 professional tools (VERIFIED: https://huggingface.co/datasets/likaixin/ScreenSpot-Pro/raw/main/eval.yaml); that metadata discrepancy is retained rather than silently resolved. The evaluation code counts a point inside the ground-truth box as correct (VERIFIED: https://github.com/likaixin2000/ScreenSpot-Pro-GUI-Grounding/blob/main/eval_screenspot_pro.py), and the leaderboard says greedy decoding and micro-average numbers (VERIFIED: https://gui-agent.github.io/grounding-leaderboard/). The table preserves the reported setting instead of treating all scores as one controlled comparison.

| Model id | ScreenSpot-Pro score | Coordinate scale | Licence | Size | Reported latency |
|---|---|---|---|---|---|
| `beipo-ai/NorthCUA-Mini` | 92.41%, SFT, direct full screenshot | `normalized_1000`, [0,1000] | Apache-2.0 | 35B total/3B active; ~70.23 GB BF16 | NOT FOUND for this released checkpoint |
| `thinkingmachines/Inkling-2-Mini` | 76.5% original / 87.7% with Python | NOT FOUND in the Mini card | Apache-2.0 | 26.4B total/3.4B active; 5.4B effective with looping | NOT FOUND |
| `thinkingmachines/TML-d24-varloop-research` | 54.4–73.4% original / 80.7–88.1% with Python across 1–5 passes; research model | NOT FOUND in the card | Apache-2.0 | 26.4B total/3.4B active; ~20 GB checkpoint | NOT FOUND |
| `meta-models/Muse-Glimmer-1.5-30B` | 72.6% original / 83.9% with Python | NOT FOUND in the card | Apache-2.0 | ~29.6B; BF16 59.6 GB / NVFP4 17.4 GB | NOT FOUND |
| `beipo-ai/NorthCUA-Nano` | 72.87%, SFT, direct full screenshot | `normalized_1000`, [0,1000] | Apache-2.0 | 9B dense; ~18.84 GB BF16 | 266.8 s mean task time with Head+LoRA vs 616.8 s full generation; fixed 320-task success-selected WebArena subset, one GPU—not single-screenshot latency |
| `meta-models/Muse-Glimmer-30B` | 75.4% | NOT FOUND in the card | Apache-2.0 | ~29.6B; about 60 GB BF16 | NOT FOUND |
| `Qwen/Qwen4-35B-A3B` | 70.0% original / 71.4% with Python, Meta-reported xhigh | `norm1000` in the integration dialect (UNVERIFIED secondary); official card contract NOT FOUND | Apache-2.0 | 35B/3B active, plus 20B n-gram embedding and 2B MTP | NOT FOUND for a comparable screenshot call |
| `Qwen/Qwen3.5-27B` | 70.3% | 0–1000 in the ScreenSpot adapter; native contract NOT FOUND | Apache-2.0 | 27B | NOT FOUND |
| `inclusionAI/UI-Venus-1.5-8B` | 68.4% | normalized [0,1000] | Apache-2.0 | 8B dense | NOT FOUND |
| `inclusionAI/UI-Venus-1.5-30B-A3B` | 69.6% | normalized [0,1000] | Apache-2.0 | 30B/3B active | NOT FOUND |

Sources for the rows: NorthCUA cards and technical report (VERIFIED: https://huggingface.co/beipo-ai/NorthCUA-Mini, https://huggingface.co/beipo-ai/NorthCUA-Nano, https://arxiv.org/html/2611.02102); Inkling and TML-d24 cards (VERIFIED: https://huggingface.co/thinkingmachines/Inkling-2-Mini, https://huggingface.co/thinkingmachines/TML-d24-varloop-research); Muse cards and official artifact sizes (VERIFIED: https://huggingface.co/meta-models/Muse-Glimmer-1.5-30B, https://huggingface.co/meta-models/Muse-Glimmer-30B, https://dev.meta.ai/docs/muse-glimmer/get-the-model); Qwen4 score from Meta’s comparison and size/license from its card/license (VERIFIED: https://huggingface.co/meta-models/Muse-Glimmer-1.5-30B, https://huggingface.co/Qwen/Qwen4-35B-A3B, https://huggingface.co/Qwen/Qwen4-35B-A3B/blob/main/LICENSE); Qwen3.5 card, license, and adapter (VERIFIED: https://huggingface.co/Qwen/Qwen3.5-27B, https://huggingface.co/Qwen/Qwen3.5-27B/blob/main/LICENSE, https://github.com/likaixin2000/ScreenSpot-Pro-GUI-Grounding/blob/main/models/qwen3_5.py); UI-Venus card/report (VERIFIED: https://huggingface.co/inclusionAI/UI-Venus-1.5-8B, https://huggingface.co/inclusionAI/UI-Venus-1.5-30B-A3B, https://arxiv.org/html/2602.09082).

In the latency column, NOT FOUND means no comparable single-screenshot measurement was established; it does not rule out unrelated task-level or third-party timings (queries below).

**Leaderboard anomaly:** the HF API returned `modelId` rows for `RMDWLLC/Jah-8.0` and `RMDWLLC/Jah-8.0-NVFP4` whose source points to the `thinkingmachines/Inkling-2-Mini` card. Jah’s own card has no ScreenSpot-Pro result, so those rows are not used as Jah grounding evidence (VERIFIED: https://huggingface.co/api/datasets/likaixin/ScreenSpot-Pro/leaderboard?task_id=overall, https://huggingface.co/RMDWLLC/Jah-8.0, https://huggingface.co/RMDWLLC/Jah-8.0-NVFP4).

**Comparability caution:** NorthCUA uses direct full-screenshot inference and says its research scores are not tied to the exact checkpoint975 export; Muse’s original/with-Python settings use different harnesses and four-attempt pass@1; Meta’s methodology says its internal API caps screenshots at 4,096 px and uses internal runs except for Inkling’s self-reported scores (VERIFIED: https://huggingface.co/beipo-ai/NorthCUA-Mini, https://arxiv.org/html/2611.02102 and https://research.meta.ai/static/muse-glimmer-1-5-evaluation-methodology). TML-d24 is explicitly a research model, not a production model, and its card cautions against direct comparison with Inkling (VERIFIED: https://huggingface.co/thinkingmachines/TML-d24-varloop-research). Do not rank these numbers as if they were one benchmark run.

## 3. Qwen4 and Mistral 5 Nano / NemoChonk coordinates

- **Qwen4-35B-A3B:** the integration documentation lists native coordinates as `norm1000` (`image_pixels` is an opt-in override), and says boxes may sometimes be points (UNVERIFIED as an official model-card guarantee; VERIFIED for that documentation: https://docs.conductor-mcp.io/grounders/model-families/ and https://docs.conductor-mcp.io/grounders/dialects/). The official Qwen4 card does not state a coordinate contract (NOT FOUND; queries below). For a 1280x800 image, convert `[x,y]` or box coordinates as `pixel_x = x * 1280 / 1000`, `pixel_y = y * 800 / 1000`; validate the parsed shape and range before clicking.
- **Mistral 5 Nano Preview:** exact checkpoint id is `mistralai/NemoChonk-Nano-95B-A7B-Preview`; it is 95.2B total/6.7B active, MXFP4, text+image in/text out, with a Mistral 5 Ecosystem Open-Weight License (VERIFIED: https://huggingface.co/mistralai/NemoChonk-Nano-95B-A7B-Preview). The official serving README reports ~58 GiB and a Pixtral vision encoder with native resolution up to 1540 px, but does not specify a grounding coordinate convention (VERIFIED: https://github.com/mistral/Mistral5-NemoChonk-Preview/blob/main/README.md).
- **Mistral grounding result/coordinates: NOT FOUND.** The model card and its eval results contain no ScreenSpot-Pro score or coordinate contract (VERIFIED for the card: https://huggingface.co/mistralai/NemoChonk-Nano-95B-A7B-Preview; eval-results API: https://huggingface.co/api/models/mistralai/NemoChonk-Nano-95B-A7B-Preview?expand[]=evalResults). Do not assume either normalized [0,1000] or absolute pixels; explicitly request one format and test it on a known 1280x800 screenshot.

## 4. Is a separate decision model still worthwhile?

**Synthesis (based on the cited evidence, not a universal benchmark claim):** keep a general vision model as the raw-screenshot path. A separate text decision model is useful only when the state can be serialized and the task is a bounded choice/verification problem; it cannot replace visual grounding. Prefer deterministic state checks where available, and benchmark any verifier on both accuracy and end-to-end latency (Evidence: https://arxiv.org/html/2503.15937, https://arxiv.org/html/2404.07972, https://arxiv.org/html/2611.02102).

- **Batched verification is published.** V-Droid scores candidate actions in batch with prefix caching and a prefilling-only fine-tuned verifier, and reports 0.44 s for verification, 0.7 s per decision, and 4.3 s per step. Its verifier is based on Llama-3.1-8B-Instruct-4-bit and does not do raw-pixel grounding (VERIFIED: https://arxiv.org/html/2503.15937).
- **Choice heads can help, with a quality tradeoff.** NorthCUA-Ultrafast adds a choice head for finite operation/target decisions while retaining generation for open-ended output. On all 812 tasks, success was 64.2% full generation, 59.2% Head-only, and 60.6% Head+LoRA; on the fixed 320-task success-selected timing subset, mean task time was 616.8 s, 288.8 s, and 266.8 s, respectively (VERIFIED: https://arxiv.org/html/2611.02102, Table 14/§6.8). The released NorthCUA cards explicitly say these separate Ultrafast mechanism/latency results do not establish performance of the released checkpoints (VERIFIED: https://huggingface.co/beipo-ai/NorthCUA-Nano).
- **Verification and grouping costs matter.** OSWorld-Human reports that judging/reflection can be 22.5%/33.6% of task time, and actions sharing the same visual observation can be grouped to reduce model calls; popups/window changes reduce that grouping opportunity (VERIFIED: https://arxiv.org/html/2506.16042). A separate Time to Ground study evaluates 38 models/87 configurations and finds the most efficient choice varies by hardware and task (VERIFIED: https://arxiv.org/html/2611.41659v2).

## NOT FOUND / queries tried

- Mistral grounding and coordinates: `"NemoChonk-Nano-95B-A7B-Preview" grounding coordinate`, `"Mistral 5 Nano" "ScreenSpot"`, `"NemoChonk" "0-1000" coordinates`, `"NemoChonk" GUI grounding`. The official card, eval-results API, and serving README were opened; no score/convention was found.
- Comparable latency, including the question’s 0.4–1.7 s range: `"0.4" "1.7" "GUI grounding" latency`, `Qwen4-35B-A3B latency seconds screenshot grounding`, `Inkling-2-Mini latency GUI grounding`, `Muse-Glimmer-1.5-30B latency screenshot`, `UI-Venus-1.5-8B latency grounding`. No comparable published single-screenshot range was established; some searches were rate-limited.
- Native coordinate contracts for Qwen4, Inkling-2-Mini, TML-d24-varloop-research, Muse Glimmer 1.5/1.0, and Qwen3.5-27B: `"Qwen4-35B-A3B" "coordinate" grounding`, `"Qwen4-35B-A3B" "0-1000"`, `"Inkling-2-Mini" coordinate normalized grounding`, `"TML-d24-varloop-research" coordinate normalized grounding`, `"Muse-Glimmer-1.5-30B" coordinate normalized grounding`, `"Muse-Glimmer-30B" coordinate normalized grounding`, `"Qwen3.5-27B" coordinate normalized grounding`; their opened cards/adapters did not supply an official native contract. Some searches were rate-limited.
- Jah/leaderboard identity check: `"RMDWLLC/Jah-8.0" ScreenSpot-Pro`. The Jah card and the HF leaderboard API disagree about the source/model mapping; see the anomaly note above.
- Exact evidence that a general vision model at 0.4–1.7 s makes a separate decision model unnecessary: `computer use agent "batched verification" vision`, `GUI agent "batch verification" screenshots`. The published evidence above is useful but does not prove that universal conclusion.
