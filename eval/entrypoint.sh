#!/usr/bin/env bash
# hello-computer eval sandbox entrypoint.
#
# Brings up a deterministic headless desktop (Xvfb + Openbox + dbus-run-session +
# AT-SPI), starts the mock web apps, then runs the caller's command (default:
# `computer-use-linux doctor`) and exits with its exact exit code.
set -euo pipefail

# --- XDG runtime dir --------------------------------------------------------
export XDG_RUNTIME_DIR=/tmp/runtime-root
mkdir -p "$XDG_RUNTIME_DIR"
chmod 700 "$XDG_RUNTIME_DIR"

# --- Xvfb --------------------------------------------------------------------
Xvfb :99 -screen 0 1280x800x24 -dpi 96 -ac +extension RANDR +render &
XVFB_PID=$!

wait_for() {
    # wait_for <description> <timeout-seconds> <command...>
    local desc="$1" timeout="$2"
    shift 2
    local deadline=$((SECONDS + timeout))
    while [ "$SECONDS" -lt "$deadline" ]; do
        if "$@" >/dev/null 2>&1; then
            return 0
        fi
        sleep 0.5
    done
    echo "entrypoint: TIMEOUT waiting for ${desc}" >&2
    return 1
}

if ! wait_for "Xvfb :99 (xdpyinfo)" 30 xdpyinfo -display :99; then
    kill "$XVFB_PID" 2>/dev/null || true
    exit 1
fi

# --- Everything else under ONE dbus-run-session ------------------------------
# A single session bus guarantees DBUS_SESSION_BUS_ADDRESS / DISPLAY /
# XDG_RUNTIME_DIR are identical for every process in the stack.
INNER_SCRIPT=$(cat <<'INNER'
set -euo pipefail

PIDS=()
cleanup() {
    local pid
    for pid in "${PIDS[@]:-}"; do
        [ -n "$pid" ] && kill "$pid" 2>/dev/null || true
    done
    wait 2>/dev/null || true
}
trap cleanup EXIT INT TERM

wait_for() {
    local desc="$1" timeout="$2"
    shift 2
    local deadline=$((SECONDS + timeout))
    while [ "$SECONDS" -lt "$deadline" ]; do
        if "$@" >/dev/null 2>&1; then
            return 0
        fi
        sleep 0.5
    done
    echo "entrypoint: TIMEOUT waiting for ${desc}" >&2
    return 1
}

# --- AT-SPI accessibility bus -------------------------------------------------
AT_SPI_LAUNCHER=""
for candidate in /usr/libexec/at-spi-bus-launcher /usr/lib/at-spi2-core/at-spi-bus-launcher; do
    if [ -x "$candidate" ]; then
        AT_SPI_LAUNCHER="$candidate"
        break
    fi
done
if [ -z "$AT_SPI_LAUNCHER" ]; then
    echo "entrypoint: FATAL: at-spi-bus-launcher not found" >&2
    exit 1
fi
"$AT_SPI_LAUNCHER" --launch-immediately &
PIDS+=("$!")

if ! wait_for "org.a11y.Bus on D-Bus" 30 \
        bash -c 'dbus-send --session --print-reply --dest=org.freedesktop.DBus /org/freedesktop/DBus \
            org.freedesktop.DBus.ListNames | grep -q org.a11y.Bus'; then
    exit 1
fi

dbus-send --session --print-reply --dest=org.a11y.Bus /org/a11y/bus \
    org.freedesktop.DBus.Properties.Set \
    string:org.a11y.Status string:IsEnabled variant:boolean:true >/dev/null
dbus-send --session --print-reply --dest=org.a11y.Bus /org/a11y/bus \
    org.freedesktop.DBus.Properties.Set \
    string:org.a11y.Status string:ScreenReaderEnabled variant:boolean:true >/dev/null

# --- Openbox -------------------------------------------------------------------
openbox >/tmp/openbox.log 2>&1 &
PIDS+=("$!")
if ! wait_for "Openbox (_NET_SUPPORTING_WM_CHECK)" 30 \
        bash -c 'xprop -root _NET_SUPPORTING_WM_CHECK | grep -q _NET_SUPPORTING_WM_CHECK'; then
    exit 1
fi

# --- Mock web apps (8080 app / 8081 control) -----------------------------------
node /app/mocks/server.mjs >/tmp/mocks.log 2>&1 &
PIDS+=("$!")
if ! wait_for "mock control port 8081 /__health" 30 \
        curl -fsS http://127.0.0.1:8081/__health; then
    exit 1
fi

# --- Static mock apps (8082: canvas + GTK fixture pages) ------------------------
python3 -m http.server 8082 --directory /app/eval/mock_apps --bind 127.0.0.1 >/tmp/mock_apps.log 2>&1 &
PIDS+=("$!")
if ! wait_for "mock_apps 8082 /canvas_app.html" 30 \
        curl -fsS http://127.0.0.1:8082/canvas_app.html; then
    exit 1
fi

# --- Run the caller's command (default: computer-use-linux doctor) ---------------
if [ "$#" -eq 0 ]; then
    set -- computer-use-linux doctor
fi
rc=0
"$@" || rc=$?
exit "$rc"
INNER
)

dbus-run-session -- bash -c "$INNER_SCRIPT" hello-computer-eval "$@" && RC=0 || RC=$?

kill "$XVFB_PID" 2>/dev/null || true
wait "$XVFB_PID" 2>/dev/null || true
exit "$RC"
