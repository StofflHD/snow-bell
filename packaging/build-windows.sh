#!/usr/bin/env bash
# Cross-builds dist/SnowBell-<version>-x86_64.exe on Linux (target x86_64-pc-windows-gnu).
#
# One exe: snow-bell-webview.exe (WebView2 login window) and WebView2Loader.dll are embedded
# into snow-bell.exe and extracted to %LOCALAPPDATA%\snow-bell on first use (see build.rs).
#
# Requirements: rustup, cargo. The MinGW-w64 cross compiler is used from PATH; without it, its
# Debian packages are downloaded and unpacked into target/mingw (apt-get + dpkg-deb, no root).
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
DIST="$ROOT/dist"
TARGET=x86_64-pc-windows-gnu
VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT/Cargo.toml" | head -1)"
CARGO="${CARGO:-$(command -v cargo || echo "$HOME/.cargo/bin/cargo")}"

echo "==> SnowBell $VERSION for Windows"
rustup target list --installed 2>/dev/null | grep -qx "$TARGET" || rustup target add "$TARGET"

if ! command -v x86_64-w64-mingw32-gcc >/dev/null; then
    MINGW="$ROOT/target/mingw"
    if [ ! -x "$MINGW/root/usr/bin/x86_64-w64-mingw32-gcc" ]; then
        echo "==> Unpacking MinGW-w64 into $MINGW"
        mkdir -p "$MINGW/debs"
        (cd "$MINGW/debs" && apt-get download gcc-mingw-w64-x86-64-win32 gcc-mingw-w64-x86-64-win32-runtime \
            gcc-mingw-w64-base binutils-mingw-w64-x86-64 mingw-w64-x86-64-dev mingw-w64-common)
        for d in "$MINGW"/debs/*.deb; do dpkg-deb -x "$d" "$MINGW/root"; done
        ln -sf x86_64-w64-mingw32-gcc-win32 "$MINGW/root/usr/bin/x86_64-w64-mingw32-gcc"
    fi
    export PATH="$MINGW/root/usr/bin:$PATH"
fi
export CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=x86_64-w64-mingw32-gcc

echo "==> Building the login window"
"$CARGO" build --release --manifest-path "$ROOT/Cargo.toml" --target "$TARGET" -p snow-bell-webview
OUT="$ROOT/target/$TARGET/release"
EMBED="$ROOT/target/windows-webview"
mkdir -p "$EMBED" "$DIST"
cp "$OUT/snow-bell-webview.exe" "$EMBED/"
DLL="$(ls -t "$OUT"/build/webview2-com-sys-*/out/x64/WebView2Loader.dll | head -1)"
cp "$DLL" "$EMBED/"

echo "==> Building snow-bell.exe"
SNOW_BELL_WEBVIEW_DIR="$EMBED" "$CARGO" build --release --manifest-path "$ROOT/Cargo.toml" --target "$TARGET" -p snow-bell
cp "$OUT/snow-bell.exe" "$DIST/SnowBell-$VERSION-x86_64.exe"
echo "==> Done: $DIST/SnowBell-$VERSION-x86_64.exe"
