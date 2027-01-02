# Protocol Notes — Verified Upstream Wire Contracts

Phase 0 protocol audit reconciling the draft v3 planning kit against the **real upstream `Accio-org/SkyCUA` server source** (`src/skycua/serving/{types,wire,client,actions,server}.py`) and the **real live `minicpm-o-5-5` endpoint** (`docs/wire_sample.jsonl`).

---

## 1. SkyCUA `/v1/cua/act` (Verified Against `Accio-org/SkyCUA` `main`)

### Endpoints
- `GET /readyz` (also `/healthz`, `/v1/cua/info`) → HTTP 200 JSON:
  ```json
  {
    "ready": true,
    "status": "ok",
    "backend": "vllm_unified",
    "supported_modes": ["skycua_fast", "skycua_dual", "native_think", "native_no_think"],
    "protocol_version": 1
  }
  ```
- `POST /v1/cua/act` → `multipart/form-data` (or `application/json`, max 96 MiB, max 10 file parts + 1 `metadata` field).

### Request Format (`ActRequest` in `metadata` JSON part)
Every field verified against `wire.py:validate()` and `wire.py:decode_request()`:

```json
{
  "version": 1,
  "task": "Click target 1",
  "domain": "desktop",
  "mode": "skycua_dual",
  "request_id": "req-uuid",
  "episode_id": "ep-uuid",
  "step": 0,
  "profile": "default",
  "observation": {
    "width": 1280,
    "height": 720,
    "encoding": "png",
    "channels": 3,
    "dtype": "uint8",
    "stride": null,
    "pixel_sha256": null,
    "image": "current"
  },
  "history": [
    {
      "step": 0,
      "accepted_route": "fast",
      "plan": {
        "actions": [{ "kind": "click", "point": [0.5, 0.5] }],
        "terminal": null,
        "terminal_message": "",
        "raw_text": null,
        "coordinate_protocol": "normalized_0_1"
      },
      "feedback": "",
      "native_response": null,
      "frame_ref": "history_0"
    }
  ],
  "history_frames": [
    {
      "width": 1280,
      "height": 720,
      "encoding": "png",
      "channels": 3,
      "dtype": "uint8",
      "stride": null,
      "pixel_sha256": null,
      "image": "history_0"
    }
  ],
  "context": {
    "slow_plan_handoff": true,
    "screen_unchanged": false
  },
  "routing": {
    "escalations_used": 0,
    "sticky_remaining": 0,
    "stall_detected": false,
    "stall_count": 0,
    "repeat_action_count": 0,
    "same_frame_count": 0,
    "verify_before_finish": true,
    "max_slow_steps_per_ep": 12
  }
}
```

### Critical Upstream Validation Rules (`wire.py`)
1. `version` MUST be integer `1`.
2. `task` MUST be a non-empty string (NOT `goal`).
3. `domain` MUST be one of `"grounding" | "desktop" | "browser" | "mobile"`.
4. `mode` MUST be one of `"skycua_fast" | "skycua_dual" | "native_think" | "native_no_think"`.
5. Every multipart image part (`current`, `history_0..8`) MUST be referenced by `observation.image` or `history_frames[i].image`; unreferenced parts return HTTP 422 (`"Unreferenced image parts"`).
6. `len(history_frames) <= 9` AND `len(history_frames) <= len(history)`.
7. `routing.max_slow_steps_per_ep` MUST be omitted (or `0`) when `mode` starts with `"native_"` (`wire.py` rejects non-zero caps on native-only requests), and omitted when `0` for legacy v1 server compatibility.
8. `history[i].accepted_route` MUST be `"fast"` or `"native"` (NOT `"slow"`).
9. PNG bytes MUST start with `\x89PNG\r\n\x1a\n` and decoded dimensions MUST match `width × height`.

### Response Format (`ActResult`)
```json
{
  "version": 1,
  "request_id": "req-uuid",
  "status": "ok",
  "plan": {
    "actions": [
      {
        "kind": "click",
        "point": [0.125, 0.19444],
        "end_point": null,
        "text": null,
        "key": null,
        "keys": [],
        "direction": null,
        "amount": null,
        "repeat": 1,
        "duration_ms": null,
        "enter": false,
        "clear": false,
        "select": false,
        "app": null,
        "url": null,
        "index": null,
        "button": null,
        "raw_args": {}
      }
    ],
    "terminal": null,
    "terminal_message": "",
    "raw_text": "<think>...</think>...",
    "coordinate_protocol": "normalized_0_1"
  },
  "route": {
    "attempted": ["fast"],
    "accepted": "fast",
    "reason": "fast_default",
    "fallback": false,
    "entropy": 0.12,
    "uncertainty": 0.08
  },
  "usage": {
    "input_tokens": 1200,
    "prompt_tokens": 1200,
    "writer_tokens": 0,
    "native_tokens": 0,
    "decode_tokens": 0,
    "thinking_tokens": 0
  },
  "timing_ms": {
    "queue": 1.2,
    "preprocess": 14.0,
    "vision": 85.0,
    "prefill": 180.0,
    "head": 8.0,
    "decode": 0.0,
    "model_total": 273.0,
    "server_total": 295.0
  },
  "profile_id": "default",
  "failure_kind": null,
  "error_message": null,
  "raw_model_output": null,
  "finish_reason": null,
  "metadata": {}
}
```

### Deltas Reconciled vs. Original Draft Kit
| Draft Kit Field | Real Upstream `Accio-org/SkyCUA` v1 Field |
|---|---|
| `metadata.goal` | `metadata.task` (+ required `version: 1`, `profile: "default"`) |
| `metadata.history_actions` | `metadata.history` (`Vec<HistoryItem>`) + `metadata.history_frames` (`Vec<ObservationMeta>`) + `metadata.observation` (`ObservationMeta` referencing `"current"`) |
| Response `action` (single struct) | `plan.actions` (`Vec<AtomicAction>`, ordered multi-action turn) |
| `ActionStep.action_type`, `x`, `y`, `to_x`, `to_y` | `AtomicAction.kind`, `point: Option<[f32; 2]>`, `end_point: Option<[f32; 2]>`, `direction`, `amount`, `enter`, `clear`, `select`, `duration_ms` |
| Response `terminal: bool` | `plan.terminal: Option<"finished" \| "infeasible" \| "needs_user" \| "grounding_refusal">` + `plan.terminal_message` |
| Response `route: "fast" \| "slow"` | `route: RouteInfo { accepted: "fast" \| "native", attempted, reason, fallback, entropy, uncertainty }` |
| Response `short_plan: Option<String>` | Extracted from `plan.raw_text` (`<think>...</think>` summary) or `metadata.short_plan` (optional extension) |
| Response `model_ms: Option<f32>` | `timing_ms.model_total` and `timing_ms.server_total` |

---

## 2. MiniCPM-o 5.5 `/v1/realtime` (Verified Against Live `minicpm-o-5-5`)

Captured live 56-event trace in [docs/wire_sample.jsonl](wire_sample.jsonl) from `minicpm-o-5-5` (`/v1/realtime?model=minicpm-o-5-5&mode=omni` with `Authorization: Bearer $LLMC_API_KEY`).

### Dialect A: `openbmb_fc_duplex` (Live Verified Default)
- **Init:** `{"type":"session.init","payload":{"fc_duplex":true,"generate_audio":<bool>,"system":{"segments":[{"kind":"text","text":"..."}]},"tools":[...]}}`
- **1s TDM Unit:** `{"type":"input.append","input":{"input_id":"unit_000000","audio":"<base64 16kHz f32 LE PCM>","video_frames":["<base64 JPEG>"]}}`
- **Server Events:**
  - `session.created` (`session_id`)
  - `response.output.delta` (`kind: "listen" | "text" | "audio" | "tool_call"` — **MUST ignore `kind: "tool_call"`** because it duplicates `response.tool_call.done`)
  - `response.tool_call.begin` (`tool_call_id`, `call.name`)
  - `response.tool_call.done` (`tool_call_id`, `call: { name, arguments }`)
  - `response.done` (unit boundary)
  - Non-fatal SGLang notice: `{"type":"error","sglang":{"fatal":false},...}` → log warning, **do NOT disconnect**!
- **Tool Result:** `{"type":"input.tool_result","tool_call_id":"...","content":"<non-blank JSON <= 3000 chars>"}`
- **Background Update Injection:** `{"type":"input.standalone_event","event_type":"cua_update","content":"..."}`

### Dialect B: `openai_compat` (vLLM-Omni / OpenAI Realtime Style)
- **Init:** `{"type":"session.update","session":{"fc_duplex":true,"generate_audio":<bool>,"instructions":"...","tools":[...]}}`
- **Tool Call:** `response.function_call_arguments.done` (`call_id`, `name`, `arguments`)
- **Tool Result:** `{"type":"conversation.item.create","item":{"type":"function_call_output","call_id":"...","output":"<non-blank JSON <= 3000 chars>"}}`
