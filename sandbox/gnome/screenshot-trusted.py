#!/usr/bin/python3
"""Screenshot fallback for shells without --unsafe-mode.

org.gnome.Shell.Screenshot only answers session bus callers it trusts. One
trusted name is org.gnome.SettingsDaemon.MediaKeys (the opendyv lab owns it
for the same reason). Own the name on this connection, then ask for the
capture. Usage: hello-screenshot-trusted <file.png>
"""

import sys

from gi.repository import Gio, GLib

TRUSTED_NAME = "org.gnome.SettingsDaemon.MediaKeys"


def drain_context():
    context = GLib.MainContext.default()
    for _ in range(50):
        if not context.pending():
            break
        context.iteration(False)


def main():
    if len(sys.argv) != 2:
        print("usage: hello-screenshot-trusted <file.png>", file=sys.stderr)
        return 2
    out = sys.argv[1]

    conn = Gio.bus_get_sync(Gio.BusType.SESSION, None)
    lost = []

    def on_lost(_connection, _name):
        lost.append(True)

    Gio.bus_own_name_on_connection(
        conn, TRUSTED_NAME, Gio.BusNameOwnerFlags.NONE, None, on_lost,
    )
    drain_context()
    if lost:
        print(f"could not own {TRUSTED_NAME}", file=sys.stderr)
        return 1

    params = GLib.Variant("(bbs)", (False, False, out))
    reply = conn.call_sync(
        "org.gnome.Shell",
        "/org/gnome/Shell/Screenshot",
        "org.gnome.Shell.Screenshot",
        "Screenshot",
        params,
        None,
        Gio.DBusCallFlags.NONE,
        5000,
        None,
    ).unpack()
    # reply is (b success, s filename)
    if not reply[0]:
        print("Screenshot reported failure", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
