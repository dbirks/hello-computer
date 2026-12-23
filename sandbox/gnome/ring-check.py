#!/usr/bin/python3
"""Verify the extension's action ring is drawn at the expected position.

The hello-computer extension draws an accent-coloured (#4c8dff) ring at
the 0-1 point an agent action acts on. This checker loads a captured
frame, looks for accent pixels in a window around the expected position
and reports whether a ring is centred there.

Usage: hello-ring-check <frame.png> <x-fraction> <y-fraction> [tolerance]

Prints:
  ACCENT=<count> CENTER=<x>,<y> EXPECTED=<x>,<y> DIST=<px> OK=<yes|no>

OK is yes when enough accent pixels were found and their centroid sits
within `tolerance` (default 80) pixels of the expected position. Exit 0
when the ring is at the expected place, 1 when it is not, 2 on a usage
or read error.
"""

import sys

import gi

# GdkPixbuf, not Gdk: GTK4 dropped Gdk.Pixbuf, and the pixbuf gir is what
# the image carries. Decoding stays fast and dependency-light.
gi.require_version("GdkPixbuf", "2.0")
from gi.repository import GdkPixbuf  # noqa: E402

# The ring accent colour the extension draws (extension.js: ACCENT).
ACCENT = (0x4C, 0x8D, 0xFF)
COLOR_TOLERANCE = 48  # per channel
WINDOW = 160  # pixels around the expected centre to scan
MIN_ACCENT = 40  # a ring band is hundreds of pixels at either scale
DEFAULT_TOLERANCE = 80.0


def load(path):
    pixbuf = GdkPixbuf.Pixbuf.new_from_file(path)
    return {
        "width": pixbuf.get_width(),
        "height": pixbuf.get_height(),
        "channels": pixbuf.get_n_channels(),
        "rowstride": pixbuf.get_rowstride(),
        "pixels": pixbuf.get_pixels(),
    }


def find_ring(img, ex, ey):
    """Scan the window around (ex, ey); return (count, centroid_x, centroid_y)."""
    left = max(0, int(ex) - WINDOW)
    right = min(img["width"], int(ex) + WINDOW + 1)
    top = max(0, int(ey) - WINDOW)
    bottom = min(img["height"], int(ey) + WINDOW + 1)
    count = 0
    sum_x = 0
    sum_y = 0
    for y in range(top, bottom):
        row = y * img["rowstride"]
        for x in range(left, right):
            i = row + x * img["channels"]
            r, g, b = img["pixels"][i], img["pixels"][i + 1], img["pixels"][i + 2]
            if (
                abs(r - ACCENT[0]) <= COLOR_TOLERANCE
                and abs(g - ACCENT[1]) <= COLOR_TOLERANCE
                and abs(b - ACCENT[2]) <= COLOR_TOLERANCE
            ):
                count += 1
                sum_x += x
                sum_y += y
    if count == 0:
        return 0, 0.0, 0.0
    return count, sum_x / count, sum_y / count


def main():
    if len(sys.argv) not in (4, 5):
        print(
            "usage: hello-ring-check <frame.png> <x-fraction> <y-fraction> [tolerance]",
            file=sys.stderr,
        )
        return 2
    try:
        img = load(sys.argv[1])
        x_fraction = float(sys.argv[2])
        y_fraction = float(sys.argv[3])
        tolerance = float(sys.argv[4]) if len(sys.argv) == 5 else DEFAULT_TOLERANCE
    except Exception as error:  # noqa: BLE001 - report any parse/read failure
        print(f"hello-ring-check: {error}", file=sys.stderr)
        return 2

    ex = x_fraction * img["width"]
    ey = y_fraction * img["height"]
    count, cx, cy = find_ring(img, ex, ey)
    dist = ((cx - ex) ** 2 + (cy - ey) ** 2) ** 0.5 if count else float("inf")
    ok = count >= MIN_ACCENT and dist <= tolerance
    print(
        f"ACCENT={count} CENTER={cx:.0f},{cy:.0f} "
        f"EXPECTED={ex:.0f},{ey:.0f} DIST={dist:.1f} OK={'yes' if ok else 'no'}"
    )
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())