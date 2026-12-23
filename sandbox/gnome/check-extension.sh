#!/usr/bin/env bash
# Extension half of the Wayland parity check; runs inside the container as
# the entrypoint command, after "gnome ready".
#
# Usage: hello-check-extension [wayland_smoke]
#
#   The optional wayland_smoke binary enables the click-through check: a
#   click sent at the ring's position while the ring is visible must reach
#   the target window below it (the ring draws on top but must never take
#   the click).
#
# Checks, in order:
#   1. the extension is installed, enabled and error-free
#      (Shell.Extensions.ListExtensions + GetExtensionInfo over D-Bus; the
#      gnome-extensions CLI cannot talk to this headless shell — it makes
#      no bus call at all and reports "Failed to connect to GNOME Shell"),
#   2. the shell log has no JS errors,
#   3. the overlay appears at the right place for a sample message: an
#      action_exec line on $XDG_RUNTIME_DIR/hello-computer.sock at
#      (0.5, 0.5) draws the accent ring; a captured frame must show that
#      ring centred on the point (hello-ring-check), at any scale,
#   4. click-through: while the ring is visible, a click at the ring's
#      position (wayland_smoke with empty text) reaches the target
#      button below it (the state file's clicks go up),
#   5. GetActiveWindow reports the real focused window (the target app
#      this check starts),
#   6. disabling the extension removes everything: the D-Bus service is
#      gone, the agent socket has no client any more, and the shell log
#      has no JS errors from the disable path.
#
# Prints PASS/FAIL lines and exits non-zero when any check fails.
set -uo pipefail

SMOKE=${1:-}
UUID=${HELLO_EXTENSION_UUID:-hello-computer@dbirks.github.io}
SHELL_LOG=/var/log/hello/gnome-shell.log
STATE=/tmp/hello-ext-state.json
failures=0

pass() { printf 'PASS: %s\n' "$1"; }
fail() { printf 'FAIL: %s\n' "$1"; failures=$((failures + 1)); }
skip() { printf 'SKIP: %s\n' "$1"; }

# ------------------------------------------------------------- target app --
# The checks need a real window: GetActiveWindow must report it, and the
# click-through click must land on its button (the screen centre).
rm -f "$STATE"
HELLO_TARGET_STATE="$STATE" gjs -m /opt/hello/target.js >/tmp/hello-ext-target.log 2>&1 &
app_pid=$!
for _ in $(seq 1 100); do
    [[ -s "$STATE" ]] && break
    sleep 0.1
done
if [[ ! -s "$STATE" ]]; then
    fail "target app did not write $STATE; see /tmp/hello-ext-target.log"
    kill "$app_pid" 2>/dev/null || true
    exit 1
fi
# The headless shell opens the overview at startup; its surface would
# swallow the clicks below.
hello-close-overview
# The app wrote its state right after present(), but under load its window
# may still be unmapped, and the overview may still be coming down: wait
# until the app is mapped, sized, drawn and really on screen before the
# clicks below. A lost click must fail the check, never be retried.
if ! wait_msg=$(hello-wait-ready "$STATE"); then
    fail "target app was not on screen before the clicks: ${wait_msg:-hello-wait-ready failed}"
    kill "$app_pid" 2>/dev/null || true
    exit 1
fi

# ------------------------------------------------------- 1. info + state --
list=$(gdbus call --session --dest org.gnome.Shell --object-path /org/gnome/Shell \
    --method org.gnome.Shell.Extensions.ListExtensions 2>&1)
if grep -q "$UUID" <<<"$list"; then
    pass "ListExtensions knows $UUID"
else
    fail "ListExtensions does not know $UUID: $list"
fi

ext_info=$(gdbus call --session --dest org.gnome.Shell --object-path /org/gnome/Shell \
    --method org.gnome.Shell.Extensions.GetExtensionInfo "$UUID" 2>&1)
if grep -q "'enabled': <true>" <<<"$ext_info" && grep -q "'error': <''>" <<<"$ext_info"; then
    pass "GetExtensionInfo reports enabled and no error"
else
    fail "GetExtensionInfo: $ext_info"
fi

# --------------------------------------------------------- 2. no JS errors --
if [[ -f "$SHELL_LOG" ]] && grep -q 'JS ERROR' "$SHELL_LOG"; then
    fail "shell log has JS errors: $(grep -m1 'JS ERROR' "$SHELL_LOG")"
else
    pass "no JS errors in $SHELL_LOG"
fi

# ------------------------------------------------ 3 + 4. overlay + click --
# The sample action_exec sits at (0.5, 0.5), so the ring must appear
# centred there. Lines at 150 ms intervals keep the ring on screen
# continuously (VISIBLE_MS is 180 ms), so any capture during the burst
# can see it.
hello-socket-probe --interval 150 --count 80 >/tmp/hello-ext-probe.log 2>&1 &
probe_pid=$!
ring=/tmp/hello-ext-ring.png
rm -f "$ring"
seen=0
ring_out=''
for _ in 1 2 3 4 5 6 7 8; do
    sleep 1
    hello-shot "$ring" 2>/dev/null || continue
    ring_out=$(hello-ring-check "$ring" 0.5 0.5 2>/dev/null)
    if grep -q 'OK=yes' <<<"$ring_out"; then
        seen=1
        break
    fi
done

# Close the burst before the disable check so its socket cannot confuse
# the "never connects" probe in check 6.
if kill -0 "$probe_pid" 2>/dev/null; then
    kill "$probe_pid" 2>/dev/null || true
fi
wait "$probe_pid" 2>/dev/null
probe_status=$?

if (( seen == 1 )); then
    pass "overlay ring at the sample point (0.5, 0.5): $ring_out"
elif (( probe_status == 3 )); then
    fail "the extension never connected to the agent socket"
else
    fail "overlay ring not at (0.5, 0.5) after the sample message: ${ring_out:-no capture}"
fi
rm -f "$ring"

# Click-through: while the ring is still up, click its position; the
# click must reach the button below (the overlay must never take it).
if (( seen == 1 )); then
    if [[ -n "$SMOKE" && -x "$SMOKE" ]]; then
        click_frame=/tmp/hello-ext-click-frame.png
        rm -f "$click_frame"
        if "$SMOKE" "$click_frame" 0.5 0.5 "" >/tmp/hello-ext-smoke.log 2>&1; then
            clicks=0
            for _ in 1 2 3 4 5 6 7 8 9 10; do
                clicks=$(python3 -c "import json; print(json.load(open('$STATE'))['clicks'])" 2>/dev/null || echo 0)
                (( clicks >= 1 )) && break
                sleep 1
            done
            if (( clicks >= 1 )); then
                pass "click through the visible overlay reached the button (clicks=$clicks)"
            else
                fail "click through the overlay did not reach the button (clicks=$clicks); see /tmp/hello-ext-smoke.log"
            fi
        else
            fail "wayland_smoke click-through run failed; see /tmp/hello-ext-smoke.log"
        fi
    else
        skip "click-through check: no wayland_smoke binary passed to hello-check-extension"
    fi
fi

# A frame a person can read: the entry holds typed text while the ring is
# up at the same time. The smoke binary's own PNG is captured before it
# types, so this frame comes from hello-shot after the typing landed.
if (( seen == 1 )) && [[ -n "$SMOKE" && -x "$SMOKE" ]]; then
    hello-socket-probe --interval 150 --count 40 >/tmp/hello-ext-probe2.log 2>&1 &
    probe2_pid=$!
    sleep 1
    typed_frame="/work/typed-ring-$SCALE.png"
    rm -f "$typed_frame"
    if "$SMOKE" /tmp/hello-ext-typed-frame.png 0.5 0.5 "hello parity" \
        >/tmp/hello-ext-smoke2.log 2>&1; then
        sleep 1
        if hello-shot "$typed_frame" 2>/dev/null \
            && hello-ring-check "$typed_frame" 0.5 0.5 >/dev/null 2>&1; then
            pass "typed+ring frame saved at $typed_frame"
        else
            fail "could not capture typed text with the ring visible"
        fi
    else
        fail "typed-frame smoke run failed; see /tmp/hello-ext-smoke2.log"
    fi
    if kill -0 "$probe2_pid" 2>/dev/null; then
        kill "$probe2_pid" 2>/dev/null || true
    fi
    wait "$probe2_pid" 2>/dev/null
else
    skip "typed+ring frame: needs the ring check and a wayland_smoke binary"
fi

# ---------------------------------------------------- 5. GetActiveWindow --
active=$(gdbus call --session --dest io.github.dbirks.HelloComputer.Shell \
    --object-path /io/github/dbirks/HelloComputer/Shell \
    --method io.github.dbirks.HelloComputer.Shell.GetActiveWindow 2>&1)
if grep -q "('Hello Target', '.*')" <<<"$active"; then
    pass "GetActiveWindow reports the real window: $active"
else
    fail "GetActiveWindow did not report the target window: $active"
fi

# ------------------------------------------------------------- 6. disable --
if ! gdbus call --session --dest org.gnome.Shell --object-path /org/gnome/Shell \
    --method org.gnome.Shell.Extensions.DisableExtension "$UUID" >/dev/null 2>&1; then
    fail "DisableExtension failed"
fi
sleep 1

# The D-Bus service must be gone.
if gdbus call --session --dest io.github.dbirks.HelloComputer.Shell \
    --object-path /io/github/dbirks/HelloComputer/Shell \
    --method io.github.dbirks.HelloComputer.Shell.GetActiveWindow >/dev/null 2>&1; then
    fail "GetActiveWindow still answers after disabling the extension"
else
    pass "D-Bus service gone after disable"
fi

# The agent socket must have no client: the probe waits for a connection
# that never comes (exit 3).
hello-socket-probe --count 1 --timeout 4 >/dev/null 2>&1
probe_status=$?
if (( probe_status == 3 )); then
    pass "extension disconnected from the agent socket"
else
    fail "something still connects to the agent socket after disable (probe exit $probe_status)"
fi

# And the disable path must not have thrown.
if [[ -f "$SHELL_LOG" ]] && grep -q 'JS ERROR' "$SHELL_LOG"; then
    fail "shell log has JS errors after disable: $(grep -m1 'JS ERROR' "$SHELL_LOG")"
else
    pass "no JS errors after disable"
fi

kill "$app_pid" 2>/dev/null || true
wait "$app_pid" 2>/dev/null || true

if (( failures > 0 )); then
    printf 'extension check: %d failure(s)\n' "$failures"
    exit 1
fi
printf 'extension check: all passed\n'
exit 0