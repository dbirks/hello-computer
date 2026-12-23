# r-wayland — GNOME Wayland control stack in Rust (research, 2026-12-23)

ANSWER (5 lines):
1. All 9 crates exist and are current: ashpd 0.14.3, reis 0.7.1, pipewire 0.10.1, gtk4 0.11.5, gtk4-layer-shell 0.9.0, x11rb 0.14.0, xcap 0.11.0, evdev 0.13.2, lamco_portal 0.6.2. Only pipewire, gtk4, gtk4-layer-shell, xcap need C system libs at build time.
2. Headless GNOME in Docker works: `gnome-shell --headless --virtual-monitor WxH` (or `mutter --headless …`) gives a full compositor with output `Meta-0`; xdg-desktop-portal-gnome serves ScreenCast/RemoteDesktop portals on top. The portal consent dialog is the CI blocker — bypass via Mutter's direct D-Bus (`org.gnome.Mutter.ScreenCast` / `org.gnome.Mutter.RemoteDesktop`, no dialog, any same-user caller), a custom portal backend, or a ydotool auto-clicker.
3. ashpd supports one combined session: `RemoteDesktop::create_session()` then `Screencast::select_sources()` on the *same* session, then `RemoteDesktop::start()`; persist via `PersistMode` + `set_restore_token()`. Input: `connect_to_eis()` → `OwnedFd` → `UnixStream::from(fd)` → `reis::ei::Context::new(stream)` (real example: reis `examples/type-text.rs`).
4. Current GNOME is 51 "A Coruña" (released 2026-09-16; mutter 51.2 latest). Minimal extension = `metadata.json` + `extension.js` (ESM, `extends Extension`, `enable()`/`disable()`); overlay actor goes in `Main.layoutManager.uiGroup` with `reactive: false` for click-through.
5. GlobalShortcuts portal: YES on current GNOME — `org.freedesktop.impl.portal.GlobalShortcuts` is in xdg-desktop-portal-gnome's interface list, with fixes through 51.rc.

All crate versions from the crates.io API (`https://crates.io/api/v1/crates/<name>`, fetched 2026-12-23) — VERIFIED.

## 1. Crate versions, maintenance, system libraries

| Crate | Ver (updated) | Maintenance | Build-time system libs | Runtime needs |
|---|---|---|---|---|
| ashpd | 0.14.3 (2026-11-21) | Active; bilelmoussaoui; 26.5M dl | None — pure Rust over zbus ("Rust & zbus wrapper of the XDG portals DBus interfaces", README) | D-Bus session/system bus + xdg-desktop-portal |
| reis | 0.7.1 (2026-07-30) | Active but small: ids1024, 40★, last push 2026-08-19; README: "API is subject to change" | None — pure Rust (rustix; calloop/tokio/async-io optional) | An EIS socket (portal `ConnectToEIS` or a libeis server) |
| pipewire | 0.10.1 (2026-08-19) | Official pipewire-rs (freedesktop); README: "work-in-progress. Expect frequent breakage" | PipeWire 0.3 development files + Clang (bindgen); Rust ≥ 1.80 (README, gitlab.freedesktop.org/pipewire/pipewire-rs) | libpipewire-0.3 + a PipeWire daemon |
| gtk4 | 0.11.5 (2026-09-20) | Active; gtk-rs team | System `gtk4` ≥ 4.0.0 via system-deps/pkg-config (gtk4/sys/Cargo.toml + build.rs in gtk-rs/gtk4-rs); feature flags `v4_2`…`v4_26` | GTK 4 runtime |
| gtk4-layer-shell | 0.9.0 (2026-11-21) | Bindings repo badge: "passively-maintained (as of 2023-04-12)"; auto-generated from .gir; upstream C lib is wmww/gtk4-layer-shell (README) | C lib `gtk4-layer-shell-0` ≥ 1 (optionally 1.3) via system-deps (gtk4-layer-shell-sys/Cargo.toml) | wlroots-family compositor only (Mutter does not implement wlr-layer-shell — handoff premise, not re-verified here) |
| x11rb | 0.14.0 (2026-07-16) | Mature; psychon; 115M dl | None — generated xcb code is bundled (README) | libxcb ≥ 1.12 at runtime for `XCBConnection` (README) |
| xcap | 0.11.0 (2026-12-22) | Active; nashaofu | `apt-get install pkg-config libclang-dev libxcb1-dev libxrandr-dev libdbus-1-dev libpipewire-0.3-dev libwayland-dev` (README "Linux System Requirements") | X11 capture works; Linux Wayland screen capture marked ⛔ "not fully supported"; GNOME/KDE Wayland recording "uses the compositor API directly" (README) |
| evdev | 0.13.2 (2025-09-15) | Stable/minimal; cmr; 3.1M dl | None — "a re-implementation of libevdev in rust" (README) | `/dev/input/event*` read access (input group) |
| lamco_portal | 0.6.2 (2026-12-16) | Active; Lamco Development LLC (lamco-admin/lamco-wayland); small adoption (5.7k dl); part of lamco-wayland 0.15.x line | None for lamco-portal itself (deps: ashpd 0.14, zbus 6, tokio — crates/lamco-portal/Cargo.toml); sibling lamco-pipewire needs libpipewire ≥ 0.3.62 (README) | xdg-desktop-portal; MSRV Rust 1.89 (README) |

URLs: crates.io API per crate; github.com/bilelmoussaoui/ashpd; github.com/ids1024/reis; gitlab.freedesktop.org/pipewire/pipewire-rs (README, `main` branch); github.com/gtk-rs/gtk4-rs; github.com/pentamassiv/gtk4-layer-shell-gir; github.com/psychon/x11rb; github.com/nashaofu/xcap; github.com/cmr/evdev; github.com/lamco-admin/lamco-wayland — all VERIFIED (fetched).

## 2. Headless GNOME + portals in Docker/CI

Works. Evidence:
- `gnome-shell --headless --virtual-monitor 1920x1080` "runs a full compositor whose output can be captured through `org.gnome.Mutter.ScreenCast` and PipeWire, and whose settings and extensions can be driven over D-Bus"; the repo's images are CI bases for extension testing (github.com/jkitching/x11docker-gnome README) — VERIFIED.
- opendyv lab: "GNOME Shell 51 (Mutter) with `--headless --virtual-monitor 3840x2160`, output `Meta-0` at a temporary scale of 1.25, logical 3072x1728", in an Ubuntu 26.10 image (ottoops.com/opendyv/validation-lab.html) — VERIFIED.
- Base images: `ghcr.io/jkitching/gnome-shell-51`, built from `quay.io/fedora/fedora:45` (Fedora 45 = GNOME 51); "GNOME 49 removed the X11 session upstream, and 50+ is Wayland-only everywhere" (x11docker-gnome README) — VERIFIED. opendyv uses a custom `lab/Containerfile.gnome` on Ubuntu 26.10 (validation-lab page) — VERIFIED.
- `mutter --headless --unsafe-mode` was used with mutter 51.1 in rustdesk's Wayland fix PR (github.com/rustdesk/rustdesk/pull/17295) — UNVERIFIED (search snippet only; PR not opened). `--unsafe-mode` itself NOT FOUND in mutter source search.
- xdg-desktop-portal-gnome must run alongside xdg-desktop-portal to expose the portal interfaces (commit message, github.com/p120ph37/mechatron commit d143773) — UNVERIFIED (snippet). niri discussion #3085 reports the ScreenCast portal interface only appears when mutter is running (github.com/niri-wm/niri discussions/3085) — UNVERIFIED (snippet).

Dialog auto-approval options for CI (xdg-desktop-portal-gnome asks consent every session "because the client asks the portal not to remember the choice" — opendyv ADR 0010, VERIFIED):
1. **Direct Mutter D-Bus (recommended for CI)**: `gdbus call --session --dest org.gnome.Mutter.ScreenCast --object-path /org/gnome/Mutter/ScreenCast --method org.gnome.Mutter.ScreenCast.CreateSession "{}"` and `… --dest org.gnome.Mutter.RemoteDesktop --method org.gnome.Mutter.RemoteDesktop.CreateSession` — "verified on GNOME 50.1 … not portal-gated … screencast.py records without a consent dialog" (github.com/tristanmuzzu/deskwright SECURITY.md) — VERIFIED. opendyv ADR: Mutter's APIs "answer any caller on the session bus" — VERIFIED. mutter's own headless input tests use this route (mail.gnome.org/archives/commits-list/2021-April/msg07732.html) — UNVERIFIED (snippet).
2. **Custom dialog-less portal backend**: opendyv ships `gnome/portal.js` owning `org.freedesktop.impl.portal.desktop.opendyvlab`, implementing ScreenCast + RemoteDesktop without dialogs, selected via `XDG_DESKTOP_PORTAL_DIR` + a `gnome-portals.conf` (github.com/OttoOps/opendyv docs/adr/0010-gnome-lab-portal-and-ci.md) — VERIFIED.
3. **Auto-click the dialog**: deskflow/accept-portal-dialog drives ydotool to press Enter/Tab on GNOME portal dialogs (github.com/deskflow/accept-portal-dialog README) — VERIFIED.
4. **PersistMode + restore token**: persist consent after the first dialog via `set_persist_mode`/`set_restore_token` (API VERIFIED in ashpd source; "restored sessions skip the dialog" is spec behavior, NOT VERIFIED here — spec page not opened).
5. Built-in auto-approve env var/flag in xdg-desktop-portal-gnome: NOT FOUND. Queries tried: "xdg-desktop-portal-gnome auto approve screencast dialog CI headless environment variable workaround" (exa rate-limited; brave/ddg providers unconfigured).

## 3. ashpd: combined ScreenCast + RemoteDesktop, restore tokens, reis EIS

Combined session (ashpd module docs, github.com/bilelmoussaoui/ashpd blob/main/client/src/desktop/remote_desktop.rs) — VERIFIED: create the session with `RemoteDesktop::create_session()`, then call `Screencast::select_sources()` **on the same session**, then `RemoteDesktop::start()`; the `SelectedDevices` response exposes both `devices()` and `streams()`:

```rust
let remote_desktop = RemoteDesktop::new().await?;
let screencast = Screencast::new().await?;
let session = remote_desktop.create_session(Default::default()).await?;
remote_desktop.select_devices(&session, SelectDevicesOptions::default()
    .set_devices(DeviceType::KEYBOARD | DeviceType::POINTER)).await?;
screencast.select_sources(&session, SelectSourcesOptions::default()
    .set_cursor_mode(CursorMode::METADATA)
    .set_sources(SourceType::MONITOR | SourceType::WINDOW)
    .set_persist_mode(PersistMode::ExplicitlyRevoked)
    .set_restore_token(saved_token)).await?;   // token from a previous run
let response = remote_desktop.start(&session, None, Default::default()).await?.response()?;
// response.devices(), response.streams(), response.restore_token() — persist it
```

- `PersistMode` (ashpd 0.14, client/src/desktop/mod.rs): `DoNot` (default), `Application`, `ExplicitlyRevoked` — VERIFIED. (Note: not the older ExplicitRestore/RestoreAnonymous names.)
- Restore tokens: `SelectSourcesOptions::set_restore_token()` / `Streams::restore_token()`; `SelectDevicesOptions::set_restore_token()` / `SelectedDevices::restore_token()` (client/src/desktop/screencast.rs, remote_desktop.rs) — VERIFIED.
- Screen-cast-only stream FD: `Screencast::open_pipe_wire_remote(&session, OpenPipeWireRemoteOptions::default()) -> OwnedFd` — VERIFIED. Example: client/examples/screen_cast_pw.rs (same repo).
- Input via EIS: `RemoteDesktop::connect_to_eis(&session, ConnectToEISOptions::default()) -> OwnedFd` (versioned call, portal v2) — VERIFIED.
- reis side, real example github.com/ids1024/reis blob/master/examples/type-text.rs — VERIFIED: `let stream = UnixStream::from(fd); ei::Context::new(stream).unwrap();` then calloop `Generic` source on the context; EI handshake (`handshake_version(1)`, `ContextType::Sender`, interfaces `ei_callback/ei_connection/ei_seat/ei_device/ei_pingpong/ei_keyboard`); on `ei::Event::Device` Done: `device.start_emulating(sequence, last_serial)`, `keyboard.key(keycode - 8, KeyState::Press/Released)`, `device.frame(last_serial, 1)`, `device.stop_emulating(last_serial)`. Caveat: the example pins ashpd 0.13 dev-dep and uses `BitFlags::from(DeviceType::Keyboard)`; ashpd 0.14 uses `DeviceType::KEYBOARD` bitflags const (VERIFIED in source).
- Alternative input path without EIS: `RemoteDesktop::notify_keyboard_keycode(&session, keycode, KeyState::Pressed, …)` etc. — VERIFIED (module example).

## 4. GNOME version + minimal extension shape

- GNOME 51 "A Coruña", released September 16, 2026 (release.gnome.org/51) — VERIFIED. mutter 51.2 is latest (`LATEST-IS-51.2`, download.gnome.org/sources/mutter/51/) — VERIFIED. xdg-desktop-portal-gnome 51.0 is current (NEWS file, github.com/GNOME/xdg-desktop-portal-gnome) — VERIFIED.
- Minimal extension (gjs.guide/extensions/overview/anatomy.html) — VERIFIED: two required files, `metadata.json` + `extension.js`, installed to `~/.local/share/gnome-shell/extensions/<uuid>/`. Minimal metadata: `{"uuid": "…", "name": "…", "description": "…", "shell-version": ["51"], "url": "…"}`. `shell-version` is major-only since GNOME 40. `extension.js` (ESM since GNOME 45): `import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js'; export default class X extends Extension { enable() {} disable() {} }`.
- Always-on-top overlay: `Main.layoutManager.uiGroup` sits above `global.window_group` on `global.stage`; "To insert actors at the top of uiGroup, we use addTopChrome() or add the actor directly using uiGroup.add_child()" (gnome-shell js/ui/layout.js, github.com/GNOME/gnome-shell) — VERIFIED.
- Click-through: overlay actor with `reactive: false` "so it never steals input" (github.com/fdicostanzo/mouse-tickler docs/design/02-gnome-integration.md, written against GNOME Shell 50.1) — VERIFIED. Older confirmation: clutter-list 2013 thread on passing clicks through the stage (lists.gnome.org/archives/clutter-list/2013-November/msg00018.html) — UNVERIFIED (snippet).
- Headless extension testing: `gnome-shell --headless --virtual-monitor WxH` and `gnome-shell-test-tool --headless --extension <zip> <script.js>` (mouse-tickler doc §5) — VERIFIED.

## 5. GlobalShortcuts portal

Works on current GNOME. `org.freedesktop.impl.portal.GlobalShortcuts` is listed in xdg-desktop-portal-gnome's `data/meson.build` portal interfaces (github.com/GNOME/xdg-desktop-portal-gnome blob/main/data/meson.build) — VERIFIED. NEWS: "Changes in 51.rc — Various fixed to the Global Shortcuts portal" (same repo NEWS) — VERIFIED. Implementation landed via gitlab.gnome.org/GNOME/xdg-desktop-portal-gnome merge_requests/208 (Jan 2025, relies on gnome-shell Grab/UngrabAccelerator + mutter!3680) — UNVERIFIED (snippet). GNOME Discourse #189 (Feb 2025): "the GNOME desktop portal now supports the Global Shortcuts interface. Applications can register desktop-wide shortcuts, and users can edit and revoke them through the system settings" (discourse.gnome.org/t/189-global-shortcuts/27375) — UNVERIFIED (snippet). Conclusion: available and actively fixed through GNOME 51; ashpd-side support not checked (NOT FOUND — did not search ashpd for a global_shortcuts module).

## Gaps / follow-ups

- "Restored portal session skips the dialog" claim needs the xdg-desktop-portal spec page (doc-org.freedesktop.portal.ScreenCast.html) before we rely on it for unattended reruns.
- `mutter --unsafe-mode` semantics unconfirmed in source; treat as rustdesk-specific workaround.
- exa search rate-limited late in the run; brave/ddg providers unconfigured — some secondary claims left UNVERIFIED rather than chased.
