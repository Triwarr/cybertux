#!/bin/sh
# Builds CyberTux-linux-x86_64.tar.gz from a compiled binary.
set -eu
BIN=${1:?path to the cybertux binary}
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
D=$(mktemp -d)/cybertux
mkdir -p "$D/icons"
install -m755 "$BIN" "$D/cybertux"
install -m755 "$ROOT/packaging/linux/install.sh" "$D/install.sh"
install -m644 "$ROOT/assets/io.cybertux.CyberTux.desktop" "$ROOT/LICENSE" "$ROOT/README.md" "$D/"
for s in 16 24 32 48 64 128 256 512; do install -m644 "$ROOT/assets/icons/cybertux-$s.png" "$D/icons/"; done
tar -C "$(dirname "$D")" -czf "${OUT:-CyberTux-linux-x86_64.tar.gz}" cybertux
