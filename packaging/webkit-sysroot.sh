#!/usr/bin/env bash
# Prepares target/sysroot with the pkg-config files of WebKitGTK 4.1 / GTK 3 for building
# snow-bell-webview on a machine without the -dev packages and without root rights.
# The .deb files are only unpacked; the linker symlinks point to the host's runtime libraries.
# Prints the environment to use: eval "$(packaging/webkit-sysroot.sh)"
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
SR="$ROOT/target/sysroot"
LIB=x86_64-linux-gnu
if [ ! -f "$SR/.done" ]; then
    rm -rf "$SR" && mkdir -p "$SR/debs" "$SR/root"
    pkgs=$(apt-cache depends --recurse --no-recommends --no-suggests --no-conflicts --no-breaks \
               --no-replaces --no-enhances libwebkit2gtk-4.1-dev libgtk-3-dev libsoup-3.0-dev \
               libjavascriptcoregtk-4.1-dev 2>/dev/null | grep -E '^[a-z0-9].*-dev$' | sort -u)
    ( cd "$SR/debs" && apt-get download $pkgs shared-mime-info krb5-multidev >/dev/null 2>&1 ) >&2
    for d in "$SR"/debs/*.deb; do dpkg-deb -x "$d" "$SR/root"; done
    find "$SR/root/usr/lib/$LIB" -maxdepth 2 -name 'lib*.so' -xtype l | while read -r l; do
        b="$(basename "$(readlink "$l")")"
        [ -e "/usr/lib/$LIB/$b" ] && ln -sf "/usr/lib/$LIB/$b" "$l"
    done
    touch "$SR/.done"
fi
echo "export PKG_CONFIG_LIBDIR='$SR/root/usr/lib/$LIB/pkgconfig:$SR/root/usr/share/pkgconfig' PKG_CONFIG_SYSROOT_DIR='$SR/root'"
