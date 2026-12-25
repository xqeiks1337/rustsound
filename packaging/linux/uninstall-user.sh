#!/usr/bin/env bash
set -euo pipefail

APP_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/rustsound"
BIN_LINK="$HOME/.local/bin/rustsound"
DESKTOP_FILE="${XDG_DATA_HOME:-$HOME/.local/share}/applications/rustsound.desktop"
ICON_BASE="${XDG_DATA_HOME:-$HOME/.local/share}/icons/hicolor"

rm -rf "$APP_DIR" "$BIN_LINK" "$DESKTOP_FILE"
for sz in 16 32 48 64 128 256 512; do
    rm -f "$ICON_BASE/${sz}x${sz}/apps/rustsound.png"
done

if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "${XDG_DATA_HOME:-$HOME/.local/share}/applications" >/dev/null 2>&1 || true
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -f -t "$ICON_BASE" >/dev/null 2>&1 || true
fi

echo "Rustsound removed from user profile (data in ~/.config/Rustsound preserved)."
