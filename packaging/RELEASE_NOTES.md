## Downloads

| | File |
|---|---|
| 🐧 Linux, any distro (no install needed) | **CyberTux-x86_64.AppImage**: make it executable and double-click |
| 🐧 Linux, plain files | CyberTux-linux-x86_64.tar.gz: unpack, run `./cybertux` or `./install.sh` |
| 🪟 Windows installer | **CyberTux-Setup.exe** |
| 🪟 Windows portable | CyberTux-Windows-Portable.zip: unzip and run `CyberTux.exe` |

Windows may show "Windows protected your PC" the first time, because the program isn't signed
with a paid certificate: click **More info → Run anyway**.

## What's new in 0.5.0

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
