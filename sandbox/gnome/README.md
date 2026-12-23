# Headless GNOME sandbox (`sandbox/gnome/`)

A Fedora 45 (GNOME 51) container that runs `gnome-shell` headless on a
virtual monitor, so the Wayland backend and the GNOME Shell extension can
be tested without a display, a GPU or the host desktop.

```
scripts/gnome.sh build            # build hello-gnome:dev + hello-gnome-build:dev
scripts/gnome.sh run true         # boot the session, run a command, exit
scripts/gnome.sh shot out.png     # start the test app, capture the monitor
scripts/gnome.sh run              # keep the session up for docker exec
```

`shot` launches `target.js` by default; set `SHOT_APP=<command>` to capture
something else. `SCREEN` and `SCALE` select the virtual monitor:

```sh
SCREEN=1280x800 SCALE=1 scripts/gnome.sh shot s1.png   # 1x
SCREEN=2560x1600 SCALE=2 scripts/gnome.sh shot s2.png  # 2x, logical 1280x800
```

Mutter refuses any scale that leaves the logical desktop under about
800x480, which is why the scale-2 case uses a 2560x1600 monitor instead of
scaling 1280x800 down to a 640x400 logical desktop.

## Images

| Tag | Base | Contents |
|---|---|---|
| `hello-gnome:dev` | `quay.io/fedora/fedora:45` | gnome-shell, mutter, xdg-desktop-portal(-gnome), pipewire, wireplumber, dbus, dconf, gtk4, gjs, fonts, systemd-logind. No Rust. Weak deps are off; nothing else can be dropped because gnome-shell's dependency tree is fully interlocked (see the Dockerfile comment). |
| `hello-gnome-build:dev` | same | the above build deps plus rustup (pinned by `rust-toolchain.toml`), gtk4-devel, pipewire-devel, clang, gcc. |

The builder keeps cargo's registry and target dir in the named volume
`hello-gnome-target` (mounted at `/var/lib/hello-gnome`), so rebuilds do
not grow the image layers. `scripts/gnome.sh build` checks free disk
before and after each stage and stops below 4 GiB free.

Build the images separately when needed:

```sh
docker build -f sandbox/gnome/Dockerfile --target builder -t hello-gnome-build:dev .
docker build -f sandbox/gnome/Dockerfile --target runtime -t hello-gnome:dev .
```

## The session (`entrypoint.sh`)

Runs as root, then drops to the normal `agent` user (uid 1000). It starts,
in order:

1. a private system bus and a private session bus (the session bus config
   has no service activation directories, so nothing outside the container
   can be activated through it),
2. PipeWire and WirePlumber,
3. `systemd-logind` (GNOME Shell 48+ queries it at startup and dies when
   it is missing; the real binary runs fine once `/run/systemd` exists),
4. `gnome-shell --headless --virtual-monitor ${SCREEN:-1280x800}` with
   `--unsafe-mode` when the binary supports it (it makes
   `org.gnome.Shell.Screenshot` answer any session-bus caller; safe here
   because the bus is private),
5. the display scale: the virtual monitor has no `--scale` flag, so
   `hello-set-scale` applies the scale through
   `org.gnome.Mutter.DisplayConfig.ApplyMonitorsConfig` in temporary mode
   (the same route the opendyv lab uses). Scale 2 needs a monitor whose
   logical size stays at or above ~800x480, so pair `SCALE=2` with
   `SCREEN=2560x1600`.
6. `xdg-desktop-portal` (+ the GNOME backend).

Then it prints `gnome ready in Ns` and runs the given command as `agent`
with `HELLO_SANDBOX=1`. Settings are kiosk-style: no animations, no lock
screen, no idle blank, no welcome tour package installed. Logs are in
`/var/log/hello/`.

Environment knobs: `SCREEN` (default `1280x800`), `SCALE` (default `1`),
`HELLO_WAYLAND_DIRECT`, `HELLO_SMOKE_TEXT` and `HELLO_TARGET_DELAY_MS`
(passed through to the command; the last one is milliseconds the target
app waits before showing its window, a test knob for the window race).
The smoke example also understands `HELLO_SMOKE_HOLD_SECONDS`
(keep the backend session alive after typing, so a checker can inspect
the restored clipboard) and the backend understands
`HELLO_WAYLAND_NO_CLIPBOARD=1` (refuse untypeable text instead of
pasting it).

## Files

| File | Role |
|---|---|
| `entrypoint.sh` | the session bootstrap described above |
| `target.js` | gjs/GTK4 test app (run it with `gjs -m`: the ESM imports only parse in module mode): fullscreen window, big centred button that counts clicks, an entry; writes `{"clicks","text","last_click","ready"}` to `$HELLO_TARGET_STATE` on every change; `ready` turns true only once the window is mapped, has its final size and has drawn a frame (`HELLO_TARGET_DELAY_MS` delays the window on purpose) |
| `set-scale.py` | applies the virtual monitor scale over Mutter's DisplayConfig D-Bus |
| `hello-shot` | captures the monitor via `org.gnome.Shell.Screenshot` |
| `hello-shot-app` | starts an app (`SHOT_APP`, default the test app), waits for it, then captures; this is what `gnome.sh shot` runs |
| `close-overview.py` | installed as `hello-close-overview`: sends Escape through Mutter's RemoteDesktop input session so the overview stops covering the screen (it would swallow clicks and clutter captures) |
| `wait-ready.py` | installed as `hello-wait-ready`: waits up to 30 s for `target.js`'s `"ready": true`, then checks a capture shows the app window (bright corners) rather than the overview or the empty desktop (both dark); the checkers call it instead of a fixed sleep before clicking |
| `screenshot-trusted.py` | fallback capture that owns a session name GNOME Shell trusts (for shells without `--unsafe-mode`) |
| `frame-check.py` | reports `SIZE`, `BLANK` and (with two images) `DIFF` for captured frames |
| `ring-check.py` | verifies the extension's accent ring is centred on an expected 0-1 point of a captured frame (overlay position check) |
| `socket-probe.py` | binds `$XDG_RUNTIME_DIR/hello-computer.sock` and feeds the extension sample `action_exec` lines |
| `check-parity.sh` | in-container half of the parity check (frame size/blank, click, typed text, or the refusal of untypeable text) |
| `check-paste.sh` | in-container clipboard-paste check: a holder session puts a value on the clipboard, the smoke pastes untypeable text, and a reader session must read the holder's value back afterwards |
| `check-extension.sh` | in-container extension check: loads without errors, ring at the right place, click-through, typed+ring frame, GetActiveWindow, clean disable |

## Parity check

`scripts/check_wayland_parity.sh` runs the full gate; `--host-only` runs
just the clippy/test and grep steps. Step (a) clippy+tests the crates the
gate guards (`os-backend`, `core-engine`, `agent-types`), not the whole
workspace, so an in-progress sibling crate cannot break it. It expects
`wayland_smoke` (`crates/os-backend/examples/wayland_smoke.rs`) to follow
its real contract: `wayland_smoke <png> <x-fraction> <y-fraction> [text]`
captures one frame to `<png>`, clicks `(x, y)` and types `[text]`,
printing `FRAME_SIZE=`, `SCREEN_SIZE=`, `CLICKED=` and `TYPED_TEXT=`
lines. `HELLO_WAYLAND_DIRECT=1` selects Mutter's direct D-Bus over the
portal consent flow. The container runs the stock US layout: every
printable ASCII character (0x20 to 0x7e) is typed into the target app's
entry at scale 1 and scale 2 and compared exactly, on top of the default
`hello parity` run.

Characters the layout lacks (ü, €, 日本語, …) have no keyboard route on
this Mutter: its EIS server offers no `ei_text`, and
`NotifyKeyboardKeysym` drops keysyms the keymap has no keycode for. The
backend therefore pastes the whole string through the clipboard instead:
it saves the user's clipboard, offers the text as
`text/plain;charset=utf-8`, presses ctrl+v, answers the selection
transfer, and restores the saved clipboard afterwards. Step (c2) proves
this live at both scales with `check-paste.sh`: a holder session puts a
known value on the clipboard, the smoke types
`Grüße, naïve café — 5 € 日本語` into the entry, and a reader session
must read the holder's value back — the paste must not leave its own
text on the clipboard. With clipboard access switched off
(`HELLO_WAYLAND_NO_CLIPBOARD=1`) there is no route at all and step (c3)
asserts the old refusal end to end: the smoke run fails with
`cannot type "<char>" with this keyboard layout` (`HELLO_EXPECT_UNTYPEABLE=1`)
and the entry keeps whatever it had (nothing).

The paste runs over Mutter's own `org.gnome.Mutter.RemoteDesktop.Session`
interface (`EnableClipboard`, `SetSelection`, `SelectionTransfer`,
`SelectionWrite`, `SelectionWriteDone`, `SelectionRead`), which the
direct session uses. The portal path (`org.freedesktop.portal.Clipboard`,
requested on the RemoteDesktop session before it starts) is what a real
desktop user session gets, but the container's portal exports no
RemoteDesktop clipboard support, so that path is **not tested on a real
desktop**; only its signal-shape parsing has unit tests, and the code
says so. The parity check runs at scale 1 on 1280x800 and at scale 2 on
2560x1600 (Mutter rejects scale 2 for 1280x800: the logical desktop
would drop under ~800x480). Until the example exists the parity step
SKIPs. The extension step uses
`org.gnome.Shell.Extensions` over D-Bus directly: the `gnome-extensions`
CLI cannot talk to this headless shell at all (it makes no bus call and
reports "Failed to connect to GNOME Shell").

## Notes

- Mutter renders through Mesa; the image forces `llvmpipe` software
  rendering because the container has no GPU node.
- The headless shell opens the overview at startup and a newly mapped
  window does not close it; the overview surface covers the screen and
  would swallow emulated clicks. `hello-close-overview` sends Escape
  through Mutter's RemoteDesktop session so captures and input see the
  app window. The session object dies with the connection that created
  it, so CreateSession, Start and the key events share one connection.
- The checkers used to `sleep 1` after `hello-close-overview`, which
  could expire before the app window was mapped under load (the
  "clicks=0" flake: the saved frame showed an empty desktop). Now
  `target.js` sets `"ready": true` only once the window is mapped, has
  its final size and has drawn a frame, and `hello-wait-ready` waits
  for that flag and then proves the overview is really gone: the open
  overview and the empty desktop are dark, the fullscreen app window is
  bright, so bright frame corners mean the click has somewhere to land.
  A lost click is never retried; it fails the check.
- The extension (`gnome-extension/`) is installed by the entrypoint when
  mounted read-only at `/opt/hello-extension`; GNOME 48+ only scans
  extensions at shell startup.
- Never point this at the host display: the whole point is that the only
  Wayland client is the one in the container.
