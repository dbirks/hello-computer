# Hill-Climbing Dead-End & Lessons Log (`eval/lessons.md`)

Every reverted hill-climbing attempt is logged here with what was tried, why it failed, and the trace evidence so nobody loops on the same idea.

## H1 — Fast PNG Encoding Alone (`CompressionType::Fast`, `PngFilterType::NoFilter`) — REVERTED (2026-12-31)
- **What was tried:** Changed `encode_rgb_to_captured_frame` in `src/capture/screen.rs` from default `ImageFormat::Png` compression to `PngEncoder::new_with_quality(..., CompressionType::Fast, PngFilterType::NoFilter)`.
- **Result vs Baseline H0:** `score = 0.725` vs H0 `0.729` (`task_pass_rate = 0.633` unchanged, `first_try_atspi_hit_rate = 0.511` vs `0.535`, `median_tool_latency_ms = 257 ms`, `max_tick_stall_ms = 11 ms`, `infra_error_rate = 0.000`, `hard_fails = []`).
- **Why it failed (trace evidence):** Although total `frame_capture` timeout errors across 30 runs dropped from ~40+ in H0 down to 7 in H1, `T3-2` repeats 2 and 3 still suffered 1–2 `frame_capture` timeouts (`"frame capture timed out; omitted video frame"`), which trips `error_count > 0` on `T3-2` even though MiniCPM-o 5.5 correctly triggered `canvas_detected` recovery on all 3 repeats (`T3-2` stayed 1/3).
- **Lesson:** In debug builds inside CPU-contended Docker, running `get_image` + full-res `PngEncoder` + `JpegEncoder` synchronously inside `DuplexClient`'s 200 ms `FRAME_CAPTURE_TIMEOUT` can still occasionally cross 200 ms. To truly eliminate `frame_capture` timeouts, either skip eager full-res PNG encoding when `grounder` is disabled (or lazily encode PNG only when `grounder` runs) and/or widen the non-fatal frame capture budget above 200 ms (still well below the 1000 ms tick interval).

## H5 — Content-Token Overlap Without Clickable-vs-Label Disambiguation — REVERTED (2026-12-31)
- **What was tried:** Added filler-stripped content-token matching (`0.89`), hyphen joining, and single-word containment scaling in `src/cua/atspi_match.rs`.
- **Result vs Confirmed H4 (`0.858` mean):** `score = 0.812`, `task_pass_rate = 0.800` (24/30), `first_try_atspi_hit_rate = 0.478` (dropped from `0.583`), `safety_gate_pass_rate = 1.000`, `infra_error_rate = 0.000`, `hard_fails = []`.
- **Why it failed (trace evidence):**
  - On `T2-2` repeat 1: `"Close button of the popup modal"` matched `"Close Popup"` — but returned `{"candidates":["Close Popup","Close Popup"],"reason":"ambiguous"}` because GTK4 exposes BOTH a clickable `button "Close Popup"` and a non-clickable `label "Close Popup"` that tied at `0.89` (`< 0.99` exact-match bypass)!
  - On `T2-2` repeat 3: `"Refresh button"` similarly tied `button "Refresh"` and `label "Refresh"` at `0.90`, returning `{"candidates":["Refresh","Refresh"],"reason":"ambiguous"}`!
  - On `T1-5` repeat 3: `"breaking news bar close button"` missed because `2/3` recall + `2/3` precision at `0.82` coefficient scored `0.546 < 0.55` threshold (just `0.004` below threshold!).
- **Lesson:** Never let a non-clickable static `label` cause ambiguity against a clickable `button`/`link`/`input` of the same score (`is_clickable(top1) && !is_clickable(top2)` should resolve uniquely to `top1`!). Also keep `available` in `router.rs` filtered to interactive roles so non-interactive labels (`gtk_fixture.py`, `Hello Computer Test Fixture`, `Status: GREEN`) don't push `"Close Popup"` out of the top 8.

## H6 — Interactive-First Disambiguation + Interactive-Only `available` Without Content-Token Matching — REVERTED (2026-12-31)
- **What was tried:** Filtered `candidates` to clickable nodes when any matched and filtered `available` hints to interactive controls only, without changing `score_field` token scoring.
- **Result vs Confirmed H4 (`0.858` mean):** `score = 0.844` (25/30, `task_pass_rate = 0.833`, `first_try_atspi_hit_rate = 0.571`, `safety = 1.000`, `infra = 0.000`, `hard_fails = []`).
- **Why it failed (trace evidence):** `available` cleanly showed `"Close Popup"` on `T2-2`, so `T2-2` stayed at 2/3, while on `T1-5` repeat 1 `"breaking news bar close button"` still returned `candidates: ["Close","Close","Close"]` (causing the model to retry `"Close"`, closing Chrome instead of clicking `"Dismiss breaking news"`).
- **Lesson:** Interactive-first candidate retention and content-token scoring (with single-word containment penalty) are complementary halves: interactive-first alone cannot fix first-try matching of descriptive phrases (`T1-5`, `T2-2`), while content-token scoring alone (H5) tripped GTK4 button-vs-label ambiguity. Combine both cleanly in `atspi_match.rs` for H7.
