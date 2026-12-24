#!/bin/bash
# mac_update.sh <folder with CyberTux-macOS.zip and .dmg> <work folder>: tests updating. A
# stand-in for GitHub offers these same files as version 99.0.0.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
dist=$1 work=$2
mkdir -p "$work/hub" "$work/old" "$work/fixed"
cp "$dist/CyberTux-macOS.zip" "$dist/CyberTux-macOS.dmg" "$work/hub"
ditto -x -k "$dist/CyberTux-macOS.zip" "$work/signer"
python3 "$here/release_server.py" 21800 99.0.0 "$work/hub" "$work/signer/CyberTux.app/Contents/MacOS/cybertux" >/dev/null 2>&1 </dev/null &
server=$!
trap 'kill $server' EXIT
curl -sf --retry 30 --retry-delay 1 --retry-connrefused http://127.0.0.1:21800/tag/v99.0.0 >/dev/null
export CYBERTUX_UPDATE_SERVER=http://127.0.0.1:21800

# The whole app is replaced.
ditto -x -k "$dist/CyberTux-macOS.zip" "$work/old"
touch "$work/old/CyberTux.app/Contents/Resources/old"
# It isn't signed with the real key: then nothing may be installed.
if "$work/old/CyberTux.app/Contents/MacOS/cybertux" --update; then echo "a wrong signature was accepted"; exit 1; fi
test -e "$work/old/CyberTux.app/Contents/Resources/old"
export CYBERTUX_UPDATE_TEST_KEY=$(cat "$work/hub.pub")
"$work/old/CyberTux.app/Contents/MacOS/cybertux" --update
test ! -e "$work/old/CyberTux.app/Contents/Resources/old"
codesign --verify --strict "$work/old/CyberTux.app"
"$work/old/CyberTux.app/Contents/MacOS/cybertux" --version
test "$(ls -A "$work/old")" = CyberTux.app

# Where that isn't possible, the disk image is saved.
ditto -x -k "$dist/CyberTux-macOS.zip" "$work/fixed"
chmod 555 "$work/fixed"
"$work/fixed/CyberTux.app/Contents/MacOS/cybertux" --update
chmod 755 "$work/fixed"
cmp "$dist/CyberTux-macOS.dmg" ~/Downloads/CyberTux-macOS-99.0.0.dmg
rm ~/Downloads/CyberTux-macOS-99.0.0.dmg
echo "updating OK"
