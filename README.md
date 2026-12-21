# CyberTux

A native Linux file transfer client written in Rust, with a layout modelled on the
Windows Cyberduck client: menu bar, big-icon toolbar, Quick Connect, bookmarks and
history, a file browser and a separate Transfers window.

> Independent project. Not affiliated with Cyberduck or iterate GmbH, and contains no Cyberduck code.

## Protocols

| Protocol | Login | Notes |
|---|---|---|
| SFTP | password, keyboard-interactive, private key (with passphrase), ssh-agent | host keys checked against `~/.ssh/known_hosts` and CyberTux's own list; unknown and changed keys are shown for confirmation |
| FTP / FTPS | username + password, anonymous | FTPS = explicit AUTH TLS; option to accept self-signed certificates |
| WebDAV (HTTP / HTTPS) | username + password | streaming uploads, option to accept self-signed certificates |
| Amazon S3 & S3-compatible | Access Key ID + Secret Access Key | any S3-compatible server (MinIO, Wasabi, R2, …) via the Server field; region detected automatically on AWS |
| Azure Blob Storage | account name + account key | |
| Google Cloud Storage | service-account JSON file or OAuth token | Project ID needed to list/create buckets (read from the JSON file if present) |
| Backblaze B2 | application key ID + application key | |

Cloud storage works like Cyberduck: enter the server and your keys, and after connecting
your buckets (Azure: containers) appear as top-level folders. The first folder of a path
is the bucket, so `/photos/2024` means bucket `photos`, folder `2024`. Put a bucket in
More Options → Path to open it directly (needed for keys that can't list buckets).
At the top level, New Folder creates a bucket and Delete empties and removes one.

The connection window has an editable **URL** field: paste a link such as
`https://s3.amazonaws.com/my-bucket`, `https://my-bucket.s3.eu-west-1.amazonaws.com/dir`,
`https://account.blob.core.windows.net/container` or `sftp://user@host:2222/var/www`
and it fills in protocol, server, port, username, path and region. For a local or
plain-HTTP S3 server, type the server with its scheme, e.g. `http://127.0.0.1:9000`.

## Features

- Browse, sort (name/size/date/permissions), search/filter, show hidden files
- Upload files and folders (button, menu, or drag them from Nemo/Dolphin/Nautilus into the window). Drop onto a folder row to upload straight into that folder; drop anywhere else to upload into the current folder
- Download files and folders (to the download folder or “Download To…”)
- New folder, rename, delete (folders recursively), Copy URL
- **Move items on the server**: drag files/folders onto a folder (or onto the ↑ Enclosing Folder button to move them up), or use **Cut** and **Paste** (right-click menu, Edit menu, Ctrl+X / Ctrl+V; Esc cancels a cut). Moves never overwrite: items whose name already exists in the destination are skipped and listed. A folder can't be moved into itself. On cloud storage, moving between buckets isn't supported, and folders are moved by copying every object first and deleting the originals only after all copies succeeded
- **Edit with default editor**: opens a remote file locally and uploads every time you save it
- Info window with Unix permissions editor (SFTP and FTP)
- Transfers window: parallel transfers (1–10), progress, speed, stop, resume/reload, remove, clean up, open, show in folder
- If a file already exists: overwrite, skip, or keep both
- Bookmarks (create, edit, duplicate, delete) and connection history
- Passwords saved in the system keyring (KWallet / GNOME Keyring via Secret Service), never in plain text
- Keyboard: F5 refresh, Enter open, Backspace up, Alt+←/→ back/forward, F2 rename, Del delete, Ctrl+X cut, Ctrl+V paste, Esc cancel cut/drag, Ctrl+A select all, Ctrl+I info, Ctrl+Shift+N new folder

## Build on CachyOS / Arch

```sh
sudo pacman -S --needed rust gtk3 dbus libxkbcommon pkgconf
cargo build --release
./target/release/cybertux
```

Or build and install it as a package (adds a menu entry and icon):

```sh
makepkg -si
```

## Wayland

CyberTux runs through XWayland by default, because its window library (winit 0.30) can't receive file drops on native Wayland. Everything else is identical. To force native Wayland anyway (drag-and-drop then won't work): `CYBERTUX_WAYLAND=1 cybertux`.

## Quitting

Closing the main window (X button, Alt+F4, taskbar, File > Exit) closes everything, including the Transfers window. If transfers are still running, CyberTux asks first; stopped uploads leave the server's files unchanged and stopped downloads are removed.

## Safe overwrites

When an upload replaces an existing file over SFTP or FTP, it is first written to `<name>.cybertux-part` and then swapped in, so a stopped or failed upload never damages the original. If the server can't swap files, the original is moved aside and put back on failure, and is only deleted once the new file is in place. Symlinked folders are deleted as links (their target is never touched) and are not followed by folder transfers.

## Where things are stored

- Bookmarks, history, settings: `~/.config/cybertux/`
- Accepted SSH host keys: `~/.config/cybertux/known_hosts`
- Passwords: system keyring (service `cybertux`)
- Files opened with “Edit”: `~/.cache/cybertux/edit/`

## Developer self-test

Runs every file operation against a live server:

```sh
cybertux --selftest "sftp://user@host:22" 'password'
cybertux --selftest "ftps://user@host" 'password' insecure=1
cybertux --selftest "s3://bucket" SECRET user=ACCESS_KEY endpoint=https://s3.example.com region=eu-west-1
cybertux --selftest "https://s3.amazonaws.com" SECRET user=ACCESS_KEY   # top level: creates, uses and deletes a test bucket
```

## Troubleshooting

Run with `CYBERTUX_DEBUG=1 cybertux` to print timestamped diagnostics to the terminal.

## Developer tests

```sh
cargo test
tests/edge_fixture.sh /path/on/server/edge      # run on the server
cybertux --edgetest "sftp://user@host" 'password' /path/on/server/edge
```

## Known limitations

- Dragging files *out of* the window to the desktop is not supported (use Download / Download To…).
- Google Cloud Storage and Backblaze B2 have not yet been tested against a live account.
- Retrying a failed “Edit” download re-downloads the file but doesn't reopen it in the editor.
- No Cryptomator vault support, no Dropbox/Google Drive/OneDrive (OAuth) yet.
