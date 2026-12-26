#!/usr/bin/env bash
set -euo pipefail

export DISPLAY="${DISPLAY:-:99}"
export HELLO_SANDBOX=1
export PATH="/opt/hello/bin:$PATH"

LOG_DIR=/var/log/hello
mkdir -p "$LOG_DIR"
SECONDS=0

service_pids=()
service_names=()
command_pid=""
SERVICE_PID=""

start_service() {
  local name=$1
  shift
  "$@" >"$LOG_DIR/$name.log" 2>&1 &
  SERVICE_PID=$!
  service_pids+=("$SERVICE_PID")
  service_names+=("$name")
}

cleanup() {
  local status=$?
  trap - EXIT INT TERM
  if [[ -n "$command_pid" ]]; then
    kill "$command_pid" 2>/dev/null || true
  fi
  local pid
  for pid in "${service_pids[@]}"; do
    kill "$pid" 2>/dev/null || true
  done
  for pid in "${service_pids[@]}"; do
    wait "$pid" 2>/dev/null || true
  done
  if [[ -n "$command_pid" ]]; then
    wait "$command_pid" 2>/dev/null || true
  fi
  exit "$status"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

service_name() {
  local wanted=$1
  local index
  for index in "${!service_pids[@]}"; do
    if [[ "${service_pids[$index]}" == "$wanted" ]]; then
      printf '%s' "${service_names[$index]}"
      return 0
    fi
  done
  printf 'command'
}

require_alive() {
  local index
  for index in "${!service_pids[@]}"; do
    if ! kill -0 "${service_pids[$index]}" 2>/dev/null; then
      printf 'sandbox: %s died\n' "${service_names[$index]}" >&2
      exit 1
    fi
  done
}

x_ready() {
  xdotool getdisplaygeometry >/dev/null 2>&1
}

tcp_ready() {
  (exec 3<>"/dev/tcp/127.0.0.1/$1") >/dev/null 2>&1
}

http_ready() {
  curl --silent --fail --max-time 1 "$1" >/dev/null 2>&1
}

wait_for() {
  local description=$1
  shift
  local attempt
  for ((attempt = 0; attempt < 150; attempt++)); do
    require_alive
    if "$@"; then
      return 0
    fi
    sleep 0.1
  done
  printf 'sandbox: timed out waiting for %s\n' "$description" >&2
  return 1
}

SCREEN="${SCREEN:-1280x800x24}"
chromium=/ms-playwright/chromium-1259/chrome-linux64/chrome
chrome_flags=(
  --no-first-run
  --no-default-browser-check
  '--disable-features=Translate,MediaRouter'
  --password-store=basic
  --remote-debugging-port=9222
  '--remote-allow-origins=*'
  --start-maximized
  --user-data-dir=/tmp/chrome
  --disable-session-crashed-bubble
  --test-type
  --disable-infobars
  --disable-dev-shm-usage
  --no-sandbox
)
if [[ "${SCALE:-}" == "2" ]]; then
  SCREEN=2560x1600x24
  chrome_flags+=(--force-device-scale-factor=2)
fi

start_service xvfb Xvfb "$DISPLAY" -screen 0 "$SCREEN" -nolisten tcp
wait_for Xvfb x_ready

start_service openbox openbox --config-file /opt/hello/openbox/rc.xml --sm-disable
# Openbox needs a moment to acquire the display before clients map windows.
sleep 0.1
require_alive

start_service mock node /opt/hello/mocks/server.mjs
wait_for "mock server" http_ready http://127.0.0.1:8081/__health

# An agent can close the browser window. That run then fails, but the next one
# needs a browser again, so it is started anew whenever it ends.
keep_browser_open() {
  local browser=""
  trap 'kill "$browser" 2>/dev/null; exit 0' TERM INT
  while true; do
    "$chromium" "${chrome_flags[@]}" http://localhost:8080/mail/ &
    browser=$!
    wait "$browser" || true
    printf 'sandbox: the browser was closed, starting it again\n'
    sleep 0.5
  done
}
start_service chromium keep_browser_open
wait_for Chromium http_ready http://127.0.0.1:9222/json/version

x11vnc_args=(
  -display "$DISPLAY"
  -localhost
  -forever
  -shared
  -nopw
  -rfbport 5900
)
if [[ "${VNC_INPUT:-0}" != "1" ]]; then
  x11vnc_args+=(-viewonly)
fi
start_service x11vnc x11vnc "${x11vnc_args[@]}"
wait_for x11vnc tcp_ready 5900

start_service novnc websockify --web /usr/share/novnc 6080 localhost:5900
wait_for noVNC http_ready http://127.0.0.1:6080/vnc.html

printf 'sandbox ready in %ss\n' "$SECONDS"

if (($#)); then
  "$@" &
  command_pid=$!
  while true; do
    finished=""
    set +e
    wait -n -p finished "$command_pid" "${service_pids[@]}"
    status=$?
    set -e
    if [[ "$finished" == "$command_pid" ]]; then
      exit "$status"
    fi
    printf 'sandbox: %s died (exit %s)\n' "$(service_name "$finished")" "$status" >&2
    exit 1
  done
fi

while true; do
  finished=""
  set +e
  wait -n -p finished "${service_pids[@]}"
  status=$?
  set -e
  printf 'sandbox: %s died (exit %s)\n' "$(service_name "$finished")" "$status" >&2
  exit 1
done
