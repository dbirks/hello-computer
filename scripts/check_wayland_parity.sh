#!/usr/bin/env bash
# Wayland parity gate (handoff.md 4.2): make sure X11-only assumptions do
# not leak into core-engine and that the Wayland backend really works
# against a headless GNOME session.
#
# Usage:
#   scripts/check_wayland_parity.sh             full gate, (a)-(d)
#   scripts/check_wayland_parity.sh --host-only only (a) and (b)
#
# Steps:
#   (a) clippy and tests with --features wayland,x11 for the crates this
#       gate guards (os-backend, core-engine, agent-types). Needs the
#       pipewire development files on the host; when they are missing the
#       same commands run inside hello-gnome-build:dev instead (which
#       carries gtk4-devel, pipewire-devel and clang). The scope is
#       deliberate: a workspace-wide --all-targets run also compiles
#       every other crate's tests, and an in-progress sibling crate can
#       break the gate for reasons this gate knows nothing about.
#   (b) grep gate: no x11rb, DISPLAY or pixel maths in crates/core-engine.
#       "Pixel maths" here means X11 display calls and scale-factor
#       arithmetic; buffer indexing over the shared image::RgbImage and the
#       sanctioned agent-types NormPoint::to_pixels conversion are allowed.
#   (c) in the container with HELLO_WAYLAND_DIRECT=1, run wayland_smoke
#       against sandbox/gnome/target.js at scale 1 (1280x800) and scale 2
#       (2560x1600): frame size, not blank, click lands on the button,
#       typed text arrives, and every printable ASCII character (0x20 to
#       0x7e) arrives in the entry exactly.
#   (c2) characters the stock US layout lacks have no keyboard route on
#       this Mutter, so type_text pastes the whole string through the
#       clipboard and restores the user's clipboard afterwards; this step
#       types such a string at both scales and checks the entry got it and
#       a clipboard value set beforehand is intact afterwards.
#   (c3) with clipboard access switched off (HELLO_WAYLAND_NO_CLIPBOARD=1)
#       the same text must be refused as a whole string, naming the first
#       character it cannot produce, and nothing may be typed.
#   (d) the GNOME extension loads without errors, shows the overlay ring
#       at the right place for a sample socket message (screenshot-checked)
#       at scale 1 and 2, a click through the visible overlay reaches the
#       window below, a frame with typed text and the ring visible is
#       saved for a person to look at, GetActiveWindow answers with the
#       real window, and disabling the extension removes everything
#       without shell errors.
#
# Every step prints PASS, FAIL or SKIP with a reason. Steps that depend on
# files another worker has not written yet SKIP with that reason. Exit 1 on
# any FAIL.
set -uo pipefail

ROOT=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
cd "$ROOT" || exit 1

RUNTIME_IMAGE=hello-gnome:dev
BUILD_IMAGE=hello-gnome-build:dev
TARGET_VOLUME=hello-gnome-target
SCRATCH=$ROOT/target/scratch/gnome-parity
FEATURES=os-backend/wayland,os-backend/x11

# The container scripts, the wait helper they call and the target app are
# baked into the image. Mount the repo versions over them so the gate runs
# what is in the tree without an image rebuild (the trick step (c2) already
# used for check-paste.sh); the entrypoint mount also keeps the
# HELLO_TARGET_DELAY_MS test knob working inside the gate.
OVER_IMAGE_MOUNTS=(
    -v "$ROOT/sandbox/gnome/entrypoint.sh:/usr/local/bin/hello-entrypoint:ro"
    -v "$ROOT/sandbox/gnome/wait-ready.py:/usr/local/bin/hello-wait-ready:ro"
    -v "$ROOT/sandbox/gnome/target.js:/opt/hello/target.js:ro"
)

# Every printable ASCII character, 0x20 to 0x7e, for the exact-typing gate.
PRINTABLE_ASCII=$(printf '%b' \
    "$(for ((code = 32; code <= 126; code++)); do printf '\\x%02x' "$code"; done)")

HOST_ONLY=0
case ${1:-} in
    --host-only) HOST_ONLY=1 ;;
    "") ;;
    *) printf 'usage: %s [--host-only]\n' "$0" >&2; exit 2 ;;
esac

PASS_COUNT=0
FAIL_COUNT=0
SKIP_COUNT=0

pass() { printf 'PASS: %s\n' "$1"; PASS_COUNT=$((PASS_COUNT + 1)); }
fail() { printf 'FAIL: %s\n' "$1"; FAIL_COUNT=$((FAIL_COUNT + 1)); }
skip() { printf 'SKIP: %s\n' "$1"; SKIP_COUNT=$((SKIP_COUNT + 1)); }

have_image() { docker image inspect "$1" >/dev/null 2>&1; }

# ------------------------------------------------------------ (a) build --
# Clippy and tests with the Wayland feature on. The host can only do it
# when the pipewire development files are installed; otherwise the build
# container (which exists for exactly this) runs the same commands.
run_a() {
    local label="os-backend/core-engine/agent-types clippy and tests"
    local scope=(-p os-backend -p core-engine -p agent-types)
    local cmd=(cargo clippy --locked "${scope[@]}" --all-targets --features "$FEATURES" -- -D warnings)
    local test_cmd=(cargo test --locked "${scope[@]}" --features "$FEATURES")

    if pkg-config --exists pipewire-0.3 2>/dev/null; then
        printf -- '--- (a) host: %s\n' "${cmd[*]}"
        if "${cmd[@]}"; then
            printf -- '--- (a) host: %s\n' "${test_cmd[*]}"
            if "${test_cmd[@]}"; then
                pass "$label (host toolchain)"
            else
                fail "$label: tests failed on the host"
            fi
        else
            fail "$label: clippy failed on the host"
        fi
        return
    fi

    if have_image "$BUILD_IMAGE"; then
        printf -- '--- (a) container %s (host lacks pipewire-0.3 dev files)\n' "$BUILD_IMAGE"
        local script
        script="cargo clippy --locked ${scope[*]} --all-targets --features $FEATURES -- -D warnings && cargo test --locked ${scope[*]} --features $FEATURES"
        if docker run --rm \
            -v "$ROOT:/work:ro" \
            -v "$TARGET_VOLUME:/var/lib/hello-gnome" \
            -w /work \
            "$BUILD_IMAGE" \
            bash -c "$script"; then
            pass "$label (in $BUILD_IMAGE; host lacks pipewire-0.3 dev files)"
        else
            fail "$label: failed inside $BUILD_IMAGE"
        fi
        return
    fi

    fail "$label: host lacks pipewire-0.3 dev files and $BUILD_IMAGE is missing; run scripts/gnome.sh build"
}

# ----------------------------------------------------------- (b) grep gate --
run_b() {
    local label="core-engine has no X11 or pixel-maths leaks"
    local hits=""
    local pattern

    # The conversion from fractions to pixels belongs to os-backend; the
    # only sanctioned helper is agent-types' NormPoint::to_pixels, which
    # screen_diff.rs is allowed to use. Everything X11-ish is banned.
    for pattern in \
        'x11rb' \
        '\bDISPLAY\b' \
        'xrandr|XImage|XGetImage|XFixes|XShape|xcb' \
        'scale_factor|scaling-factor|\bscale\b[[:space:]]*[*x/]|[*x/][[:space:]]*\bscale\b|[Hh]i[Dd][Pp][Ii]'
    do
        hits=$(grep -rnE --include='*.rs' "$pattern" crates/core-engine 2>/dev/null || true)
        if [[ -n "$hits" ]]; then
            printf '%s\n' "$hits"
            fail "$label: pattern '$pattern' found above"
            return
        fi
    done
    pass "$label"
}

# ------------------------------------------------------- (c) smoke parity --
run_c() {
    local example=crates/os-backend/examples/wayland_smoke.rs
    if [[ ! -f "$example" ]]; then
        skip "(c) wayland_smoke parity: $example is not written yet"
        return
    fi
    if ! have_image "$RUNTIME_IMAGE" || ! have_image "$BUILD_IMAGE"; then
        skip "(c) wayland_smoke parity: build the images first (scripts/gnome.sh build)"
        return
    fi

    mkdir -p "$SCRATCH"
    printf -- '--- (c) building wayland_smoke in %s\n' "$BUILD_IMAGE"
    if ! docker run --rm \
        -v "$ROOT:/work:ro" \
        -v "$TARGET_VOLUME:/var/lib/hello-gnome" \
        -w /work \
        "$BUILD_IMAGE" \
        cargo build --release --locked -p os-backend --example wayland_smoke --features wayland; then
        fail "(c) wayland_smoke build failed"
        return
    fi
    if ! docker run --rm \
        -v "$TARGET_VOLUME:/vol:ro" \
        -v "$SCRATCH:/out" \
        "$BUILD_IMAGE" \
        cp /vol/target/release/examples/wayland_smoke /out/wayland_smoke; then
        fail "(c) could not copy wayland_smoke out of the build volume"
        return
    fi

    # Mutter refuses any scale that leaves the logical desktop under about
    # 800x480, so 1280x800 cannot run at scale 2 (logical 640x400). The
    # scale-2 case uses a 2560x1600 virtual monitor instead: physical
    # 2560x1600, logical 1280x800 at scale 2.
    local scale screen
    for scale in 1 2; do
        screen=1280x800
        if (( scale == 2 )); then
            screen=2560x1600
        fi
        printf -- '--- (c) scale %s on %s\n' "$scale" "$screen"
        if docker run --rm \
            -e "SCALE=$scale" \
            -e "SCREEN=$screen" \
            -e HELLO_WAYLAND_DIRECT=1 \
            -e "HELLO_TARGET_STATE=/work/state-$scale.json" \
            -e "HELLO_TARGET_FRAME=/work/frame-$scale.png" \
            -v "$SCRATCH:/work" \
            "${OVER_IMAGE_MOUNTS[@]}" \
            -v "$ROOT/sandbox/gnome/check-parity.sh:/usr/local/bin/hello-check-parity:ro" \
            "$RUNTIME_IMAGE" \
            /usr/local/bin/hello-check-parity /work/wayland_smoke; then
            pass "(c) wayland_smoke parity at scale $scale"
        else
            fail "(c) wayland_smoke parity at scale $scale (see above)"
        fi
        # The same gate with every printable ASCII character in the entry.
        if docker run --rm \
            -e "SCALE=$scale" \
            -e "SCREEN=$screen" \
            -e HELLO_WAYLAND_DIRECT=1 \
            -e "HELLO_SMOKE_TEXT=$PRINTABLE_ASCII" \
            -e "HELLO_TARGET_STATE=/work/state-ascii-$scale.json" \
            -e "HELLO_TARGET_FRAME=/work/frame-ascii-$scale.png" \
            -v "$SCRATCH:/work" \
            "${OVER_IMAGE_MOUNTS[@]}" \
            -v "$ROOT/sandbox/gnome/check-parity.sh:/usr/local/bin/hello-check-parity:ro" \
            "$RUNTIME_IMAGE" \
            /usr/local/bin/hello-check-parity /work/wayland_smoke; then
            pass "(c) every printable ASCII character at scale $scale"
        else
            fail "(c) printable ASCII characters at scale $scale (see above)"
        fi
    done
}

# ------------------------------------------- (c2) clipboard paste gate --
# The container runs the stock US layout. Mutter 51 offers no ei_text on
# its EIS server and NotifyKeyboardKeysym drops keysyms the keymap has no
# keycode for, so characters the layout lacks have no keyboard route. The
# backend pastes the whole string through Mutter's clipboard instead and
# restores the user's clipboard afterwards; this step proves that live:
# a holder session puts a known value on the clipboard, the smoke types
# the untypeable string into the target app, and a reader session must
# read the holder's value back afterwards.
run_c2() {
    local label="untypeable text is pasted and the clipboard is restored"
    local text='Grüße, naïve café — 5 € 日本語'
    if [[ ! -x "$SCRATCH/wayland_smoke" ]]; then
        skip "(c2) $label: wayland_smoke is not built yet (step c)"
        return
    fi
    if ! have_image "$RUNTIME_IMAGE"; then
        skip "(c2) $label: build the image first (scripts/gnome.sh build)"
        return
    fi
    printf -- '--- (c2) typing "%s" must paste in %s\n' "$text" "$RUNTIME_IMAGE"
    local scale screen
    for scale in 1 2; do
        screen=1280x800
        if (( scale == 2 )); then
            screen=2560x1600
        fi
        if docker run --rm \
            -e "SCALE=$scale" \
            -e "SCREEN=$screen" \
            -e HELLO_WAYLAND_DIRECT=1 \
            -e "HELLO_SMOKE_TEXT=$text" \
            -e HELLO_CLIP_KEEP='parity keep' \
            -e "HELLO_TARGET_STATE=/work/state-paste-$scale.json" \
            -e "HELLO_TARGET_FRAME=/work/frame-paste-$scale.png" \
            -v "$SCRATCH:/work" \
            "${OVER_IMAGE_MOUNTS[@]}" \
            -v "$ROOT/sandbox/gnome/check-paste.sh:/usr/local/bin/hello-check-paste:ro" \
            "$RUNTIME_IMAGE" \
            /usr/local/bin/hello-check-paste /work/wayland_smoke; then
            pass "$label (scale $scale)"
        else
            fail "$label at scale $scale (see output above)"
        fi
    done
}

# ------------------------------------------- (c3) clipboard-off gate --
# With the clipboard switched off there is no route for characters the
# layout lacks, so type_text must refuse the whole string with the
# character named and must not type anything.
run_c3() {
    local label="untypeable text is refused when clipboard access is off"
    local text='Grüße, naïve café — 5 € 日本語'
    if [[ ! -x "$SCRATCH/wayland_smoke" ]]; then
        skip "(c3) $label: wayland_smoke is not built yet (step c)"
        return
    fi
    if ! have_image "$RUNTIME_IMAGE"; then
        skip "(c3) $label: build the image first (scripts/gnome.sh build)"
        return
    fi
    printf -- '--- (c3) typing "%s" with HELLO_WAYLAND_NO_CLIPBOARD=1 must be refused\n' "$text"
    if docker run --rm \
        -e SCALE=1 \
        -e HELLO_WAYLAND_DIRECT=1 \
        -e HELLO_WAYLAND_NO_CLIPBOARD=1 \
        -e HELLO_EXPECT_UNTYPEABLE=1 \
        -e "HELLO_SMOKE_TEXT=$text" \
        -e "HELLO_TARGET_STATE=/work/state-unicode.json" \
        -e "HELLO_TARGET_FRAME=/work/frame-unicode.png" \
        -v "$SCRATCH:/work" \
        "${OVER_IMAGE_MOUNTS[@]}" \
        -v "$ROOT/sandbox/gnome/check-parity.sh:/usr/local/bin/hello-check-parity:ro" \
        "$RUNTIME_IMAGE" \
        /usr/local/bin/hello-check-parity /work/wayland_smoke; then
        pass "$label"
    else
        fail "$label (see output above)"
    fi
}

# -------------------------------------------------- (d) extension check --
run_d() {
    local label="GNOME extension loads, overlays, click-through, GetActiveWindow, disable"
    if [[ ! -f gnome-extension/metadata.json || ! -f gnome-extension/extension.js ]]; then
        skip "(d) $label: gnome-extension is not written yet"
        return
    fi
    if ! have_image "$RUNTIME_IMAGE"; then
        skip "(d) $label: build the image first (scripts/gnome.sh build)"
        return
    fi
    if [[ ! -x "$SCRATCH/wayland_smoke" ]]; then
        fail "(d) $label: wayland_smoke is not built; step (c) must run first"
        return
    fi

    # Same two scales as step (c): the ring position is checked against
    # the physical frame, so a 2x run exercises the scale-2 geometry.
    local scale screen
    for scale in 1 2; do
        screen=1280x800
        if (( scale == 2 )); then
            screen=2560x1600
        fi
        printf -- '--- (d) extension check at scale %s on %s in %s\n' "$scale" "$screen" "$RUNTIME_IMAGE"
        if docker run --rm \
            -e "SCALE=$scale" \
            -e "SCREEN=$screen" \
            -e HELLO_WAYLAND_DIRECT=1 \
            -v "$ROOT/gnome-extension:/opt/hello-extension:ro" \
            -v "$SCRATCH:/work" \
            "${OVER_IMAGE_MOUNTS[@]}" \
            -v "$ROOT/sandbox/gnome/check-extension.sh:/usr/local/bin/hello-check-extension:ro" \
            "$RUNTIME_IMAGE" \
            /usr/local/bin/hello-check-extension /work/wayland_smoke; then
            pass "$label (scale $scale)"
        else
            fail "$label at scale $scale (see output above)"
        fi
        if [[ -s "$SCRATCH/typed-ring-$scale.png" ]]; then
            pass "(d) typed+ring frame saved at scale $scale"
        else
            fail "(d) no typed+ring frame at scale $scale"
        fi
    done
}

run_a
run_b
if (( HOST_ONLY == 0 )); then
    run_c
    run_c2
    run_c3
    run_d
fi

printf '\nparity summary: %d passed, %d failed, %d skipped\n' \
    "$PASS_COUNT" "$FAIL_COUNT" "$SKIP_COUNT"
if (( FAIL_COUNT > 0 )); then
    exit 1
fi
exit 0
