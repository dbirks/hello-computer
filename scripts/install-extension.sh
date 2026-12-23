#!/usr/bin/env bash
# Install the Hello Computer GNOME Shell extension into the user's extension
# directory. Run this on a GNOME desktop; CI and tests never run it.
set -euo pipefail

UUID="hello-computer@dbirks.github.io"
REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
SRC="$REPO_ROOT/gnome-extension"
DEST="$HOME/.local/share/gnome-shell/extensions/$UUID"

if [ ! -f "$SRC/metadata.json" ]; then
    echo "error: $SRC/metadata.json not found; run this from the repo" >&2
    exit 1
fi

mkdir -p "$DEST"
# Only the runtime files go to the install location; tests and the package.json
# that exists for Node stay in the repo.
rm -f "$DEST/metadata.json" "$DEST/extension.js" "$DEST/lib.js"
cp "$SRC/metadata.json" "$SRC/extension.js" "$SRC/lib.js" "$DEST/"

echo "Installed to: $DEST"
echo
echo "To enable it:"
echo "  1. Log out and back in (GNOME Shell loads extension code at session"
echo "     start on Wayland; a restart is the reliable way to pick it up)."
echo "  2. Run: gnome-extensions enable $UUID"
echo
echo "To remove it:"
echo "  gnome-extensions disable $UUID"
echo "  rm -rf $DEST"
