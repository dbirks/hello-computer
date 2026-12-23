#!/usr/bin/env python3
"""Wait until the GTK target app is really on screen.

The parity checkers (hello-check-parity, hello-check-paste,
hello-check-extension) start the target app, close the GNOME overview and
then click and type into the app. The app writes its state file right
after present(), but under load the window may stay unmapped, unsized or
undrawn for seconds more, and input sent that early is lost (the
"clicks=0" flake this replaces). target.js therefore sets "ready": true
in its state file only once the window is mapped, has its final size and
has drawn a frame.

This helper waits for that flag (30 s by default), then confirms the
overview is really gone: a captured frame shows the app window as a
bright fullscreen surface, while the open overview and the empty desktop
behind it are dark, so bright frame corners prove both that the app is
on screen and that nothing covers it. That matters when the app drew its
frame before the overview was closed: hello-close-overview only sends
Escape and cannot tell whether the shell has finished removing the
overview, and a click during that moment would still be swallowed.

Usage: hello-wait-ready <state-file> [timeout-seconds]

Exits 0 silently once the app is ready and on screen; on timeout prints
the reason on stdout and exits 1.
"""

import json
import os
import subprocess
import sys
import time

import gi

# GdkPixbuf, not Gdk: GTK4 dropped Gdk.Pixbuf (same choice as
# frame-check.py).
gi.require_version("GdkPixbuf", "2.0")
from gi.repository import GdkPixbuf  # noqa: E402

CORNER = 60    # corner sample box, in pixels
STEP = 4       # sample every STEP pixels inside the box
BRIGHT = 128   # mean corner luma above this means the app window shows
SHOT = "/tmp/hello-wait-ready-shot.png"


def state_ready(path):
    """True when the state file reports the window as mapped and drawn."""
    try:
        with open(path, encoding="utf-8") as handle:
            return json.loads(handle.read()).get("ready") is True
    except (OSError, ValueError):
        return False


def screen_shows_app():
    """True when a fresh capture shows the app window, not the overview.

    The overview dims the whole screen and the empty desktop behind it is
    dark too (measured: corner luma ~40-60), while the fullscreen app
    window is bright (measured ~245). Sampling the four corners ignores
    whatever the overview draws in the middle (search box, workspace
    thumbnails).
    """
    try:
        pixbuf = GdkPixbuf.Pixbuf.new_from_file(SHOT)
    except Exception:  # noqa: BLE001 - a bad capture simply means "not yet"
        return False
    width = pixbuf.get_width()
    height = pixbuf.get_height()
    channels = pixbuf.get_n_channels()
    rowstride = pixbuf.get_rowstride()
    pixels = pixbuf.get_pixels()
    total = count = 0
    for ox, oy in ((0, 0), (width - CORNER, 0),
                   (0, height - CORNER), (width - CORNER, height - CORNER)):
        for y in range(oy, oy + CORNER, STEP):
            for x in range(ox, ox + CORNER, STEP):
                i = y * rowstride + x * channels
                r, g, b = pixels[i], pixels[i + 1], pixels[i + 2]
                total += (299 * r + 587 * g + 114 * b) // 1000
                count += 1
    return count > 0 and total / count > BRIGHT


def main():
    if len(sys.argv) not in (2, 3):
        print("usage: hello-wait-ready <state-file> [timeout-seconds]",
              file=sys.stderr)
        return 2
    state_path = sys.argv[1]
    timeout = float(sys.argv[2]) if len(sys.argv) == 3 else 30.0

    deadline = time.monotonic() + timeout
    ready_seen = False
    result = 1
    try:
        while True:
            if state_ready(state_path):
                ready_seen = True
                # hello-shot handles the Screenshot trust fallbacks; its
                # output is noise here, a missing or stale capture just
                # reads as "not on screen yet".
                subprocess.run(["hello-shot", SHOT],
                               capture_output=True, check=False)
                if screen_shows_app():
                    result = 0
                    break
            if time.monotonic() >= deadline:
                break
            time.sleep(0.2)
        if result == 1:
            if ready_seen:
                print("hello-wait-ready: the target app reported ready, but "
                      f"the screen still does not show its window after "
                      f"{timeout:g}s (the overview may still be up, or the "
                      "window vanished); captures kept showing a dark "
                      "desktop")
            else:
                print("hello-wait-ready: the target app never wrote "
                      f'"ready": true to {state_path} within {timeout:g}s '
                      "(window not mapped, sized or drawn?)")
    finally:
        try:
            os.remove(SHOT)
        except OSError:
            pass
    return result


if __name__ == "__main__":
    try:
        sys.exit(main())
    except Exception as error:  # noqa: BLE001 - report any unexpected failure
        print(f"hello-wait-ready: {error}", file=sys.stderr)
        sys.exit(1)