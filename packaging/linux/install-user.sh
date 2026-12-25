#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
APP_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/rustsound"
BIN_DIR="$HOME/.local/bin"
DESKTOP_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
ICON_BASE="${XDG_DATA_HOME:-$HOME/.local/share}/icons/hicolor"

mkdir -p "$APP_DIR" "$BIN_DIR" "$DESKTOP_DIR"
install -m 0755 "$SCRIPT_DIR/rustsound" "$APP_DIR/rustsound"
ln -sf "$APP_DIR/rustsound" "$BIN_DIR/rustsound"

for sz in 16 32 48 64 128 256 512; do
    src="$SCRIPT_DIR/icons/${sz}x${sz}.png"
    if [[ -f "$src" ]]; then
        mkdir -p "$ICON_BASE/${sz}x${sz}/apps"
        install -m 0644 "$src" "$ICON_BASE/${sz}x${sz}/apps/rustsound.png"
    fi
done

ESCAPED_BIN="${APP_DIR//\\/\\\\}"
ESCAPED_BIN="${ESCAPED_BIN//\"/\\\"}"
ESCAPED_BIN="${ESCAPED_BIN//\$/\\\$}"
ESCAPED_BIN="${ESCAPED_BIN//\`/\\\`}"
ESCAPED_BIN="${ESCAPED_BIN//%/%%}/rustsound"
if [[ "$APP_DIR" == *[[:space:]]* ]]; then
    EXEC_LINE="Exec=\"${ESCAPED_BIN}\" %U"
else
    EXEC_LINE="Exec=${ESCAPED_BIN} %U"
fi
EXEC_LINE="$EXEC_LINE" awk '{ if ($0 == "Exec=rustsound %U") print ENVIRON["EXEC_LINE"]; else print }' \
    "$SCRIPT_DIR/rustsound.desktop" > "$DESKTOP_DIR/rustsound.desktop"
chmod 0644 "$DESKTOP_DIR/rustsound.desktop"

if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "$DESKTOP_DIR" >/dev/null 2>&1 || true
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -f -t "$ICON_BASE" >/dev/null 2>&1 || true
fi
if command -v xdg-mime >/dev/null 2>&1; then
    xdg-mime default rustsound.desktop x-scheme-handler/soundcloud >/dev/null 2>&1 || true
fi

echo "Rustsound installed to $APP_DIR"
echo "Launcher symlink: $BIN_DIR/rustsound"
