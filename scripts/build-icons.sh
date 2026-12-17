#!/usr/bin/env bash
# build-icons.sh — regenerate every app icon from app/src-tauri/icons/source.svg.
#
# `tauri icon` renders every size from the one 64-unit drawing. At 16 and 24 px
# that blurs the voice line into a smudge, so the .ico takes those two sizes
# from source-16.svg and source-24.svg instead, which are drawn on the pixel
# grid. The tray icon while recording (Windows) and the menu bar icon (Mac) have
# drawings of their own too. Run this after changing any of the five SVGs.
#
# Usage:  bash scripts/build-icons.sh
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
APP="$REPO_ROOT/app"
ICONS="$APP/src-tauri/icons"
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT

cd "$APP"
npx tauri icon "$ICONS/source.svg"
# Folio is a desktop app: drop the mobile icons `tauri icon` also writes.
rm -rf "$ICONS/android" "$ICONS/ios"

npx tauri icon "$ICONS/source-16.svg" -p 16 -o "$TMP/16"
npx tauri icon "$ICONS/source-24.svg" -p 24 -o "$TMP/24"
npx tauri icon "$ICONS/source-tray-recording.svg" -p 32 -o "$TMP/tray"
npx tauri icon "$ICONS/source-menu-bar.svg" -p 36 -o "$TMP/menu-bar"
cp "$TMP/tray/32x32.png" "$ICONS/tray-recording.png"
cp "$TMP/menu-bar/36x36.png" "$ICONS/menu-bar.png"

# Swap the 16 and 24 px images inside icon.ico. Each entry of a PNG-compressed
# .ico is a 16-byte directory record (width, height, ..., size, offset) followed
# later by the PNG bytes, so the file is rebuilt with the new sizes and offsets.
python3 - "$ICONS/icon.ico" "$TMP/16/16x16.png" "$TMP/24/24x24.png" <<'EOF'
import struct, sys

path, png16, png24 = sys.argv[1:]
data = open(path, "rb").read()
reserved, kind, count = struct.unpack("<HHH", data[:6])
entries = []
for i in range(count):
    record = data[6 + 16 * i : 22 + 16 * i]
    w, h, colors, res, planes, bpp, size, offset = struct.unpack("<BBBBHHII", record)
    entries.append([w, h, colors, res, planes, bpp, data[offset : offset + size]])

replacements = {16: open(png16, "rb").read(), 24: open(png24, "rb").read()}
for entry in entries:
    if entry[0] in replacements:
        entry[6] = replacements.pop(entry[0])
if replacements:
    sys.exit(f"icon.ico has no {sorted(replacements)} px image to replace")

out = bytearray(struct.pack("<HHH", reserved, kind, count))
offset = 6 + 16 * count
for w, h, colors, res, planes, bpp, png in entries:
    out += struct.pack("<BBBBHHII", w, h, colors, res, planes, bpp, len(png), offset)
    offset += len(png)
for entry in entries:
    out += entry[6]
open(path, "wb").write(out)
EOF
echo "icons written to $ICONS"
