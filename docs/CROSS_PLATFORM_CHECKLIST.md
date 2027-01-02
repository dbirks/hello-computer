# Cross-Platform Drop-In Checklist — macOS & Windows

Linux (X11 + Wayland) is implemented first. macOS and Windows backends plug
into the same traits with **zero changes to `core/`**. This checklist is the
contract for that work: every item maps 1:1 to a type in
[`crates/hello-core/src/platform/mod.rs`](../crates/hello-core/src/platform/mod.rs)
and is checked off only when the backend compiles, passes the shared contract
tests, and proves its safety invariants (capture exclusion + `< 100 ms`
takeover abort) on a real machine of that platform.

> **Scope note.** `platform/mod.rs` defines exactly four traits —
> `ScreenCapture`, `InputActuator`, `TakeoverWatcher`, `WindowControl` — plus
> the shared value types `MonitorGeometry`, `CapturedFrame`, and
> `PlatformCapabilities`. Audio is **not** a trait there yet: `AudioIO` is
> implemented with `cpal` (CoreAudio on macOS, WASAPI on Windows) and shared
> across all three platforms. Extracting an `AudioIO` trait is a separate
> follow-up; do not invent one in a platform PR.

## Shared invariants (all backends, all platforms)

- [ ] **Normalized coordinates only.** Accept SkyCUA `[0.0, 1.0]` points and
      convert exclusively via `MonitorGeometry::normalized_to_physical` (physical
      pixels, for capture) or `normalized_to_logical` (logical pixels, for
      HiDPI-scaled actuators). Never hand-roll scaling; the existing unit tests
      in `platform/mod.rs` (1080p, 4K @ 150%, offset secondary monitors) must
      pass unmodified.
- [ ] **`CapturedFrame` contract.** Every `capture_active_monitor()` returns
      PNG bytes plus a `160×90` grayscale `luma_thumb` and the
      `MonitorGeometry` of the active monitor. Stall diffing depends on the
      thumbnail; do not return a full-resolution luma image.
- [ ] **Synthetic-pointer suppression.** Every injected pointer move is
      reported via `TakeoverWatcher::record_synthetic_pointer(x, y)` *before*
      (or atomically with) injection, so the watcher never misclassifies our
      own move as a human takeover.
- [ ] **Fail-closed takeover.** Physical displacement `> 40 px`
      (`SafetyConfig.takeover_mouse_px`) or double-tap `Esc`
      (`double_esc_abort`) aborts/pauses the episode in `< 100 ms`, with zero
      further synthetic input after detection.
- [ ] **Capture exclusion.** `hide_for_capture()` hides `pill` + `overlay` and
      the caller waits `capture_hide_ui_ms` (default `16 ms`) before capturing;
      `restore_after_capture()` restores visibility **and** re-applies
      click-through. Prove it with the `#FF00FF` sentinel: zero sentinel pixels
      in any uploaded `current` / `history_*` PNG (see
      [docs/OVERNIGHT_TEST_HARNESS.md](OVERNIGHT_TEST_HARNESS.md), S4).
- [ ] **Honest capability reporting.** Fill `PlatformCapabilities`
      (`native_capture_exclusion`, `fullscreen_click_through_overlay`,
      `global_takeover_hook`, `display_server` = `"macos"` / `"windows"`)
      from probes, not constants. Degraded capabilities surface in the `debug`
      window; never silently assume a guarantee the OS does not provide.
- [ ] **No host-desktop input in tests.** Unit tests use mocks only; live
      input tests run only in a sandbox/VM of that platform, never against a
      shared host.
- [ ] **Logging hygiene.** `tracing` only; never log API keys, auth headers,
      private URLs, raw image bytes, or raw audio buffers. `unsafe_code` stays
      `deny` — any FFI boundary gets a narrow `#[allow(unsafe_code)]` with a
      `// SAFETY:` comment.

---

## macOS — `crates/hello-core/src/platform/macos/mod.rs`

Target: Apple Silicon + Intel, macOS 13+ (ScreenCaptureKit requires 12.3+).
Crates: `objc2`/`objc2-app-kit` (+ `objc2-screen-capture-kit`), `core-graphics`
bindings for `CGEvent`. No new `core/` code.

### `ScreenCapture` — ScreenCaptureKit

- [ ] Capture via **ScreenCaptureKit** (`SCStream` / `SCContentFilter` for the
      active display), converting `CMSampleBuffer` frames to RGBA → PNG +
      `160×90` luma thumbnail. Fall back to `CGWindowListCreateImage` only if
      SCK is unavailable, and report the fallback in `PlatformCapabilities`.
- [ ] Request **Screen Recording** TCC permission up front; on denial, fail
      with a typed error naming the permission (Settings → Privacy & Security →
      Screen Recording) instead of returning black frames.
- [ ] Respect Retina scaling: capture in physical pixels, record
      `MonitorGeometry.scale_factor` from `NSScreen.backingScaleFactor`, and
      use `normalized_to_physical` for capture and `normalized_to_logical`
      for injection.
- [ ] Prove capture exclusion: SCK capture must exclude the `pill`/`overlay`
      windows (see `WindowControl` below), verified by the sentinel-pixel test.

### `InputActuator` — `CGEvent`

- [ ] Inject pointer, button, key, and hotkey events via **`CGEvent`** +
      `CGEventPost(kCGHIDEventTap)`. Map every `AtomicAction` variant
      (`click`, `double_click`, `right_click`, `middle_click`, `hover`,
      `move`, `drag`, `scroll`, `type`, `key`, `hotkey`, `wait`,
      `mouse_down`, `mouse_up`, `open_app`); `open_app` uses `NSWorkspace`.
- [ ] Tag synthetic events so the watcher can suppress them: post from a
      dedicated `CGEventSource` and/or set a private event flag, and call
      `record_synthetic_pointer(x, y)` for every move.
- [ ] Request **Accessibility** TCC permission; without it, `CGEventPost`
      silently drops events — detect this (e.g. via `AXIsProcessTrusted`)
      and surface a typed error, never a silent no-op click.
- [ ] `type` uses Unicode string events (`kCGEventKeyboardSetUnicodeString`),
      not per-keystroke `CGKeyCode` lookups, so layout/locale cannot corrupt
      typed text.

### `TakeoverWatcher` — `CGEventTap`

- [ ] Install a **`CGEventTap`** (listen-only, `kCGEventTapOptionListenOnly`
      where possible; active tap only if suppression is required) on the HID
      tap for mouse-moved and key-down events. Detect `> 40 px` physical
      displacement and double-tap `Esc` within the 100 ms budget.
- [ ] Suppress synthetic events via the source/flag tagging above; a tap that
      cannot distinguish synthetic from physical input is a failed takeover
      guarantee, not a degraded one.
- [ ] Handle tap disablement (`kCGEventTapDisabledByTimeout`): re-enable the
      tap and log it; do not spin. `start()`/`stop()` must be idempotent and
      leak no run-loop sources.
- [ ] Keep the tap callback allocation-free and non-blocking; do the abort
      signalling through a channel to the episode loop.

### `WindowControl` — `NSWindow`

- [ ] Set **`NSWindow.sharingType = .none`** on `pill` and `overlay` so the
      windows are excluded from ScreenCaptureKit capture natively
      (`native_capture_exclusion = true` when honoured).
- [ ] Set **`ignoresMouseEvents = true`** on `overlay` *after* the window is
      ordered on screen (the macOS analogue of the Linux show-before-
      click-through invariant). Re-apply it in `restore_after_capture()`.
- [ ] `pill`: `level = .statusBar`, `collectionBehavior` includes
      `canJoinAllSpaces` + `stationary`, non-activating panel so typing into
      target apps is never interrupted.
- [ ] `hide_for_capture()` / `restore_after_capture()` must not steal focus
      or reorder spaces; verify with the sentinel-pixel test.

### macOS acceptance gate

- [ ] `cargo check -p hello-core --tests` + all `platform/mod.rs` coordinate
      tests pass; SCK + `CGEvent` + `CGEventTap` integration test on a real
      Mac (VM acceptable): 12/12 click-grid hits, mean pixel error `<= 3 px`,
      takeover abort `< 100 ms`, 0 sentinel pixels.
- [ ] Both TCC permissions (Screen Recording, Accessibility) exercised from a
      fresh install: denial path produces typed errors, grant path works after
      restart.

---

## Windows — `crates/hello-core/src/platform/windows/mod.rs`

Target: Windows 10 2004+ / Windows 11, x64. Crates: `windows` (Win32 +
Graphics.Capture), `windows-core`. No new `core/` code.

### `ScreenCapture` — DXGI / Windows.Graphics.Capture

- [ ] Capture via **DXGI Desktop Duplication** (`IDXGIOutputDuplication`) for
      the active monitor, or **Windows.Graphics.Capture** (`GraphicsCaptureItem`
      + `Direct3D11CaptureFramePool`) where DXGI duplication is unavailable
      (e.g. HDR / certain remoting). Convert BGRA → PNG + `160×90` luma
      thumbnail, exactly as the Linux backends do.
- [ ] Handle duplication-loss (`DXGI_ERROR_ACCESS_LOST`) by re-acquiring the
      duplication handle; never return a stale frame as `current`.
- [ ] `MonitorGeometry` from `GetMonitorInfo` + `GetDpiForMonitor`; record
      `scale_factor` from the per-monitor DPI and use
      `normalized_to_physical` for capture.

### `InputActuator` — `SendInput`

- [ ] Inject all `AtomicAction` variants via **`SendInput`** (`INPUT_MOUSE` /
      `INPUT_KEYBOARD`), using absolute coordinates scaled to the
      `0..=65535` virtual-desktop range from `GetSystemMetrics(SM_XVIRTUALSCREEN)`
      etc. — never assume a 1920×1080 primary.
- [ ] Call `record_synthetic_pointer(x, y)` for every synthetic move; the
      low-level hooks below must filter these via the suppression ring.
- [ ] `type` uses `KEYEVENTF_UNICODE` (`SendInput` with `wScan`) so typed text
      is layout-independent; `hotkey` presses modifiers in order and releases
      in reverse order.
- [ ] Detect `SendInput` partial failure (`GetLastError`) and return an error
      rather than assuming the click landed.

### `TakeoverWatcher` — `WH_MOUSE_LL` / `WH_KEYBOARD_LL`

- [ ] Install **`WH_MOUSE_LL`** and **`WH_KEYBOARD_LL`** low-level hooks on a
      dedicated message-loop thread. Detect `> 40 px` physical displacement
      and double-tap `Esc` within the 100 ms budget.
- [ ] Low-level hook callbacks **must not block**: `WH_*_LL` hooks run on the
      installing thread and Windows removes hooks that take too long. Keep the
      callback to timestamp + ring-buffer append, and signal the abort through
      a channel/event to the episode loop.
- [ ] Suppress synthetic input using the `record_synthetic_pointer` ring
      (compare incoming positions against recently injected ones); a hook that
      cannot distinguish synthetic from physical input is a failed takeover
      guarantee.
- [ ] `start()`/`stop()` must unhook cleanly (`UnhookWindowsHookEx`) and join
      the message-loop thread; leaked hooks are a crash on the next run.

### `WindowControl` — `SetWindowDisplayAffinity` + `WS_EX_TRANSPARENT`

- [ ] Call **`SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE)`** on
      `pill` and `overlay` so they are excluded from DXGI/WGC capture
      (`native_capture_exclusion = true` when the call succeeds; report
      failure, e.g. on mirrored displays, and fall back to the hide/settle
      path).
- [ ] Make `overlay` click-through with **`WS_EX_TRANSPARENT`** (plus
      `WS_EX_LAYERED` / `WS_EX_NOACTIVATE`) applied **after** the window is
      shown — the Windows analogue of the Linux show-before-click-through
      invariant. Re-apply in `restore_after_capture()`.
- [ ] `pill`: `WS_EX_TOPMOST` + `WS_EX_TOOLWINDOW`, non-activating
      (`WS_EX_NOACTIVATE`), shown without stealing foreground focus.
- [ ] Prove capture exclusion with the sentinel-pixel test (0 sentinel pixels
      in uploaded PNGs).

### DPI awareness (applies to every Windows backend)

- [ ] Declare **per-monitor DPI awareness v2** (`SetProcessDpiAwarenessContext`
      with `DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2`) **before creating any
      window or capturing any frame** — the setting is process-wide and
      irreversible once a window exists.
- [ ] Use `normalized_to_logical` for injection and `normalized_to_physical`
      for capture consistently; verify the shared coordinate tests on a 150%
      scaled display and on an offset secondary monitor.

### Windows acceptance gate

- [ ] `cargo check -p hello-core --tests` + all `platform/mod.rs` coordinate
      tests pass; DXGI/WGC + `SendInput` + `WH_*_LL` integration test on a real
      Windows machine (VM acceptable): 12/12 click-grid hits, mean pixel error
      `<= 3 px`, takeover abort `< 100 ms`, 0 sentinel pixels, no leaked hooks
      after `stop()`.
- [ ] Per-monitor DPI v2 verified on a 150% display with a second monitor at
      a non-zero origin.

---

## Sequencing

1. Land the macOS and Windows backends as compile-time stubs behind the
   existing traits first (matching the current `macos/` and `windows/`
   placeholders), so `cargo check --all-targets` is green on all three
   platforms before any FFI is written.
2. Implement one trait at a time (`ScreenCapture` → `InputActuator` →
   `TakeoverWatcher` → `WindowControl`), running the shared coordinate and
   ring-buffer contract tests after each.
3. Only then run the platform acceptance gates above and record real numbers
   (pixel error, abort latency, sample sizes) in `DECISIONS.md` / `STATUS.md`.
   A backend is not "done" on a clean build — it is done when its acceptance
   gate passes on real hardware.