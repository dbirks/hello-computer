#!/usr/bin/env bash
# Builds hello-computer-ui and screenshots each state inside the GNOME
# sandbox container, never on the host display.
#
# The outer part (host) builds the binaries and starts one container from
# the sandbox/gnome image. The inner part runs as the sandbox's `agent`
# user with HELLO_SANDBOX=1: it drives the window through HELLO_UI_ACTIONS
# (the container has no xdotool) and captures with hello-shot. Run it
# directly on the host and the inner part refuses, so no stray Xvfb or
# window ever lands on the host display.
set -euo pipefail
cd "$(dirname "$0")/.."

out=target/scratch/ui

# One state: a fresh fake service and window, the scripted actions, and the
# window's own portrait written by its last `shot` action.
shot_state() {
    local name=$1 theme=$2 actions=$3
    local sock="$PWD/$out/sock-$name"
    local shot="$out/$name-$theme.png"
    rm -f "$sock" "$shot"
    ./target/debug/examples/fake_service "$sock" 2>/dev/null &
    local fake=$!
    for _ in $(seq 1 25); do
        [ -S "$sock" ] && break
        sleep 0.1
    done
    HELLO_UI_ACTIONS="$actions" HELLO_UI_SHOT="$shot" \
        HELLO_COMPUTER_SOCKET="$sock" \
        ./target/debug/hello-computer-ui &
    local ui=$!
    # The window writes the portrait itself; wait for the file, not a sleep.
    for _ in $(seq 1 150); do
        [ -s "$shot" ] && break
        sleep 0.1
    done
    kill "$ui" "$fake" 2>/dev/null || true
    wait "$ui" "$fake" 2>/dev/null || true
    rm -f "$sock"
}

inner() {
    mkdir -p "$out"
    for theme in light dark; do
        # The palette follows the system setting; HELLO_UI_THEME keeps the
        # two runs apart even if the setting lags.
        gsettings set org.gnome.desktop.interface color-scheme "prefer-$theme" 2>/dev/null || true
        export HELLO_UI_THEME="$theme"
        shot_state idle "$theme" "+400;shot"
        shot_state running-drawer "$theme" \
            "type:Open the mail app;+200;submit;+2600;drawer;+1600;shot"
        shot_state confirm "$theme" \
            "type:Open the mail app;+200;submit;+5400;+600;shot"
        shot_state done "$theme" \
            "type:Open the mail app;+200;submit;+5400;yes;+1000;+600;shot"
        # A failing run: the reason shows on the pill in red.
        export HELLO_FAKE_FAIL=1
        shot_state failed "$theme" \
            "type:Open the mail app;+200;submit;+4600;+800;shot"
        unset HELLO_FAKE_FAIL
    done
    echo "screenshots in $out:"
    ls -1 "$out"/*.png
}

outer() {
    command -v docker >/dev/null || { echo "docker is required" >&2; exit 1; }
    cargo build --locked -p desktop-ui --example fake_service
    cargo build --locked -p desktop-ui
    mkdir -p "$out"
    # The image is owned by sandbox/gnome and scripts/gnome.sh; build it
    # only if it is not there yet.
    if ! docker image inspect hello-gnome:dev >/dev/null 2>&1; then
        scripts/gnome.sh build
    fi
    # The repo is mounted so the container uses the binaries just built and
    # writes the PNGs straight into target/scratch/ui. The small virtual
    # monitor leaves a margin around the 560 px window, which frames the
    # shots without cropping.
    docker run --rm \
        -v "$PWD":/repo \
        -w /repo \
        -e HELLO_SANDBOX=1 \
        -e SCREEN=720x700 \
        hello-gnome:dev \
        /repo/scripts/ui-shot.sh
}

if [ "${HELLO_SANDBOX:-0}" = "1" ]; then
    inner
else
    outer
fi