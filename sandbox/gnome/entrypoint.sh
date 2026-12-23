#!/usr/bin/env bash
# Headless GNOME 51 session for the hello-computer sandbox.
#
# Starts, in order: a private system bus, a private session bus, PipeWire,
# WirePlumber, gnome-shell --headless --virtual-monitor, the scale override
# (when SCALE is not 1) and xdg-desktop-portal. Then runs the given command
# as the normal `agent` user with HELLO_SANDBOX=1. With no command it stays
# up so `docker exec` can drive the session.
#
# Environment knobs (all optional):
#   SCREEN               virtual monitor size, default 1280x800 (WxH)
#   SCALE                integer scale for the virtual monitor, default 1
#   HELLO_WAYLAND_DIRECT passed through to the command (1 = use Mutter's
#                        direct D-Bus instead of the portal consent flow)
#   HELLO_SMOKE_TEXT     passed through to the command
#   HELLO_TARGET_DELAY_MS passed through to the command: milliseconds the
#                        target app (target.js) waits before showing its
#                        window; a test knob for the window-race checks
set -euo pipefail

SCREEN=${SCREEN:-1280x800}
SCALE=${SCALE:-1}
HELLO_USER=agent
HELLO_UID=1000
HELLO_GID=1000
LOG_DIR=/var/log/hello
RUN_DIR=/run/user/$HELLO_UID
WAYLAND_DISPLAY=wayland-0
START=$(date +%s)

pids=()
names=()
command_pid=""

log() { printf 'gnome-entrypoint: %s\n' "$*" >&2; }

# shellcheck disable=SC2329  # invoked via the trap below
cleanup() {
    local status=$?
    trap - EXIT INT TERM
    if [[ -n "$command_pid" ]] && kill -0 "$command_pid" 2>/dev/null; then
        kill "$command_pid" 2>/dev/null || true
    fi
    local i
    for i in "${!pids[@]}"; do
        kill "${pids[$i]}" 2>/dev/null || true
    done
    for i in "${!pids[@]}"; do
        wait "${pids[$i]}" 2>/dev/null || true
    done
    if [[ -n "$command_pid" ]]; then
        wait "$command_pid" 2>/dev/null || true
    fi
    exit "$status"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

start_service() {
    local name=$1
    shift
    log "starting $name"
    "$@" >"$LOG_DIR/$name.log" 2>&1 &
    pids+=("$!")
    names+=("$name")
}

as_agent() {
    runuser -u "$HELLO_USER" -- \
        env \
        "HOME=/home/$HELLO_USER" \
        "USER=$HELLO_USER" \
        "XDG_RUNTIME_DIR=$RUN_DIR" \
        "DBUS_SESSION_BUS_ADDRESS=$SESSION_BUS_ADDRESS" \
        "WAYLAND_DISPLAY=$WAYLAND_DISPLAY" \
        "$@"
}

# Polls a readiness command for up to 60 s, failing early when one of the
# started services dies (its log is in $LOG_DIR).
wait_for() {
    local description=$1
    shift
    local attempt
    for ((attempt = 0; attempt < 300; attempt++)); do
        local i
        for i in "${!pids[@]}"; do
            if ! kill -0 "${pids[$i]}" 2>/dev/null; then
                log "${names[$i]} died during startup; see $LOG_DIR/${names[$i]}.log"
                exit 1
            fi
        done
        if "$@" >/dev/null 2>&1; then
            return 0
        fi
        sleep 0.2
    done
    log "timed out waiting for $description"
    exit 1
}

# shellcheck disable=SC2329  # passed to wait_for as a callback
# Ping is answered by the bus daemon even before gnome-shell has exported
# its objects, so wait for a real object method instead: introspect must
# show the org.gnome.Shell interface at /org/gnome/Shell.
shell_ready() {
    as_agent env gdbus introspect --session --dest org.gnome.Shell \
        --object-path /org/gnome/Shell 2>/dev/null \
        | grep -q 'interface org.gnome.Shell {'
}

# shellcheck disable=SC2329  # passed to wait_for as a callback
portal_ready() {
    as_agent env gdbus call --session --dest org.freedesktop.DBus \
        --object-path /org/freedesktop/DBus \
        --method org.freedesktop.DBus.ListNames \
        | grep -q 'org\.freedesktop\.portal\.Desktop'
}

# shellcheck disable=SC2329  # passed to wait_for as a callback
logind_ready() {
    gdbus call --system --dest org.freedesktop.DBus \
        --object-path /org/freedesktop/DBus \
        --method org.freedesktop.DBus.ListNames \
        | grep -q 'org\.freedesktop\.login1'
}

# ------------------------------------------------------------------ setup --
mkdir -p "$LOG_DIR" "$RUN_DIR" /run/dbus
chown "$HELLO_UID:$HELLO_GID" "$RUN_DIR"
chmod 700 "$RUN_DIR"
dbus-uuidgen --ensure >/dev/null 2>&1 || true

# Install the hello-computer GNOME Shell extension when the parity check
# mounted it there. GNOME 48+ only scans extensions at shell startup, so
# this has to happen before gnome-shell starts.
if [[ -f /opt/hello-extension/metadata.json ]]; then
    uuid=$(grep -o '"uuid"[[:space:]]*:[[:space:]]*"[^"]*"' /opt/hello-extension/metadata.json \
        | head -1 | sed 's/.*:[[:space:]]*"\([^"]*\)"/\1/')
    if [[ -n "$uuid" ]]; then
        ext_dir="/home/$HELLO_USER/.local/share/gnome-shell/extensions/$uuid"
        mkdir -p "$ext_dir"
        cp -r /opt/hello-extension/. "$ext_dir/"
        chown -R "$HELLO_UID:$HELLO_GID" "/home/$HELLO_USER/.local"
        log "installed extension $uuid"
    fi
fi

# ------------------------------------------------------------- system bus --
if [[ ! -S /run/dbus/system_bus_socket ]]; then
    # --nofork: dbus-daemon daemonises by default, which the startup death
    # check below would read as a crash even though the bus works. The
    # default address (/run/dbus/system_bus_socket) is what we wait on.
    start_service system-bus dbus-daemon --system --nofork
    wait_for "system bus" test -S /run/dbus/system_bus_socket
fi

# ------------------------------------------------------------ session bus --
# A private bus with no service activation directories: nothing outside this
# container can be activated through it, and it belongs to the session only.
SESSION_BUS_ADDRESS="unix:path=$RUN_DIR/bus"
cat >"$RUN_DIR/session-bus.conf" <<EOF
<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standard/dbus-1.0/busconfig.dtd">
<busconfig>
  <type>session</type>
  <auth>EXTERNAL</auth>
  <listen>unix:path=$RUN_DIR/bus</listen>
  <policy context="default">
    <allow user="*"/>
    <allow own="*"/>
    <allow send_destination="*"/>
    <allow receive_sender="*"/>
  </policy>
</busconfig>
EOF
chown "$HELLO_UID:$HELLO_GID" "$RUN_DIR/session-bus.conf"
# No --session flag: it would request the distro session.conf, which then
# clashes with --config-file. The bus type comes from the config instead.
start_service session-bus dbus-daemon --nofork \
    --config-file="$RUN_DIR/session-bus.conf" --address="$SESSION_BUS_ADDRESS"
wait_for "session bus" test -S "$RUN_DIR/bus"
export DBUS_SESSION_BUS_ADDRESS="$SESSION_BUS_ADDRESS"

# dconf: the private session bus has no service activation, so gsettings
# cannot reach ca.desrt.dconf on its own. Run the service directly; it
# registers the name when it starts.
start_service dconf as_agent /usr/libexec/dconf-service
wait_for "dconf" as_agent env dconf read /org/gnome/desktop/interface/icon-theme

# Quiet, kiosk-style desktop: no animations, no lock screen, no idle blank.
as_agent gsettings set org.gnome.desktop.interface enable-animations false
as_agent gsettings set org.gnome.desktop.screensaver lock-enabled false
as_agent gsettings set org.gnome.desktop.screensaver idle-activation-enabled false
as_agent gsettings set org.gnome.desktop.session idle-delay 0
mkdir -p "/home/$HELLO_USER/.local/share/gnome-shell"
touch "/home/$HELLO_USER/.local/share/gnome-shell/lock-warning-shown"
chown "$HELLO_UID:$HELLO_GID" "/home/$HELLO_USER/.local/share/gnome-shell/lock-warning-shown"

# -------------------------------------------------- pipewire + wireplumber --
start_service pipewire as_agent pipewire
wait_for "PipeWire socket" test -S "$RUN_DIR/pipewire-0"
start_service wireplumber as_agent wireplumber

# ----------------------------------------------------------------- logind --
# GNOME Shell 48+ queries org.freedesktop.login1 at startup (session state
# machine and the end-session dialog) and dies when it is missing. The
# real systemd-logind runs fine in the container once /run/systemd exists.
if [[ -x /usr/lib/systemd/systemd-logind ]]; then
    mkdir -p /run/systemd
    start_service logind /usr/lib/systemd/systemd-logind
    wait_for "logind" logind_ready
fi

# ------------------------------------------------------------- gnome-shell --
shell_args=(--headless --virtual-monitor "$SCREEN")
# --unsafe-mode makes org.gnome.Shell.Screenshot answer any session-bus
# caller; safe here because nothing else can reach this private bus. Older
# shells may not know the flag, so only pass it when the binary supports it.
if gnome-shell --help 2>&1 | grep -q -- '--unsafe-mode'; then
    shell_args+=(--unsafe-mode)
fi
start_service gnome-shell as_agent gnome-shell "${shell_args[@]}"
wait_for "gnome-shell" shell_ready

# Dropping files on disk is not enough: GNOME only runs extensions listed
# in org.gnome.shell enabled-extensions. Enable the installed one over
# D-Bus (the gnome-extensions CLI cannot talk to this headless shell).
if [[ -n "${uuid:-}" ]]; then
    as_agent env gdbus call --session --dest org.gnome.Shell \
        --object-path /org/gnome/Shell \
        --method org.gnome.Shell.Extensions.EnableExtension "$uuid" >/dev/null 2>&1 || true
fi

# ------------------------------------------------------------ display scale --
# The virtual monitor has no --scale flag; Mutter's DisplayConfig API is the
# supported way (the same route the opendyv lab uses for fractional scales).
if [[ "$SCALE" != "1" ]]; then
    as_agent hello-set-scale "$SCALE"
fi

# ----------------------------------------------------------------- portals --
# Fedora ships the portal frontend in /usr/libexec, off PATH.
start_service xdg-desktop-portal as_agent /usr/libexec/xdg-desktop-portal
wait_for "xdg-desktop-portal" portal_ready

# ------------------------------------------------------------------- ready --
READY=$(( $(date +%s) - START ))
printf 'gnome ready in %ss\n' "$READY"

if (( $# == 0 )); then
    # Keep the session alive for docker exec.
    as_agent sleep infinity &
    command_pid=$!
    wait "$command_pid"
    exit $?
fi

as_agent env \
    HELLO_SANDBOX=1 \
    "HELLO_WAYLAND_DIRECT=${HELLO_WAYLAND_DIRECT:-}" \
    "HELLO_SMOKE_TEXT=${HELLO_SMOKE_TEXT:-}" \
    "HELLO_TARGET_DELAY_MS=${HELLO_TARGET_DELAY_MS:-}" \
    "$@" &
command_pid=$!
wait "$command_pid"
exit $?
