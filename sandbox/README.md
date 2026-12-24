# Hello sandbox

Build the image and start the desktop container:

```sh
scripts/build-image.sh        # static agent + bench into sandbox/bin/, then the image
./scripts/sandbox.sh up
```

`build-image.sh` runs `just sandbox-bins` first, because `sandbox/bin/` is
empty in a fresh checkout and the image copies whatever is in it. Running
`./scripts/sandbox.sh build` on its own builds the same image but leaves
`/opt/hello/bin` empty.

Watch the display at <http://localhost:6080>. The mock control endpoint is
<http://127.0.0.1:8081/__health>; both ports are bound to loopback. VNC is
view-only by default. Set `VNC_INPUT=1` only when input is wanted.

Give the agent a goal inside the container, with your model settings in the
environment (`PLANNER_BASE_URL`, `PLANNER_API_KEY`):

```sh
./scripts/sandbox.sh do agent run "Go to localhost:8080/music and play Velvet Static"
```

`do` acts in the desktop that `up` started, so you can watch it. `run` starts a
fresh desktop of its own, with `./runs` mounted at `/runs`, and removes it
afterwards. Both pass on `PLANNER_*`, `VALEN_*`, `VOICE_*` and `DECIDER_KIND`
from your shell.

The container contains Xvfb on `:99`, Openbox, Chromium, the mock sites on
`:8080`/`:8081`, x11vnc and noVNC. Mock files live in `/opt/hello/mocks` and
`bench`/`agent` binaries in `/opt/hello/bin`; executables placed in
`sandbox/bin/` are copied there at build time. `SCALE=2` selects a 2560x1600
HiDPI display.

Use `./scripts/sandbox.sh shot <file.png>` for a display screenshot, and
`./scripts/sandbox.sh down` to stop it.

A separate headless GNOME container runs the Wayland backend and the shell
extension. See [gnome/README.md](gnome/README.md) and
`scripts/check_wayland_parity.sh`.