# CyberTux user guide

For CyberTux 0.10. On a Mac, use ⌘ where this guide says Ctrl.

- [Connect to a server](#connect-to-a-server)
- [Bookmarks](#bookmarks)
- [Find your way around](#find-your-way-around)
- [Upload and download](#upload-and-download)
- [When a file exists already](#when-a-file-exists-already)
- [Several servers](#several-servers)
- [Edit files](#edit-files)
- [Synchronize folders](#synchronize-folders)
- [Permissions, and working as root](#permissions-and-working-as-root)
- [Make it look the way you like](#make-it-look-the-way-you-like)
- [Welcome to the Future](#welcome-to-the-future)
- [Updates](#updates)
- [When something doesn't work](#when-something-doesnt-work)

## Connect to a server

**With a window:** click **Open Connection** (Ctrl+O), choose the protocol, and fill in the server,
username and password. Or paste an address into the **URL** field, such as
`sftp://me@myserver.com/folder`.

**Quickly:** type an address in **Quick Connect** and press Enter. The arrow next to it lists your
bookmarks, recent connections and the servers in your `~/.ssh/config`.

**With a key:** for SFTP you can use a password, a private key, or your SSH agent. *Automatic*
tries what `~/.ssh/config` says, then your agent and your usual keys, and asks for a password last.

**Through another server:** set a **jump host** in the bookmark, or use `ProxyJump` or
`ProxyCommand` in `~/.ssh/config`.

**S3 and other cloud storage:** the access key is the username, the secret key is the password. Fill
in the name of the bucket as the path to go straight there.

The first time you connect with SFTP, CyberTux shows the server's fingerprint. Accept it only if you
trust the server. If it's different another time, CyberTux warns you and shows both: the server may have
been reinstalled, but it can also be someone who is intercepting your connection. Ask the
administrator, and only then tick the box and choose **Replace key and connect**. If your organisation signs its
servers' keys, put its `@cert-authority` line in `~/.ssh/known_hosts` and there's nothing to accept.

With FTPS and WebDAV, a server can have a certificate that no well-known authority vouches for, for
example one it made itself. CyberTux shows its SHA-256 fingerprint once. Compare it with what the
administrator says, and choose **Trust and connect**. From then on only that certificate is accepted.
When it changes, you see both. When it has expired, CyberTux tells you and asks whether you still want
to use it. In the bookmark you can make CyberTux forget it.

Passwords are only saved if you tick **Save in system keyring**. They go to the keyring of your
system, never into a file.

## Bookmarks

- **Bookmark → New Bookmark** (Ctrl+Shift+B) keeps the connection and folder you have open.
- Double-click a bookmark to connect.
- Right-click a bookmark to edit it, copy it, or move it to a **folder**.
- **Bookmark → Import From Other Programs…** takes over your sites from FileZilla, WinSCP and
  Cyberduck, and from `~/.ssh/config`. You choose which ones first.

## Find your way around

- Double-click a folder to open it. **Backspace** goes up one folder.
- Type a folder in the **path bar** and press Enter, or click the arrow for the folders above it.
- Start typing a name to jump to it.
- **Search** (Ctrl+F) filters the folder. Press Enter to search all folders below it too. `*` and
  `?` stand for any characters.
- **View → Show Hidden Files** (Ctrl+H) shows names that start with a dot.
- **View → Show Local Files** puts your own files next to the server's.

## Upload and download

- **Upload:** drag files or folders into the window, or click **Upload**.
- **Download:** select files and click **Download**. They go to your download folder, which you can
  change in Preferences. **Download To…** (File menu) asks where.
- **Drag files out** of CyberTux to your desktop or another program.
- With two panes, drag from one side to the other, or double-click a file on your side to upload it.

The **Transfers** window (Ctrl+T) shows what's going on. You can stop and resume there, limit the
speed, and set how many transfers run at once. A file that was interrupted goes on where it stopped,
also after a restart. (Uploads over WebDAV and to cloud storage start that file over.)

## When a file exists already

CyberTux asks, and shows the size and date of both files:

- **Replace** uses the new one.
- **Keep Both** gives the new one another name.
- **Skip** leaves things as they are.
- **Stop** ends the transfer.

You can use your answer for all files that follow. Prefer something else as a rule? See
**Preferences → Transfers**.

## Several servers

Connect to another server and it opens in a **tab**. Ctrl+Tab goes to the next tab, Ctrl+W closes
one. Ctrl+N opens a second window.

To copy from one server to another, drag files onto the other tab and drop them in a folder, or use
Copy here and Paste there. With **Shift**, or Cut instead of Copy, they're moved. The originals are
only deleted when everything has arrived.

## Edit files

**A quick look:** select a file and press **Space**. Text and pictures open inside CyberTux, from the
server or from your computer. You can change text there and save it with Ctrl+S; Ctrl+F finds
something. Space or Esc closes it. Text over 1 MB, or that isn't UTF-8, can only be read.

**With your own editor:** select a file and click **Edit**. It opens in your editor, and every time you save it, it's uploaded.
At the bottom you see which files are being edited, and you can stop there.

Choose your own editor in **Preferences → General**: a program, or a command such as
`code --new-window`.

**Somebody else changed it too?** Then CyberTux doesn't upload your version, but asks:

- **Compare** shows both, line by line.
- **Overwrite** puts your version there.
- **Save as Copy** uploads yours with another name. You go on editing that one.
- **Reload** gets the version of the server. Yours is lost.

Press Esc to decide later: click **Editing** at the bottom. CyberTux goes by the size, date and, where
the server has one, the version mark (ETag). A change that leaves all of those the same can't be seen.

**After a crash**, or when you quit before everything was uploaded, CyberTux offers the files you were
editing the next time it starts: **Resume Editing**, **Upload** or **Discard**. Copies are kept for 14 days.

## Synchronize folders

**File → Synchronize…** compares a folder on your computer with one on the server.

- **Upload** makes the server the same as your computer, **Download** the other way around, and
  **Mirror** copies the newest version in both directions.
- You always get a list of what will change first. Untick what you don't want, or turn a change
  around.
- Nothing is deleted unless you tick that. The button then says how many files will be deleted.
- **Keep them in a trash folder on the server**: deleted files are moved to `.cybertux-trash`, next to
  the folder you synchronize, in a folder with the date. CyberTux never empties it: that's up to you.
  (If nothing can be made there, it's inside the folder itself.)
- **Then keep the server up to date** goes on uploading every file you save, until you stop it.

**Again and again:** choose how often under **Repeat**, compare, and start it. **Window → Scheduled
Synchronizations** shows when each one is next and how the last one went.

- **Show me the changes first** waits for you: click **Review** at the bottom of the window. Without it,
  changes are made by themselves, but never when a large part would be deleted.
- **Preview** shows what would change now, and changes nothing.
- They run while CyberTux is open. One that was missed runs at the next start. The password has to be
  saved in the system keyring, unless you've connected since the start.
- Without the window, for example from cron: `cybertux --sync` does what's due, `--sync --all` everything,
  and `--sync --dry-run` only tells what would change.

## Permissions, and working as root

Select one or more files and press **Alt+Enter**. Under **Permissions** you change who can read, write
and run them, for folders also of everything inside.

To change files that belong to the system, tick **Work as root (sudo)** in the bookmark of an SFTP
server. You need to be allowed to use `sudo` there. Be careful: you can also break things.

**Open Terminal Here** (File menu) opens a terminal in the folder you're in, on your computer or on
the server.

## Make it look the way you like

- **View → Appearance** switches between light and dark.
- **View → Appearance → Themes** has *Classic*, and *Ocean*: a different layout with your computer on
  one shore and the server on the other. Click what you want to take, and click or drag it across.
  Ctrl+Z puts back what you deleted or moved.
- **View → Text Size** makes everything larger or smaller (Ctrl and +, − or 0).

## Welcome to the Future

![Three machines carry files through the hall, between the lists and graphs](screenshots/datacenter.webp)

**View → Welcome to the Future** puts your files in a live 3D datacenter. Your computer is on the
left, the server on the right. Each rack is a folder and each cartridge a file. If there are more than
fit, it says *many more*; the lists on the glass always have all of them.

- **Send something:** drag it from one list to the other, or onto a rack. A machine takes it there.
- **Look at a folder:** click its rack to fly there. Click again to open it.
- **Look around:** the wheel zooms, dragging the floor moves, dragging with the right button turns.
  Double-click the floor to see the whole hall. Leave the mouse alone and the hall sways slowly.
- **See how a transfer is doing:** click its machine. *Queue* then shows the details, with Stop and
  Try Again.
- **Colours:** ice blue is moving, green has arrived, amber waits for your answer, orange stopped.
- **Graphs** appear at the left when there's enough to show. Click a part to light up those files. The
  pin keeps a graph, the arrow shows another one. They're about the files you transferred with this
  computer. *Bookmark → History → Clear History* deletes that list.
- **Not smooth, or not beautiful enough?** Open **Hall** at the top and move the slider: from *Still*, a
  picture in which only the light moves, to *Ultra*. *Less motion* keeps the camera still.

To go back, choose **View → Leave the Datacenter**.

## Updates

CyberTux tells you when there's a new version, and only downloads it when you say so. **Help →
Download Latest Version…** looks right away, and so does `cybertux --update` in a terminal. **What's
New** shows what changed.

Every update is signed by the maker of CyberTux. If the signature is missing or isn't right, CyberTux
says so and keeps the version you have.

## When something doesn't work

- **It can't connect.** The message says what to check: the name of the server, the port, or your
  password.
- **A transfer stopped.** Open Transfers, select it and choose Resume.
- **Strange dates on an FTP server.** Set the **Timezone** in the bookmark.
- **Something else.** Start CyberTux from a terminal with `CYBERTUX_DEBUG=1` to see what it does,
  and [report it](https://github.com/Triwarr/cybertux/issues). Leave out passwords and names of
  servers you'd rather keep to yourself.
