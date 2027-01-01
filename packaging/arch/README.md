# Arch Linux Packaging (`hello-computer-git`)

This directory contains an ArchWiki-compliant VCS `PKGBUILD` for building and installing `hello-computer` from `main` on Arch Linux (following the [ArchWiki Rust package guidelines](https://wiki.archlinux.org/title/Rust_package_guidelines) and [VCS package guidelines](https://wiki.archlinux.org/title/VCS_package_guidelines)).

## Quick Install on Arch Linux + GNOME

### 1. Install `computer-use-linux` (and GNOME window targeting) with `yay`
`computer-use-linux` and its GNOME Shell extension are already available on the AUR:

```bash
yay -S computer-use-linux-bin gnome-shell-extension-computer-use-linux
```
*(Use `computer-use-linux` instead of `computer-use-linux-bin` if you prefer building it from source.)*

Then enable GNOME accessibility:
```bash
computer-use-linux setup
```
*(Log out and back in once if GNOME Shell needs to load the newly installed window-targeting extension.)*

### 2. Build & install `hello-computer-git` from this repo

**With `makepkg` (recommended — all build/runtime dependencies are in Arch's official `extra` repo):**
```bash
git clone https://github.com/dbirks/hello-computer.git
cd hello-computer/packaging/arch
makepkg -si
```

**Or build with `makepkg` and install via `yay`:**
```bash
cd hello-computer/packaging/arch
makepkg -s
yay -U hello-computer-git-*.pkg.tar.zst
```

*(If you use `paru` instead of `yay`, `paru -Bi packaging/arch` builds and installs a local PKGBUILD directly in one step.)*

> **Note on `rust` vs `rustup`:** `Cargo.toml` sets `rust-version = "1.100.1"`. If Arch's `extra/rust` package on your mirror is slightly behind `1.100.1`, either install `rustup` (`sudo pacman -S rustup && rustup default stable`) or pass `--ignore-rust-version` to `cargo build` / `cargo test` in the `PKGBUILD`.

> **Optional `gtk4-layer-shell` (for Hyprland / Sway / wlroots):** GNOME Mutter does not support `wlr-layer-shell`, so the default `PKGBUILD` builds with default features (`gui`, `audio`). If you run a wlroots compositor and want native layer-shell overlay positioning, add `'gtk4-layer-shell'` to `depends` and pass `--all-features` to `cargo build` / `cargo test`.

### 3. Configure & run

```bash
mkdir -p ~/.config/hello-computer
cp /usr/share/doc/hello-computer-git/config.example.toml ~/.config/hello-computer/config.toml

export HELLO_COMPUTER_WS_URL="wss://<your-endpoint-host>/v1/realtime?model=minicpm-o-5-5&mode=omni"
export MINICPM_API_KEY="<your-api-key>"

# Sanity checks
hello-computer --doctor
hello-computer --probe-endpoint
hello-computer --demo-pill

# Run the companion
hello-computer --config ~/.config/hello-computer/config.toml
```

Bind a Wayland-safe global kill switch in **GNOME Settings → Keyboard → View and Customize Shortcuts → Custom Shortcuts**:
- **Name:** `Stop hello-computer`
- **Command:** `hello-computer abort`
- **Shortcut:** `Super+Escape`

## Updating Later

- **From this local checkout:**
  ```bash
  cd hello-computer/packaging/arch
  makepkg -si --clean
  ```
- **If published to the AUR (`hello-computer-git`):**
  Generate `.SRCINFO` with `makepkg --printsrcinfo > .SRCINFO` before pushing to the AUR git remote. After that, install with `yay -S hello-computer-git` and pull new commits with:
  ```bash
  yay -Syu --devel
  ```

## Packaging Notes (ArchWiki Best Practices Applied)

- **`prepare()` offline fetch:** Runs `cargo fetch --locked --target "$(rustc --print host-tuple)"` with `RUSTUP_TOOLCHAIN=stable` so `build()` and `check()` run strictly offline (`--frozen`).
- **`CARGO_TARGET_DIR=target`:** Keeps build artifacts isolated inside `$srcdir` regardless of the user's shell environment.
- **`options=('!lto')`:** Avoids GCC `-flto=auto` linker conflicts in `/etc/makepkg.conf` with the `ring` crate's C/assembly objects.
- **Dynamic VCS `pkgver()`:** Uses `git describe` when `v*` tags exist, falling back to `<Cargo.toml version>.r<rev-count>.g<short-sha>` so `pacman` sees strictly monotonic upgrades.
- **`check()`:** Runs `cargo test --frozen --release` (zero network, zero host desktop input) reusing the `build()` release artifacts so tmpfs `/tmp` builds don't double-compile.
