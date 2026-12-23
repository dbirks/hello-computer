#!/usr/bin/python3
"""Check captured frames for the Wayland parity checks.

Usage: hello-frame-check <frame.png> [other.png]

Prints one line:
  SIZE=<w>x<h> BLANK=<yes|no> [DIFF=<fraction>]

BLANK is yes when every sampled pixel has (nearly) the same luma, which
catches a black or uniformly coloured frame. DIFF is the fraction of
sampled pixels whose luma differs by more than 16 when a second image is
given; the parity check uses it to see the extension's overlay appear.
"""

import sys

import gi

# GdkPixbuf, not Gdk: GTK4 dropped Gdk.Pixbuf, and the pixbuf gir is what
# the image carries. Decoding stays fast and dependency-light.
gi.require_version("GdkPixbuf", "2.0")
from gi.repository import GdkPixbuf  # noqa: E402

STEP_TARGET = 64  # sample along the shorter axis at most this many times
LUMA_DELTA = 16
BLANK_DELTA = 16


def load(path):
    pixbuf = GdkPixbuf.Pixbuf.new_from_file(path)
    return {
        "width": pixbuf.get_width(),
        "height": pixbuf.get_height(),
        "channels": pixbuf.get_n_channels(),
        "rowstride": pixbuf.get_rowstride(),
        "pixels": pixbuf.get_pixels(),
    }


def luma(img, x, y):
    i = y * img["rowstride"] + x * img["channels"]
    r, g, b = img["pixels"][i], img["pixels"][i + 1], img["pixels"][i + 2]
    return (299 * r + 587 * g + 114 * b) // 1000


def sample_points(img):
    step = max(1, min(img["width"], img["height"]) // STEP_TARGET)
    for y in range(0, img["height"], step):
        for x in range(0, img["width"], step):
            yield x, y


def is_blank(img):
    low = high = None
    for x, y in sample_points(img):
        value = luma(img, x, y)
        low = value if low is None else min(low, value)
        high = value if high is None else max(high, value)
    return (high - low) < BLANK_DELTA


def diff_fraction(a, b):
    total = changed = 0
    for x, y in sample_points(a):
        total += 1
        if abs(luma(a, x, y) - luma(b, x, y)) > LUMA_DELTA:
            changed += 1
    return changed / total if total else 0.0


def main():
    if len(sys.argv) not in (2, 3):
        print("usage: hello-frame-check <frame.png> [other.png]", file=sys.stderr)
        return 2
    try:
        first = load(sys.argv[1])
        second = load(sys.argv[2]) if len(sys.argv) == 3 else None
    except Exception as error:  # noqa: BLE001 - report any load failure
        print(f"could not read image: {error}", file=sys.stderr)
        return 2

    parts = [
        f"SIZE={first['width']}x{first['height']}",
        f"BLANK={'yes' if is_blank(first) else 'no'}",
    ]
    if second is not None:
        if (first["width"], first["height"]) != (second["width"], second["height"]):
            print("images differ in size", file=sys.stderr)
            return 2
        parts.append(f"DIFF={diff_fraction(first, second):.4f}")
    print(" ".join(parts))
    return 0


if __name__ == "__main__":
    sys.exit(main())
