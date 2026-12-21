<p align="center">
  <img src="assets/icons/cybertux-256.png" width="128" alt="CyberTux icon">
</p>

<h1 align="center">CyberTux</h1>

<p align="center">
  <b>A fast, native file transfer client for Linux and Windows.</b><br>
  SFTP · FTP · FTPS · WebDAV · Amazon S3 · Azure · Google Cloud Storage · Backblaze B2
</p>

<p align="center">
  <a href="https://github.com/Triwarr/cybertux/releases/latest"><img src="https://img.shields.io/github/v/release/Triwarr/cybertux?label=download&color=0067c0" alt="Latest release"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-GPL--3.0-blue" alt="GPL-3.0 license"></a>
  <img src="https://img.shields.io/badge/platform-Linux%20%7C%20Windows-lightgrey" alt="Linux and Windows">
  <img src="https://img.shields.io/badge/made%20with-Rust-orange" alt="Made with Rust">
</p>

CyberTux is a **clean-room implementation of [Cyberduck](https://cyberduck.io)**, written from
scratch in Rust. It has the same familiar layout as Cyberduck on Windows (bookmarks, Quick
Connect, a file browser and a Transfers window), starts in a blink and uses little memory.

<table>
  <tr>
    <th>Light</th>
    <th>Dark</th>
  </tr>
  <tr>
    <td><img src="docs/screenshots/light-browser.png" alt="File browser, light mode"></td>
    <td><img src="docs/screenshots/dark-browser.png" alt="File browser, dark mode"></td>
  </tr>
  <tr>
    <td><img src="docs/screenshots/light-bookmarks.png" alt="Bookmarks, light mode"></td>
    <td><img src="docs/screenshots/dark-bookmarks.png" alt="Bookmarks, dark mode"></td>
  </tr>
</table>

## Download

| | Download | How to use it |
|---|---|---|
| 🐧 **Linux** (any distro) | [**CyberTux-x86_64.AppImage**](https://github.com/Triwarr/cybertux/releases/latest/download/CyberTux-x86_64.AppImage) | Make it executable (`chmod +x CyberTux-x86_64.AppImage`) and double-click it. Nothing to install. |
| 🐧 Linux, plain files | [CyberTux-linux-x86_64.tar.gz](https://github.com/Triwarr/cybertux/releases/latest/download/CyberTux-linux-x86_64.tar.gz) | Unpack and run `./cybertux`. Run `./install.sh` to add it to your app menu. |
| 🐧 Arch / CachyOS | `makepkg -si` in this repository | Builds and installs a package with a menu entry. |
| 🪟 **Windows** installer | [**CyberTux-Setup.exe**](https://github.com/Triwarr/cybertux/releases/latest/download/CyberTux-Setup.exe) | Installs CyberTux with a Start-menu entry and an uninstaller. |
| 🪟 Windows portable | [CyberTux-Windows-Portable.zip](https://github.com/Triwarr/cybertux/releases/latest/download/CyberTux-Windows-Portable.zip) | Unzip anywhere (even a USB stick) and run `CyberTux.exe`. Settings stay in the folder. |

All downloads are on the [Releases page](https://github.com/Triwarr/cybertux/releases). Every
release is built automatically by GitHub from the source code in this repository.

> **Windows:** the first time you run it, Windows SmartScreen may say "Windows protected your
> PC", because the program isn't signed with a paid certificate. Click **More info → Run anyway**.

## Getting started

1. Click **Open Connection**, choose the protocol and fill in the server, username and password.
   Or paste a link into the **URL** field: `sftp://me@myserver.com`, `https://s3.amazonaws.com/my-bucket`, …
2. Click **Connect**. To keep the connection for next time, right-click it under **History**
   (the clock button) and choose **Add to Bookmarks**, or make one with **Bookmark → New Bookmark**.
3. Browse your files. **Drag files or folders in** from your file manager to upload them,
   **double-click** to open folders, and **right-click** for everything else.

<p align="center"><img src="docs/screenshots/light-menu.png" width="700" alt="Right-click menu"></p>

## What it can do

- **Upload & download** files and whole folders, with a Transfers window showing progress,
  speed, stop, resume and retry. Several transfers run side by side.
- **Drag & drop**: drag files from Explorer, Nemo, Dolphin or Nautilus onto a folder to upload
  them into it. Drag items onto another folder inside CyberTux to move them.
- **Cut & paste** to move files on the server (Ctrl+X / Ctrl+V). Moves never overwrite anything.
- **Edit in place**: open a remote file in your own editor and it's uploaded every time you save.
- **Bookmarks and history**, with passwords kept safe in the system keyring
  (KWallet / GNOME Keyring on Linux, Credential Manager on Windows), never in plain text.
- **Light and dark mode**, following your system or set by hand (View → Appearance).
- **Safe overwrites**: a stopped or failed upload never damages the file already on the server.
- Rename, delete, new folder, copy URL, file permissions (SFTP/FTP), search and hidden files.

### Protocols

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

<details>
<summary><b>Keyboard shortcuts</b></summary>

| Key | Action |
|---|---|
| Enter | Open folder / file |
| Backspace | Up one folder |
| Alt+← / Alt+→ | Back / forward |
| F5 | Refresh |
| F2 | Rename |
| Del | Delete |
| Ctrl+X / Ctrl+V | Cut / paste (move) |
| Esc | Cancel a cut or drag |
| Ctrl+A | Select all |
| Ctrl+I | Info / permissions |
| Ctrl+Shift+N | New folder |

</details>

<details>
<summary><b>Where settings are stored</b></summary>

| | Linux | Windows |
|---|---|---|
| Bookmarks, history, settings, accepted SSH host keys | `~/.config/cybertux/` | `%APPDATA%\cybertux\cybertux\config\` |
| Passwords | system keyring (service `cybertux`) | Windows Credential Manager (`cybertux`) |
| Files opened with Edit | `~/.cache/cybertux/edit/` | `%LOCALAPPDATA%\cybertux\cybertux\cache\edit\` |

**Portable mode:** if a file named `portable.txt` sits next to the program, everything except
passwords is stored in a `data` folder beside it instead. The Windows portable zip comes with
that file already in place.

</details>

<details>
<summary><b>Build it yourself</b></summary>

You need [Rust](https://rustup.rs).

**Arch / CachyOS**

```sh
sudo pacman -S --needed rust gtk3 dbus libxkbcommon pkgconf
cargo build --release
./target/release/cybertux
```

**Debian / Ubuntu / Mint**

```sh
sudo apt install build-essential pkg-config libgtk-3-dev libdbus-1-dev libxkbcommon-dev
cargo build --release
```

**Windows**: install Rust with the MSVC toolchain, then `cargo build --release`.
The program ends up in `target\release\cybertux.exe`.

</details>

<details>
<summary><b>Linux notes and troubleshooting</b></summary>

- **Wayland:** CyberTux runs through XWayland by default, because its window library can't
  receive file drops on native Wayland. Everything else is identical. To force native Wayland
  anyway (drag & drop then won't work): `CYBERTUX_WAYLAND=1 cybertux`.
- **AppImage won't start?** Some distros lack FUSE. Run it with
  `./CyberTux-x86_64.AppImage --appimage-extract-and-run`, or use the tar.gz instead.
- **Diagnostics:** run `CYBERTUX_DEBUG=1 cybertux` to print timestamped logs in the terminal.

</details>

<details>
<summary><b>For developers: built-in tests</b></summary>

`--selftest` runs every file operation against a live server:

```sh
cybertux --selftest "sftp://user@host:22" 'password'
cybertux --selftest "ftps://user@host" 'password' insecure=1
cybertux --selftest "s3://bucket" SECRET user=ACCESS_KEY endpoint=https://s3.example.com region=eu-west-1
```

Edge cases (symlinks, odd names, permissions):

```sh
cargo test
tests/edge_fixture.sh /path/on/server/edge      # run on the server
cybertux --edgetest "sftp://user@host" 'password' /path/on/server/edge
```

</details>

## Known limitations

- Dragging files *out of* CyberTux onto the desktop isn't supported yet (use Download).
- Not yet supported: Cryptomator vaults, and Dropbox / Google Drive / OneDrive.
- Google Cloud Storage and Backblaze B2 haven't been tested against a live account yet.

## License

CyberTux is free software, released under the [GNU General Public License v3.0 or later](LICENSE).
© 2026 Triwarr.

CyberTux is written from scratch and contains no Cyberduck code. It is not affiliated with or
endorsed by iterate GmbH, the makers of Cyberduck.
