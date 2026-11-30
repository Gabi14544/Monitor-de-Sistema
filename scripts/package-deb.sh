#!/bin/sh
set -eu

umask 022
cd "$(dirname "$0")/.."
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)

if [ "$#" -gt 1 ]; then
    printf '%s\n' 'Uso: scripts/package-deb.sh [binario-amd64-compilado]' >&2
    exit 2
fi
if [ "$#" -eq 0 ]; then
    cargo build --release --locked
fi
binary=${1:-"${CARGO_TARGET_DIR:-target}/release/monitor-de-sistema"}
if [ ! -x "$binary" ] || ! LC_ALL=C readelf -h "$binary" | grep -q 'Advanced Micro Devices X86-64'; then
    printf '%s\n' 'Se necesita un ejecutable Linux amd64.' >&2
    exit 1
fi

glibc=$(LC_ALL=C readelf --version-info "$binary"     | sed -n 's/.*Name: GLIBC_\([0-9.]*\) .*/\1/p' | sort -V | tail -n 1)
if [ -z "$glibc" ] || dpkg --compare-versions "$glibc" gt 2.39; then
    printf '%s\n' 'Compila con las bibliotecas de Linux Mint 22 o Ubuntu 24.04 (glibc 2.39).' >&2
    exit 1
fi

stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT HUP INT TERM
chmod 0755 "$stage"
mkdir -p "$stage/DEBIAN" dist
install -Dm755 "$binary" "$stage/usr/bin/monitor-de-sistema"
install -Dm644 data/io.github.Gabi14544.MonitorDeSistema.desktop \
    "$stage/usr/share/applications/io.github.Gabi14544.MonitorDeSistema.desktop"
install -Dm644 data/io.github.Gabi14544.MonitorDeSistema.svg \
    "$stage/usr/share/icons/hicolor/scalable/apps/io.github.Gabi14544.MonitorDeSistema.svg"
install -Dm644 README.md "$stage/usr/share/doc/monitor-de-sistema/README.md"
size=$(du -sk "$stage" | cut -f 1)
cat > "$stage/DEBIAN/control" <<CONTROL
Package: monitor-de-sistema
Version: $version
Section: utils
Priority: optional
Architecture: amd64
Maintainer: Monitor de sistema <Gabi14544@users.noreply.github.com>
Installed-Size: $size
Depends: libc6 (>= $glibc), libgtk-4-1 (>= 4.0)
Suggests: aptkit, flatpak
Homepage: https://github.com/Gabi14544/Monitor-de-Sistema
Description: Monitor de recursos y mantenimiento para Linux Mint
 Panel GTK 4, procesos en vivo, almacenamiento y mantenimiento del usuario.
CONTROL

dpkg-deb --root-owner-group --build "$stage" "dist/monitor-de-sistema_${version}_amd64.deb"
