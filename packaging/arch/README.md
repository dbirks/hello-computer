# hello-computer v3 — Arch Linux packaging

Two Arch packages for the Rust + Tauri v2 desktop assistant (SkyCUA-27B
motor cortex + optional MiniCPM-o 5.5 voice/vision foreground):

| Package | Source | Build needs |
| --- | --- | --- |
| `hello-computer-git` | `git+https://github.com/dbirks/hello-computer.git` | Rust, Node.js, pnpm (`makedepends`) |
| `hello-computer-bin` | Prebuilt GitHub Release tarball (`hello-computer-<ver>-x86_64-linux-gnu.tar.gz`) | None — runtime deps only |

Both install the same files and conflict with each other (install only one):

- `/usr/bin/hello-computer` — the Tauri v2 shell (`pill`, `overlay`, `debug`)
- `/usr/bin/hello-computer-cli` — the headless core runner (`hello_cli`)
- `/usr/share/hello-computer/config.example.toml`
- `/usr/share/applications/hello-computer.desktop`
- `/usr/share/licenses/<pkgname>/LICENSE`

## Runtime dependencies

```sh
sudo pacman -S webkit2gtk-4.1 gtk3 librsvg alsa-lib xdotool libx11 libxext
```

## Build & install: `hello-computer-git` (from source)

```sh
cd packaging/arch/hello-computer-git
makepkg -si
```

This builds `ui/` with `pnpm`, then `crates/hello-core` (`hello_cli`) and
`src-tauri` (`hello-computer-desktop`) with `cargo`, and installs the files
above. `makedepends` (`git`, `cargo`, `nodejs`, `pnpm`, plus the WebKit2GTK
headers) are pulled in by `makepkg`. `pkgver` is derived from the git history
(`r<commit-count>.<short-sha>`).

## Install: `hello-computer-bin` (prebuilt, fast)

```sh
cd packaging/arch/hello-computer-bin
makepkg -si
```

Downloads the prebuilt tarball for `pkgver` from the matching GitHub Release
(`v<pkgver>`) and unpacks it — no Rust, Node.js, or pnpm needed. When a new
tag is published, bump `pkgver` in the `PKGBUILD` and replace
`sha256sums=('SKIP')` with the `.sha256` shipped alongside the tarball in
that Release.

> **Arch ABI caveat:** `.github/workflows/release.yml` currently builds the
> release tarball on `ubuntu-latest`. On rolling Arch Linux, dynamic sonames
> (`libwebkit2gtk-4.1`, `libicu`, OpenSSL) may drift from Ubuntu LTS; prefer
> `hello-computer-git` on Arch until `release.yml` builds an Arch-native
> artifact in `archlinux:base-devel`. Neither PKGBUILD has been executed with
> `makepkg -si` on a physical Arch desktop yet (syntax-checked with `bash -n`).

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
cp /usr/share/hello-computer/config.example.toml \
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
hello-computer
```