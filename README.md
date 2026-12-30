<p align="center">
  <picture>
    <source media="(prefers-reduced-motion: reduce)" srcset="docs/screenshots/header-still.png">
    <img src="docs/screenshots/header.webp" width="1280" alt="CyberTux at work: a file is dragged to a server, read and changed with Quick View, compared with someone else's version, and a folder is synchronized. In light and dark, and in a live 3D datacenter.">
  </picture>
</p>

<h1 align="center">CyberTux</h1>

<p align="center">
  <b>File transfer client for Linux, Windows and Mac</b><br>
  SFTP, FTP, FTPS, WebDAV, Amazon S3, Azure, Google Cloud Storage and Backblaze B2. Written in Rust.
</p>

<p align="center">
  <a href="https://github.com/Triwarr/cybertux/actions/workflows/release.yml"><img src="https://github.com/Triwarr/cybertux/actions/workflows/release.yml/badge.svg" alt="Build and release"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-GPLv3-blue.svg" alt="GNU GPL v3 licence"></a>
  <img src="https://img.shields.io/badge/platform-Linux%20%7C%20Windows%20%7C%20macOS-informational.svg" alt="Linux, Windows and macOS">
  <a href="https://github.com/Triwarr/cybertux/releases/latest"><img src="https://img.shields.io/github/v/release/Triwarr/cybertux?label=download" alt="Latest release"></a>
</p>

CyberTux has the familiar layout of [Cyberduck](https://cyberduck.io) (bookmarks, Quick Connect, a file
browser and a Transfers window), but it is an independent clean-room implementation: written from
scratch, with no code from Cyberduck or any other client.

![CyberTux with two panes: the files on this computer on the left, the server on the right, two servers in tabs](docs/screenshots/dark-two-panes.png)

> **New to CyberTux?** The [**user guide**](docs/GUIDE.md) shows step by step how to do things, from
> your first connection to synchronizing on a schedule.

## Highlights

- **Connect** to SFTP, FTP, FTPS, WebDAV and cloud storage, with a password, a key or your SSH agent.
  Bring your sites along from FileZilla, WinSCP, Cyberduck and `~/.ssh/config`.
- **Transfer** by dragging: between two panes, to and from your file manager, or from server to
  server. A transfer that stopped can continue where it was, also after a restart.
- **Look and edit**: press Space to see a file on the server and change it right there, or open it in
  your own editor. If someone else changed it meanwhile, you compare and choose.
- **Synchronize** folders one way or both ways. You see every change first, and it can repeat every
  hour, day or week.
- **Stay safe**: passwords in your system's keyring, servers and certificates that are recognized,
  and signed updates.
- **Welcome to the Future**: watch your transfers in a live 3D datacenter, with real numbers.

## Download

Get the latest version here, or from the [**Releases page**](https://github.com/Triwarr/cybertux/releases/latest):

| | Install | Portable (nothing to install) |
|---|---|---|
| **Linux** (x86-64) | [`CyberTux-linux-x86_64.tar.gz`](https://github.com/Triwarr/cybertux/releases/latest/download/CyberTux-linux-x86_64.tar.gz): unpack and run `./install.sh` | [`CyberTux-x86_64.AppImage`](https://github.com/Triwarr/cybertux/releases/latest/download/CyberTux-x86_64.AppImage): `chmod +x` and run |
| **Windows** (x64) | [`CyberTux-Setup.exe`](https://github.com/Triwarr/cybertux/releases/latest/download/CyberTux-Setup.exe) | [`CyberTux-Windows-Portable.zip`](https://github.com/Triwarr/cybertux/releases/latest/download/CyberTux-Windows-Portable.zip): unzip, run `CyberTux.exe`. Settings stay in the folder |
| **Mac** (Apple silicon and Intel, macOS 11+) | [`CyberTux-macOS.dmg`](https://github.com/Triwarr/cybertux/releases/latest/download/CyberTux-macOS.dmg): open it, drag CyberTux to Applications | |

On Arch and CachyOS you can also build a package: see [Install](#install-cachyos--arch).

**Windows says "Windows protected your PC"?** CyberTux isn't signed with a paid certificate, so
SmartScreen doesn't know it yet. Choose *More info*, then *Run anyway*. To be sure you have the real
file, compare it with `SHA256SUMS.txt` on the Releases page (`certutil -hashfile FILE SHA256`).

**macOS says it can't check CyberTux?** CyberTux isn't registered with Apple (that costs money every
year). Open **System Settings › Privacy & Security**, scroll down and choose *Open Anyway*. Or install
it from Terminal, then there's nothing to allow:

```sh
curl -L https://github.com/Triwarr/cybertux/releases/latest/download/CyberTux-macOS.zip -o /tmp/CyberTux.zip
ditto -x -k /tmp/CyberTux.zip /Applications
```

After an update, macOS can ask once more whether CyberTux may use the passwords in your Keychain:
choose *Always Allow*.

**Updates:** CyberTux looks for a newer release when it starts, and asks before it downloads anything.
**Help › Download Latest Version…** does it on demand, and the startup check can be switched off in
*Preferences › Update*. **Help › What's New** shows the [changelog](CHANGELOG.md). The check only asks
GitHub for the latest version number, and an update is only installed when it carries
[the maker's signature](packaging/SIGNING.md). In a terminal: `cybertux --update` (on a Mac
`/Applications/CyberTux.app/Contents/MacOS/cybertux --update`). Installed by a package manager? Then the
new version is saved in your downloads folder instead.

**Something wrong?** *Help › Report a Bug* opens the [issues](https://github.com/Triwarr/cybertux/issues). Start
CyberTux from a terminal with `CYBERTUX_DEBUG=1` to see what it does.

## Getting started

1. Click **Open Connection**, choose the protocol and fill in the server, username and password.
   Or paste a link into the **URL** field: `sftp://me@myserver.com`, `https://s3.amazonaws.com/my-bucket`, …
   (From a terminal: `cybertux sftp://me@myserver.com`.)
2. Click **Connect**. To keep the connection for next time, choose **Bookmark › New Bookmark**
   while you're connected.
3. Browse your files. **Drag files or folders in** from your file manager to upload them,
   **double-click** to open folders, and **right-click** for everything else.
4. Want to see your own files too? Turn on **View › Show Local Files (Two Panes)** and drag
   between the two sides.

## Screenshots

<p align="center"><img src="docs/screenshots/datacenter.webp" width="100%" alt="Welcome to the Future: three machines carry files through a dark 3D datacenter, between lists of files and graphs"><br><b>Welcome to the Future</b>: every rack is a folder, every machine a transfer, and every number is real</p>

<table>
  <tr>
    <td width="50%"><img src="docs/screenshots/light-two-panes.png" alt="Two panes, light mode"><br><b>Two panes</b>: your computer on the left, the server on the right, and tabs for more servers</td>
    <td width="50%"><img src="docs/screenshots/light-bookmarks.png" alt="Bookmarks"><br><b>Bookmarks</b>: all your servers, in folders if you like</td>
  </tr>
  <tr>
    <td><img src="docs/screenshots/quick-view.png" alt="Quick View of a text file on the server"><br><b>Quick View</b>: press Space to look at a file on the server, and change it there</td>
    <td><img src="docs/screenshots/compare.png" alt="Both versions of a file, compared line by line"><br><b>Compare</b>: someone else changed your file? See both versions and choose</td>
  </tr>
  <tr>
    <td><img src="docs/screenshots/light-synchronize.png" alt="Synchronize: the list of changes"><br><b>Synchronize</b>: every change, before anything is changed</td>
    <td><img src="docs/screenshots/light-menu.png" alt="Right-click menu"><br><b>Right-click</b>: everything you can do with a file, with its shortcut</td>
  </tr>
  <tr>
    <td><img src="docs/screenshots/dark-browser.png" alt="File browser, dark mode"><br><b>Light or dark</b>: following your system, or set by hand</td>
    <td><img src="docs/screenshots/ocean.png" alt="The Ocean theme"><br><b>Ocean</b>: another look, with your computer on one shore and the server on the other</td>
  </tr>
</table>

## Features

**Transfers**
- Files and whole folders, several at a time, with progress, speed and time left
- **Continue where it stopped**: after pressing Stop, a lost connection or restarting your computer (uploads over WebDAV and to cloud storage start that file over)
- Lost connections are tried again by themselves, and unfinished transfers are still in the list after a restart
- **Never half a file**: uploads get a temporary name until they're complete, so the old version stays in place (unless the server doesn't allow renaming)
- If a file exists already, CyberTux **asks first** and shows the size and date of both: replace, skip or keep both, for one file or for all
- **From server to server**: drag files to another tab, or copy here and paste there
- **Speed limit** for uploads and downloads, and how many transfers run at once
- Files keep their modification date wherever the server allows it

**Synchronize folders**
- **Upload**, **Download** or **Mirror** (both ways). Untick anything in the list, or turn its direction around. Nothing is deleted unless you ask for it
- **Keep the server up to date**: every file you save is uploaded by itself while CyberTux is open
- **On a schedule**: every hour, day or week. CyberTux shows the changes first, or makes them by itself, and always asks when much would be deleted
- `cybertux --sync` does it from a terminal or cron
- Files that a synchronization deletes on the server can go to a **trash folder** there

**Working with files**
- **Two panes** if you like (*View › Show Local Files*), and **tabs** and several windows for several servers at once
- **Drag & drop** both ways: with Explorer, Finder, Nemo, Dolphin or Nautilus, between the panes, and between folders on the server (hold Ctrl, or ⌘ on a Mac, to copy instead of move)
- **Cut, copy and paste**, also to and from your file manager, and **Duplicate**. Moving and copying never overwrite anything
- **Quick View** (Space): text files and pictures, and change text right there
- **Edit in your own editor**: uploaded every time you save, and your changes survive a crash
- **Open Terminal Here**, in a folder on your computer or on an SFTP server
- **Search** in all subfolders (`*` and `?` work too), and calculate the size of a folder
- **Share a file from cloud storage** with a link that works for an hour, a day or a week
- Rename, delete, new folder, new file, hidden files, and permissions (SFTP/FTP) for one or many files at once
- **Work as root** over SFTP with *Work as root (sudo)* in the bookmark

**Connections and safety**
- **Import** your sites from FileZilla, WinSCP and Cyberduck. Servers from `~/.ssh/config`, jump hosts included, work by their short name
- Passwords are kept in the system keyring (KWallet / GNOME Keyring, Credential Manager, Keychain), never in plain text
- **Knows who it's talking to**: SSH host keys, SSH certificate authorities, and self-signed TLS certificates by their fingerprint. You're warned when one changes or has expired, and nothing goes on until you've confirmed it

**Appearance**
- Light and dark mode, and larger or smaller text
- **[Welcome to the Future](docs/GUIDE.md#welcome-to-the-future)** (*View* menu): your files in a live 3D datacenter, where a machine carries every transfer from your rack to the server's. A slider sets how much your graphics card has to do
- **Ocean** (*View › Appearance › Themes*): a completely different layout

## Protocols

| Protocol | Log in with |
|---|---|
| **SFTP** | password, keyboard-interactive, private key (with passphrase), SSH agent (ssh-agent, Windows OpenSSH agent or Pageant) |
| **FTP / FTPS** | username + password, or anonymous |
| **WebDAV** (HTTP / HTTPS) | username + password |
| **Amazon S3** and S3-compatible (MinIO, Wasabi, Cloudflare R2, …) | Access Key ID + Secret Access Key |
| **Azure Blob Storage** | account name + account key |
| **Google Cloud Storage** | service-account JSON file or OAuth token |
| **Backblaze B2** | application key ID + application key |

Cloud storage works like in Cyberduck: after connecting, your buckets appear as folders.
New Folder at the top level creates a bucket.

## Coming from Cyberduck?

You'll find everything in the same menus, with the same names:

| You're looking for | It's here |
|---|---|
| Open Connection, Quick Connect, bookmarks, history | in the same places |
| Synchronize (Upload / Download / Mirror) | **File › Synchronize…** |
| Duplicate, New Folder, New File, Info | **File** menu, same shortcuts |
| Pre-signed links | **Edit › Copy URL** |
| Stop, Resume, Reload, Clean Up, connections, bandwidth | the **Transfers** window (Ctrl+T) |
| Folder size | **File › Info** (Alt+Enter), then **Calculate** |
| Filter and search in subfolders | the search field (Ctrl+F); press Enter to include subfolders |
| Retry failed connections | **Edit › Preferences… › Connection** |

New here: **View › Show Local Files (Two Panes)**, **Quick View** (Space), and **Then keep the server
up to date** and **Repeat** in Synchronize. Not here yet: see [Known limitations](#known-limitations).

## Install (CachyOS / Arch)

```bash
sudo pacman -S --needed base-devel git rust gtk3 dbus libxkbcommon pkgconf
git clone https://github.com/Triwarr/cybertux.git && cd cybertux
makepkg -si
```

`makepkg` builds a package with a menu entry and installs it. Or just run it in place:

```bash
cargo run --release
```

Don't want the 3D datacenter in it? Add `--no-default-features` to the `cargo` command.

### Debian / Ubuntu / Mint

Use one of the downloads. To build it yourself, install [Rust](https://rustup.rs) and:

```bash
sudo apt install build-essential pkg-config libgtk-3-dev libdbus-1-dev libxkbcommon-dev
cargo build --release
```

### Windows

Download the installer or the portable zip. To build it yourself: install Rust with the MSVC
toolchain and run `cargo build --release`. The program ends up in `target\release\cybertux.exe`.

### Mac

Download the disk image. To build it yourself: install Rust and run
`cargo build --release && packaging/macos/build-app.sh target/release/cybertux`. That makes
`dist/CyberTux.app` and the disk image.

### Linux notes

- **Wayland:** CyberTux runs through XWayland by default, because its window library can't receive
  file drops on native Wayland. Everything else is identical. To use native Wayland anyway (drag &
  drop then won't work): `CYBERTUX_WAYLAND=1 cybertux`.
- **AppImage won't start?** Some distros lack FUSE. Run it with
  `./CyberTux-x86_64.AppImage --appimage-extract-and-run`, or use the tar.gz instead.

## Keyboard shortcuts

| Key | Action |
|---|---|
| Ctrl+N / Ctrl+O | New window / open connection |
| Ctrl+Tab / Ctrl+Shift+Tab | Next / previous tab |
| Ctrl+W | Close the tab |
| Ctrl++ / Ctrl+− / Ctrl+0 | Larger / smaller / normal text |
| Ctrl+B / Ctrl+T | Bookmarks / transfers |
| Ctrl+Shift+B / Ctrl+E | New bookmark / edit bookmark |
| Enter | Open folder / file |
| Space | Quick View |
| ↑ ↓ Home End PgUp PgDn | Move through the list (with Shift: select) |
| Type a name | Jump to it |
| Backspace or Ctrl+↑ | Up one folder |
| Alt+← / Alt+→ | Back / forward |
| Ctrl+G | Go to folder |
| F5 or Ctrl+R | Refresh |
| Ctrl+F, then Enter | Filter this folder, then search its subfolders too |
| Alt+↓ / Alt+↑ | Download / upload |
| Ctrl+X, Ctrl+C, Ctrl+V | Cut, copy, paste |
| Ctrl+D / F2 / Del | Duplicate / rename / delete |
| Ctrl+Shift+N / Ctrl+Shift+F | New folder / new file |
| Alt+Enter | Info / permissions |
| Ctrl+A | Select all |
| Ctrl+H | Show hidden files |
| Ctrl+, | Preferences |
| Ctrl+Y | Disconnect |
| Esc | Cancel a cut or drag, leave the search results |

On a Mac, use ⌘ instead of Ctrl and ⌥ instead of Alt. These are different there:

| Key | Action |
|---|---|
| ⌘⌫ | Delete |
| ⌘↑ | Up one folder (⌫ alone does nothing) |
| ⌘[ / ⌘] | Back / forward |
| ⌘I | Info / permissions |
| ⇧⌘. | Show hidden files |
| ⌘W / ⌘M / ⌘H / ⌘Q | Close / minimize / hide / quit |

## How it works

| Module | Role |
| --- | --- |
| `remote.rs` | One interface over all protocols |
| `sftp.rs`, `ssh.rs`, `ssh_config.rs` | SFTP (russh): logging in, jump hosts, what `~/.ssh/config` says |
| `known_hosts.rs`, `cert.rs` | Is this really the server we know? Host keys, SSH certificate authorities, TLS certificates |
| `ftp.rs`, `ftp_conn.rs`, `ftp_list.rs`, `clock.rs` | FTP and FTPS: connections, folder lists, and the server's own clock |
| `webdav.rs` | WebDAV (reqwest) |
| `cloud.rs`, `objects.rs` | S3, Azure, Google Cloud Storage and Backblaze B2 (OpenDAL) |
| `transfers.rs` | The queue: uploads and downloads of files and whole folders |
| `upload.rs`, `download.rs`, `copy.rs` | One file: uploading without ever losing anything, downloading, copying on the server |
| `resume.rs`, `unfinished.rs`, `net.rs`, `limits.rs` | Continuing where it stopped, also after a restart; when to try again; the speed limit |
| `sync.rs`, `schedule.rs` | Comparing folders and working out what to do; doing it at set times |
| `store.rs`, `model.rs`, `import.rs` | Bookmarks and settings, passwords in the keyring, sites of other programs |
| `update.rs`, `signing.rs` | Updates from GitHub releases: check, download, signature and checksum, install |
| `dragout/`, `dnd.rs`, `mac.rs` | Dragging files out and in; what only macOS has |
| `app/` | The window: file lists, menus, tabs, dialogs, editing, Quick View, Synchronize, Transfers |
| `app/warehouse/` | Welcome to the Future: the hall, its machines, and the panes in front of it (OpenGL) |
| `app/future/` | The Ocean theme |
| `selftest.rs`, `edgetest.rs` | Tests against a live server |

### Where things are kept

| | Linux | Windows | macOS |
|---|---|---|---|
| Bookmarks, history, settings, accepted SSH host keys | `~/.config/cybertux/` | `%APPDATA%\cybertux\cybertux\config\` | `~/Library/Application Support/io.cybertux.cybertux/` |
| Passwords | system keyring (service `cybertux`) | Windows Credential Manager (`cybertux`) | Keychain (`cybertux`) |
| Files opened with Edit | `~/.cache/cybertux/edit/` | `%LOCALAPPDATA%\cybertux\cybertux\cache\edit\` | `~/Library/Caches/io.cybertux.cybertux/edit/` |

**Portable mode:** if a file named `portable.txt` sits next to the program, everything except
passwords is stored in a `data` folder beside it instead. The Windows portable zip comes with
that file already in place.

## Known limitations

- Dragging files *out of* CyberTux: if you change your mind, press Esc. To move something inside
  CyberTux, keep the pointer in the window.
- On a Mac, CyberTux's menus are in its window, as on Linux and Windows. The bar at the top of the
  screen only has the usual few: About, Preferences, Hide, Quit and Window.
- Not yet supported: Cryptomator vaults, and Dropbox / Google Drive / OneDrive.
- A few FTP servers list times in their own time zone without saying which. CyberTux finds out by
  itself after the first upload or comparison; if it can't, set **Timezone** in the bookmark.
- Cloud storage can't store modification dates, so files there get the time of the upload.
  Synchronize takes that into account.
- Google Cloud Storage and Backblaze B2 haven't been tested against a live account yet.

## Tests

```bash
cargo test --release                                          # the unit tests
cargo test --release warehouse                                # only those of the 3D datacenter
cargo test --release --no-default-features                    # everything without the datacenter

# every file operation, against a live server:
cybertux --selftest "sftp://user@host:22" 'password'
cybertux --selftest "ftps://user@host" 'password' insecure=1
cybertux --selftest "s3://bucket" SECRET user=ACCESS_KEY endpoint=https://s3.example.com region=eu-west-1

# symlinks, odd names and permissions:
tests/edge_fixture.sh /path/on/server/edge                    # run on the server
cybertux --edgetest "sftp://user@host" 'password' /path/on/server/edge
```

GitHub Actions builds and tests every release on Linux, Windows and Mac, from the source code in this
repository. Releases are signed: [how to check one yourself](packaging/SIGNING.md).

## License

Copyright (C) 2026 Triwar Design.

CyberTux is free software: you can redistribute it and/or modify it under the terms of the
[GNU General Public License](LICENSE) as published by the Free Software Foundation, either
version 3 of the License, or (at your option) any later version. It comes with no warranty.

CyberTux is not affiliated with or endorsed by iterate GmbH, the makers of Cyberduck.

## Credits

- Font of the Ocean theme and the datacenter: Fira Sans ([SIL Open Font License](assets/fonts/OFL.txt)).
- App icon: made for CyberTux.

---

<p align="center">
  <a href="https://www.opensourcealternatives.to"><img src="https://www.opensourcealternatives.to/badge-osa.svg" alt="As seen on Open Source Alternatives"></a>
</p>
