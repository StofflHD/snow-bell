#!/usr/bin/env bash
# Builds all packages and publishes them as GitHub release v<version> (needs gh, logged in).
# The updater installs the asset for its system after checking it against <asset>.sha256.
#
# Usage:  packaging/release.sh [--draft]
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
DIST="$ROOT/dist"
VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT/Cargo.toml" | head -1)"
GH="${GH:-$(command -v gh || echo "$HOME/.local/bin/gh")}"

"$ROOT/packaging/build-appimage.sh"
"$ROOT/packaging/build-windows.sh"
"$ROOT/packaging/build-macos.sh"

ASSETS=()
for f in "SnowBell-$VERSION-x86_64.AppImage" "SnowBell-$VERSION-x86_64.exe" \
         "SnowBell-$VERSION-macos-arm64.zip" "SnowBell-$VERSION-macos-x64.zip"; do
    [ -f "$DIST/$f" ] || { echo "missing $DIST/$f" >&2; exit 1; }
    (cd "$DIST" && sha256sum "$f" > "$f.sha256")
    ASSETS+=("$DIST/$f" "$DIST/$f.sha256")
done

echo "==> Creating release v$VERSION"
"$GH" release create "v$VERSION" "${ASSETS[@]}" --repo StofflHD/snow-bell --title "SnowBell $VERSION" \
    --generate-notes "$@"
