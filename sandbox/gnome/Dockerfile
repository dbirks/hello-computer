# syntax=docker/dockerfile:1
# Two images from one file, built by scripts/gnome.sh:
#
#   hello-gnome:dev        runtime: headless GNOME 51 (Fedora 45) desktop
#                          sandbox. No Rust toolchain inside.
#   hello-gnome-build:dev  builder: the runtime base plus a Rust toolchain
#                          (rustup, pinned by rust-toolchain.toml) and the
#                          -devel libraries os-backend's wayland feature
#                          needs (gtk4-devel, pipewire-devel, clang, gcc).
#
# The builder keeps cargo's registry and target dir in the named volume
# `hello-gnome-target` (mounted at /var/lib/hello-gnome) so repeated builds
# never grow the image layers.

# ---------------------------------------------------------------- runtime --
FROM quay.io/fedora/fedora:45 AS runtime

# Weak dependencies are off: they would pull the tour, extra games and the
# rest of the desktop into an image meant for CI. Slimming further was
# tried and does not work: Fedora 45's gnome-shell interlocks the whole
# tree (it requires gdm, both webkit stacks, evolution-data-server,
# libgweather and NetworkManager-libnm), and removing the packages that
# look like orphans cascades into gnome-shell itself — `dnf remove
# webkit2gtk4.1` alone takes out 144 packages. Every remaining package
# has a dependent, so this is the minimal install.
RUN dnf -y --setopt=install_weak_deps=False install \
        gnome-shell \
        mutter \
        xdg-desktop-portal \
        xdg-desktop-portal-gnome \
        pipewire \
        wireplumber \
        dbus-daemon \
        dconf \
        gtk4 \
        gjs \
        python3 \
        python3-gobject \
        mesa-dri-drivers \
        mesa-libGL \
        adwaita-icon-theme \
        google-noto-sans-fonts \
    && dnf clean all \
    && rm -rf /var/cache/dnf /var/log/dnf*

# The sandbox command runs as this normal user, never as root.
RUN useradd --create-home --uid 1000 --shell /bin/bash agent

COPY sandbox/gnome/entrypoint.sh /usr/local/bin/hello-entrypoint
COPY sandbox/gnome/hello-shot /usr/local/bin/hello-shot
COPY sandbox/gnome/hello-shot-app /usr/local/bin/hello-shot-app
COPY sandbox/gnome/close-overview.py /usr/local/bin/hello-close-overview
COPY sandbox/gnome/set-scale.py /usr/local/bin/hello-set-scale
COPY sandbox/gnome/frame-check.py /usr/local/bin/hello-frame-check
COPY sandbox/gnome/ring-check.py /usr/local/bin/hello-ring-check
COPY sandbox/gnome/socket-probe.py /usr/local/bin/hello-socket-probe
COPY sandbox/gnome/screenshot-trusted.py /usr/local/bin/hello-screenshot-trusted
COPY sandbox/gnome/check-extension.sh /usr/local/bin/hello-check-extension
COPY sandbox/gnome/check-parity.sh /usr/local/bin/hello-check-parity
COPY sandbox/gnome/check-paste.sh /usr/local/bin/hello-check-paste
COPY sandbox/gnome/wait-ready.py /usr/local/bin/hello-wait-ready
COPY sandbox/gnome/target.js /opt/hello/target.js

RUN chmod 755 /usr/local/bin/hello-entrypoint /usr/local/bin/hello-shot \
        /usr/local/bin/hello-shot-app /usr/local/bin/hello-close-overview \
        /usr/local/bin/hello-set-scale /usr/local/bin/hello-frame-check \
        /usr/local/bin/hello-ring-check /usr/local/bin/hello-socket-probe \
        /usr/local/bin/hello-screenshot-trusted /usr/local/bin/hello-check-extension \
        /usr/local/bin/hello-check-parity /usr/local/bin/hello-check-paste \
        /usr/local/bin/hello-wait-ready \
    && mkdir -p /var/log/hello \
    && chown -R agent:agent /opt/hello /var/log/hello

# Mutter renders through Mesa; inside a container there is no GPU node, so
# force the software rasteriser instead of failing to open a render node.
ENV LIBGL_ALWAYS_SOFTWARE=1 \
    GALLIUM_DRIVER=llvmpipe \
    MESA_LOADER_DRIVER_OVERRIDE=llvmpipe

# The entrypoint starts as root so it can set up buses and the runtime
# directory, then drops to this user with runuser for everything else.
WORKDIR /opt/hello
ENTRYPOINT ["/usr/local/bin/hello-entrypoint"]

# ---------------------------------------------------------------- builder --
FROM quay.io/fedora/fedora:45 AS builder

# gtk4-devel and pipewire-devel are what the gtk4 and pipewire crates'
# build scripts need (system-deps/pkg-config + bindgen). clang is bindgen's
# backend.
RUN dnf -y --setopt=install_weak_deps=False install \
        gcc \
        gcc-c++ \
        clang \
        make \
        pkgconf-pkg-config \
        gtk4-devel \
        pipewire-devel \
        glib2-devel \
        openssl-devel \
        curl \
        tar \
        gzip \
        findutils \
        grep \
        diffutils \
        patch \
    && dnf clean all \
    && rm -rf /var/cache/dnf /var/log/dnf*

# rustup and everything cargo writes live under /var/lib/hello-gnome, which
# is a declared volume: the image itself stays small and the cache survives
# container removal.
ENV RUSTUP_HOME=/var/lib/hello-gnome/rustup \
    CARGO_HOME=/var/lib/hello-gnome/cargo \
    CARGO_TARGET_DIR=/var/lib/hello-gnome/target \
    PATH=/var/lib/hello-gnome/cargo/bin:${PATH}

RUN curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs \
        | sh -s -- -y --no-modify-path --profile minimal --default-toolchain none \
    && mkdir -p "$CARGO_HOME" "$CARGO_TARGET_DIR"

# rustup reads this file and installs exactly the pinned toolchain
# (1.100.1 with rustfmt and clippy), same as on the host.
COPY rust-toolchain.toml /opt/rust-toolchain.toml
RUN cd /opt && rustup show

VOLUME /var/lib/hello-gnome
WORKDIR /work
