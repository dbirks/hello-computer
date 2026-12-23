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
# The container keymap is the stock US layout: every printable ASCII
# character (0x20 to 0x7e) must arrive exactly, which scripts/check_wayland_parity.sh
# checks at both scales. Characters the layout lacks (ü, €, …) have no
# keyboard route on this Mutter: its EIS server offers no ei_text and
# NotifyKeyboardKeysym drops keysyms the keymap has no keycode for. The
# backend pastes such strings through the clipboard instead (checked by
# scripts/check_wayland_parity.sh step (c2) with hello-check-paste); with
# clipboard access switched off (HELLO_WAYLAND_NO_CLIPBOARD=1) there is no
# route at all, and the backend refuses the whole string before typing
# anything, naming the first character it cannot produce; with
# HELLO_EXPECT_UNTYPEABLE=1 this script checks exactly that refusal: the
# smoke run fails with `cannot type "<char>" with this keyboard layout`
# and the entry keeps whatever it had (nothing).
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
EXPECT_UNTYPEABLE=${HELLO_EXPECT_UNTYPEABLE:-0}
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
# The app wrote its state right after present(), but under load its window
# may still be unmapped, and the overview may still be coming down: wait
# until the app is mapped, sized, drawn and really on screen before the
# smoke clicks. A lost click must fail the check, never be retried.
if ! wait_msg=$(hello-wait-ready "$STATE"); then
    fail "target app was not on screen before the click: ${wait_msg:-hello-wait-ready failed}"
    kill "$app_pid" 2>/dev/null || true
    exit 1
fi
export HELLO_WAYLAND_DIRECT=1
smoke_log=/work/hello-smoke.log
smoke_ok=1
"$SMOKE" "$FRAME" 0.5 0.5 "$EXPECTED_TEXT" > "$smoke_log" 2>&1 || smoke_ok=0
if (( EXPECT_UNTYPEABLE == 1 )); then
    if (( smoke_ok == 1 )); then
        fail "wayland_smoke typed text the layout cannot produce; it must refuse the whole string"
        kill "$app_pid" 2>/dev/null || true
        exit 1
    fi
    if grep -qF 'cannot type "' "$smoke_log"; then
        pass "wayland_smoke refused the untypeable text: $(grep -m1 -o 'cannot type .*keyboard layout' "$smoke_log")"
    else
        fail "wayland_smoke failed without naming an unavailable character; see $smoke_log"
        cat "$smoke_log"
        kill "$app_pid" 2>/dev/null || true
        exit 1
    fi
else
    if (( smoke_ok == 0 )); then
        fail "wayland_smoke failed; see $smoke_log"
        cat "$smoke_log"
        kill "$app_pid" 2>/dev/null || true
        exit 1
    fi
    if grep -qF "TYPED_TEXT=$EXPECTED_TEXT" "$smoke_log"; then
        pass "wayland_smoke reported TYPED_TEXT=$EXPECTED_TEXT"
    else
        fail "wayland_smoke did not report TYPED_TEXT=$EXPECTED_TEXT: $(grep TYPED "$smoke_log" || echo no TYPED_TEXT line)"
    fi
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
# entry. The app writes state on every change. Mutter can still be busy
# when the smoke run ends (software rendering, the screencast stream it
# just opened), so queued key events may land a second or more late:
# poll the state instead of reading it once.
settle_deadline=$(( $(date +%s) + 15 ))
state=''
clicks=0
got_text=''
while :; do
    state=$(cat "$STATE" 2>/dev/null)
    clicks=$(python3 -c "import json,sys; print(json.loads(sys.argv[1])['clicks'])" "$state" 2>/dev/null || echo 0)
    got_text=$(python3 -c "import json,sys; print(json.loads(sys.argv[1])['text'])" "$state" 2>/dev/null || echo '')
    if (( EXPECT_UNTYPEABLE == 1 )); then
        if (( clicks >= 1 )) && [[ -z "$got_text" ]]; then
            break
        fi
    elif (( clicks >= 1 )) && [[ "$got_text" == "$EXPECTED_TEXT" ]]; then
        break
    fi
    if (( $(date +%s) >= settle_deadline )); then
        break
    fi
    sleep 0.5
done
if (( clicks >= 1 )); then
    pass "click landed on the button (clicks=$clicks)"
else
    fail "click did not reach the button (clicks=$clicks, state=$state)"
fi
if (( EXPECT_UNTYPEABLE == 1 )); then
    if [[ -z "$got_text" ]]; then
        pass "the refused text left nothing in the entry"
    else
        fail "the refused text left '$got_text' in the entry"
    fi
else
    if [[ "$got_text" == "$EXPECTED_TEXT" ]]; then
        pass "typed text arrived in the entry"
    else
        fail "typed text missing in the entry (got '$got_text', want '$EXPECTED_TEXT')"
    fi
fi

kill "$app_pid" 2>/dev/null || true
wait "$app_pid" 2>/dev/null || true

if (( failures > 0 )); then
    printf 'parity check: %d failure(s)\n' "$failures"
    exit 1
fi
printf 'parity check: all passed\n'
exit 0
