#!/usr/bin/env bash
# Build and drive the headless GNOME sandbox image.
#
# Usage:
#   scripts/gnome.sh build            build hello-gnome:dev and hello-gnome-build:dev
#   scripts/gnome.sh run <cmd...>     run one command inside the GNOME session
#   scripts/gnome.sh run              start the session and keep it up (docker exec)
#   scripts/gnome.sh shot <file.png>  start the test app (SHOT_APP overrides)
#                                     and capture the virtual monitor
#
# Environment:
#   SCREEN               virtual monitor size, default 1280x800
#   SCALE                integer monitor scale for `run` and `shot`, default 1
#   HELLO_WAYLAND_DIRECT passed through to the command (1 = Mutter direct D-Bus)
#   HELLO_SMOKE_TEXT     passed through to the command (text the smoke types)
#
# `build` checks free disk before and after each stage and stops when free
# space would fall below 4 GiB.
set -euo pipefail

ROOT=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
IMAGE=hello-gnome:dev
BUILD_IMAGE=hello-gnome-build:dev
TARGET_VOLUME=hello-gnome-target
DOCKERFILE=$ROOT/sandbox/gnome/Dockerfile
MIN_FREE=$((4 * 1024 * 1024 * 1024))

die() { printf 'gnome.sh: %s\n' "$*" >&2; exit 1; }

free_bytes() { df -B1 --output=avail / | tail -1 | tr -d ' '; }

check_disk() {
    local stage=$1
    local free
    free=$(free_bytes)
    printf 'gnome.sh: after %s: %s bytes (%s) free\n' \
        "$stage" "$free" "$(df -h / | tail -1 | awk '{print $4}')"
    if (( free < MIN_FREE )); then
        die "STOP: free space fell below 4 GiB after $stage ($free bytes); stopping the build"
    fi
}

image_size() {
    docker image inspect "$1" --format '{{index .RepoTags 0}} {{.Size}}' \
        | awk '{printf "%s: %.2f GB\n", $1, $2 / 1024 / 1024 / 1024}'
}

cmd_build() {
    local before
    before=$(free_bytes)
    printf 'gnome.sh: before build: %s bytes (%s) free\n' \
        "$before" "$(df -h / | tail -1 | awk '{print $4}')"
    if (( before < MIN_FREE )); then
        die "refusing to build: only $before bytes free (< 4 GiB)"
    fi

    docker build -f "$DOCKERFILE" --target runtime -t "$IMAGE" "$ROOT"
    check_disk runtime

    docker build -f "$DOCKERFILE" --target builder -t "$BUILD_IMAGE" "$ROOT"
    check_disk builder

    # The volume holds cargo's registry and target dir so rebuilds never
    # grow the image layers. Create it now so the first build run is fast.
    docker volume create "$TARGET_VOLUME" >/dev/null
    image_size "$IMAGE"
    image_size "$BUILD_IMAGE"
}

passthrough_env() {
    # One -e argument per set variable; empty when nothing is set.
    PASSTHROUGH=()
    [[ -n ${SCREEN:-} ]] && PASSTHROUGH+=(-e "SCREEN=$SCREEN")
    [[ -n ${SCALE:-} ]] && PASSTHROUGH+=(-e "SCALE=$SCALE")
    [[ -n ${HELLO_WAYLAND_DIRECT:-} ]] && PASSTHROUGH+=(-e "HELLO_WAYLAND_DIRECT=$HELLO_WAYLAND_DIRECT")
    [[ -n ${HELLO_SMOKE_TEXT:-} ]] && PASSTHROUGH+=(-e "HELLO_SMOKE_TEXT=$HELLO_SMOKE_TEXT")
    # The trailing [[ ]] above can leave a false status; keep the function
    # returning 0 so `set -e` does not abort the caller.
    return 0
}

cmd_run() {
    passthrough_env
    docker run --rm -i \
        "${PASSTHROUGH[@]}" \
        "$IMAGE" "$@"
}

cmd_shot() {
    local out=${1:?usage: scripts/gnome.sh shot <file.png>}
    local scratch=$ROOT/target/scratch/gnome
    local inner
    mkdir -p "$scratch"
    inner=".shot-$$.png"
    passthrough_env
    docker run --rm \
        "${PASSTHROUGH[@]}" \
        -e "SHOT_APP=${SHOT_APP:-gjs -m /opt/hello/target.js}" \
        -v "$scratch:/shot" \
        "$IMAGE" /usr/local/bin/hello-shot-app "/shot/$inner"
    if [[ ! -s "$scratch/$inner" ]]; then
        die "shot: the container wrote no image to /shot/$inner"
    fi
    mv "$scratch/$inner" "$out"
    printf 'gnome.sh: wrote %s\n' "$out"
}

case ${1:-} in
    build) shift; cmd_build "$@" ;;
    run) shift; cmd_run "$@" ;;
    shot) shift; cmd_shot "$@" ;;
    *)
        printf 'usage: scripts/gnome.sh build|run <cmd...>|shot <file.png>\n' >&2
        exit 2
        ;;
esac
