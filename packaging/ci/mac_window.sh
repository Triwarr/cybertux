#!/bin/bash
# Installs CyberTux from its disk image on a Mac, and uses its window. The test servers have
# to run (see test_servers.py). Pictures go to mac-*.png.
set -euo pipefail
app=/Applications/CyberTux.app
log=${RUNNER_TEMP:-/tmp}/cybertux-window.log
fail() { echo "FAILED: $1"; screencapture -x mac-failed.png || true; cat "$log" || true; exit 1; }
running() { pgrep -f "$app/Contents/MacOS/cybertux" || true; }
count() { running | wc -l | tr -d ' '; }
key() { osascript -e "tell application \"System Events\" to $1"; }
wait_for() { for _ in $(seq 40); do eval "$2" && return 0; sleep 0.5; done; fail "$1"; }

disk=$(hdiutil attach -nobrowse -readonly "$1" | sed -n 's|.*\(/Volumes/.*\)|\1|p')
test -L "$disk/Applications"
ditto "$disk/CyberTux.app" "$app"
hdiutil detach -quiet "$disk"

# Two panes, with a folder on this Mac.
site=~/Website
mkdir -p "$site/images" ~/Library/Application\ Support/io.cybertux.cybertux
echo "<h1>Hello</h1>" > "$site/index.html"
echo x > "$site/日本語 café.txt"
cat > ~/Library/Application\ Support/io.cybertux.cybertux/settings.json <<J
{"download_dir":"$site","max_parallel_transfers":3,"show_hidden":false,"confirm_delete":true,"local_pane":true,"local_dir":"$site","check_updates":false}
J

# A link in another program starts it, and it connects.
: > "$log"
open -a "$app" --env CYBERTUX_DEBUG=1 --stderr "$log" "ftp://ftpuser:Ftp%21pass@127.0.0.1:2121"
wait_for "it doesn't start" '[ "$(count)" = 1 ]'
wait_for "the link didn't arrive" 'grep -q "open an address" "$log"'
sleep 8
[ "$(count)" = 1 ] || fail "it closed by itself"
screencapture -x mac-window.png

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
