## Downloads

| | File |
|---|---|
| 🐧 Linux, any distro (no install needed) | **CyberTux-x86_64.AppImage**: make it executable and double-click |
| 🐧 Linux, plain files | CyberTux-linux-x86_64.tar.gz: unpack, run `./cybertux` or `./install.sh` |
| 🪟 Windows installer | **CyberTux-Setup.exe** |
| 🪟 Windows portable | CyberTux-Windows-Portable.zip: unzip and run `CyberTux.exe` |

Windows may show "Windows protected your PC" the first time, because the program isn't signed
with a paid certificate: click **More info → Run anyway**.

## What's new in 0.6.1

- CyberTux tells you when there's a newer version, and can download and install it for you. It
  checks when it starts (you can turn that off in Preferences → Update) and never downloads
  anything without asking.
- **Help → Download Latest Version…** does it whenever you like, and so does `cybertux --update`.

**Do you have 0.6.0 or older?** Download this version once by hand; after that it goes by itself.

## What was new in 0.6.0

**Synchronize folders** (File → Synchronize…)
- Upload, Download or Mirror, with a list of every change before anything happens. Untick what
  you don't want, or turn a change around.
- "Then keep the server up to date" uploads every file you save, for as long as CyberTux is open.

**Two panes** (View → Show Local Files)
- Your own files next to the server's, with drag & drop both ways. Off by default.

**Transfers**
- They really continue now: after Stop, a lost connection or a restart, a file goes on where it
  stopped. (Uploads over WebDAV and to cloud storage start that file over.)
- A lost connection is retried by itself, and the server reconnects while you browse.
- Uploads get a temporary name until they're complete, so there's never half a file on the server
  and the old version stays until the new one is there.
- Files keep their modification date where the server allows it.
- Speed limits, and one file that can't be transferred no longer stops the rest of the folder.

**Files**
- Copy, Paste and Duplicate on the server, without downloading where the server can do it.
- Search in all subfolders, and calculate the size of a folder.
- Links to files in cloud storage that work for an hour, a day or a week.
- New File, Download As, and several windows (File → New Browser).

**Easier to use**
- Menus, names and shortcuts now match Cyberduck's. Move through the list with the arrow keys,
  or type a name to jump to it.
- Column widths can be dragged and are remembered.

**Fixed**
- Copying and pasting between CyberTux and other programs didn't work at all, so you couldn't
  paste a password or use "Copy URL". It does now.
- File names in Chinese, Japanese, Korean, Arabic, Hebrew, Thai and more are shown properly.
- Files you were editing weren't uploaded while CyberTux was in the background. Closing it now
  warns about changes that aren't on the server yet.
- On Windows, editing a script could run it instead of opening it in an editor.
- FTPS servers that insist on reusing the TLS session (such as ProFTPD) refused transfers after
  the first connection.
- Stopping an upload to cloud storage left invisible pieces behind, which cost storage.
- Host keys are judged the same way as `ssh` does.
- Error messages are much clearer.
- With "Keep both", files with the same name that were transferred at the same moment could
  overwrite each other.
