# Changelog

## 0.10.3 (30 December 2026)

- **When a host key or certificate can't be saved, CyberTux doesn't connect** and shows why. Before, it connected
  anyway and the old key could stay trusted.
- The box you tick to confirm a changed key or certificate is empty again for every new warning.
- If you accepted a certificate because the clock of your computer was wrong, you still hear about it when that
  certificate expires. If you accepted a certificate with wrong dates in 0.10.2, you're asked once more.
- A build without the 3D datacenter no longer switches it off for the full version.

## 0.10.2 (30 December 2026)

Safer when something about a server is wrong:

- **A changed host key or certificate**: Cancel is now the main button, and Enter presses it. To go on, you
  first have to tick that you checked the new one. You see the old fingerprint next to the new one.
- After you replace a host key, the old one is no longer accepted, also when `~/.ssh/known_hosts` still has it.
- **A certificate you trusted that has expired** is no longer accepted silently. CyberTux tells since when, and
  asks once whether you want to keep using it.
- The first question about an unknown certificate also tells when it's out of date.
- **New bookmarks don't save your password** unless you tick the box. Bookmarks you already have stay as they are.

Also:

- Building the package on CachyOS and Arch no longer fails when LTO is on in `makepkg.conf`.
- The 3D datacenter is now an optional part of the program: `cargo build --release --no-default-features` builds
  CyberTux without it. It's also tested by itself.
- An FTPS error no longer mentions an option that doesn't exist anymore.

## 0.10.1 (24 December 2026)

- **Signed updates.** From this version on, CyberTux only installs an update that's signed with the key
  of its maker. A download that was changed or replaced on the way is refused, even when its checksum
  was changed along with it. How to check a download yourself is in
  [SIGNING.md](https://github.com/Triwarr/cybertux/blob/main/packaging/SIGNING.md).

## 0.10.0 (24 December 2026)

**Your work is safer**
- **Editing never overwrites someone else's change.** Before CyberTux uploads a file you edited, it
  checks whether the one on the server is still the version you opened, also when the upload has to be
  tried again. If it isn't, you choose: **Compare** both versions line by line, **Overwrite**, **Save as
  Copy** or **Reload**.
- **Edited files survive a crash.** The next time you start CyberTux, it offers to resume editing,
  upload your changes, or discard them.
- **Certificates that nobody vouches for** (FTPS and WebDAV) are shown to you once, with their SHA-256
  fingerprint. CyberTux remembers the one you trust and warns you when it changes. This replaces the
  old setting “Accept untrusted certificates”, so a server that used it asks you once.
- **SSH certificate authorities**: `@cert-authority` lines in `known_hosts` are used, so servers with a
  signed host key are trusted without a question.
- Bookmarks, settings and trusted servers can't get lost anymore by a power cut or a disk error while
  they're saved.

**Quick View** (Space)
- Look at a text file or picture without opening another program, on the server or on your computer.
  Text can be changed right there: Ctrl+S saves it, on the server too.

**Synchronize by itself**
- **Repeat**: every 15 minutes, hour, day or week. CyberTux shows you the changes first, or makes them
  by itself. When much would be deleted, it always asks. **Window → Scheduled Synchronizations** lists
  them all, with a preview that changes nothing. In a terminal, `cybertux --sync` does what's due.
- **A trash folder on the server** for files that a synchronization deletes.

**Easier on the eyes**
- Each of the two panes says whose files it shows, and has its own count.
- Sizes stand on the right of their column, so they're easy to compare.
- The Quick Connect field shows what to type.

**Under the hood**
- Updates can be signed. CyberTux then refuses any update without the right signature.

## 0.9.0 (24 December 2026)

**Welcome to the Future** (View → Welcome to the Future)
- CyberTux in a live 3D datacenter that still runs, years after everyone left. On the left are the
  folders on your computer, on the right those of the server, and every cartridge in the racks is
  one of your files.
- **Every transfer is a machine**: a picker takes the cartridge out of its rack, a carrier drives it
  through the gate, and another picker puts it away. How far it is, is how far your file is. Orange
  means it stopped, amber that it waits for your answer.
- **Everything still works**: the lists, menus and shortcuts you know are there on panes of glass.
  Click a rack to fly to it, click again to open it, or drag files onto a rack.
- **Only real numbers**: speed second by second, the queue, the time left and what happened. What
  isn't known isn't shown.
- **Graphs that appear by themselves** once you've transferred some files: kinds, sizes, records,
  the busiest hour, and names that belong together. Click a part and those files light up. The list
  behind it stays on your computer and goes with *Clear History*.
- **Zoom** with the wheel, drag to move, drag with the right button to turn. Double-click the floor
  to see everything again.
- **From a still picture to everything on**: CyberTux measures what your computer can do and
  chooses a level of detail. The *Hall* menu has a slider, and a switch for less motion.

**Also new**
- A [user guide](https://github.com/Triwarr/cybertux/blob/main/docs/GUIDE.md).

## 0.8.0 (24 December 2026)

**Never overwrite by accident**
- When a file exists already, CyberTux asks what to do and shows the size and date of both. Choose
  Replace, Keep Both or Skip, for one file or for all of them.

**Several servers in one window**
- **Tabs**: connect to a second server and it opens next to the first. Ctrl+Tab goes to the next one.
- **Copy straight from one server to another**: drag files onto the other tab, or use Copy or Cut
  here and Paste there.

**Drag files out**
- Drag files and folders from CyberTux to your desktop, your file manager or another program.

**Bring your sites along**
- **Bookmark → Import From Other Programs…** takes over your sites from FileZilla, WinSCP and Cyberduck.
- CyberTux uses your `~/.ssh/config`: type the short name of a server and it knows the rest. Jump
  hosts and proxy commands work too.
- Bookmarks can be sorted into folders.

**For the daily work**
- **Your own editor**: choose the program for Edit in Preferences.
- **Open Terminal Here**, for a folder on your computer or on an SFTP server.
- **Work as root**: with “Work as root (sudo)” in an SFTP bookmark you can change files that belong to the
  system.
- Permissions and Info for several files at once, and for everything inside a folder.
- Transfers that weren't finished are still there after a restart, ready to go on.
- Type a folder in the path bar to go there. There's a Download button in the toolbar, and what
  doesn't fit in a small window is under More.
- **Text Size** makes everything larger or smaller (View menu, or Ctrl and + or −).
- When you synchronize with deletions, the button says how many files will be deleted.

**A new theme: Ocean** (View → Appearance → Themes)
- A completely different layout, with your computer on one shore and the server on the other.
  Pick up files, carry them across and see them travel. Classic stays the default.

**Fixed**
- Errors when connecting say what to check, in plain words.
- “Save in system keyring” is no longer ticked by itself.
- Pasting files copied in PCManFM works.
- The list of local files notices changes made by other programs.
- Opening a file for editing twice no longer makes a second copy.

## 0.7.0 (23 December 2026)

**CyberTux for Mac.** Everything that works on Linux and Windows works there too, and it feels at
home:
- One app for Macs with an Apple and with an Intel processor.
- Mac shortcuts (⌘N, ⌘⌫, ⌘[, ⇧⌘., ⌘Q…), and Control-click is a right click.
- Passwords are kept in your Keychain, deleted files go to the Trash, and files can be dragged
  and pasted from Finder.
- It can open `sftp://`, `ftp://` and `ftps://` links from other programs.
- Names with accents from Finder get their usual spelling on the server, and `.DS_Store` files stay
  on your Mac.
- The Mac stays awake while files are being transferred, also when CyberTux is in the background.
- It updates itself, like the others.

**On every system**
- **What's New** on the update screen shows what changed, right inside CyberTux. You'll also find
  it under Help.

## 0.6.1 (22 December 2026)

- CyberTux tells you when there's a newer version, and can download and install it for you. It
  checks when it starts (you can turn that off in Preferences → Update) and never downloads
  anything without asking.
- **Help → Download Latest Version…** does it whenever you like, and so does `cybertux --update`.

## 0.6.0 (22 December 2026)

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

## 0.5.0 (21 December 2026)

- **Windows version**, as an installer and as a portable zip. Passwords are kept in Windows
  Credential Manager. SSH agent login works with the Windows OpenSSH agent and with Pageant.
  Drag files in from Explorer.
- **Portable Linux AppImage** that runs on most distributions without installing.
- **Dark mode**: View → Appearance → Same as system / Light / Dark.
- **Portable mode**: a `portable.txt` file next to the program keeps settings in a `data` folder beside it.
- Downloads now always get a safe local file name: names Windows can't store (`:`, `?`, `*`, …)
  are adjusted, and a server can never make a download land outside the chosen folder.
- `--version` command-line option.
- Now licensed under the GNU GPL v3 or later.

## 0.4.2 (21 December 2026)

- The first version: a file transfer client for Linux with SFTP, FTP, FTPS, WebDAV, S3, Azure,
  Google Cloud Storage and Backblaze B2.
