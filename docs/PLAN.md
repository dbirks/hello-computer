# Build plan

`handoff.md` is the spec. `agent-handoff.md` lists corrections to it. This file says how the work is split, in what order, and how we know each part is finished.

## Constraints that shape the plan

- **The fast decision model and the voice model are not deployed yet.** Nothing may wait on them. Each sits behind a trait with a stand-in.
- **Disk: about 8.8 GB free.** One shared cargo target dir, no debug info, one sandbox image built on the Playwright image already on the machine. Check free space before each image pull. Below 2 GB free, stop and clean up our own files only. Heavy work goes to the cluster.
- **Memory: about 5 GB available, 4 cores.** Rust builds go through one lock so workers don't compile at the same time. Aim for the full 6 Mistral and 6 Qwen4 workers. If this machine struggles, move builds to the cluster before cutting workers.
- **Workers and the benchmark share the planner endpoint.** No Mistral workers run during a benchmark. Qwen4 workers can.

## Using the home cluster

The owner's Kubernetes cluster takes the heavy work, so this machine only needs to edit, check and orchestrate.

- **What goes there:** benchmark sandboxes, full builds, and the headless GNOME container. Quick `cargo check` runs stay local.
- **Where:** checked 2026-12-23, one untainted 8-core node had 17% of its memory requested and over 400 GB of disk. Avoid the node that serves the models: its memory is 84% requested, and load there would skew the benchmark. Check again before each batch.
- **How:** through GitOps in `dbirks/home-k8s`; Flux applies what lands on `main`. Read that repo's `AGENTS.md` first. Work from our own clone, because the existing checkout has someone else's uncommitted files.
- **Scope:** only add or change files under `apps/hello-computer/`, in a `hello-computer` namespace. Every Job has CPU and memory requests and limits, `ttlSecondsAfterFinished`, and no GPU. Storage goes in its own file, so removing a Job never deletes results. Remove finished Jobs from the repo, or Flux will run them again after the TTL deletes them.
- **Secrets:** both repos are public. The Collective key, base URL and any other private setting go in one SOPS-encrypted Secret, `apps/hello-computer/hello-computer-env.enc.yaml`, loaded with `envFrom`. Pipe the key from `pi auth print-api-key` straight into `sops encrypt`, never through a file or the terminal. Check that the file is encrypted before committing. This machine can encrypt but not decrypt, which is fine.
- **Images:** GitHub Actions builds the sandbox image and pushes it to GHCR. The cluster also has GitHub's runner controller installed, so builds can move to local runners if the hosted ones are too slow. No secrets go in an image. If the package is private, use the image-pull Secret pattern already in that repo.
- **Fair benchmarks:** never compare a cluster run with a local one. A candidate and the current best always run on the same node.

## Design decisions

1. **Single-model baseline first.** Mistral looks at the screenshot and returns the next action and target in one call. This works today, and it is the bar the two-model design has to beat. The fast path sits behind a `Decider` trait: `MistralDecider` now, `ValenDecider` (`/v1/systemone`) tested against recorded responses until the model is live.
2. **All model coordinates become 0-1 inside the client.** Valen returns 0-1. Mistral is asked for 0-1000. Pixels exist only in `os-backend`.
3. **Grounding is measured before the engine is tuned.** The mock pages can report the true box of every element, so a script can produce hundreds of labelled screenshots with no hand labelling. Score each candidate model on hit rate and latency.
4. **The agent never sees `/__state`.** Only `bench` reads it, and it is served on a separate port.
5. **Benchmark noise is handled by repeats.** During bring-up, each task runs once. For hill-climbing, screen a change cheaply on the tasks it should affect. If it looks promising, run the full suite 3 times per task, interleaved with the current best. A pass-rate gain counts only if it holds on a second fresh set of repeats. With pass rate level, a change may be kept for being faster or simpler.
6. **More actions than the spec lists.** Add `hover` and `key_combo`; the hover-only buttons in `mock-music` need them.
7. **Heavy system libraries stay out of the default build.** GTK4 and PipeWire sit behind features and outside `default-members`, so everyday builds stay small.
8. **The holdout set is written by a worker and scored only in audits.** The hill-climber sees its total score, not its tasks or traces.

## Rust setup

This is the owner's first Rust project, so the repo should show normal Rust practice and explain itself.

- **Rust version:** installed with `rustup`. `rust-toolchain.toml` pins an exact release (1.100.1 is current stable) with `rustfmt` and `clippy`. Anyone who enters the repo gets that version automatically.
- **Workspace:** `edition = "2024"`, `resolver = "3"`, and `rust-version` set once in `[workspace.package]`.
- **Dependencies:** every version is declared once in `[workspace.dependencies]`; crates use `dep.workspace = true`. Normal version ranges go in `Cargo.toml`, and the committed `Cargo.lock` holds the exact versions. Builds in CI and the benchmark use `--locked`.
- **Adding a dependency:** only the orchestrator edits the root `Cargo.toml` and `Cargo.lock`. Workers ask for a crate in their report. Check that it is maintained, and turn off default features we don't use.
- **Updates:** Dependabot opens grouped weekly pull requests for crates and GitHub Actions. The Rust version is bumped on purpose, in its own commit.
- **Lints:** set in `[workspace.lints]`. `unsafe_code` is denied, with a documented exception where a system library needs it. Clippy warnings fail CI.
- **Errors and logs:** `thiserror` in library crates, `anyhow` in binaries, `tracing` for logs. No `unwrap()` outside tests.
- **Checks before each commit:** `cargo fmt --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo test --workspace --locked`. CI runs the same, plus `cargo deny check` for security advisories, licences and duplicate crates.
- **`justfile`:** one short command for each everyday job, such as `just check`, `just sandbox`, `just bench`, `just cluster-bench` and `just ui`. CI calls the same recipes.
- **Licence:** Apache-2.0, in `LICENSE` and `[workspace.package]`.
- **`docs/RUST.md`:** a short guide for the owner covering the layout, everyday commands, how to update things, and why each choice was made.

## Phases

Gates close in order. Work that depends only on the shared traits may start early.

### 0. Contract (orchestrator)
Work goes straight to `main`, in small commits that pass the checks. The Rust setup above with CI, the workspace skeleton, and `docs/ARCHITECTURE.md` with traits, event types, config keys and file ownership.
**Gate:** the pre-commit checks pass on the skeleton, locally and in CI.

### 1. Clients, sandbox, mocks (parallel)
| Task | Owns |
|---|---|
| Planner client and `--probe` | `crates/model-clients/src/planner*` |
| Decider: Valen and stand-in, with recorded-response tests | `crates/model-clients/src/decider*` |
| X11 capture, input, takeover events | `crates/os-backend/src/x11*` |
| Flight recorder and frame annotation | `crates/flight-recorder` |
| Sandbox image, reset, noVNC | `sandbox/` |
| Mock server and oracle, then one task per site | `mocks/<name>/` |
| Labelled screenshot generator and grounding score | `evals/grounding/` |

**Gate:** probe passes for every deployed model; capture under 15 ms; a Rust click flips oracle state; grounding table for each candidate model.

**Decision point:** use the grounding table to choose who does the grounding. When Valen is live, compare it with the single-model baseline on accuracy and total task time, and keep the split only if it wins.

### 2. Engine and benchmark
Engine loop, three-zone prompt, ledger and compaction, safety gate, no-progress guard, `bench`, `agent run` and `agent replay`.
**Gate:** at least one task per mock site passes with real models, and the first full scorecard is committed as the baseline.

### 3. Hill-climbing starts here, not at the end
It is the core of the project, so it runs while Qwen4 workers build phases 4 and 5. The system-library code there (PipeWire, libei, GTK) is hard for small models, so it gets narrower briefs and closer review.
**Gate:** at least 10 iterations and 2 audits, with a confirmed improvement over the baseline.

### 4. Voice
Client for the native `/v1/voice-control` protocol (20 ms packets), mapping `delegate` kinds to delegate, interrupt and cancel. Deduplication, strict whitelist, `wav-test`. Test clips come from the text-to-speech model already on the Collective. A local fake server follows the protocol in the published source.
**Gate:** request, interrupt, cancel and negation clips behave correctly against the live model. If it isn't deployed, the same tests against the fake server, reported as **not verified live**.

### 5. GNOME Wayland, UI, MCP
Portal and PipeWire capture, libei input, GTK4 pill and drawer, GNOME extension, `agent-mcp`, parity script. Tested in a headless GNOME container, using Mutter's D-Bus interface where the consent dialog blocks automation.
**Gate:** spec phase 5 gate, with anything that needs a real desktop listed for the user to try.

### 6. Handoff
`STATUS.md` as in spec section 9, including what was not verified.

## Step-back reviews

At the end of each phase and every 5 hill-climbing iterations:
1. Run the spec's Record Scratch checklist (section 7.4).
2. Give Gemini Neon a short rundown and ask what it would do differently.
3. Record in `DECISIONS.md` what it said, what we changed, and what we rejected and why.

## Records

- **`docs/adrs/`**: one short file per lasting decision: context, decision, consequences.
- **`docs/journal.md`**: kept up to date as work happens. Which workers ran, on which model, how each did, what broke, and running totals for the retrospective.
- **`DECISIONS.md`**: the log of step-back reviews and second opinions.

## Biggest risks

| Risk | Response |
|---|---|
| Stand-in decider is slow (about 1 s or more per tick) | Expected. Report its speed separately and re-baseline when Valen arrives |
| Valen grounds GUI elements poorly | Keep it for yes/no and choice answers, ground with Mistral, or request `NorthCUA-Nano` |
| Mock sites are too easy | Harvest patterns from real sites; use a slice of MiniWoB++ as an outside check |
| Disk or memory runs out here | Move builds, benchmarks and the GNOME container to the cluster |
| A secret leaks into a public repo | One SOPS-encrypted Secret, and a secret scan in CI and before each push |

## Second opinion on this plan (Gemini Neon, 2026-12-23)

**Taken:** single-model baseline first, `hover` and `key_combo`, one run per task during bring-up, heavy libraries kept out of the default build, MiniWoB++ as an outside check, closer review of system-library code.

**Not taken:**
- *Prototype in Python, port to Rust later.* The spec asks for Rust, and a port would mean building the engine twice.
- *Cut voice, Wayland and the UI.* They are in the spec. They come after the baseline instead.
- *Replace most mock sites with MiniWoB++.* The mocks cover multi-step tasks and interruptions that MiniWoB++'s tiny pages don't.
- *Free `/tmp` first.* Those files belong to other projects. We use a build directory in the repo.
