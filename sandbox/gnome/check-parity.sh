#!/usr/bin/env bash
# Container half of the Wayland parity check; runs inside the container as
# the entrypoint command, after "gnome ready", with the wayland_smoke
# binary mounted at $1 (default /work/wayland_smoke).
#
# Contract for wayland_smoke (crates/os-backend/examples/wayland_smoke.rs):
#   wayland_smoke <png> <x-fraction> <y-fraction> [text]
# captures one frame to <png>, clicks (x, y) and types [text] (default
# "é✓"), printing FRAME_SIZE=, SCREEN_SIZE=, CLICKED= and TYPED_TEXT=
# lines. HELLO_WAYLAND_DIRECT=1 (set by the entrypoint pass-through) makes
# it use Mutter's direct D-Bus instead of the portal consent flow.
#
# The default expected text here is ASCII on purpose: Mutter's emulated
# input types through the container's keymap, which has no é or ✓, so a
# non-ASCII smoke text dies with "character is unavailable in the EIS
# keymap". Override with HELLO_SMOKE_TEXT when the keymap knows more.
#
# This script then checks:
#   - the frame has a sane size (physical or logical, depending on scale)
#     and is not blank,
#   - the click reached the target app's button (state file clicks >= 1),
#   - the typed text arrived in the target app's entry.
#
# Prints PASS/FAIL lines and exits non-zero when any check fails.
set -uo pipefail

SMOKE=${1:-/work/wayland_smoke}
SCREEN=${SCREEN:-1280x800}
SCALE=${SCALE:-1}
EXPECTED_TEXT=${HELLO_SMOKE_TEXT:-hello parity}
STATE=${HELLO_TARGET_STATE:-/work/hello-target-state.json}
FRAME=${HELLO_TARGET_FRAME:-/work/hello-target-frame.png}
failures=0

pass() { printf 'PASS: %s\n' "$1"; }
fail() { printf 'FAIL: %s\n' "$1"; failures=$((failures + 1)); }

if [[ ! -x "$SMOKE" ]]; then
    printf 'FAIL: wayland_smoke binary not found at %s\n' "$SMOKE"
    exit 1
fi

# Start the GTK target app and wait for its first state write.
rm -f "$STATE" "$STATE.tmp" "$FRAME"
HELLO_TARGET_STATE="$STATE" gjs -m /opt/hello/target.js >/tmp/hello-target.log 2>&1 &
app_pid=$!
for _ in $(seq 1 100); do
    [[ -s "$STATE" ]] && break
    sleep 0.1
done
if [[ ! -s "$STATE" ]]; then
    fail "target app did not write $STATE; see /tmp/hello-target.log"
    kill "$app_pid" 2>/dev/null || true
    exit 1
fi

# One smoke run: capture, click the centre, type the text. The example's
# contract: wayland_smoke <png> <x-fraction> <y-fraction> [text]; it prints
# FRAME_SIZE=, SCREEN_SIZE=, CLICKED= and TYPED_TEXT= lines.
#
# First close the overview: its surface covers the whole screen and would
# swallow the smoke's click and its typed text.
hello-close-overview
sleep 1
export HELLO_WAYLAND_DIRECT=1
smoke_log=/work/hello-smoke.log
if ! "$SMOKE" "$FRAME" 0.5 0.5 "$EXPECTED_TEXT" > "$smoke_log" 2>&1; then
    fail "wayland_smoke failed (exit $?); see $smoke_log"
    cat "$smoke_log"
    kill "$app_pid" 2>/dev/null || true
    exit 1
fi
if grep -q "TYPED_TEXT=$EXPECTED_TEXT" "$smoke_log"; then
    pass "wayland_smoke reported TYPED_TEXT=$EXPECTED_TEXT"
else
    fail "wayland_smoke did not report TYPED_TEXT=$EXPECTED_TEXT: $(grep TYPED "$smoke_log" || echo no TYPED_TEXT line)"
fi
if grep -q '^CLICKED=0.5,0.5$' "$smoke_log"; then
    pass "wayland_smoke clicked the centre (0.5, 0.5)"
else
    fail "wayland_smoke did not report the click: $(grep CLICKED "$smoke_log" || echo no CLICKED line)"
fi

# Give the input events a moment to settle in the app.
sleep 1

# Frame: the example prints the size it captured; it must be the physical
# or the logical monitor size, never blank. At scale 2 Mutter's screen cast
# may deliver either one, and which one the backend picks is its contract;
# both are sane here.
frame_size=$(grep -o 'FRAME_SIZE=[0-9]*x[0-9]*' "$smoke_log" 2>/dev/null | cut -d= -f2)
if [[ ! -s "$FRAME" ]]; then
    fail "no frame written to $FRAME"
elif [[ -z "$frame_size" ]]; then
    fail "wayland_smoke printed no FRAME_SIZE line"
else
    check=$(hello-frame-check "$FRAME")
    size=$frame_size
    blank=$(grep -o 'BLANK=[a-z]*' <<<"$check" | cut -d= -f2)
    IFS=x read -r pw ph <<<"$SCREEN"
    lw=$(( pw / SCALE ))
    lh=$(( ph / SCALE ))
    if [[ "$size" == "${pw}x${ph}" || "$size" == "${lw}x${lh}" ]]; then
        pass "frame size $size matches the $SCREEN monitor at scale $SCALE"
    else
        fail "frame size $size matches neither ${pw}x${ph} nor ${lw}x${lh}"
    fi
    if [[ "$blank" == "no" ]]; then
        pass "frame is not blank"
    else
        fail "frame is blank"
    fi
fi

# Interaction: the click must have reached the button and the text the
# entry. The app writes state on every change.
state=$(cat "$STATE" 2>/dev/null)
clicks=$(python3 -c "import json,sys; print(json.loads(sys.argv[1])['clicks'])" "$state" 2>/dev/null || echo 0)
got_text=$(python3 -c "import json,sys; print(json.loads(sys.argv[1])['text'])" "$state" 2>/dev/null || echo '')
if (( clicks >= 1 )); then
    pass "click landed on the button (clicks=$clicks)"
else
    fail "click did not reach the button (clicks=$clicks, state=$state)"
fi
if [[ "$got_text" == "$EXPECTED_TEXT" ]]; then
    pass "typed text arrived in the entry"
else
    fail "typed text missing in the entry (got '$got_text', want '$EXPECTED_TEXT')"
fi

kill "$app_pid" 2>/dev/null || true
wait "$app_pid" 2>/dev/null || true

if (( failures > 0 )); then
    printf 'parity check: %d failure(s)\n' "$failures"
    exit 1
fi
printf 'parity check: all passed\n'
exit 0
