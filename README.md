# hello-computer

A lightweight Rust Linux desktop companion powered by a self-hosted **MiniCPM-o 5.5** full-duplex model (`/v1/realtime`, `fc_duplex: true`) and **`computer-use-linux`** (stdio MCP actuator + AT-SPI + click-ripple indicator).

- **Always-on duplex listening & 1 fps screen watching**, with text-only replies by default (`generate_audio: false`) in a compact top-center GTK4 floating pill — plus a runtime toggle for spoken audio (`24 kHz PCM`).
- **AT-SPI-first actuation** via `computer-use-linux mcp`, with an optional `Grounder` fallback (`grounder.enabled = false` initially) for `<canvas>` and unlabelled UI.
- **Local deterministic safety gates** and a **headless Docker desktop testbench** for reproducible evaluation and hill-climbing.

## Install on Arch Linux (GNOME)

A VCS `PKGBUILD` (`hello-computer-git`) lives in [packaging/arch/](packaging/arch/README.md).

### 1. Install `computer-use-linux` + GNOME extension (AUR)
```bash
yay -S computer-use-linux-bin gnome-shell-extension-computer-use-linux
```
*(Or `computer-use-linux` to build from source.)*

### 2. Build & install `hello-computer-git`
```bash
git clone https://github.com/dbirks/hello-computer.git
cd hello-computer/packaging/arch
makepkg -si
```
*(Or build with `makepkg -s` and install with `yay -U hello-computer-git-*.pkg.tar.zst`.)*

### 3. Manual GNOME setup (one-time)
1. **Enable GNOME accessibility:**
   ```bash
   computer-use-linux setup
   ```
   Log out and back in once if GNOME Shell needs to load the newly installed `gnome-shell-extension-computer-use-linux` window-targeting extension, then verify with `hello-computer --doctor`.
2. **Bind the Wayland-safe global kill switch:**
   In **GNOME Settings → Keyboard → View and Customize Shortcuts → Custom Shortcuts**, add:
   - **Name:** `Stop hello-computer`
   - **Command:** `hello-computer abort`
   - **Shortcut:** `Super+Escape`
3. **Configure your MiniCPM-o 5.5 endpoint:**
   ```bash
   mkdir -p ~/.config/hello-computer
   cp /usr/share/doc/hello-computer-git/config.example.toml ~/.config/hello-computer/config.toml
   export HELLO_COMPUTER_WS_URL="wss://<your-endpoint-host>/v1/realtime?model=minicpm-o-5-5&mode=omni"
   export MINICPM_API_KEY="<your-api-key>"
   ```
4. **First-run GNOME Wayland notes:**
   - **ScreenCast portal:** On first launch (`screen_backend = "auto"`), GNOME will show a one-time screen-sharing portal dialog to share your desktop with `computer-use-linux`.
   - **Chrome / Chromium / Electron apps:** Launch with `--force-renderer-accessibility` (or set `ACCESSIBILITY_ENABLED=1`) so web/Electron UI controls appear in AT-SPI.
   - **Floating pill placement:** GNOME Mutter does not implement `wlr-layer-shell`, so the pill runs as a frameless GTK4 window (drag or set a window rule if Mutter doesn't place it top-center).
   - **Audio:** PipeWire ALSA (`pipewire-alsa`) handles 16 kHz mic and 24 kHz TTS playback; check `wpctl status` / `pavucontrol` if you want a specific input device.

### 4. Sanity checks & launch
```bash
hello-computer --doctor
hello-computer --probe-endpoint
hello-computer --demo-pill
hello-computer --config ~/.config/hello-computer/config.toml
```

See [packaging/arch/README.md](packaging/arch/README.md) for update commands (`makepkg -si --clean` / `yay -Syu --devel`) and optional `gtk4-layer-shell` notes for wlroots compositors.

## Key Documents

- [docs/SPEC.md](docs/SPEC.md) — system architecture, wire protocol, 5-tool contract, milestones, and eval design
- [docs/GOAL.md](docs/GOAL.md) — active milestone & hill-climbing plan
- [docs/safety-rules.md](docs/safety-rules.md) — destructive-action confirmation policy and required test vectors
- [AGENTS.md](AGENTS.md) — engineering, orchestration, and fair-eval rules
- [docs/adrs/](docs/adrs/README.md) — architecture decision records
- [DECISIONS.md](DECISIONS.md) — step-back reviews, second opinions, and experiment log
- [docs/RUST.md](docs/RUST.md) — Rust tooling and house rules
- [STATUS.md](STATUS.md) — verified results (with sample sizes) and known desktop gaps
- [packaging/arch/](packaging/arch/README.md) — Arch Linux `PKGBUILD` (`hello-computer-git`) and GNOME install notes

## Previous Prototype

The earlier turn-based, vision-only prototype (Mistral/Valen + custom X11/Wayland backend + GNOME extension) is preserved on branch `v1-archive`.

## License

Apache-2.0 — see [LICENSE](LICENSE).
