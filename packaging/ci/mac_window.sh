#!/bin/bash
# Installs CyberTux from its disk image on a Mac, and uses its window. The test servers have
# to run (see test_servers.py), with their files in the second folder. Pictures go to mac-*.png.
#
# mac_window.sh <CyberTux-macOS.dmg> <folder of the FTP server>
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
ftp=$2
app=/Applications/CyberTux.app
log=${RUNNER_TEMP:-/tmp}/cybertux-window.log
fail() { echo "FAILED: $1"; screencapture -x mac-failed.png || true; cat "$log" || true; exit 1; }
running() { pgrep -f "$app/Contents/MacOS/cybertux" || true; }
count() { running | wc -l | tr -d ' '; }
# Click at a place in the window.
swiftc -o "${RUNNER_TEMP:-/tmp}/click" "$here/mac_click.swift"
click() {
  local w x y
  w=$(osascript -e 'tell application "System Events" to get position of window 1 of (first process whose frontmost is true)')
  x=${w%%,*}; y=${w##*, }
  "${RUNNER_TEMP:-/tmp}/click" $((x + $1)) $((y + $2)) ${3:-}
  sleep 1
}
key() { osascript -e "tell application \"System Events\" to $1"; }
wait_for() { for _ in $(seq 40); do eval "$2" && return 0; sleep 0.5; done; fail "$1"; }

disk=$(hdiutil attach -nobrowse -readonly "$1" | sed -n 's|.*\(/Volumes/.*\)|\1|p')
test -L "$disk/Applications"
ditto "$disk/CyberTux.app" "$app"
hdiutil detach -quiet "$disk"

# Two panes, with a folder on this Mac.
site=~/Website
mkdir -p "$site/images" ~/Library/Application\ Support/io.cybertux.cybertux
# (With the speed limit below, this takes two seconds to upload.)
head -c 400000 /dev/zero | tr '\0' ' ' > "$site/index.html"
echo x > "$site/日本語 café.txt"
cat > ~/Library/Application\ Support/io.cybertux.cybertux/settings.json <<J
{"download_dir":"$site","max_parallel_transfers":3,"show_hidden":false,"confirm_delete":true,"open_transfers":false,"limit_up":200000,"local_pane":true,"local_dir":"$site","check_updates":false}
J

# A link in another program starts it, and it connects.
: > "$log"
open -a "$app" --env CYBERTUX_DEBUG=1 --stderr "$log" "ftp://ftpuser:Ftp%21pass@127.0.0.1:2121"
wait_for "it doesn't start" '[ "$(count)" = 1 ]'
wait_for "the link didn't arrive" 'grep -q "open an address" "$log"'
sleep 8
[ "$(count)" = 1 ] || fail "it closed by itself"
screencapture -x mac-window.png

# Upload index.html, the second file on this Mac, and delete it on the server.
click 70 254
key 'key code 126 using option down'
wait_for "⌥↑ doesn't upload" 'cmp -s "$site/index.html" "$ftp/index.html"'
wait_for "macOS wasn't told about the transfer" 'grep -q "busy: Transferring" "$log" && tail -5 "$log" | grep -q "busy: No"'
sleep 2
click 470 228
screencapture -x mac-uploaded.png
key 'key code 51 using command down'
sleep 1
screencapture -x mac-delete.png
# (Enter does nothing here, on purpose.)
click 656 382
wait_for "⌘⌫ doesn't delete" '[ ! -e "$ftp/index.html" ]'

# The menus: with the Control key, and in the window.
click 70 254 control
screencapture -x mac-context.png
key 'key code 53'
sleep 0.5
click 28 43
screencapture -x mac-menu.png
key 'key code 53'
sleep 0.5
click 284 43
click 315 139
screencapture -x mac-news.png
key 'key code 53'
sleep 0.5

# The second link opens in a window of its own, because this one is in use.
open -a "$app" "ftp://ftpuser:Ftp%21pass@127.0.0.1:2121"
wait_for "no second window" '[ "$(count)" = 2 ]'
sleep 5
screencapture -x mac-two.png
key 'keystroke "q" using command down'
wait_for "⌘Q doesn't end the window in front" '[ "$(count)" = 1 ]'

# About, from the menu at the top of the screen.
osascript -e 'tell application "System Events" to tell (first process whose name is "cybertux" or name is "CyberTux")
  set frontmost to true
  click menu item "About CyberTux" of menu 1 of menu bar item 2 of menu bar 1
end tell'
sleep 2
screencapture -x mac-about.png

# Quit, as the Dock does it.
osascript -e 'tell application "CyberTux" to quit'
wait_for "it doesn't quit" '[ "$(count)" = 0 ]'
cat "$log"
grep -q "from macOS: Quit" "$log" || fail "it ended without closing its window"
grep -q "exiting" "$log" || fail "it didn't end the normal way"
echo "window OK"
