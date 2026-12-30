# 3. `computer-use-linux` Integration, Wayland Screen Capture Sharing, and Kill Switch

Status: accepted, 2026-12-30

## Context

Day-0 verification installed `agent-sh/computer-use-linux` `v0.7.79` (`computer-use-linux-x86_64-unknown-linux-gnu`, SHA-256 verified) and inspected both `computer-use-linux doctor` and `computer-use-linux mcp` (`tools/list` — 21 tools).

Two Linux Wayland constraints surfaced immediately:
1. **Double GNOME ScreenCast portal prompt risk:** On GNOME Wayland, `computer-use-linux` already acquires and persists an `xdg-desktop-portal` `RemoteDesktop`/`ScreenCast` grant (and exposes a `screenshot` MCP tool plus `reset_portal_session`). If `hello-computer`'s own 1 fps `FrameSource` opened a second independent `org.freedesktop.portal.ScreenCast` session, GNOME Wayland would prompt the user twice on startup.
2. **No unprivileged global key sniffing on GNOME Wayland:** Unprivileged Wayland clients cannot install global X11 key grabs (`XGrabKey`) or read `/dev/input` to detect bare double-`Esc` when another window has focus.

## Decision

### 1. Pin `computer-use-linux` installation & MCP tool mapping
- Pin `agent-sh/computer-use-linux` release `v0.7.79` (with SHA-256 verification) in `eval/Dockerfile` and documentation.
- Map `hello-computer`'s 5 compact MiniCPM tools onto `computer-use-linux` v0.7.79 MCP tools:
  - `act` → `get_app_state` / `get_tree_page` (AT-SPI discovery) + `click` / `perform_action` / `set_value` / `type_text` / `scroll` (or pixel `click` via optional `Grounder`).
  - `hotkey` → `press_key`.
  - `focus_window` → `list_windows` + `activate_window`.
  - `read_screen` → `focused_window` + `get_app_state` (`include_screenshot: false`, `tree_detail: "minimal"`) truncated to <= 400 chars.
  - `stop_actions` → local cancellation of queued/in-flight router work (no extra MCP call needed).

### 2. Wayland-safe Screen Capture Strategy (`capture.screen_backend`)
Support `auto | mcp | x11 | grim | mock`:
- **`x11` (used in Docker Xvfb/Openbox and native X11 sessions):** Direct `x11rb` X11 capture (zero contention with MCP calls, ~5–15 ms/frame, full-res RGB/PNG cached in RAM + resized JPEG for 1 fps MiniCPM stream).
- **`grim` (wlroots compositors: Sway, Hyprland, labwc, niri):** Spawns `grim` (no portal consent dialog).
- **`mcp` (default under `auto` on GNOME/KDE Wayland):** Calls `computer-use-linux` MCP `screenshot` (`format: "jpeg"`, `max_width: 1280`, `quality: 75`) so `hello-computer` reuses `computer-use-linux`'s single portal grant and never triggers a second GNOME screencast dialog.
- `auto` selects `x11` when `$DISPLAY` is set and `$WAYLAND_DISPLAY` is unset; `grim` on Wayland when `grim` is on `PATH` and `$XDG_CURRENT_DESKTOP` is not GNOME/KDE; and `mcp` on GNOME/KDE Wayland.

### 3. Wayland-safe 3-Layer Kill Switch
1. **Floating Pill Stop button:** Always visible on the top-center pill; one click cancels the active `CancellationToken`, drops pending MCP actions, flushes the 24 kHz TTS ring buffer, and notifies MiniCPM via `input.standalone_event`.
2. **Local UNIX domain control socket + CLI trigger (`hello-computer abort`):** `hello-computer` listens on `$XDG_RUNTIME_DIR/hello-computer.sock` (or `safety.control_socket` in config) for newline-delimited JSON commands (`{"cmd":"abort"}`, `{"cmd":"toggle_mute"}`, `{"cmd":"toggle_tts"}`). Users on GNOME Wayland, KDE, Hyprland, or Sway bind any desktop hotkey (e.g. `Super+Escape`) to `hello-computer abort` with zero extra privileges.
3. **Best-effort `xdg-desktop-portal` GlobalShortcuts (future/optional):** Leave room for optional D-Bus `GlobalShortcuts` registration without depending on it, since GNOME versions and compositors vary widely in portal support.

## Consequences

- GNOME Wayland users never face duplicate screencast permission dialogs.
- X11 / Docker sandbox runs enjoy fast, lock-free 1 fps frame capture via `x11rb` without contending with MCP tool calls.
- Global abort works reliably across GNOME Wayland, KDE, wlroots, X11, and headless Docker without root or `input` group privileges.
