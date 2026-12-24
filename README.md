<p align="center">
  <picture>
    <source media="(prefers-reduced-motion: reduce)" srcset="docs/screenshots/header-still.png">
    <img src="docs/screenshots/header.webp" width="1280" alt="CyberTux at work: a file is dragged to a server, read and changed with Quick View, compared with someone else's version, and a folder is synchronized. In light and dark.">
  </picture>
</p>

<h1 align="center">CyberTux</h1>

<p align="center">
  <b>A fast, native file transfer client for Linux, Windows and macOS.</b><br>
  SFTP · FTP · FTPS · WebDAV · Amazon S3 · Azure · Google Cloud Storage · Backblaze B2
</p>

<p align="center">
  <a href="https://github.com/Triwarr/cybertux/releases/latest"><img src="https://img.shields.io/github/v/release/Triwarr/cybertux?label=download&color=0067c0" alt="Latest release"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-GPL--3.0-blue" alt="GPL-3.0 license"></a>
  <img src="https://img.shields.io/badge/platform-Linux%20%7C%20Windows%20%7C%20macOS-lightgrey" alt="Linux, Windows and macOS">
  <img src="https://img.shields.io/badge/made%20with-Rust-orange" alt="Made with Rust">
</p>

CyberTux is a **clean-room implementation of [Cyberduck](https://cyberduck.io)**, written from
scratch in Rust. It has the same familiar layout as Cyberduck on Windows (bookmarks, Quick
Connect, a file browser and a Transfers window), starts in a blink and uses little memory.
It can also keep folders in sync, open several servers in tabs, and show your own files next to
the server's in two panes.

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
    <td><img src="docs/screenshots/light-two-panes.png" alt="Two panes, light mode"></td>
    <td><img src="docs/screenshots/dark-two-panes.png" alt="Two panes, dark mode"></td>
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
| 🍎 **macOS** 11 or newer | [**CyberTux-macOS.dmg**](https://github.com/Triwarr/cybertux/releases/latest/download/CyberTux-macOS.dmg) | Open it and drag CyberTux to Applications. For Macs with an Apple or an Intel processor. See the note below for the first start. |

**Updating:** CyberTux looks for a newer version when it starts, and asks before it downloads
anything. You can also do it yourself: **Help → Download Latest Version…**, or `cybertux --update`
in a terminal. Your bookmarks and settings stay as they are. The check only asks GitHub which
version is the latest; you can turn it off in Preferences → Update. (Installed by a package manager?
Then the new version is saved in your downloads folder instead. On a Mac, the command is
`/Applications/CyberTux.app/Contents/MacOS/cybertux --update`.)

**What's New** on the update screen (also in the Help menu) shows what changed in each version. It's
the same list as in [CHANGELOG.md](CHANGELOG.md).

All downloads are on the [Releases page](https://github.com/Triwarr/cybertux/releases). Every
release is built automatically by GitHub from the source code in this repository.

> **Windows:** the first time you run it, Windows SmartScreen may say "Windows protected your
> PC", because the program isn't signed with a paid certificate. Click **More info → Run anyway**.

> **macOS:** CyberTux isn't signed with a paid Apple certificate either, so the first time your Mac
> refuses to open it. Go to **System Settings → Privacy & Security**, scroll down and click
> **Open Anyway**. Or install it from Terminal, then there's nothing to allow:
>
> ```sh
> curl -L https://github.com/Triwarr/cybertux/releases/latest/download/CyberTux-macOS.zip -o /tmp/CyberTux.zip
> ditto -x -k /tmp/CyberTux.zip /Applications
> ```
>
> After an update, macOS can ask once more whether CyberTux may use the passwords it saved in your
> Keychain. Choose **Always Allow**.

## Getting started

1. Click **Open Connection**, choose the protocol and fill in the server, username and password.
   Or paste a link into the **URL** field: `sftp://me@myserver.com`, `https://s3.amazonaws.com/my-bucket`, …
   (From a terminal: `cybertux sftp://me@myserver.com`.)
2. Click **Connect**. To keep the connection for next time, choose **Bookmark → New Bookmark**
   while you're connected.
3. Browse your files. **Drag files or folders in** from your file manager to upload them,
   **double-click** to open folders, and **right-click** for everything else.
4. Want to see your own files too? Turn on **View → Show Local Files (Two Panes)** and drag
   between the two sides.

<p align="center"><img src="docs/screenshots/light-menu.png" width="700" alt="Right-click menu"></p>

**[Read the user guide](docs/GUIDE.md)** for everything else, step by step.

## What it can do

**Transfers**
- Upload and download files and whole folders, several at a time, with progress, speed and time left.
- **Continue where it stopped**: after pressing Stop, a lost connection or restarting your
  computer, transfer the same file again and it picks up from there. (Uploads over WebDAV and to
  cloud storage start that file over.) Lost connections are retried by themselves.
- **Speed limit** for uploads and downloads, and how many transfers run at once.
- Files keep their modification date wherever the server allows it.
- If a file already exists, CyberTux **asks first** and shows the size and date of both: replace it,
  skip it or keep both, for one file or for all.
- **From server to server**: drag files to another tab, or copy here and paste there.
- Transfers that weren't finished are still in the list after a restart.
- **Never half a file**: uploads get a temporary name until they're complete, so the old version
  stays in place until the new one is there (unless the server doesn't allow renaming).

**Synchronize folders**
- **Upload**, **Download** or **Mirror** (both ways). You first get a list of what will change,
  and can untick anything or turn its direction around. Nothing is deleted unless you ask for it.
- **Keep the server up to date**: every file you save is uploaded by itself while CyberTux is open.
- **On a schedule**: every hour, day or week. CyberTux shows the changes first, or makes them by
  itself, and always asks when much would be deleted. `cybertux --sync` does it from a terminal or cron.
- Files that a synchronization deletes on the server can go to a **trash folder** there.

<p align="center"><img src="docs/screenshots/light-synchronize.png" width="800" alt="Synchronize: the list of changes, before anything is changed"></p>

**Working with files**
- **Two panes** if you like: your computer on the left, the server on the right. Off by default.
- **Drag & drop** both ways: from Explorer, Finder, Nemo, Dolphin or Nautilus into CyberTux and out
  again, between the two panes, and between folders on the server (hold Ctrl, or ⌘ on a Mac, to
  copy instead of move).
- **Cut, Copy and Paste**, also to and from your file manager, and **Duplicate**. Moving and
  copying never overwrite anything.
- **Quick View**: press Space to look at a text file or picture, and change text right there.
- **Edit in place**: open a remote file in your own editor and it's uploaded every time you save. If
  someone else changed it meanwhile, CyberTux shows both versions and lets you choose. Your changes
  survive a crash.
- **Open Terminal Here**, in a folder on your computer or on an SFTP server.
- **Search** in all subfolders (`*` and `?` work too), and calculate the size of a folder.
- **Share a file from cloud storage** with a link that works for an hour, a day or a week.
- Rename, delete, new folder, new file, file permissions (SFTP/FTP) for one or
  many files at once, hidden files.
- **Work as root** over SFTP with “Work as root (sudo)” in the bookmark.

<table>
  <tr>
    <th>Quick View: press Space</th>
    <th>Someone else changed your file? You choose</th>
  </tr>
  <tr>
    <td><img src="docs/screenshots/quick-view.png" alt="Quick View of a text file on the server"></td>
    <td><img src="docs/screenshots/compare.png" alt="Both versions of a file, compared line by line"></td>
  </tr>
</table>

**And also**
- **Tabs** and several windows, for several servers at once.
- **Import** your sites from FileZilla, WinSCP and Cyberduck. Servers from your `~/.ssh/config`,
  jump hosts included, work by their short name.
- Bookmarks (in folders, if you like) and history, with passwords kept safe in the system keyring (KWallet / GNOME
  Keyring on Linux, Credential Manager on Windows, Keychain on macOS), never in plain text.
- **Knows who it's talking to**: SSH host keys, SSH certificate authorities, and self-signed TLS
  certificates that are remembered by their fingerprint. You're warned when one changes.
- **Signed updates**: CyberTux only installs an update that carries the signature of its maker
  ([how that works](packaging/SIGNING.md)).
- Light and dark mode, following your system or set by hand (View → Appearance), and larger or
  smaller text.
- **Welcome to the Future**: your files in a live 3D datacenter, where every transfer is a machine
  carrying a cartridge from your rack to the server's. With real numbers, and graphs of what you
  transferred ([more about it](docs/GUIDE.md#welcome-to-the-future)).
- **Themes**: Classic, or **Ocean**, a completely different layout with your computer on one shore
  and the server on the other (View → Appearance → Themes).

<p align="center"><img src="docs/screenshots/ocean.png" width="800" alt="The Ocean theme: files travel from your computer to the server"></p>

## Coming from Cyberduck?

You'll find everything in the same menus, with the same names:

| You're looking for | It's here |
|---|---|
| Open Connection, Quick Connect, bookmarks, history | in the same places |
| Synchronize (Upload / Download / Mirror) | **File → Synchronize…** |
| Duplicate, New Folder, New File, Info | **File** menu, same shortcuts |
| Pre-signed links | **Edit → Copy URL** |
| Stop, Resume, Reload, Clean Up, connections, bandwidth | the **Transfers** window (Ctrl+T) |
| Folder size | **File → Info** (Alt+Enter), then **Calculate** |
| Filter and search in subfolders | the search field (Ctrl+F); press Enter to include subfolders |
| Retry failed connections | **Edit → Preferences… → Connection** |

New here: **View → Show Local Files (Two Panes)**, **Quick View** (Space), and **Then keep the server
up to date** and **Repeat** in Synchronize. Not here yet: see [Known limitations](#known-limitations).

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

</details>

<details>
<summary><b>Where settings are stored</b></summary>

| | Linux | Windows | macOS |
|---|---|---|---|
| Bookmarks, history, settings, accepted SSH host keys | `~/.config/cybertux/` | `%APPDATA%\cybertux\cybertux\config\` | `~/Library/Application Support/io.cybertux.cybertux/` |
| Passwords | system keyring (service `cybertux`) | Windows Credential Manager (`cybertux`) | Keychain (`cybertux`) |
| Files opened with Edit | `~/.cache/cybertux/edit/` | `%LOCALAPPDATA%\cybertux\cybertux\cache\edit\` | `~/Library/Caches/io.cybertux.cybertux/edit/` |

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

**macOS**: `cargo build --release && packaging/macos/build-app.sh target/release/cybertux` makes
`dist/CyberTux.app` and the disk image.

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

## License

CyberTux is free software, released under the [GNU General Public License v3.0 or later](LICENSE).
© 2026 Triwar Design.

CyberTux is written from scratch and contains no Cyberduck code. It is not affiliated with or
endorsed by iterate GmbH, the makers of Cyberduck. The Ocean theme uses the font Fira Sans
([SIL Open Font License](assets/fonts/OFL.txt)).

---

<p align="center">
  <a href="https://www.opensourcealternatives.to"><img src="https://www.opensourcealternatives.to/badge-osa.svg" alt="As seen on Open Source Alternatives"></a>
</p>
