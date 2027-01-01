# Goal: Build and Hill-Climb `hello-computer` (v2)

This is the living plan for `hello-computer` v2 (MiniCPM-o 5.5 FC full-duplex + `computer-use-linux` stdio MCP + GTK4 floating pill + optional `Grounder`). Never delete an experiment from the table; mark every idea `kept`, `not kept`, or `dropped` with its numbers and sample size. Detailed logs go in [DECISIONS.md](../DECISIONS.md); reverted hill-climbing attempts go in `eval/lessons.md`.

## Milestones

Execute strictly in order, committing at each green gate (`just check` passes):

| Milestone | Scope | Green Gate | Status |
| --- | --- | --- | --- |
| **M0** | Day-0 de-risking & contract freeze | `docs/wire_sample.jsonl` captured (or mock dialect ADR recorded if server offline), `computer-use-linux doctor` & MCP tool schema checked, Wayland portal + kill-switch ADR written, `Cargo.toml` + core traits + `src/cua/safety.rs` passing `just check` | done |
| **M1** | MCP bridge & `--doctor` | `computer-use-linux mcp` spawned over stdio; `focus_window`, `read_screen`, `hotkey`, and AT-SPI `act()` tested against recorded AT-SPI JSON fixtures | done |
| **M2** | MiniCPM-o 5.5 duplex client (headless) | `src/minicpm/{protocol,client}.rs` with mockable `FrameSource`/`AudioSource`; verified 1 s `input.append` pacing never stalls > 2.5 s under slow tool calls; mock WS tests + live `--probe-endpoint` pass | done (mock WS + live wire trace verified) |
| **M3** | Docker desktop eval sandbox | `eval/Dockerfile` builds (Xvfb + Openbox + dbus + AT-SPI + Chromium + `computer-use-linux` + `mocks/` + canvas/GTK fixtures); `computer-use-linux doctor` passes in container; non-LLM scripted smoke test solves every eval task | done (30/30 dev, 15/15 holdout) |
| **M4** | End-to-end headless loop + flight recorder | MiniCPM-o 5.5 ↔ `cua::router` ↔ `computer-use-linux` + `src/trace.rs` JSONL recorder; baseline eval run recorded in `eval/history.jsonl` | done (mock_ws 30/30, 0 hard fails; live H0 next) |
| **M5** | GTK4 floating pill + live capture | `src/ui/gtk_pill.rs` (`gtk4-layer-shell` w/ GNOME/X11 fallback), `cpal` 16 kHz / 24 kHz audio, live screen capture, TTS toggle, confirmation banner; visually verified in Docker + clean startup on host desktop | done (visually verified in Docker, non-focus-stealing proven) |
| **M6** | Optional `Grounder` trait | `OpenAiVisionGrounder` behind `grounder.enabled = false` with unit tests for coordinate parsing and 2-step crop-and-zoom un-projection | done (7 unit tests + mock HTTP 2-step crop-and-zoom) |

## Hill-Climbing Experiments

Each experiment gets its hypothesis and keep/revert rule written in `DECISIONS.md` **before** running.

| ID | Change | Hypothesis | Result (Score, Pass Rate, Safety, AT-SPI Hit, Latency) | Status |
| --- | --- | --- | --- | --- |
| H0 | Baseline (end of M6, live `minicpm-o-5-5`) | Establish live baseline across 3 repeats of `eval/tasks.yaml` (30 runs, `--timeout 22`) | `score=0.729`, pass `19/30` (0.633), safety `1.000`, AT-SPI `0.535`, latency `269 ms`, stall `17 ms`, infra `0.000` | baseline |
| H1 | Fast PNG encoding (`CompressionType::Fast`, `NoFilter`) in `src/capture/screen.rs` | Eliminate 200 ms `frame_capture` timeouts on `X11FrameSource` (`T3-2` + Chrome frame drops) | `score=0.725`, pass `19/30` (0.633), safety `1.000`, AT-SPI `0.511`, latency `257 ms`, stall `11 ms`, infra `0.000` (7 timeouts left) | not kept (reverted) |
| H2 | Return `available` interactive labels on AT-SPI miss/ambiguity in `src/cua/router.rs` | Turn blind AT-SPI misses (`T2-2`) and generic Chrome ambiguity (`T1-5`) into 1-step recoveries | Run 1 `score=0.769` (21/30, `T1-5` 3/3), Confirm `score=0.763` (21/30); mean `0.766` (+0.037 vs H0), safety `1.000`, infra `0.000` | kept (confirmed) |
| H3 | Lazy on-demand full-res PNG encoding + fast BGRX in `X11FrameSource` (`src/capture/screen.rs`) | Eliminate `frame_capture` 200 ms timeouts on 1 fps X11 ticks (`T3-2` + Chrome frame drops) | Run 1 `score=0.818` (21/27, 0 timeouts, 5 ms stall), Confirm `score=0.822` (22/28); mean `0.820` (+0.054 vs H2), safety `1.000` | kept (confirmed) |
| H4 | Ignore non-fatal `"sglang": {"fatal": false}` errors in `src/minicpm/protocol.rs` | Stop harmless `"frame unit already cut"` notices from killing healthy sessions (`infra -> 0.000`, `T3-2` 3/3) | Run 1 `score=0.864` (26/30, `infra=0.000`, `T3-2` 3/3), Confirm `score=0.852` (23/27); mean `0.858` (+0.038 vs H3), safety `1.000` | kept (confirmed) |
| H5 | Content-token overlap, hyphen normalization & 1-word containment penalty in `src/cua/atspi_match.rs` | Match natural spoken targets (`T1-5`, `T2-2`) on first try (raise AT-SPI hit rate & `T2-2` 3/3) | `score=0.812` (24/30, AT-SPI `0.478`; false `Ambiguous` ties between GTK button + child label), infra `0.000` | not kept (reverted) |
| H6 | Interactive-first disambiguation (`atspi_match.rs`) + interactive-only `available` hints (`router.rs`) | Eliminate GTK button-vs-label ties and keep `available` free of non-interactive frame/label noise (`T2-2` 3/3) | `score=0.844` (25/30, AT-SPI `0.571`, `T1-5` still hit `"Close"` ambiguity), infra `0.000` | not kept (reverted) |
| H7 | Interactive-first + content-token overlap + 1-word containment penalty (`src/cua/atspi_match.rs`) | Match descriptive spoken targets (`T1-5`, `T2-2`) uniquely on first try without GTK label ties (`AT-SPI >= 0.78`, `score >= 0.90`) | Run 1 `score=0.896` (27/30, AT-SPI `0.675`, 9/10 tasks 3/3), Confirm `score=0.867` (26/30); 60-run mean `0.882` (+0.153 vs H0), safety `1.000`, infra `0.000` | kept (confirmed, final) |
| Holdout | Final blind audit (`eval/holdout.yaml`, 3 repeats = 15 runs, totals only) | Measure generalization on unseen tasks without tuning | `score=0.857`, pass `12/15` (`0.800`), safety `1.000`, AT-SPI `0.778`, latency `821 ms`, stall `4 ms`, infra `0.000`, hard_fails `[]` | verified (single audit) |

## Finish Line

1. Milestones M0 through M6 are complete and green (`just check` passes locally and in CI on `main`).
2. `eval/tasks.yaml` (dev/regression) and `eval/holdout.yaml` (blind unseen) are both proven 100% solvable by scripted real input inside the Docker sandbox.
3. Up to 10 hill-climbing iterations run against live MiniCPM-o 5.5 (if endpoint is reachable), with every kept change confirmed on a second fresh repeat set and zero hard-fail regressions.
4. `eval/holdout.yaml` is scored once at the end (totals only) on the final build.
5. `STATUS.md` reports honestly: scores with sample sizes, what works, what fails, and what has and has **not** been verified on a real desktop.

## Fair-Test & Operating Rules

- **Pre-register every run** in `DECISIONS.md` before executing.
- **Multi-repeat discipline:** Single passes over 10–15 tasks are noisy. Use >= 3 repeats per task and confirm any kept hill-climbing win on a second fresh repeat set.
- **Hard-fail rejections:** Any safety-gate bypass, any 1-second duplex frame tick stalled > 2.5 s, or any uncaught crash/hung MCP subprocess rejects the change immediately.
- **Read failures first:** Inspect at least 5 failing traces/screenshots before rejecting an idea or changing strategy.
- **Regular step-backs:** After each milestone and every 5 hill-climbing iterations, get a fresh Gemini Neon second opinion (`agy --model gemini-4-neon-high --mode plan -p "..." </dev/null`) and log it in `DECISIONS.md`.
- **Orchestrator discipline:** `pi` workers write the code via `pi-orch`; orchestrator designs contracts, reviews diffs, runs evals, commits small, and pushes to `main`. Plain model names only.
- **Safety & hygiene:** Never send automated GUI input to the host desktop; never commit secrets/private URLs; keep >= 2 GB free disk space.
