# ADR 0002: Linux X11/Wayland Strategy, Tauri Lifecycle Invariants, and CI-First Verification

- **Status:** Accepted
- **Date:** 2027-01-02

## Context

`hello-computer` v3 is Linux-first but cross-platform by architecture
(see [ADR 0001](0001-skycua-dual-speed-and-minicpm-v3.md)): all OS calls live behind
the traits in [`crates/hello-core/src/platform/mod.rs`](../../crates/hello-core/src/platform/mod.rs)
(`ScreenCapture`, `InputActuator`, `TakeoverWatcher`, `WindowControl`), so
macOS/Windows backends drop in with zero `core/` changes. The platform layer must
serve two masters that pull in opposite directions:

1. **A tight vision loop.** SkyCUA-27B (`POST /v1/cua/act`) needs a fresh screenshot
   on every step (`observation.image = "current"` plus up to nine `history_*`
   frames), and the episode loop must abort on human takeover in `< 100 ms`.
2. **A fail-closed safety story.** Physical mouse movement `> 40 px` (excluding our
   own synthetic moves) or a double-tap of `Esc` must pause/abort an episode; the
   `pill` and `overlay` windows must never leak into screenshots sent to SkyCUA
   (see [docs/safety-rules.md](../safety-rules.md) and
   [docs/DESIGN.md](../DESIGN.md)).

Linux splits these requirements along a hard seam: **X11** gives unrestricted
capture and synthetic input, while **Wayland** (the default on GNOME/KDE) forbids
both by design and routes them through user-consented XDG Desktop Portals. The
desktop shell adds a third seam: Tauri v2 on Linux is backed by GTK/tao, where
click-through (`set_ignore_cursor_events(true)`) is only meaningful once the
window has been mapped. Finally, automated input must never reach the host
desktop, so verification has to be split between a public CI runner that can
reach nothing private and a local sandbox that can reach the live model
endpoints over Tailscale.

## Decision

### 1. X11: `x11rb` capture + XTest injection, 15 ms takeover poll

- **Capture (`ScreenCapture`).** Use `x11rb` `GetImage` over the active monitor
  (XSharedMemory fast path where available, `GetImage` as the portable fallback),
  then convert RGBA → PNG and derive the `160×90` luma thumbnail used for
  stall diffing. Coordinates are normalized `[0.0, 1.0]` and converted through
  `MonitorGeometry::normalized_to_physical` / `normalized_to_logical`, so
  HiDPI and offset secondary monitors behave identically to the unit-tested
  contract in `platform/mod.rs`.
- **Injection (`InputActuator`).** Use `x11rb` XTest (`FakeInput`) for pointer,
  button, and key events. The `xdotool` fallback is a last resort only; it is
  not on the hot path because its process-spawn latency breaks the ~550–650 ms
  `fast`-route budget.
- **Takeover (`TakeoverWatcher`).** Poll pointer position and `Esc` state every
  **15 ms** (pointer/key polling, or X Input Extension 2 where available).
  A physical displacement `> 40 px` (`SafetyConfig.takeover_mouse_px`, default
  `40`) or a double-tap of `Esc` (`double_esc_abort`, default `true`) aborts or
  pauses the episode in `< 100 ms`. Every synthetic pointer move the actuator
  makes is recorded via `TakeoverWatcher::record_synthetic_pointer(x, y)` into a
  suppression ring so our own injection is never misclassified as a human
  takeover. The 15 ms poll is the budget that keeps worst-case detection well
  under the 100 ms abort bound even with scheduler jitter.

### 2. Wayland: XDG Desktop Portals via `ashpd`, capability-degraded, never blocking

- **Capture (`ScreenCapture`).** Use the XDG Desktop Portal `ScreenCast` API
  through `ashpd`. The portal requires one-time user consent; the returned
  **restore token is persisted** (in the user config directory, never committed)
  so subsequent runs can re-acquire the stream without re-prompting, subject to
  the compositor honouring the stored token.
- **Injection (`InputActuator`).** Use the XDG Desktop Portal `RemoteDesktop`
  API through `ashpd` (the `libei` backend where the portal exposes it), again
  gated by user consent and a persisted restore token.
- **Graceful capability fallback.** Compositors — notably GNOME Mutter —
  restrict fullscreen overlays and programmatic window positioning. When a
  capability is unavailable, the backend must **report it, not crash or hang**:
  `PlatformCapabilities` (`fullscreen_click_through_overlay`,
  `native_capture_exclusion`, `global_takeover_hook`, `display_server`) is
  probed at startup and the `debug` window surfaces what degraded. Concretely:
  - If fullscreen click-through positioning is unavailable, the `overlay`
    degrades to a borderless topmost window at the compositor's placement and
    the `pill` falls back to a user-placed position; the episode loop still runs,
    only the reticle layer is approximate.
  - If native capture exclusion is unavailable, capture exclusion falls back to
    the hide-and-settle path in §3 (below).
  - If no global takeover hook is available on Wayland, the watcher degrades to
    portal-provided input events where present and otherwise to polling the
    portal stream; the `< 100 ms` abort guarantee is then best-effort and is
    surfaced as such in `PlatformCapabilities`, never silently assumed.
- **No silent XWayland impersonation.** Do not route Wayland sessions through
  XWayland and pretend they are X11: capture and injection semantics differ,
  and the sentinel-pixel capture-exclusion proof (Layer 3, S4) would be
  measuring the wrong compositor.

### 3. Tauri v2 / GTK lifecycle invariant and capture exclusion

- **`overlay` MUST be shown/mapped before `set_ignore_cursor_events(true)`.**
  On Linux, tao/GTK creates the underlying `gdk_window` only on `show()`; calling
  `set_ignore_cursor_events(true)` before map is a no-op (or worse, a panic) and
  leaves the fullscreen overlay swallowing clicks. The required order is:
  create → `show()` → immediately `set_ignore_cursor_events(true)`. The
  `overlay` must also be listed in `src-tauri/capabilities/default.json` with
  `core:window:allow-set-ignore-cursor-events`. The `pill` is non-focus-stealing
  (`focus: false` on show/update) so typing into target apps is never
  interrupted.
- **Capture exclusion.** Before every screenshot sent to `/v1/cua/act`, hide
  `pill` and `overlay` via `WindowControl::hide_for_capture()` and wait one
  frame-settle interval (`SafetyConfig.capture_hide_ui_ms`, default `16 ms`) so
  SkyCUA never sees its own UI or reticle in `current` or `history_0..8`. On
  restore (`restore_after_capture()`), re-apply click-through on the `overlay`
  (re-`show()` then `set_ignore_cursor_events(true)` if the hide unmapped it),
  because a hide/show cycle can drop the ignore-cursor state. This is proven by
  the `#FF00FF` sentinel-pixel test (Layer 3, S4): with
  `HELLO_COMPUTER_TEST_SENTINEL=1`, zero sentinel pixels may appear in any
  uploaded PNG.

### 4. CI-first verification: public runners prove determinism, local sandbox proves live behaviour

- **GitHub Actions (`ubuntu-latest`) owns Layers 1–3.** The `tauri-e2e` job
  installs `libwebkit2gtk-4.1-dev` / `libgtk-3-dev`, builds and typechecks
  `ui/` with `pnpm`, builds/lints `src-tauri` with `cargo clippy --all-targets
  -- -D warnings` + `cargo build`, then runs the headless Xvfb E2E harness
  (`xvfb-run -a -s "-screen 0 1280x720x24" python3 harness/run_e2e.py`) under
  `HELLO_SANDBOX=1` with screenshot and flight-recorder artifacts uploaded.
  Layers 1–3 are: deterministic unit/contract tests (`just check`), the
  upstream-faithful mock servers in `harness/`, and the real-desktop
  `S1`–`S7` scenarios in the Xvfb sandbox (see
  [docs/OVERNIGHT_TEST_HARNESS.md](../OVERNIGHT_TEST_HARNESS.md)). Phase gates
  require S1–S7 to pass **3 consecutive times with zero flakes**; workers never
  run Docker or compile `src-tauri` locally — they run only fast checks
  (`cargo fmt --check`, `cargo check -p hello-core`, single-module
  `cargo test -p hello-core <mod>`, `pnpm typecheck`, `node --test`,
  `python3 -m py_compile`). Orchestrators commit reviewed waves to a
  `ci/<phase>-<slug>` branch, push, watch CI, and fast-forward green branches
  into `main`.
- **Local sandboxed runs own Layer 4.** Live verification against `skycua` and
  `minicpm-o` runs only from the workstation, inside the Docker sandbox
  (`HELLO_SANDBOX=1`, `--network host`) so the container can reach the
  Tailscale endpoints that public GitHub runners cannot. This covers the live
  MiniCPM-o 5.5 full-duplex smoke (`--probe-minicpm`, `eval/audio_fixtures/`)
  and the live SkyCUA-27B S1/S2/`mocks/` smoke with real `fast`/`native`
  p50/p95 latency. Public CI must never be a prerequisite for — or a substitute
  for — Layer 4, and live endpoints must never be hit from unit tests.
- **Host-desktop safety.** Automated mouse/keyboard input is only ever sent
  inside the Xvfb/Docker sandbox (`HELLO_SANDBOX=1`). No CI or local automated
  run injects input into the host desktop.

## Consequences

- **Positive:** One trait set, two honest Linux backends. X11 gives full
  fidelity and the `< 100 ms` takeover guarantee today; Wayland degrades
  explicitly through `PlatformCapabilities` instead of failing mysteriously on
  GNOME. The show-before-click-through invariant and hide/settle/re-apply
  capture-exclusion sequence are testable in Xvfb (S4/S5), not just asserted.
  CI-first verification means every merged change has a reproducible,
  artifact-backed proof on a public runner, while live-model truth stays local
  where the endpoints are reachable.
- **Negative / costs:** Wayland support is consent-gated and compositor-bound;
  restore-token persistence adds state to manage (revocation, expiry, and
  re-consent flows). The 15 ms takeover poll is a deliberate CPU wakeup tax on
  X11 to buy the abort-latency guarantee. The CI/local split means a green CI
  run does **not** prove live-model behaviour — `STATUS.md` must say so, and
  Layer 4 results must be recorded separately with sample sizes.
- **Rejected alternatives:** (a) XWayland-only "Wayland support" — measures the
  wrong compositor and breaks the capture-exclusion proof. (b) `xdotool` as the
  primary injector — process-spawn latency breaks the `fast` budget. (c)
  Polling-only takeover on Wayland without portal events — silently exceeds the
  100 ms bound; degraded capability must be reported, not hidden. (d) Running
  `src-tauri` builds locally per worker — wastes workstation CPU and risks host
  input; offloaded to CI by design.

## Verification

- X11: Xvfb Layer 3 S1 (12/12, mean pixel error `<= 3 px`), S5 (takeover abort
  `< 100 ms` on `> 40 px` external move), S4 (0 sentinel pixels).
- Wayland: portal consent + persisted restore token re-acquisition; degraded
  `PlatformCapabilities` reported in the `debug` window when Mutter restricts
  fullscreen overlay positioning.
- Tauri lifecycle: `overlay` click-through verified after map; capture
  exclusion re-applies click-through on restore (S4).
- CI: `check` + `tauri-e2e` jobs green on `ubuntu-latest`, S1–S7 × 3
  consecutive runs, artifacts retained. Layer 4 live results recorded locally
  only, with explicit "not verified on a physical desktop" caveats.