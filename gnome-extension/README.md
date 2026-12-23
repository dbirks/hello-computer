# Hello Computer — GNOME Shell extension

A small companion for the `hello-computer` desktop agent (`agent serve`). It
has three jobs, all optional — the agent works fine without it:

1. **Action overlay.** Connects to `$XDG_RUNTIME_DIR/hello-computer.sock` and
   draws a ring plus a short label where the agent just acted (the ring fades
   out after 900 ms). The overlay is hidden whenever the agent is about to
   take a screenshot, so the model never sees it.
2. **Pill window pinning.** When the agent's UI window (`hello-computer-ui` /
   `io.github.dbirks.HelloComputer`) appears, it is moved above other windows,
   stuck to all workspaces, and placed top-centre under the panel. After that
   it is left alone.
3. **Active window over D-Bus.** Exports
   `io.github.dbirks.HelloComputer.Shell` at
   `/io/github/dbirks/HelloComputer/Shell` with
   `GetActiveWindow() -> (ss)` (title and WM class, empty strings when none).

Requires GNOME Shell 49–51 (Wayland-only GNOME). No build step.

## Install

```sh
./scripts/install-extension.sh
```

Then log out and back in (GNOME Shell must pick up the new code), and enable
it:

```sh
gnome-extensions enable hello-computer@dbirks.github.io
```

## Remove

```sh
gnome-extensions disable hello-computer@dbirks.github.io
rm -rf ~/.local/share/gnome-shell/extensions/hello-computer@dbirks.github.io
```

## Tests

The pure logic in `lib.js` is tested with Node (no shell needed):

```sh
node --test gnome-extension/lib.test.mjs
```
