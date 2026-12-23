#!/usr/bin/python3
"""Close the GNOME overview so captures and emulated input see the app.

The headless shell opens the overview at startup and a newly mapped window
does not close it; the overview surface covers the whole screen and
swallows clicks meant for the app. Escape is the shell's "close overview"
key, injected here through Mutter's RemoteDesktop input session — the same
D-Bus the Wayland backend's direct mode uses. The session object only
lives as long as the connection that created it, so CreateSession and the
key events share one connection. Harmless when the overview is already
closed.
"""

import sys

from gi.repository import Gio, GLib

ROOT = "org.gnome.Mutter.RemoteDesktop"
SESSION_IFACE = ROOT + ".Session"
ESCAPE_KEYSYM = 0xFF1B


def main():
    conn = Gio.bus_get_sync(Gio.BusType.SESSION, None)
    reply = conn.call_sync(
        ROOT,
        "/org/gnome/Mutter/RemoteDesktop",
        ROOT,
        "CreateSession",
        None,
        None,
        Gio.DBusCallFlags.NONE,
        -1,
        None,
    )
    path = reply.unpack()[0]
    # The session refuses input until it is started.
    conn.call_sync(
        ROOT,
        path,
        SESSION_IFACE,
        "Start",
        None,
        None,
        Gio.DBusCallFlags.NONE,
        -1,
        None,
    )
    for pressed in (True, False):
        args = GLib.Variant("(ub)", (ESCAPE_KEYSYM, pressed))
        conn.call_sync(
            ROOT,
            path,
            SESSION_IFACE,
            "NotifyKeyboardKeysym",
            args,
            None,
            Gio.DBusCallFlags.NONE,
            -1,
            None,
        )
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except Exception as error:  # noqa: BLE001 - report any D-Bus failure
        print(f"hello-close-overview: {error}", file=sys.stderr)
        sys.exit(1)