#!/usr/bin/env bash
# Builds dist/SnowBell-<version>-macos-<arch>.zip containing "ServiceNow Bell.app".
#
#   Contents/MacOS/snow-bell          the app (menu bar icon, notifications, settings)
#   Contents/MacOS/snow-bell-webview  the Office 365 / SSO login window (WKWebView)
#   Contents/Resources/snow-bell.icns
#
# On a Mac: cargo with the Xcode command line tools. On Linux: cross-build with cargo-zigbuild
# (Zig as linker) against a macOS SDK:
#   rustup target add aarch64-apple-darwin x86_64-apple-darwin
#   cargo install cargo-zigbuild
#   Zig 0.15 (ZIG_DIR, default the newest ~/.local/share/macos-cross/zig-*)
#   a macOS SDK (SDKROOT, default the newest ~/.local/share/macos-cross/MacOSX*.sdk)
#   zip, ImageMagick (magick or convert) for the icon
#
# Signing: the Zig linker signs the arm64 executables ad hoc, enough to run on Apple silicon.
# On a Mac the bundle is signed with codesign (CODESIGN_IDENTITY, default "-" = ad hoc).
# Without a Developer ID + notarization, Gatekeeper blocks the downloaded app the first time
# (see README).
#
# Usage:  packaging/build-macos.sh [arm64|x64 ...]   (default: both; output in ./dist)
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
DIST="$ROOT/dist"
WORK="$ROOT/target/macos"
APP_NAME="ServiceNow Bell"
BUNDLE_ID="io.github.stofflhd.snowbell"
VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT/Cargo.toml" | head -1)"
CROSS="${MACOS_CROSS:-$HOME/.local/share/macos-cross}"
IS_MAC=0
[ "$(uname -s)" = "Darwin" ] && IS_MAC=1
ARCHES=("$@")
[ ${#ARCHES[@]} -eq 0 ] && ARCHES=(arm64 x64)

if [ $IS_MAC = 0 ]; then
    ZIG_DIR="${ZIG_DIR:-$(ls -d "$CROSS"/zig-* 2>/dev/null | sort -V | tail -1)}"
    export SDKROOT="${SDKROOT:-$(ls -d "$CROSS"/MacOSX*.sdk 2>/dev/null | sort -V | tail -1)}"
    if [ ! -x "$ZIG_DIR/zig" ] || [ ! -d "$SDKROOT" ] || ! command -v cargo-zigbuild >/dev/null; then
        echo "Cross-build tools missing: Zig ('$ZIG_DIR'), macOS SDK ('$SDKROOT') and cargo-zigbuild" >&2
        echo "are needed (see the comment at the top of this script)." >&2
        exit 1
    fi
    export PATH="$ZIG_DIR:$PATH"
fi

echo "==> SnowBell $VERSION for macOS (${ARCHES[*]})"
rm -rf "$WORK"
mkdir -p "$WORK" "$DIST"

echo "==> Building the icon"
IM="$(command -v magick || command -v convert || true)"
ICNS="$WORK/snow-bell.icns"
if [ -n "$IM" ]; then
    for size in 16 32 64 128 256 512 1024; do
        "$IM" -background none -density 600 "$ROOT/packaging/snow-bell.svg" -resize "${size}x${size}" "PNG32:$WORK/icon_$size.png"
    done
    # ICNS = "icns" + length, then (type, length, PNG data) entries.
    python3 - "$WORK" "$ICNS" <<'PY'
import struct, sys
work, out = sys.argv[1], sys.argv[2]
types = [("icp4", 16), ("icp5", 32), ("icp6", 64), ("ic07", 128), ("ic08", 256), ("ic09", 512), ("ic10", 1024)]
body = b""
for kind, size in types:
    data = open(f"{work}/icon_{size}.png", "rb").read()
    body += kind.encode() + struct.pack(">I", len(data) + 8) + data
open(out, "wb").write(b"icns" + struct.pack(">I", len(body) + 8) + body)
PY
else
    echo "    ImageMagick not found; building without an icon."
fi

for ARCH in "${ARCHES[@]}"; do
    case "$ARCH" in
        arm64) TARGET=aarch64-apple-darwin ;;
        x64) TARGET=x86_64-apple-darwin ;;
        *) echo "Unknown architecture '$ARCH' (use arm64 or x64)." >&2; exit 1 ;;
    esac
    echo "==> Building $TARGET"
    for pkg in snow-bell snow-bell-webview; do
        if [ $IS_MAC = 1 ]; then
            cargo build --release --manifest-path "$ROOT/Cargo.toml" --target "$TARGET" -p "$pkg"
        else
            cargo zigbuild --release --manifest-path "$ROOT/Cargo.toml" --target "$TARGET" -p "$pkg"
        fi
    done
    APP="$WORK/$ARCH/$APP_NAME.app"
    mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
    install -m 755 "$ROOT/target/$TARGET/release/snow-bell" "$ROOT/target/$TARGET/release/snow-bell-webview" "$APP/Contents/MacOS/"
    [ -f "$ICNS" ] && cp "$ICNS" "$APP/Contents/Resources/"
    cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key>
    <string>$APP_NAME</string>
    <key>CFBundleDisplayName</key>
    <string>$APP_NAME</string>
    <key>CFBundleIdentifier</key>
    <string>$BUNDLE_ID</string>
    <key>CFBundleExecutable</key>
    <string>snow-bell</string>
    <key>CFBundleIconFile</key>
    <string>snow-bell.icns</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleVersion</key>
    <string>$VERSION</string>
    <key>CFBundleShortVersionString</key>
    <string>$VERSION</string>
    <key>CFBundleInfoDictionaryVersion</key>
    <string>6.0</string>
    <key>LSMinimumSystemVersion</key>
    <string>13.0</string>
    <key>LSApplicationCategoryType</key>
    <string>public.app-category.productivity</string>
    <key>NSHighResolutionCapable</key>
    <true/>
    <key>NSPrincipalClass</key>
    <string>NSApplication</string>
    <key>NSHumanReadableCopyright</key>
    <string>© StofflHD and Claude</string>
</dict>
</plist>
PLIST
    if command -v codesign >/dev/null 2>&1; then
        echo "==> Signing with codesign (${CODESIGN_IDENTITY:--})"
        codesign --force --deep --timestamp=none --sign "${CODESIGN_IDENTITY:--}" "$APP"
    fi
    OUT="$DIST/SnowBell-$VERSION-macos-$ARCH.zip"
    rm -f "$OUT"
    (cd "$WORK/$ARCH" && zip -qry "$OUT" "$APP_NAME.app")
    echo "==> Done: $OUT"
done
