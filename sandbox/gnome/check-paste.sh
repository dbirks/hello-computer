#!/usr/bin/env bash
# Container half of the clipboard-paste parity check; runs inside the
# container as the entrypoint command, after "gnome ready", with the
# wayland_smoke binary mounted at $1 (default /work/wayland_smoke).
#
# The stock US layout cannot type characters such as ü, €, or 日本語, so
# type_text must paste the whole string through the clipboard and put the
# user's clipboard back afterwards. This script proves all of that live on
# Mutter's direct D-Bus interface (HELLO_WAYLAND_DIRECT=1, set by the
# entrypoint pass-through):
#
#   1. a holder session puts a known value on the clipboard and keeps it
#      alive (the container's GTK typelib has no Clipboard class, so the
#      holder talks Mutter's Session interface directly);
#   2. wayland_smoke types the untypeable text into the target app; with
#      HELLO_SMOKE_HOLD_SECONDS set it stays alive afterwards so the
#      restored clipboard can still be read;
#   3. the entry must hold exactly the pasted text;
#   4. a reader session must read the holder's value back — the paste
#      saved it, offered its text, and restored what was there.
#
# Prints PASS/FAIL lines and exits non-zero when any check fails.
set -uo pipefail

SMOKE=${1:-/work/wayland_smoke}
SCREEN=${SCREEN:-1280x800}
SCALE=${SCALE:-1}
EXPECTED_TEXT=${HELLO_SMOKE_TEXT:-Grüße, naïve café — 5 € 日本語}
KEEP=${HELLO_CLIP_KEEP:-parity keep}
STATE=${HELLO_TARGET_STATE:-/work/hello-target-state.json}
FRAME=${HELLO_TARGET_FRAME:-/work/hello-target-frame.png}
HOLD_SECONDS=${HELLO_CLIP_HOLD:-20}
MIME='text/plain;charset=utf-8'
WORK=$(dirname "$STATE")
HELPER=$WORK/clip-helper.py
failures=0

pass() { printf 'PASS: %s\n' "$1"; }
fail() { printf 'FAIL: %s\n' "$1"; failures=$((failures + 1)); }

if [[ ! -x "$SMOKE" ]]; then
    printf 'FAIL: wayland_smoke binary not found at %s\n' "$SMOKE"
    exit 1
fi

# ---------------------------------------------------------------- holder --
# The clipboard helper: one Mutter remote session holds a value on the
# clipboard and answers its transfers; another session reads the current
# clipboard back. Both need the session bus, which the entrypoint sets up.
cat >"$HELPER" <<'PYEOF'
#!/usr/bin/env python3
"""Holder/getter for the session clipboard via a Mutter remote session.

  clip-helper.py hold <text>   put <text> on the clipboard and keep it.
  clip-helper.py get <mime>    read <mime> from the clipboard owner.
"""
import os
import select
import sys
import time

import gi

gi.require_version("Gio", "2.0")
from gi.repository import GLib, Gio  # noqa: E402

DEST = "org.gnome.Mutter.RemoteDesktop"
ROOT = "/org/gnome/Mutter/RemoteDesktop"
SESSION_IF = "org.gnome.Mutter.RemoteDesktop.Session"
MIME = "text/plain;charset=utf-8"


def new_session():
    conn = Gio.bus_get_sync(Gio.BusType.SESSION, None)
    res = conn.call_sync(DEST, ROOT, "org.gnome.Mutter.RemoteDesktop",
                         "CreateSession", None, None,
                         Gio.DBusCallFlags.NONE, -1, None)
    path = res.unpack()[0]
    conn.call_sync(DEST, path, SESSION_IF, "Start", None, None,
                   Gio.DBusCallFlags.NONE, -1, None)
    conn.call_sync(DEST, path, SESSION_IF, "EnableClipboard",
                   GLib.Variant("(a{sv})", ({},)), None,
                   Gio.DBusCallFlags.NONE, -1, None)
    return conn, path


def pump(ctx, seconds):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        while ctx.pending():
            ctx.iteration(False)
        time.sleep(0.05)


def read_fd(fd):
    # Mutter hands out a non-blocking pipe filled by an asynchronous
    # transfer, so wait for readability instead of failing on EAGAIN.
    chunks = []
    deadline = time.monotonic() + 10
    while True:
        ready, _, _ = select.select([fd], [], [], max(0.0, deadline - time.monotonic()))
        if not ready:
            print("READ-TIMEOUT", flush=True)
            break
        chunk = os.read(fd, 65536)
        if not chunk:
            break
        chunks.append(chunk)
    os.close(fd)
    return b"".join(chunks)


def main():
    mode = sys.argv[1]
    conn, path = new_session()
    ctx = GLib.MainContext.default()
    if mode == "hold":
        text = sys.argv[2].encode("utf-8")

        def on_signal(c, s, p, iface, name, params, data):
            if name != "SelectionTransfer":
                return
            _mime, serial = params.unpack()
            body, fd_list = conn.call_with_unix_fd_list_sync(
                DEST, path, SESSION_IF, "SelectionWrite",
                GLib.Variant("(u)", (serial,)), None,
                Gio.DBusCallFlags.NONE, -1, None)
            fd = int(fd_list.get(body.unpack()[0]))
            payload = text
            while payload:
                written = os.write(fd, payload)
                payload = payload[written:]
            os.close(fd)
            conn.call_sync(DEST, path, SESSION_IF, "SelectionWriteDone",
                           GLib.Variant("(ub)", (serial, True)), None,
                           Gio.DBusCallFlags.NONE, -1, None)

        conn.signal_subscribe(DEST, SESSION_IF, "SelectionTransfer", path,
                              None, Gio.DBusSignalFlags.NONE, on_signal, None)
        options = GLib.Variant("(a{sv})", ({"mime-types": GLib.Variant("as", [MIME])},))
        conn.call_sync(DEST, path, SESSION_IF, "SetSelection", options,
                       None, Gio.DBusCallFlags.NONE, -1, None)
        print("HELD:" + text.decode("utf-8"), flush=True)
        while True:
            pump(ctx, 0.2)
    elif mode == "get":
        mime = sys.argv[2]
        body, fd_list = conn.call_with_unix_fd_list_sync(
            DEST, path, SESSION_IF, "SelectionRead",
            GLib.Variant("(s)", (mime,)), None,
            Gio.DBusCallFlags.NONE, -1, None)
        data = read_fd(int(fd_list.get(body.unpack()[0])))
        print("CLIP:" + data.decode("utf-8", "replace"), flush=True)
    else:
        raise SystemExit("mode must be hold or get")


if __name__ == "__main__":
    main()
PYEOF

# ------------------------------------------------------------- target app --
rm -f "$STATE" "$STATE.tmp" "$FRAME"
HELLO_TARGET_STATE="$STATE" gjs -m /opt/hello/target.js >"$WORK/hello-target.log" 2>&1 &
app_pid=$!
for _ in $(seq 1 100); do
    [[ -s "$STATE" ]] && break
    sleep 0.1
done
if [[ ! -s "$STATE" ]]; then
    fail "target app did not write $STATE; see $WORK/hello-target.log"
    kill "$app_pid" 2>/dev/null || true
    exit 1
fi
# Its surface covers the whole screen and would swallow the paste combo.
hello-close-overview
# The app wrote its state right after present(), but under load its window
# may still be unmapped, and the overview may still be coming down: wait
# until the app is mapped, sized, drawn and really on screen before the
# smoke clicks. A lost click must fail the check, never be retried.
if ! wait_msg=$(hello-wait-ready "$STATE"); then
    fail "target app was not on screen before the paste: ${wait_msg:-hello-wait-ready failed}"
    kill "$app_pid" 2>/dev/null || true
    exit 1
fi

# ------------------------------------------------------------------ holder --
python3 "$HELPER" hold "$KEEP" >"$WORK/clip-holder.log" 2>&1 &
holder_pid=$!
held=0
for _ in $(seq 1 100); do
    grep -q "^HELD:" "$WORK/clip-holder.log" 2>/dev/null && held=1 && break
    sleep 0.1
done
if (( held == 1 )); then
    pass "holder put \"$KEEP\" on the clipboard"
else
    fail "holder did not take the clipboard; see $WORK/clip-holder.log"
    kill "$holder_pid" "$app_pid" 2>/dev/null || true
    exit 1
fi

# ------------------------------------------------------------------- smoke --
export HELLO_WAYLAND_DIRECT=1 HELLO_SMOKE_HOLD_SECONDS="$HOLD_SECONDS"
"$SMOKE" "$FRAME" 0.5 0.5 "$EXPECTED_TEXT" >"$WORK/hello-smoke.log" 2>&1 &
smoke_pid=$!

# The pasted text must land in the entry while the smoke session is alive.
arrived=0
deadline=$(( $(date +%s) + 20 ))
while (( $(date +%s) < deadline )); do
    got=$(python3 -c "import json,sys; print(json.loads(sys.argv[1])['text'])" "$(cat "$STATE" 2>/dev/null)" 2>/dev/null)
    if [[ "$got" == "$EXPECTED_TEXT" ]]; then
        arrived=1
        break
    fi
    sleep 0.5
done
if (( arrived == 1 )); then
    pass "the untypeable text arrived in the entry"
else
    fail "the untypeable text never arrived (got '$got', want '$EXPECTED_TEXT'); see $WORK/hello-smoke.log"
fi

# The holder's value must be back on the clipboard: the paste saved it,
# offered its own text, and restored what was there. The restore happens
# after the target's reads settle, so the value can still be the pasted
# text for a moment; keep reading until the holder's value shows up.
clip_ok=0
clip_line=""
clip_deadline=$(( $(date +%s) + 10 ))
while (( $(date +%s) < clip_deadline )); do
    clip_line=$(timeout 15 python3 "$HELPER" get "$MIME" 2>"$WORK/clip-get.log")
    clip_value=${clip_line#CLIP:}
    if [[ "$clip_line" == CLIP:* && "$clip_value" == "$KEEP" ]]; then
        clip_ok=1
        break
    fi
    sleep 0.3
done
if (( clip_ok == 1 )); then
    pass "the clipboard was restored to \"$KEEP\" after the paste"
else
    fail "the clipboard was not restored (got '${clip_line:-<error>}', want 'CLIP:$KEEP'); see $WORK/clip-get.log"
fi

wait "$smoke_pid"
smoke_status=$?
if (( smoke_status == 0 )) && grep -qF "TYPED_TEXT=$EXPECTED_TEXT" "$WORK/hello-smoke.log"; then
    pass "wayland_smoke reported TYPED_TEXT=$EXPECTED_TEXT"
else
    fail "wayland_smoke did not report TYPED_TEXT=$EXPECTED_TEXT (exit $smoke_status)"
    cat "$WORK/hello-smoke.log"
fi
if grep -q '^CLICKED=0.5,0.5$' "$WORK/hello-smoke.log"; then
    pass "wayland_smoke clicked the centre (0.5, 0.5)"
else
    fail "wayland_smoke did not report the click"
fi

kill "$holder_pid" 2>/dev/null || true
kill "$app_pid" 2>/dev/null || true
wait "$app_pid" 2>/dev/null || true

if (( failures > 0 )); then
    printf 'paste check: %d failure(s)\n' "$failures"
    exit 1
fi
printf 'paste check: all passed\n'
exit 0
