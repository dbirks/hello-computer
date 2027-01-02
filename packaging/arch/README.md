# hello-computer v3 — Arch Linux packaging

AUR-style `hello-computer-git` package for the Rust + Tauri v2 desktop
assistant (SkyCUA-27B motor cortex + optional MiniCPM-o 5.5 voice/vision
foreground).

## Runtime dependencies

```sh
sudo pacman -S webkit2gtk-4.1 gtk3 librsvg alsa-lib xdotool
```

## Build & install

```sh
cd packaging/arch
makepkg -si
```

This builds `ui/` with `pnpm`, then `crates/hello-core` and `src-tauri`
with `cargo`, and installs:

- `hello-computer-desktop` — the Tauri v2 shell (`pill`, `overlay`, `debug`)
- `hello_cli` — the headless core runner, when the crate ships a binary
- `/usr/share/doc/hello-computer-git/config.example.toml` and the `LICENSE`

`makedepends` (`git`, `cargo`, `nodejs`, `pnpm`) are pulled in by `makepkg`.

## X11 vs Wayland

- **X11 (recommended for full fidelity):** capture via `x11rb` (XSHM /
  `GetImage`), input via XTest, takeover polling every 15 ms. Human
  takeover (physical mouse move `> 40 px` or double-tap `Esc`) aborts an
  episode in `< 100 ms`. `xdotool` is only a last-resort fallback.
- **Wayland:** capture and input go through XDG Desktop Portals
  (`ashpd` ScreenCast / RemoteDesktop) and require one-time user consent;
  the restore token is persisted so later runs re-acquire without
  re-prompting. Compositors such as GNOME Mutter may restrict fullscreen
  overlays and global takeover hooks — degraded capabilities are reported
  in the `debug` window, not silently assumed. Wayland sessions are never
  routed through XWayland.

## Configuration

Copy the example and edit it (never commit secrets or private URLs):

```sh
mkdir -p ~/.config/hello-computer
cp /usr/share/doc/hello-computer-git/config.example.toml \
   ~/.config/hello-computer/config.toml
```

User config lives at `~/.config/hello-computer/config.toml`
(overridable via `HELLO_COMPUTER_CONFIG`). Point it at your own local
model servers, e.g. a SkyCUA server exposing `GET /readyz` and
`POST /v1/cua/act`, and a MiniCPM-o 5.5 `WS /v1/realtime` endpoint.

## Environment variables

Secrets and endpoint overrides belong in the environment, not in git:

| Variable | Purpose |
| --- | --- |
| `SKYCUA_URL` | Overrides `[skycua] base_url` |
| `MINICPM_WS_URL` | Overrides `[voice] minicpm_ws_url` |
| `LLMC_API_KEY` | Bearer key for STT / MiniCPM-o (`stt_api_key_env`, `minicpm_api_key_env`) |
| `SKYCUA_API_KEY` | Bearer key for SkyCUA (`[skycua] api_key_env`) |
| `HELLO_COMPUTER_CONFIG` | Alternative config file path |

Example:

```sh
export SKYCUA_URL=http://127.0.0.1:18000
export MINICPM_WS_URL='ws://127.0.0.1:18001/v1/realtime?model=minicpm-o-5-5&mode=omni'
export LLMC_API_KEY='...'
hello-computer-desktop
```