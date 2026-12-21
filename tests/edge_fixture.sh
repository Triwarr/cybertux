#!/bin/sh
# Create the server-side fixture used by `cybertux --edgetest` in folder $1.
set -e
d="$1"
rm -rf "$d"
mkdir -p "$d/real" "$d/tree/sub"
printf KEEP > "$d/real/keep.txt"
chmod 600 "$d/real/keep.txt"
echo f > "$d/tree/sub/f.txt"
ln -s real "$d/link"
ln -s .. "$d/tree/up"
ln -s ../real "$d/tree/outside"
ln -s real/keep.txt "$d/keeplink"
