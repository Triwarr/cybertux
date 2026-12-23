#!/bin/bash
# Makes CyberTux.app, CyberTux-macOS.zip and CyberTux-macOS.dmg. Runs on a Mac.
#
# Usage: packaging/macos/build-app.sh <program> [<program for the other processor>]
# The files go to $OUT (default: dist).
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
root=$here/../..
out=${OUT:-dist}
version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$root/Cargo.toml" | head -1)
app=$out/CyberTux.app

mkdir -p "$out"
rm -rf "$out/CyberTux.app" "$out/CyberTux-macOS.zip" "$out/CyberTux-macOS.dmg"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
lipo -create "$@" -output "$app/Contents/MacOS/cybertux"
chmod 755 "$app/Contents/MacOS/cybertux"
sed "s/@VERSION@/$version/g" "$here/Info.plist" > "$app/Contents/Info.plist"
plutil -lint "$app/Contents/Info.plist"
cp "$root/LICENSE" "$app/Contents/Resources/LICENSE.txt"

# The icon, in all the sizes that macOS wants.
work=$(mktemp -d)
icons=$work/CyberTux.iconset
mkdir "$icons"
for size in 16 32 128 256 512; do
  cp "$root/assets/icons/cybertux-$size.png" "$icons/icon_${size}x${size}.png"
  cp "$root/assets/icons/cybertux-$((size * 2)).png" "$icons/icon_${size}x${size}@2x.png"
done
iconutil -c icns "$icons" -o "$app/Contents/Resources/CyberTux.icns"

# Signed without an Apple certificate: Macs with an Apple processor run nothing else.
codesign --force --sign - "$app"
codesign --verify --strict "$app"

ditto -c -k --keepParent "$app" "$out/CyberTux-macOS.zip"

# The disk image, to drag CyberTux to Applications.
mkdir "$work/disk"
ditto "$app" "$work/disk/CyberTux.app"
ln -s /Applications "$work/disk/Applications"
for try in 1 2 3 4 5; do
  # (Sometimes something on the build machine is still looking at the disk.)
  hdiutil create -quiet -ov -volname CyberTux -fs HFS+ -format UDZO -srcfolder "$work/disk" "$out/CyberTux-macOS.dmg" && break
  [ "$try" = 5 ] && exit 1
  sleep 5
done
ls -l "$out"
