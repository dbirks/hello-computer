#!/usr/bin/env bash
# Extension half of the Wayland parity check; runs inside the container as
# the entrypoint command, after "gnome ready". Checks, in order:
#
#   1. the hello-computer extension is installed, enabled and error-free
#      (Shell.Extensions.ListExtensions + GetExtensionInfo over D-Bus; the
#      gnome-extensions CLI cannot talk to this headless shell — it makes
#      no bus call at all and reports "Failed to connect to GNOME Shell"),
#   2. the shell log has no JS errors,
#   3. a sample action_exec line on $XDG_RUNTIME_DIR/hello-computer.sock
#      makes the overlay appear (before/after capture diff),
#   4. GetActiveWindow answers on the extension's D-Bus service.
#
# Prints PASS/FAIL lines and exits non-zero when any check fails.
set -uo pipefail

UUID=${HELLO_EXTENSION_UUID:-hello-computer@dbirks.github.io}
SHELL_LOG=/var/log/hello/gnome-shell.log
failures=0

pass() { printf 'PASS: %s\n' "$1"; }
fail() { printf 'FAIL: %s\n' "$1"; failures=$((failures + 1)); }

# ------------------------------------------------------- 1. info + state --
# The gnome-extensions CLI fails in this headless session even though the
# D-Bus interface answers, so go straight to the interface. ListExtensions
# must mention the uuid, and GetExtensionInfo must report enabled=true
# and an empty error string.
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

# ---------------------------------------------------- 3. overlay on socket --
pre=/tmp/hello-parity-pre.png
post=/tmp/hello-parity-post.png
rm -f "$pre" "$post"
if ! hello-shot "$pre"; then
    fail "could not capture the pre-message frame"
else
    hello-socket-probe --count 5 --interval 500 &
    probe_pid=$!
    # The extension retries its socket connection every 2 s; the first
    # action_exec shows the ring for 900 ms, five lines keep it up ~3 s.
    # Capture at t=2 s, 3 s and 4 s and take whichever sees the ring.
    seen=0
    for delay in 2 1 1; do
        sleep "$delay"
        hello-shot "$post" 2>/dev/null || true
        if [[ -s "$post" ]]; then
            diff=$(hello-frame-check "$pre" "$post" 2>/dev/null | grep -o 'DIFF=[0-9.]*' | cut -d= -f2)
            if [[ -n "$diff" ]] && python3 -c "import sys; sys.exit(0 if float('$diff') > 0.001 else 1)"; then
                seen=1
                break
            fi
        fi
        rm -f "$post"
    done
    wait "$probe_pid" 2>/dev/null
    probe_status=$?
    if (( probe_status == 3 )); then
        fail "the extension never connected to the agent socket"
    elif (( seen == 1 )); then
        pass "overlay appeared for the sample socket message"
    else
        fail "overlay did not appear for the sample socket message"
    fi
fi

# ----------------------------------------------------- 4. GetActiveWindow --
active=$(gdbus call --session --dest io.github.dbirks.HelloComputer.Shell \
    --object-path /io/github/dbirks/HelloComputer/Shell \
    --method io.github.dbirks.HelloComputer.Shell.GetActiveWindow 2>&1)
if grep -qE "\('.*', '.*'\)" <<<"$active"; then
    pass "GetActiveWindow answered: $active"
else
    fail "GetActiveWindow did not answer: $active"
fi

if (( failures > 0 )); then
    printf 'extension check: %d failure(s)\n' "$failures"
    exit 1
fi
printf 'extension check: all passed\n'
exit 0
