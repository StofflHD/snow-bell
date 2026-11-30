#!/usr/bin/env bash
# Builds dist/SnowBell-<version>-x86_64.AppImage.
#
# snow-bell (pure Rust: rustls, zbus, egui) links only against glibc. snow-bell-webview needs
# WebKitGTK 4.1: the build copies it with all its libraries from the build host into the AppImage
# (usr/lib/x86_64-linux-gnu), so the target system needs nothing extra. Libraries every desktop
# has (glibc, GL/EGL/DRM, X11/xcb, Wayland, fontconfig/freetype, systemd/udev) stay excluded.
# The bundled libraries require the glibc of the build host; on older systems snow-bell falls
# back to the system's WebKitGTK and then to Firefox (see src/webview.rs).
#
# Requirements: Rust toolchain (cargo), curl (only if appimagetool is not cached), the runtime
# package of WebKitGTK 4.1 (libwebkit2gtk-4.1-0) on the build host.
# Debian/Ubuntu build host: apt-get + dpkg-deb (only if the WebKitGTK -dev packages are missing).
# Usage:  packaging/build-appimage.sh      (APPIMAGETOOL=/path/to/tool to skip the download)
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
DIST="$ROOT/dist"
WORK="$ROOT/target/appimage"
APPDIR="$WORK/AppDir"
VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT/Cargo.toml" | head -1)"
CARGO="${CARGO:-$(command -v cargo || echo "$HOME/.cargo/bin/cargo")}"

echo "==> SnowBell $VERSION"
"$CARGO" build --release --manifest-path "$ROOT/Cargo.toml" -p snow-bell
BIN="$ROOT/target/release/snow-bell"

# Login helper with the built-in webview. It links the host's WebKitGTK 4.1 at runtime;
# without it, snow-bell falls back to Firefox. Building only needs the pkg-config files,
# which packaging/webkit-sysroot.sh unpacks without root rights if the -dev packages are missing.
echo "==> Building the webview login helper"
if ! pkg-config --exists webkit2gtk-4.1 2>/dev/null; then
    eval "$("$ROOT/packaging/webkit-sysroot.sh")"
fi
"$CARGO" build --release --manifest-path "$ROOT/Cargo.toml" -p snow-bell-webview
HELPER="$ROOT/target/release/snow-bell-webview"

rm -rf "$APPDIR"
mkdir -p "$APPDIR/usr/bin" "$APPDIR/usr/share/applications" \
         "$APPDIR/usr/share/icons/hicolor/256x256/apps" "$APPDIR/usr/share/icons/hicolor/scalable/apps" "$DIST"
install -m 755 "$BIN" "$HELPER" "$APPDIR/usr/bin/"
install -m 755 "$ROOT/packaging/AppRun" "$APPDIR/AppRun"
cp "$ROOT/packaging/snow-bell.desktop" "$APPDIR/"
cp "$ROOT/packaging/snow-bell.desktop" "$APPDIR/usr/share/applications/"
cp "$ROOT/packaging/snow-bell.png" "$APPDIR/"
cp "$ROOT/packaging/snow-bell.png" "$APPDIR/usr/share/icons/hicolor/256x256/apps/"
cp "$ROOT/packaging/snow-bell.svg" "$APPDIR/usr/share/icons/hicolor/scalable/apps/"
ln -sf snow-bell.png "$APPDIR/.DirIcon"

# --- Bundled WebKitGTK -------------------------------------------------------------------------
echo "==> Bundling WebKitGTK"
SYSLIB=/usr/lib/x86_64-linux-gnu
LIB="$APPDIR/usr/lib/x86_64-linux-gnu"
WK="$SYSLIB/webkit2gtk-4.1"
[ -x "$WK/WebKitWebProcess" ] || { echo "WebKitGTK 4.1 runtime (libwebkit2gtk-4.1-0) is not installed" >&2; exit 1; }
mkdir -p "$LIB/webkit2gtk-4.1/injected-bundle" "$LIB/gio/modules" "$LIB/gdk-pixbuf-2.0/2.10.0" "$APPDIR/usr/share/glib-2.0/schemas"
cp -L "$WK"/WebKitWebProcess "$WK"/WebKitNetworkProcess "$WK"/WebKitGPUProcess "$LIB/webkit2gtk-4.1/"
cp -L "$WK"/injected-bundle/*.so "$LIB/webkit2gtk-4.1/injected-bundle/"
# TLS for libsoup (gnutls) and proxy support (libproxy: environment, PAC, desktop settings).
for m in libgiognutls.so libgiolibproxy.so; do
    [ -f "$SYSLIB/gio/modules/$m" ] && cp -L "$SYSLIB/gio/modules/$m" "$LIB/gio/modules/"
done
# PNG/JPEG are built into gdk-pixbuf; an empty cache keeps the host's loaders out.
: > "$LIB/gdk-pixbuf-2.0/2.10.0/loaders.cache"
cp /usr/share/glib-2.0/schemas/gschemas.compiled "$APPDIR/usr/share/glib-2.0/schemas/"
# Libraries that are part of every desktop system (or must match its drivers) stay out.
EXCLUDE='/(libc|libm|libdl|libpthread|librt|libresolv|libutil|ld-linux[^/]*|libEGL|libGL|libGLX|libGLdispatch|libOpenGL|libdrm|libgbm|libvulkan|libX11|libX11-xcb|libxcb[^/]*|libXau|libXdmcp|libwayland-[^/]*|libfontconfig|libfreetype|libexpat|libgcc_s|libsystemd|libudev)\.so'
ldd "$HELPER" "$LIB"/webkit2gtk-4.1/WebKit*Process "$LIB"/webkit2gtk-4.1/injected-bundle/*.so "$LIB"/gio/modules/*.so \
    | awk '/=> \//{print $3}' | sort -u | grep -vE "$EXCLUDE" | while read -r l; do cp -L "$l" "$LIB/"; done
if ldd "$HELPER" "$LIB"/webkit2gtk-4.1/WebKit*Process | grep -q "not found"; then
    echo "missing libraries for the webview" >&2; exit 1
fi
# libwebkit2gtk starts its helper processes from a path fixed at build time. Patch it to a
# relative path of the same length; snow-bell starts the webview with \$APPDIR/usr as working dir.
perl -pi -e 's|/usr/lib/x86_64-linux-gnu/webkit2gtk-4.1|././/lib/x86_64-linux-gnu/webkit2gtk-4.1|g' "$LIB/libwebkit2gtk-4.1.so.0"
grep -q "/usr/lib/x86_64-linux-gnu/webkit2gtk-4.1" "$LIB/libwebkit2gtk-4.1.so.0" && { echo "patching libwebkit2gtk failed" >&2; exit 1; }
echo "    $(ls "$LIB" | wc -l) libraries, $(du -sh "$LIB" | cut -f1)"

TOOL="${APPIMAGETOOL:-$WORK/appimagetool-x86_64.AppImage}"
if [ ! -x "$TOOL" ]; then
    echo "==> Downloading appimagetool"
    curl -fsSL -o "$TOOL" \
        https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-x86_64.AppImage
    chmod +x "$TOOL"
fi

OUT="$DIST/SnowBell-$VERSION-x86_64.AppImage"
# Build next to the target and rename, so a running copy does not block the build.
ARCH=x86_64 APPIMAGE_EXTRACT_AND_RUN=1 "$TOOL" --no-appstream "$APPDIR" "$OUT.new"
chmod +x "$OUT.new"
mv -f "$OUT.new" "$OUT"
echo "==> Done: $OUT"
