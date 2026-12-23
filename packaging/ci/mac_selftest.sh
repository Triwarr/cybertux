#!/bin/bash
# mac_selftest.sh <CyberTux.app> <work folder>: tests the app with an SFTP, FTP, WebDAV and S3
# server on this Mac. They keep running afterwards; the files of FTP are in <work folder>/ftp.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
b=$1/Contents/MacOS/cybertux work=$2 s=$2-ssh
mkdir -p "$work" "$s"
python3 -m venv "$work-venv"
"$work-venv/bin/pip" install -q pyftpdlib wsgidav cheroot "moto[server]"
nohup "$work-venv/bin/python" "$here/test_servers.py" "$work" >"$work.log" 2>&1 </dev/null &

# macOS has an SFTP server of its own.
ssh-keygen -q -t ed25519 -N "" -f "$s/host"
ssh-keygen -q -t ed25519 -N "" -f "$s/key"
cp "$s/key.pub" "$s/allowed"
printf '%s\n' "Port 2222" "ListenAddress 127.0.0.1" "HostKey $s/host" "AuthorizedKeysFile $s/allowed" "StrictModes no" "UsePAM no" "PidFile $s/pid" "Subsystem sftp internal-sftp" > "$s/config"
/usr/sbin/sshd -f "$s/config"
curl -sf --retry 60 --retry-delay 1 --retry-connrefused -X PUT http://127.0.0.1:5000/cbtest
sleep 5

"$b" --selftest "sftp://$USER@127.0.0.1:2222" "" auth=key "key=$s/key"
eval "$(ssh-agent -s)"
ssh-add -q "$s/key"
"$b" --selftest "sftp://$USER@127.0.0.1:2222" "" auth=agent
ssh-agent -k >/dev/null
"$b" --selftest "ftp://ftpuser@127.0.0.1:2121" 'Ftp!pass'
"$b" --selftest "http://davuser@127.0.0.1:8080/" 'Dav!pass'
"$b" --selftest "s3://cbtest" SK user=AK endpoint=http://127.0.0.1:5000 region=us-east-1
