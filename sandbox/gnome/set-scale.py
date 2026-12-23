#!/usr/bin/python3
"""Apply an integer scale factor to Mutter's headless virtual monitor.

The virtual monitor created by `gnome-shell --headless --virtual-monitor`
has no --scale flag; org.gnome.Mutter.DisplayConfig is the supported way
to change its scale (this is the same route the opendyv lab uses for
fractional scales). Usage: hello-set-scale <scale>

Exits 0 when the compositor reports the new scale back, 1 otherwise.
"""

import sys

from gi.repository import Gio, GLib

DEST = "org.gnome.Mutter.DisplayConfig"
PATH = "/org/gnome/Mutter/DisplayConfig"
IFACE = "org.gnome.Mutter.DisplayConfig"


def call(conn, method, params, reply):
    return conn.call_sync(
        DEST, PATH, IFACE, method, params, reply,
        Gio.DBusCallFlags.NONE, 5000, None,
    )


def main():
    if len(sys.argv) != 2:
        print("usage: hello-set-scale <scale>", file=sys.stderr)
        return 2
    scale = float(sys.argv[1])
    if not 0.5 <= scale <= 4.0:
        print(f"scale {scale} out of range", file=sys.stderr)
        return 2

    conn = Gio.bus_get_sync(Gio.BusType.SESSION, None)
    state = call(conn, "GetCurrentState", None, None).unpack()
    serial, monitors = state[0], state[1]
    if not monitors:
        print("no monitors reported by Mutter", file=sys.stderr)
        return 1

    # One virtual monitor in this sandbox; take the first and use its
    # current mode so the resolution does not change, only the scale.
    spec, modes, _props = monitors[0]
    connector = spec[0]
    current_mode, supported = None, []
    for mode in modes:
        mode_id, _w, _h, _refresh, _pref, scales, mode_props = mode
        if mode_props.get("is-current", False):
            current_mode = mode_id
            supported = list(scales)
    if current_mode is None and modes:
        current_mode = modes[0][0]
        supported = list(modes[0][5])
    if current_mode is None:
        print("no mode on the virtual monitor", file=sys.stderr)
        return 1
    if supported and scale not in supported:
        print(
            f"scale {scale} not supported; modes offer {supported}",
            file=sys.stderr,
        )
        return 1

    # Method 1 is "temporary": the change lives for this session only.
    logical = GLib.Variant(
        "a(iiduba(ssa{sv}))",
        [(0, 0, scale, 0, True, [(connector, current_mode, {})]),],
    )
    params = GLib.Variant(
        "(uua(iiduba(ssa{sv}))a{sv})",
        (serial, 1, logical, {}),
    )
    call(conn, "ApplyMonitorsConfig", params, None)

    # Verify Mutter actually adopted the scale.
    after = call(conn, "GetCurrentState", None, None).unpack()
    for logical_monitor in after[2]:
        if logical_monitor[5]:  # monitors list is non-empty
            got = logical_monitor[2]
            print(f"scale applied: virtual monitor now at {got}")
            if abs(got - scale) < 0.001:
                return 0
            return 1
    print("Mutter reported no logical monitors after applying", file=sys.stderr)
    return 1


if __name__ == "__main__":
    sys.exit(main())
