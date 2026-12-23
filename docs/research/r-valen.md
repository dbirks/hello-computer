1. **Exists — VERIFIED:** `Valen-Team/Valen-Decision-1.5-9B`, published by `Valen-Team`; Apache-2.0, `gated:false`. https://huggingface.co/api/models/Valen-Team/Valen-Decision-1.5-9B
2. **Release — VERIFIED:** release announced 2026-11-09; the HF repository was created 2026-11-04. https://raw.githubusercontent.com/Valen-Team/Valen/main/README.md and https://huggingface.co/api/models/Valen-Team/Valen-Decision-1.5-9B
3. **Serving — VERIFIED:** official SGLang/vLLM plugins, a Valen-patched llama.cpp runtime for GGUF, and Valen's own hosted/ONNX services. https://valen-team.github.io/docs/valen/gguf/ and https://valen-team.github.io/docs/valen/sglang-plugin/ and https://valen-team.github.io/docs/valen/vllm-plugin/
4. **Images/boxes — VERIFIED:** images and video are accepted; `bbox` returns `[x1,y1,x2,y2]` and centre `point`, normalized to `[0,1]` against the original image, top-left origin. https://valen-team.github.io/docs/valen/bbox/
5. **Official 9B ScreenSpot-Pro/OSWorld-G accuracy and official per-size 9B latency: NOT FOUND.** Related official results are VERIFIED: 4B–9B combined text latency 49–81 ms; 27B grounding 27/30 at IoU 0.50 and 0.75. https://arxiv.org/html/2612.19976v1

# Valen-Decision-1.5-9B research

`VERIFIED` means the cited primary source was opened and says so. `UNVERIFIED` marks self-reported or insufficiently documented claims. JSON below is copied from official documentation (whitespace compacted), not from a live 9B server.

## 1. Identity, release and weights

| Item | Result | Evidence |
|---|---|---|
| HF repo / publisher | `Valen-Team/Valen-Decision-1.5-9B` / `Valen-Team` | VERIFIED — https://huggingface.co/api/models/Valen-Team/Valen-Decision-1.5-9B |
| Release announcement | 2026-11-09 | VERIFIED — https://raw.githubusercontent.com/Valen-Team/Valen/main/README.md |
| HF repository creation | 2026-11-04T05:57:17Z | VERIFIED — https://huggingface.co/api/models/Valen-Team/Valen-Decision-1.5-9B |
| Licence / gated | Apache-2.0 / `false` | VERIFIED — https://huggingface.co/api/models/Valen-Team/Valen-Decision-1.5-9B and https://huggingface.co/Valen-Team/Valen-Decision-1.5-9B/raw/main/LICENSE |
| Parameters / native weight bytes | 8,404,269,597 parameters; HF `safetensors.totalFileSize` = 16,831,864,056 bytes (about 16.83 GB), with four weight shards and an index | VERIFIED — https://huggingface.co/api/models/Valen-Team/Valen-Decision-1.5-9B and https://arxiv.org/html/2612.19976v1 |
| Storage precision | BF16 backbone; FP32 decision and grounding heads | VERIFIED — https://huggingface.co/Valen-Team/Valen-Decision-1.5-9B/raw/main/README.md |

### Available formats and quantizations

- **Native:** BF16 backbone plus FP32 heads, as above — VERIFIED — https://huggingface.co/Valen-Team/Valen-Decision-1.5-9B/raw/main/README.md
- **ONNX:** `fp32` (33.71 GB), `q8-mlp` (8-bit weight-only MLP layers; 19.81 GB), and `cuda-fp16` (17.83 GB) — VERIFIED — https://huggingface.co/Valen-Team/Valen-Decision-1.5-9B-ONNX/raw/main/README.md and https://huggingface.co/api/models/Valen-Team/Valen-Decision-1.5-9B-ONNX/tree/main?recursive=true&expand=false
- **GGUF:** `Valen-Decision-1.5-9B-Q8_0.gguf` (7.91 GiB), `Valen-Decision-1.5-9B-F32.gguf` (29.62 GiB), and `vision-native-limits-F32.gguf` (1.70 GiB) — VERIFIED — https://huggingface.co/Valen-Team/Valen-Decision-1.5-9B-GGUF/raw/main/README.md and https://huggingface.co/api/models/Valen-Team/Valen-Decision-1.5-9B-GGUF/tree/main?recursive=true&expand=false
- **Official INT4 / FP8 / NVFP4:** NOT FOUND in the `Valen-Team` author listing or HF API searches for `INT4`, `FP8`, `NVFP4`, and `Q4` — https://huggingface.co/api/models?author=Valen-Team&limit=100 and https://huggingface.co/api/models?search=Valen-Decision-1.5-9B%20INT4&limit=20 and https://huggingface.co/api/models?search=Valen-Decision-1.5-9B%20FP8&limit=20 and https://huggingface.co/api/models?search=Valen-Decision-1.5-9B%20NVFP4&limit=20 and https://huggingface.co/api/models?search=Valen-Decision-1.5-9B%20Q4&limit=20
- **Third-party 4-bit MLX:** `sergolsub/valen-decision-1.5-9B-MLX-4bit` exists; this is an MLX conversion, not an official Valen-Team INT4 export — VERIFIED (existence and card contents) — https://huggingface.co/sergolsub/valen-decision-1.5-9B-MLX-4bit/raw/main/README.md
- **Source discrepancy:** the paper's system card says `BF16 GGUF`, but the actual 9B GGUF file list contains F32/Q8_0 text and F32 vision — VERIFIED — https://arxiv.org/html/2612.19976v1 and https://huggingface.co/api/models/Valen-Team/Valen-Decision-1.5-9B-GGUF/tree/main?recursive=true&expand=false

## 2. Serving, versions and memory

Supported routes are native Transformers, ONNX Runtime/SDKs, official SGLang/vLLM plugins, and Valen's custom GGUF runtime; generic upstream llama.cpp is not a drop-in replacement — VERIFIED — https://valen-team.github.io/docs/valen/choosing/ and https://valen-team.github.io/docs/valen/gguf/

| Route | Documented compatible requirement | Evidence |
|---|---|---|
| SGLang | Python >=3.11; official SGLang 0.5.23; plugin `0.1.0.dev3`; NVIDIA GPU supporting FA3 (card says H100/H200-class) | VERIFIED — https://raw.githubusercontent.com/Valen-Team/Valen/main/serving/sglang/pyproject.toml and https://valen-team.github.io/docs/valen/sglang-plugin/ and https://huggingface.co/Valen-Team/Valen-Decision-1.5-9B/raw/main/README.md |
| vLLM | Python >=3.11; official vLLM 0.33.0; plugin `0.1.0.dev2`; one NVIDIA GPU | VERIFIED — https://raw.githubusercontent.com/Valen-Team/Valen/main/serving/vllm/pyproject.toml and https://valen-team.github.io/docs/valen/vllm-plugin/ |
| GGUF | Valen runtime 0.2.0; Ubuntu 22.04+, glibc 2.35+, AVX2/FMA/F16C/BMI2; CPU | VERIFIED — https://github.com/Valen-Team/Valen/releases/tag/gguf-runtime-v0.2.0 and https://valen-team.github.io/docs/valen/gguf/ |

These are the documented compatible versions, not a claim that older engines cannot work.

### Exact 9B launch commands from the model card

SGLang (install plugin, then launch on port 30000) — VERIFIED — https://huggingface.co/Valen-Team/Valen-Decision-1.5-9B/raw/main/README.md

```bash
python -m pip install "git+https://github.com/Valen-Team/Valen.git#subdirectory=serving/sglang"
valen-sglang --model-path Valen-Team/Valen-Decision-1.5-9B \
  --served-model-name valen --host 127.0.0.1 --port 30000 \
  --attention-backend fa3 --dtype bfloat16
```

vLLM (install plugin, then launch on port 8000) — VERIFIED — https://huggingface.co/Valen-Team/Valen-Decision-1.5-9B/raw/main/README.md

```bash
python -m pip install "git+https://github.com/Valen-Team/Valen.git#subdirectory=serving/vllm"
valen-vllm --model-path Valen-Team/Valen-Decision-1.5-9B \
  --served-model-name valen --host 127.0.0.1 --port 8000
```

GGUF (after installing/extracting runtime 0.2.0 as linked above) — VERIFIED — https://huggingface.co/Valen-Team/Valen-Decision-1.5-9B-GGUF/raw/main/README.md

```bash
hf download Valen-Team/Valen-Decision-1.5-9B-GGUF Valen-Decision-1.5-9B-Q8_0.gguf vision-native-limits-F32.gguf --local-dir .
./serve -m "$PWD/Valen-Decision-1.5-9B-Q8_0.gguf" --mmproj "$PWD/vision-native-limits-F32.gguf" \
  --load-mode none --device none -ngl 0 \
  --host 127.0.0.1 --port 8080 -c 4096 -b 4096 -ub 4096 \
  -t 4 --parallel 1 --no-warmup
```

**Minimum VRAM for 9B: NOT FOUND.** Searches covered the HF metadata/card, arXiv terms `VRAM`, `GPU memory`, and `peak memory`, and the SGLang/vLLM/GGUF/ONNX guides: https://huggingface.co/api/models/Valen-Team/Valen-Decision-1.5-9B and https://arxiv.org/html/2612.19976v1 and https://valen-team.github.io/docs/valen/sglang-plugin/ and https://valen-team.github.io/docs/valen/vllm-plugin/ and https://valen-team.github.io/docs/valen/gguf/ and https://valen-team.github.io/docs/valen/onnx/
The 16.83 GB native file size is not a measured VRAM minimum; the paper's 49.1 GB peak applies to its 27B grounding run, not 9B — VERIFIED — https://huggingface.co/api/models/Valen-Team/Valen-Decision-1.5-9B and https://arxiv.org/html/2612.19976v1

## 3. Images, batching and coordinates

- Decisions images use `input_image` content parts; SystemOne uses `image_url` content or `assets` — VERIFIED — https://raw.githubusercontent.com/Valen-Team/valen-team.github.io/main/docs/valen/api/decisions.md and https://raw.githubusercontent.com/Valen-Team/valen-team.github.io/main/docs/valen/api/systemone.md
- A `bbox` question can be mixed with predicate/choice/score questions in one forward pass. `bbox` is `[x1,y1,x2,y2]`; `point` is `[x,y]`, the box centre; both are normalized to `[0,1]` against original width/height, with top-left origin. Multiply x by image width and y by image height for pixels — VERIFIED — https://valen-team.github.io/docs/valen/bbox/
- Hosted API: one image and at most eight questions per request; it serves only 0.8B/2B/4B, while 9B requires downloaded weights — VERIFIED — https://raw.githubusercontent.com/Valen-Team/valen-team.github.io/main/docs/valen/api/decisions.md and https://valen-team.github.io/docs/valen/getting-started/
- Local vLLM plugin: up to 16 images, each at most 24 MiB encoded and 32 megapixels — VERIFIED — https://raw.githubusercontent.com/Valen-Team/Valen/main/serving/vllm/README.md

## 4. Exact documented JSON

Sources: VERIFIED — https://raw.githubusercontent.com/Valen-Team/valen-team.github.io/main/docs/valen/api/decisions.md and https://raw.githubusercontent.com/Valen-Team/valen-team.github.io/main/docs/valen/api/systemone.md and https://valen-team.github.io/openapi.json
Hosted examples use `valen-2b`; for the local launch above, `model` must instead be `valen`, the configured served name — VERIFIED — https://raw.githubusercontent.com/Valen-Team/Valen/main/serving/sglang/README.md
The abbreviated answer examples omit top-level fields documented separately as `model` and `usage`; OpenAPI requires `model` and `answers` — VERIFIED — https://valen-team.github.io/openapi.json

**Important schema differences from the handoff:** there is no `options` field. Decisions choice uses `choices: [{value,description}]` and score uses `levels: [{label,description}]`; SystemOne choice uses an object `criteria`, and SystemOne score uses an ordered array `criteria`. Decisions answers are an array; SystemOne answers are keyed by question ID; Decisions `predicate` becomes SystemOne `noul` — VERIFIED — https://raw.githubusercontent.com/Valen-Team/valen-team.github.io/main/docs/valen/api/decisions.md and https://raw.githubusercontent.com/Valen-Team/valen-team.github.io/main/docs/valen/api/systemone.md

### `POST /v1/decisions`: predicate

Request — VERIFIED — https://raw.githubusercontent.com/Valen-Team/valen-team.github.io/main/docs/valen/api/decisions.md

```json
{"model":"valen-2b","temperature":1.0,"input":"A cat is on the sofa.","questions":[{"name":"q0","type":"predicate","instructions":"The cat is on the sofa."}]}
```

Response — VERIFIED — https://raw.githubusercontent.com/Valen-Team/valen-team.github.io/main/docs/valen/api/decisions.md

```json
{"answers":[{"type":"predicate","name":"q0","probability":0.98}]}
```

### `POST /v1/systemone`: noul

Request — VERIFIED — https://raw.githubusercontent.com/Valen-Team/valen-team.github.io/main/docs/valen/api/systemone.md

```json
{"model":"valen-2b","temperature":1.0,"state":"A cat is on the sofa.","questions":{"q0":{"type":"noul","instructions":"The cat is on the sofa.","criteria":{"true":"A cat is sitting or lying on the sofa","false":"The sofa is empty, or the cat is somewhere else"}}}}
```

Response — VERIFIED — https://raw.githubusercontent.com/Valen-Team/valen-team.github.io/main/docs/valen/api/systemone.md

```json
{"answers":{"q0":{"type":"noul","noul":0.98}}}
```

### `POST /v1/decisions`: image + bbox

Request — VERIFIED — https://raw.githubusercontent.com/Valen-Team/valen-team.github.io/main/docs/valen/api/decisions.md

```json
{"model":"valen-2b","input":[{"role":"user","content":[{"type":"input_image","image_url":"data:image/jpeg;base64,..."}]}],"questions":[{"name":"mug","type":"bbox","instructions":"The blue mug.","image":0}]}
```

Response — VERIFIED — https://raw.githubusercontent.com/Valen-Team/valen-team.github.io/main/docs/valen/api/decisions.md

```json
{"answers":[{"type":"bbox","name":"mug","bbox":[0.2846,0.2767,0.8271,0.7705],"point":[0.5558,0.5236],"confidence":0.8549}]}
```

### `POST /v1/systemone`: image + bbox

Request — VERIFIED — https://raw.githubusercontent.com/Valen-Team/valen-team.github.io/main/docs/valen/api/systemone.md

```json
{"model":"valen-2b","state":"Answer using only the visible image.\nvalen-example-photo","assets":{"valen-example-photo":{"type":"image","format":"jpeg","data_base64":"..."}},"questions":{"mug":{"type":"bbox","instructions":"The blue mug.","image":0}}}
```

Response — VERIFIED — https://raw.githubusercontent.com/Valen-Team/valen-team.github.io/main/docs/valen/api/systemone.md

```json
{"answers":{"mug":{"type":"bbox","bbox":[0.294,0.3206,0.8645,0.808],"point":[0.5793,0.5643],"confidence":0.907}}}
```

## 5. Published accuracy and latency

- **9B official decision metrics:** VisualDecisionBench Image 89.71% and Video 87.58% accuracy; JevBench 86.15%; Decision Index Vision 79.93 is a normalized index, not an accuracy percentage — VERIFIED — https://huggingface.co/Valen-Team/Valen-Decision-1.5-9B/raw/main/README.md and https://arxiv.org/html/2612.19976v1
- **ScreenSpot-Pro / OSWorld-G for 9B:** NOT FOUND. The paper mentions ScreenSpot-Pro in decontamination/related work and lists full-split ScreenSpot-Pro evaluation as future work; OSWorld does not occur in the paper — NOT FOUND — https://arxiv.org/html/2612.19976v1
- **Closest official box result:** 27B, not 9B: 27/30 predictions met both IoU 0.50 and 0.75 on 13 COCO images with 30 RefCOCO/RefCOCOg expressions; mean IoU 0.83, median 0.90. This is not a ScreenSpot/OSWorld GUI score — VERIFIED — https://arxiv.org/html/2612.19976v1
- **Official latency ranges:** after warm-up, mean request latency across five text tracks is 49–81 ms for the combined 4B–9B range; across sizes, DI Vision averages 602–622 ms and video 1.11–1.41 s per clip. Exact 9B-only and image/bbox latency: NOT FOUND — VERIFIED for the stated ranges — https://arxiv.org/html/2612.19976v1
- **27B grounding timing/memory:** 142 ms mean (137 ms median) for six or seven questions per image; peak memory 49.1 GB — VERIFIED — https://arxiv.org/html/2612.19976v1
- **Third-party 9B MLX 4-bit card:** self-reports mean box IoU 0.7837 and 4/4 hits at IoU>=0.5; median decision latency 528 ms versus 492 ms for original BF16. UNVERIFIED (third-party custom evaluation; not an official ScreenSpot/OSWorld result) — https://huggingface.co/sergolsub/valen-decision-1.5-9B-MLX-4bit/raw/main/README.md

Question 6 is not applicable because the exact requested model exists — VERIFIED — https://huggingface.co/api/models/Valen-Team/Valen-Decision-1.5-9B

## Search log for unresolved items

- HF API searches: `Valen-Decision-1.5-9B INT4`, `... FP8`, `... NVFP4`, and `... Q4`; also the full `Valen-Team` author listing — NOT FOUND for official INT4/FP8/NVFP4 — https://huggingface.co/api/models?author=Valen-Team&limit=100
- arXiv HTML full-text searches: `ScreenSpot`, `OSWorld`, `VRAM`, `GPU memory`, and `peak memory` — NOT FOUND for 9B ScreenSpot-Pro/OSWorld-G scores or exact 9B minimum VRAM — https://arxiv.org/html/2612.19976v1
- General web-search providers failed (rate limit/missing key/unparseable response), so HF/GitHub APIs and official primary pages were fetched directly. No model server was started and no live 9B request was made.
