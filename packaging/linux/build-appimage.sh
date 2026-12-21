#!/bin/sh
# Builds CyberTux-x86_64.AppImage from a compiled binary.
# Usage: packaging/linux/build-appimage.sh target/release/cybertux [appimagetool]
set -eu
BIN=${1:?path to the cybertux binary}
TOOL=${2:-appimagetool}
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
APPDIR=$(mktemp -d)/CyberTux.AppDir
mkdir -p "$APPDIR/usr/bin" "$APPDIR/usr/share/applications" "$APPDIR/usr/share/licenses/cybertux"
install -m755 "$BIN" "$APPDIR/usr/bin/cybertux"
install -m644 "$ROOT/assets/io.cybertux.CyberTux.desktop" "$APPDIR/usr/share/applications/"
install -m644 "$ROOT/assets/io.cybertux.CyberTux.desktop" "$APPDIR/io.cybertux.CyberTux.desktop"
install -m644 "$ROOT/LICENSE" "$APPDIR/usr/share/licenses/cybertux/LICENSE"
for s in 16 24 32 48 64 128 256 512; do
  install -Dm644 "$ROOT/assets/icons/cybertux-$s.png" "$APPDIR/usr/share/icons/hicolor/${s}x${s}/apps/cybertux.png"
done
install -m644 "$ROOT/assets/icons/cybertux-256.png" "$APPDIR/cybertux.png"
ln -s cybertux.png "$APPDIR/.DirIcon"
cat > "$APPDIR/AppRun" <<'RUN'
#!/bin/sh
HERE=$(dirname "$(readlink -f "$0")")
exec "$HERE/usr/bin/cybertux" "$@"
RUN
chmod 755 "$APPDIR/AppRun"
ARCH=x86_64 "$TOOL" --no-appstream "$APPDIR" "${OUT:-CyberTux-x86_64.AppImage}"
