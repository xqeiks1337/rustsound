#!/usr/bin/env bash
set -euo pipefail

# Writes unsigned Linux release metadata (mirroring scripts/Write-ReleaseManifest.ps1)
# and optionally signs AppImage + PortableTar updater envelopes via `release-sign sign-target`
# when RUSTSOUND_RELEASE_REPO, RUSTSOUND_UPDATE_PUBLIC_KEY, RUSTSOUND_UPDATE_PRIVATE_KEY_FILE,
# and RUSTSOUND_RELEASE_NOTES_FILE are provided.
#
# Usage: write-release-manifest.sh <version> <arch: x86_64|aarch64> <dist-dir> [release-sign-bin]

VERSION="${1:?version required}"
ARCH="${2:?arch required (x86_64|aarch64)}"
DIST_DIR="${3:?dist dir required}"
SIGN_BIN="${4:-}"

case "$ARCH" in
    x86_64)
        TRIPLE="x86_64-unknown-linux-gnu"
        DEB_ARCH="amd64"
        ;;
    aarch64)
        TRIPLE="aarch64-unknown-linux-gnu"
        DEB_ARCH="arm64"
        ;;
    *)
        echo "Unsupported arch: $ARCH" >&2
        exit 1
        ;;
esac

COMMIT="workspace-snapshot"
if command -v git >/dev/null 2>&1; then
    COMMIT="$(git rev-parse --short HEAD 2>/dev/null || echo workspace-snapshot)"
fi
BUILT_AT="$(date -u +%Y-%m-%dT%H:%M:%SZ)"

write_artifact_entry() {
    local file="$1"
    local role="$2"
    local update_target="$3"
    local full="$DIST_DIR/$file"
    if [[ ! -f "$full" ]]; then
        return 1
    fi
    local size sha
    size="$(stat -c%s "$full")"
    sha="$(sha256sum "$full" | awk '{print tolower($1)}')"
    printf '    {"file":"%s","role":"%s","update_target":%s,"size_bytes":%s,"sha256":"%s"}' \
        "$file" "$role" "$update_target" "$size" "$sha"
}

ENTRIES=()
if e="$(write_artifact_entry "rustsound-${VERSION}-${ARCH}.AppImage" "Self-updating AppImage" "\"linux-${ARCH}\"")"; then
    ENTRIES+=("$e")
fi
if e="$(write_artifact_entry "rustsound-${VERSION}-${ARCH}.tar.gz" "Portable self-updating tar.gz" "\"linux-${ARCH}-tar\"")"; then
    ENTRIES+=("$e")
fi
if e="$(write_artifact_entry "rustsound_${VERSION}_${DEB_ARCH}.deb" "Debian/Ubuntu/Kali package" "null")"; then
    ENTRIES+=("$e")
fi
if e="$(write_artifact_entry "rustsound-${VERSION}-1.${ARCH}.rpm" "Fedora/openSUSE RPM package" "null")"; then
    ENTRIES+=("$e")
fi

MANIFEST_OUT="$DIST_DIR/release-manifest-linux-${ARCH}.json"
{
    printf '{\n'
    printf '  "product": "Rustsound",\n'
    printf '  "version": "%s",\n' "$VERSION"
    printf '  "source_commit": "%s",\n' "$COMMIT"
    printf '  "built_at_utc": "%s",\n' "$BUILT_AT"
    printf '  "target": "%s",\n' "$TRIPLE"
    printf '  "artifacts": [\n'
    for i in "${!ENTRIES[@]}"; do
        printf '%s' "${ENTRIES[$i]}"
        if (( i + 1 < ${#ENTRIES[@]} )); then
            printf ','
        fi
        printf '\n'
    done
    printf '  ]\n'
    printf '}\n'
} > "$MANIFEST_OUT"
echo "Wrote $MANIFEST_OUT (${#ENTRIES[@]} artifacts)"

if [[ -n "$SIGN_BIN" && -x "$SIGN_BIN" \
    && -n "${RUSTSOUND_RELEASE_REPO:-}" \
    && -n "${RUSTSOUND_UPDATE_PUBLIC_KEY:-}" \
    && -n "${RUSTSOUND_UPDATE_PRIVATE_KEY_FILE:-}" \
    && -f "${RUSTSOUND_UPDATE_PRIVATE_KEY_FILE}" \
    && -n "${RUSTSOUND_RELEASE_NOTES_FILE:-}" \
    && -f "${RUSTSOUND_RELEASE_NOTES_FILE}" ]]; then
    APPIMAGE="$DIST_DIR/rustsound-${VERSION}-${ARCH}.AppImage"
    TARBALL="$DIST_DIR/rustsound-${VERSION}-${ARCH}.tar.gz"
    if [[ -f "$APPIMAGE" ]]; then
        "$SIGN_BIN" sign-target \
            "$RUSTSOUND_UPDATE_PRIVATE_KEY_FILE" \
            "$RUSTSOUND_RELEASE_REPO" \
            "$RUSTSOUND_UPDATE_PUBLIC_KEY" \
            "linux-${ARCH}" \
            "$APPIMAGE" \
            "$DIST_DIR/latest-linux-${ARCH}.json" \
            "$RUSTSOUND_RELEASE_NOTES_FILE"
        echo "Signed $DIST_DIR/latest-linux-${ARCH}.json"
    fi
    if [[ -f "$TARBALL" ]]; then
        "$SIGN_BIN" sign-target \
            "$RUSTSOUND_UPDATE_PRIVATE_KEY_FILE" \
            "$RUSTSOUND_RELEASE_REPO" \
            "$RUSTSOUND_UPDATE_PUBLIC_KEY" \
            "linux-${ARCH}-tar" \
            "$TARBALL" \
            "$DIST_DIR/latest-linux-${ARCH}-tar.json" \
            "$RUSTSOUND_RELEASE_NOTES_FILE"
        echo "Signed $DIST_DIR/latest-linux-${ARCH}-tar.json"
    fi
fi
