#!/usr/bin/env bash
set -euo pipefail

# Builds reproducible Linux artifacts for a compiled Rustsound binary:
#   - .tar.gz (portable + user install script)
#   - .AppImage (when appimagetool is available)
#   - .deb (Debian 12+, Kali Linux, Ubuntu 22.04/24.04, Linux Mint)
#   - .rpm (Fedora, openSUSE, Alma/Rocky — when nfpm is available)
#   - SHA256SUMS.txt
#
# Usage: build-packages.sh <version> <arch: x86_64|aarch64> <binary-path> <out-dir>

VERSION="${1:?version required}"
ARCH="${2:?arch required (x86_64|aarch64)}"
BIN_PATH="${3:?binary path required}"
OUT_DIR="${4:?output dir required}"
ABS_BIN_PATH="$(readlink -f "$BIN_PATH")"

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
PKG_SRC="$ROOT_DIR/packaging/linux"
WORK_DIR="$(mktemp -d)"
trap 'rm -rf "$WORK_DIR"' EXIT

mkdir -p "$OUT_DIR"

case "$ARCH" in
    x86_64)
        DEB_ARCH="amd64"
        RPM_ARCH="x86_64"
        ;;
    aarch64)
        DEB_ARCH="arm64"
        RPM_ARCH="aarch64"
        ;;
    *)
        echo "Unsupported arch: $ARCH" >&2
        exit 1
        ;;
esac

# 1. Portable tar.gz
TAR_ROOT="$WORK_DIR/rustsound-${VERSION}-${ARCH}"
mkdir -p "$TAR_ROOT/icons"
install -m 0755 "$BIN_PATH" "$TAR_ROOT/rustsound"
install -m 0644 "$PKG_SRC/rustsound.desktop" "$TAR_ROOT/rustsound.desktop"
install -m 0755 "$PKG_SRC/install-user.sh" "$TAR_ROOT/install-user.sh"
install -m 0755 "$PKG_SRC/uninstall-user.sh" "$TAR_ROOT/uninstall-user.sh"
install -m 0644 "$ROOT_DIR/LICENSE" "$TAR_ROOT/LICENSE"
install -m 0644 "$ROOT_DIR/THIRD_PARTY_NOTICES.md" "$TAR_ROOT/THIRD_PARTY_NOTICES.md"
cp -f "$PKG_SRC/icons/"*.png "$TAR_ROOT/icons/" 2>/dev/null || true

TAR_OUT="$OUT_DIR/rustsound-${VERSION}-${ARCH}.tar.gz"
tar -C "$WORK_DIR" -czf "$TAR_OUT" "rustsound-${VERSION}-${ARCH}"
echo "Built $TAR_OUT"

# 2. .deb package (supports both Debian 12/Ubuntu 22.04 libasound2 and Kali/Ubuntu 24.04 libasound2t64)
if command -v dpkg-deb >/dev/null 2>&1; then
    DEB_ROOT="$WORK_DIR/deb"
    mkdir -p \
        "$DEB_ROOT/DEBIAN" \
        "$DEB_ROOT/usr/bin" \
        "$DEB_ROOT/usr/share/applications" \
        "$DEB_ROOT/usr/share/rustsound" \
        "$DEB_ROOT/usr/share/doc/rustsound"
    install -m 0755 "$BIN_PATH" "$DEB_ROOT/usr/bin/rustsound"
    install -m 0644 "$PKG_SRC/rustsound.desktop" "$DEB_ROOT/usr/share/applications/rustsound.desktop"
    install -m 0644 "$ROOT_DIR/LICENSE" "$DEB_ROOT/usr/share/doc/rustsound/copyright"
    touch "$DEB_ROOT/usr/share/rustsound/.pkg-deb"
    for sz in 16 32 48 64 128 256 512; do
        if [[ -f "$PKG_SRC/icons/${sz}x${sz}.png" ]]; then
            mkdir -p "$DEB_ROOT/usr/share/icons/hicolor/${sz}x${sz}/apps"
            install -m 0644 "$PKG_SRC/icons/${sz}x${sz}.png" \
                "$DEB_ROOT/usr/share/icons/hicolor/${sz}x${sz}/apps/rustsound.png"
        fi
    done

    cat > "$DEB_ROOT/DEBIAN/control" <<EOF
Package: rustsound
Version: ${VERSION}
Section: sound
Priority: optional
Architecture: ${DEB_ARCH}
Depends: libc6 (>= 2.35), libasound2t64 | libasound2, libxkbcommon0, libxkbcommon-x11-0, libx11-6, libx11-xcb1, libxcursor1, libxi6, libxrandr2, libwayland-client0
Recommends: ffmpeg, pipewire-alsa | pulseaudio-utils, xdg-desktop-portal, libvulkan1, libgl1, libegl1, pkexec | policykit-1, wl-clipboard, xclip, zenity
Maintainer: Rustsound Contributors <noreply@rustsound.local>
Description: Native SoundCloud desktop client
 High-performance Rust desktop client for SoundCloud with DSP effects,
 live wallpapers, MPRIS2 media controls, global hotkeys, and anti-block networking.
EOF

    cat > "$DEB_ROOT/DEBIAN/postinst" <<'EOF'
#!/bin/sh
set -e
if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database /usr/share/applications >/dev/null 2>&1 || true
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -f -t /usr/share/icons/hicolor >/dev/null 2>&1 || true
fi
EOF
    chmod 0755 "$DEB_ROOT/DEBIAN/postinst"

    DEB_OUT="$OUT_DIR/rustsound_${VERSION}_${DEB_ARCH}.deb"
    dpkg-deb --root-owner-group --build "$DEB_ROOT" "$DEB_OUT"
    echo "Built $DEB_OUT"
fi

# 3. .AppImage (uses APPIMAGE_EXTRACT_AND_RUN=1 so it works without libfuse2 in CI/containers)
if command -v appimagetool >/dev/null 2>&1; then
    APPDIR="$WORK_DIR/Rustsound.AppDir"
    mkdir -p "$APPDIR/usr/bin" "$APPDIR/usr/share/applications" "$APPDIR/usr/share/icons/hicolor/256x256/apps"
    install -m 0755 "$BIN_PATH" "$APPDIR/usr/bin/rustsound"
    install -m 0644 "$PKG_SRC/rustsound.desktop" "$APPDIR/rustsound.desktop"
    install -m 0644 "$PKG_SRC/rustsound.desktop" "$APPDIR/usr/share/applications/rustsound.desktop"
    if [[ -f "$PKG_SRC/icons/256x256.png" ]]; then
        install -m 0644 "$PKG_SRC/icons/256x256.png" "$APPDIR/rustsound.png"
        ln -sf rustsound.png "$APPDIR/.DirIcon"
        install -m 0644 "$PKG_SRC/icons/256x256.png" "$APPDIR/usr/share/icons/hicolor/256x256/apps/rustsound.png"
    fi
    cat > "$APPDIR/AppRun" <<'EOF'
#!/usr/bin/env bash
HERE="$(dirname "$(readlink -f "$0")")"
exec "$HERE/usr/bin/rustsound" "$@"
EOF
    chmod 0755 "$APPDIR/AppRun"

    APPIMAGE_OUT="$OUT_DIR/rustsound-${VERSION}-${ARCH}.AppImage"
    ARCH="$ARCH" APPIMAGE_EXTRACT_AND_RUN=1 appimagetool "$APPDIR" "$APPIMAGE_OUT"
    chmod 0755 "$APPIMAGE_OUT"
    echo "Built $APPIMAGE_OUT"
else
    echo "WARN: appimagetool not found; skipping .AppImage" >&2
fi

# 4. .rpm package (via nfpm if installed)
if command -v nfpm >/dev/null 2>&1; then
    MARKER="$WORK_DIR/.pkg-rpm"
    touch "$MARKER"
    NFPM_CFG="$WORK_DIR/nfpm.yaml"
    cat > "$NFPM_CFG" <<EOF
name: "rustsound"
arch: "${RPM_ARCH}"
platform: "linux"
version: "${VERSION}"
section: "sound"
priority: "optional"
maintainer: "Rustsound Contributors"
description: "Native SoundCloud desktop client"
license: "GPL-3.0-only"
depends:
  - alsa-lib
  - libxkbcommon
  - libxkbcommon-x11
  - libX11
  - libX11-xcb
  - libXcursor
  - libXi
  - libXrandr
  - libwayland-client
recommends:
  - ffmpeg
  - xdg-desktop-portal
  - vulkan-loader
  - mesa-libGL
  - mesa-libEGL
  - polkit
  - wl-clipboard
  - xclip
  - zenity
contents:
  - src: "${ABS_BIN_PATH}"
    dst: /usr/bin/rustsound
    file_info:
      mode: 0755
  - src: "${PKG_SRC}/rustsound.desktop"
    dst: /usr/share/applications/rustsound.desktop
    file_info:
      mode: 0644
  - src: "${MARKER}"
    dst: /usr/share/rustsound/.pkg-rpm
    file_info:
      mode: 0644
  - src: "${ROOT_DIR}/LICENSE"
    dst: /usr/share/licenses/rustsound/LICENSE
    file_info:
      mode: 0644
EOF
    for sz in 16 32 48 64 128 256 512; do
        if [[ -f "$PKG_SRC/icons/${sz}x${sz}.png" ]]; then
            cat >> "$NFPM_CFG" <<EOF
  - src: "${PKG_SRC}/icons/${sz}x${sz}.png"
    dst: /usr/share/icons/hicolor/${sz}x${sz}/apps/rustsound.png
    file_info:
      mode: 0644
EOF
        fi
    done
    RPM_OUT="$OUT_DIR/rustsound-${VERSION}-1.${RPM_ARCH}.rpm"
    nfpm package --config "$NFPM_CFG" --packager rpm --target "$RPM_OUT"
    echo "Built $RPM_OUT"
else
    echo "WARN: nfpm not found; skipping .rpm" >&2
fi

# Note: run packaging/linux/write-release-manifest.sh afterwards to generate
# release-manifest-linux-${ARCH}.json and (when signing keys are provided)
# latest-linux-${ARCH}.json + latest-linux-${ARCH}-tar.json.
(
    cd "$OUT_DIR"
    shopt -s nullglob
    sha256sum rustsound* > SHA256SUMS.txt
)
echo "Wrote $OUT_DIR/SHA256SUMS.txt"
