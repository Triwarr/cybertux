#!/bin/sh
# Adds CyberTux to your app menu (for your user only; no root needed).
# Run from the unpacked folder: ./install.sh      Remove again: ./install.sh --uninstall
set -eu
HERE=$(cd "$(dirname "$0")" && pwd)
BIN="$HOME/.local/bin"
SHARE="${XDG_DATA_HOME:-$HOME/.local/share}"
if [ "${1:-}" = "--uninstall" ]; then
  rm -f "$BIN/cybertux" "$SHARE/applications/io.cybertux.CyberTux.desktop"
  for s in 16 24 32 48 64 128 256 512; do rm -f "$SHARE/icons/hicolor/${s}x${s}/apps/cybertux.png"; done
  echo "CyberTux removed. Your bookmarks and settings in ~/.config/cybertux were kept."
  exit 0
fi
install -Dm755 "$HERE/cybertux" "$BIN/cybertux"
install -Dm644 "$HERE/io.cybertux.CyberTux.desktop" "$SHARE/applications/io.cybertux.CyberTux.desktop"
for s in 16 24 32 48 64 128 256 512; do
  install -Dm644 "$HERE/icons/cybertux-$s.png" "$SHARE/icons/hicolor/${s}x${s}/apps/cybertux.png"
done
# Point the menu entry at the installed program, even if ~/.local/bin isn't on PATH.
sed -i "s|^Exec=cybertux|Exec=$BIN/cybertux|" "$SHARE/applications/io.cybertux.CyberTux.desktop"
command -v update-desktop-database >/dev/null && update-desktop-database "$SHARE/applications" 2>/dev/null || true
command -v gtk-update-icon-cache >/dev/null && gtk-update-icon-cache -q "$SHARE/icons/hicolor" 2>/dev/null || true
echo "CyberTux installed: find it in your app menu, or run $BIN/cybertux"
