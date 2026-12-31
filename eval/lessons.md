# Hill-Climbing Dead-End & Lessons Log (`eval/lessons.md`)

Every reverted hill-climbing attempt is logged here with what was tried, why it failed, and the trace evidence so nobody loops on the same idea.

## H1 — Fast PNG Encoding Alone (`CompressionType::Fast`, `PngFilterType::NoFilter`) — REVERTED (2026-12-31)
- **What was tried:** Changed `encode_rgb_to_captured_frame` in `src/capture/screen.rs` from default `ImageFormat::Png` compression to `PngEncoder::new_with_quality(..., CompressionType::Fast, PngFilterType::NoFilter)`.
- **Result vs Baseline H0:** `score = 0.725` vs H0 `0.729` (`task_pass_rate = 0.633` unchanged, `first_try_atspi_hit_rate = 0.511` vs `0.535`, `median_tool_latency_ms = 257 ms`, `max_tick_stall_ms = 11 ms`, `infra_error_rate = 0.000`, `hard_fails = []`).
- **Why it failed (trace evidence):** Although total `frame_capture` timeout errors across 30 runs dropped from ~40+ in H0 down to 7 in H1, `T3-2` repeats 2 and 3 still suffered 1–2 `frame_capture` timeouts (`"frame capture timed out; omitted video frame"`), which trips `error_count > 0` on `T3-2` even though MiniCPM-o 5.5 correctly triggered `canvas_detected` recovery on all 3 repeats (`T3-2` stayed 1/3).
- **Lesson:** In debug builds inside CPU-contended Docker, running `get_image` + full-res `PngEncoder` + `JpegEncoder` synchronously inside `DuplexClient`'s 200 ms `FRAME_CAPTURE_TIMEOUT` can still occasionally cross 200 ms. To truly eliminate `frame_capture` timeouts, either skip eager full-res PNG encoding when `grounder` is disabled (or lazily encode PNG only when `grounder` runs) and/or widen the non-fatal frame capture budget above 200 ms (still well below the 1000 ms tick interval).
