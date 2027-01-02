# `hello-computer` v3 — Status

Blunt, evidence-backed summary of what works, what is broken or incomplete, and what has **not** been verified on a physical desktop. Full numbers and traces are in [OVERNIGHT_REPORT.md](OVERNIGHT_REPORT.md).

## 1. What Works & Is Verified

- **Clean v3 `main`:** `v1-archive` and `v2-archive` preserve prior prototypes untouched. `main` (`e632ec6`+) is a clean Rust + Tauri v2 workspace (`crates/hello-core`, `src-tauri`, `ui/`).
- **Layer 1 (`just check`):** 100% green locally and on GitHub Actions (`cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo deny --locked check`, **76/76** Rust tests, **138/138** `mocks/` JS tests, **13/13** `ui/` smoke tests, `just secrets` / `gitleaks` clean).
- **Layer 2 (Tauri v2 Desktop Shell & Glassmorphic UI):** `ui/` builds via Vite 6 + strict TypeScript; `src-tauri` compiles cleanly with `--features custom-protocol` against WebKit2GTK 4.1 on `ubuntu-latest`; all 8 Chrome UI state screenshots visually inspected.
- **Layer 3 (Headless Xvfb E2E, GHA run `53272464474`):** **3/3 consecutive runs green (21/21 scenarios, 0 flakes)** using the real `hello-computer-desktop` and `hello_cli` binaries:
  - **S1:** `12/12` hits, **`0.0 px`** mean / **`0.0 px`** max error (`0` misses)
  - **S2:** `dragCompleted: true`, `typedText: "hello skycua"`
  - **S3:** `unlockClicked: true`, `4` stalls, `native` escalation telemetry verified
  - **S4:** **`3,622` pre-hide `#FF00FF` pixels** → **`0` sentinel pixels** across 39 captures
  - **S5:** physical mouse takeover abort in **`3.48–13.19 ms`** (target `< 100 ms`)
  - **S6:** MiniCPM-o full-duplex voice delegation (`2` tool results, `0` invalid, `0.48–0.51 ms` reply, `12/12` arena hits)
  - **S7:** `mocks/mail` + `SafetyGate` (`send: confirm`, `delete: confirm`, `sudo: deny`, `mail_sent: []`)
- **Layer 4 (Live Tailscale Endpoints inside Sandboxed Docker Xvfb `HELLO_SANDBOX=1`):**
  - **Live SkyCUA-27B (`<tailscale:skycua>`, `vllm_unified`, `skycua_dual`):**
    - `probe-skycua`: ready (`71 ms`)
    - Live **S1**: **`12/12` hits**, `5.99 px` mean / `10.05 px` max error (`15` steps: `3` fast @ `1540 ms` p50, `12` native @ `8107 ms` p50)
    - Live **S2**: **`dragCompleted: true`**, **`typedText: "hello skycua"`** (`5` steps: `3` fast @ `1350 ms` p50, `2` native)
    - Live **M1** (`mocks/mail`): **`state_ok: true`** (`3` steps: `1` fast @ `358 ms`, `2` native)
  - **Live MiniCPM-o 5.5 (`<tailscale:minicpm-o>`, `openbmb_fc_duplex`):**
    - `probe-minicpm` on `request-01-af_heart.wav` & `request-02-af_bella.wav`: both `ok: true`, `tool_calls: 1`, `text_replies: 3`, `units_sent: 7`
    - Live **`run-voice-e2e` → Live SkyCUA-27B** on `mocks/mail`: **`ok: true`**, `episodes_completed: 1`, **`6/6` fast steps @ `646 ms` p50** (`837 ms` p95), opened Alex Kim's email and sent reply
- **Arch Linux Packaging:** Added `packaging/arch/hello-computer-git/PKGBUILD`, `packaging/arch/hello-computer-bin/PKGBUILD`, `packaging/arch/README.md`, and `.github/workflows/release.yml` (passed `bash -n`).

## 2. Known Gaps / Broken or Unfinished Items

- **Unlabeled pixel-only clicks bypass click-label `SafetyGate` (exposed in Live M2):** SkyCUA-27B's fast head returns raw `[x, y]` coordinates with `short_plan: null` and no element label, so clicking `"Send"` in Live M2 sent 1 message (`safety_confirm_events: 0`). Hotkeys, typed commands, and labeled clicks are gated; pixel-only clicks need optional AT-SPI / local crop OCR label lookup at `(x, y)` in v3.2.
- **Wayland backend (`platform/linux/wayland.rs`):** Portal/PipeWire capture, RemoteDesktop input, and Wayland input-region click-through are not implemented or tested on a live compositor.
- **macOS & Windows backends (`platform/macos/`, `platform/windows/`):** Compile-clean stubs only (see [docs/CROSS_PLATFORM_CHECKLIST.md](docs/CROSS_PLATFORM_CHECKLIST.md)).
- **Live microphone/speaker audio (`cpal`):** Implemented behind optional `--features audio`, not tested with physical hardware or AEC barge-in.

## 3. Not Verified on a Physical Desktop

- GNOME Wayland, KDE KWin, Hyprland, or real X11 desktop sessions with multi-monitor layouts or fractional HiDPI scaling (`1.25×` / `1.5×`).
- Physical microphone/speaker full-duplex barge-in.
- Running `makepkg -si` for `hello-computer-git` or `hello-computer-bin` on a real Arch Linux system (and verifying Ubuntu-built `-bin` ABI compatibility on rolling Arch).
