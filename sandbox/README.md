# Hello sandbox

Build and start the desktop container:

```sh
./scripts/sandbox.sh build
./scripts/sandbox.sh up
```

Watch the display at <http://localhost:6080>. The mock control endpoint is
<http://127.0.0.1:8081/__health>; both ports are bound to loopback. VNC is
view-only by default. Set `VNC_INPUT=1` only when input is wanted.

The container contains Xvfb on `:99`, Openbox, Chromium, the mock sites on
`:8080`/`:8081`, x11vnc and noVNC. Mock files live in `/opt/hello/mocks` and
`bench`/`agent` binaries in `/opt/hello/bin`; executables placed in
`sandbox/bin/` are copied there at build time. `SCALE=2` selects a 2560x1600
HiDPI display.

Use `./scripts/sandbox.sh run <cmd...>` for a one-shot run (with `./runs`
mounted at `/runs`), `./scripts/sandbox.sh shot <file.png>` for a display
screenshot, and `./scripts/sandbox.sh down` to stop it.
