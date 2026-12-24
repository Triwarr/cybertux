//! Opening a terminal: in a folder on this computer, or on a server, logged in with `ssh`.

use super::*;
use std::path::Path;
use std::process::Command;

/// A word for the shell on the server.
fn quoted(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// What `ssh` is started with, to get a shell in this folder.
fn ssh_args(bm: &Bookmark, dir: &str) -> Result<Vec<String>, String> {
    let host = bm.host.trim();
    let user = bm.username.trim();
    if host.starts_with('-') || user.starts_with('-') || bm.jump.trim().starts_with('-') {
        return Err("A server or username that starts with “-” can't be used here.".into());
    }
    let mut a: Vec<String> = vec!["-t".into()];
    if bm.port != 0 {
        a.extend(["-p".into(), bm.port.to_string()]);
    }
    if bm.ssh_auth == SshAuth::PrivateKey && !bm.key_path.trim().is_empty() {
        a.extend(["-i".into(), crate::sftp::expand_tilde(bm.key_path.trim())]);
    }
    if !bm.jump.trim().is_empty() {
        a.extend(["-J".into(), bm.jump.split_whitespace().collect()]);
    }
    a.push(if user.is_empty() { host.to_string() } else { format!("{user}@{host}") });
    // Also when the folder can't be opened with this account.
    a.push(format!("cd {} ; exec \"${{SHELL:-/bin/sh}}\" -l", quoted(dir)));
    Ok(a)
}

/// Run a command in a terminal, and leave the window open when it went wrong.
#[cfg(not(any(windows, target_os = "macos")))]
mod system {
    use super::*;

    const KEEP: &str = r#""$@"; s=$?; [ $s = 0 ] || { printf '\nThis ended with an error (%s). Press Enter to close the window. ' "$s"; read -r _; }"#;

    /// Terminals, and what goes in front of a command.
    const TERMINALS: [(&str, &[&str]); 20] = [
        ("xdg-terminal-exec", &[]),
        ("konsole", &["-e"]),
        ("gnome-terminal", &["--"]),
        ("ptyxis", &["--"]),
        ("kgx", &["--"]),
        ("xfce4-terminal", &["-x"]),
        ("mate-terminal", &["-x"]),
        ("cosmic-term", &["-e"]),
        ("tilix", &["-x"]),
        ("terminator", &["-x"]),
        ("x-terminal-emulator", &["-e"]),
        ("ghostty", &["-e"]),
        ("kitty", &[]),
        ("alacritty", &["-e"]),
        ("wezterm", &["start", "--"]),
        ("foot", &[]),
        ("qterminal", &["-e"]),
        ("urxvt", &["-e"]),
        ("st", &["-e"]),
        ("xterm", &["-e"]),
    ];

    fn on_path(name: &str) -> bool {
        let path = std::env::var_os("PATH").unwrap_or_default();
        name.contains('/') && Path::new(name).is_file() || std::env::split_paths(&path).any(|d| d.join(name).is_file())
    }

    /// The user's terminal, or one that belongs to this desktop.
    fn find() -> Option<(String, &'static [&'static str])> {
        let how = |name: &str| TERMINALS.iter().find(|t| Path::new(name).file_name().is_some_and(|f| f == t.0)).map_or(&["-e"][..], |t| t.1);
        if let Some(t) = std::env::var("TERMINAL").ok().filter(|t| !t.is_empty() && on_path(t)) {
            let h = how(&t);
            return Some((t, h));
        }
        let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default().to_lowercase();
        let own = [("kde", "konsole"), ("gnome", "ptyxis"), ("gnome", "kgx"), ("gnome", "gnome-terminal"), ("cinnamon", "gnome-terminal"), ("xfce", "xfce4-terminal"), ("mate", "mate-terminal"), ("cosmic", "cosmic-term"), ("lxqt", "qterminal")];
        let first = own.iter().filter(|(d, _)| desktop.contains(d)).map(|(_, t)| *t);
        first.chain(TERMINALS.iter().map(|t| t.0)).find(|t| on_path(t)).map(|t| (t.to_string(), how(t)))
    }

    pub fn run(dir: Option<&Path>, command: &[String]) -> Result<(), String> {
        let (name, how) = find().ok_or("No terminal program was found on this computer.")?;
        let mut c = Command::new(&name);
        if !command.is_empty() {
            c.args(how).args(["/bin/sh", "-c", KEEP, "sh"]).args(command);
        }
        if let Some(d) = dir {
            c.current_dir(d);
        }
        let mut child = c.stdin(std::process::Stdio::null()).spawn().map_err(|e| format!("Could not start {name}: {e}"))?;
        std::thread::spawn(move || child.wait());
        Ok(())
    }
}

#[cfg(windows)]
mod system {
    use super::*;
    use std::os::windows::process::CommandExt;

    const NEW_CONSOLE: u32 = 0x10;

    pub fn run(dir: Option<&Path>, command: &[String]) -> Result<(), String> {
        let (program, args) = match command {
            [p, args @ ..] => (p.as_str(), args),
            [] => ("powershell.exe", &[][..]),
        };
        let mut c = Command::new(program);
        c.args(args).creation_flags(NEW_CONSOLE);
        if let Some(d) = dir {
            c.current_dir(d);
        }
        match c.spawn() {
            Ok(_) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && program.starts_with("ssh") => {
                Err("Windows' SSH program isn't installed. You can add it in Settings > System > Optional features: “OpenSSH Client”.".into())
            }
            Err(e) => Err(format!("Could not start {program}: {e}")),
        }
    }
}

#[cfg(target_os = "macos")]
mod system {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    pub fn run(dir: Option<&Path>, command: &[String]) -> Result<(), String> {
        let what = match dir.filter(|_| command.is_empty()) {
            Some(d) => d.to_path_buf(),
            None => {
                // Terminal runs files with this ending. It's gone as soon as it has started.
                let f = store::cache_dir().join(format!("{}.command", Uuid::new_v4()));
                let line: Vec<String> = command.iter().map(|c| quoted(c)).collect();
                let cd = dir.map(|d| format!("cd {}\n", quoted(&d.to_string_lossy()))).unwrap_or_default();
                let text = format!("#!/bin/sh\nrm -f -- \"$0\"\nclear\n{cd}exec {}\n", line.join(" "));
                let made = std::fs::write(&f, text).and_then(|_| std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o700)));
                made.map_err(|e| format!("Could not start Terminal: {e}"))?;
                f
            }
        };
        let out = Command::new("/usr/bin/open").args(["-a", "Terminal"]).arg(what).output().map_err(|e| e.to_string())?;
        if out.status.success() { Ok(()) } else { Err("Could not start Terminal.".into()) }
    }
}

/// Run something in a terminal (nothing: just a shell).
pub(super) fn run_in_terminal(dir: Option<&Path>, command: &[String]) -> Result<(), String> {
    system::run(dir, command)
}

impl CyberTuxApp {
    /// A terminal on the server, in this folder.
    pub(super) fn terminal(&mut self, dir: &str) {
        let Some(s) = self.session.as_ref().filter(|s| s.bm.protocol == Protocol::Sftp) else { return };
        let done = ssh_args(&s.bm, dir).and_then(|a| {
            let mut all = vec![if cfg!(windows) { "ssh.exe".to_string() } else { "ssh".into() }];
            all.extend(a);
            run_in_terminal(None, &all)
        });
        match done {
            Ok(()) => self.say(format!("Terminal opened on {}. It logs in by itself, so it may ask for the password again.", s.bm.host.trim())),
            Err(e) => self.error = Some((e, false)),
        }
    }

    pub(super) fn local_terminal(&mut self, dir: &Path) {
        if let Err(e) = run_in_terminal(Some(dir), &[]) {
            self.error = Some((e, false));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ssh_commands() {
        let bm = Bookmark { protocol: Protocol::Sftp, host: " web.example ".into(), username: "sam".into(), port: 2222, jump: "gate.example, second".into(), ..Default::default() };
        let a = ssh_args(&bm, "/srv/it's here").unwrap();
        assert_eq!(a[..6], ["-t", "-p", "2222", "-J", "gate.example,second", "sam@web.example"].map(String::from));
        assert_eq!(a[6], "cd '/srv/it'\\''s here' ; exec \"${SHELL:-/bin/sh}\" -l");
        assert!(ssh_args(&Bookmark { host: "-oProxyCommand=x".into(), username: String::new(), ..bm }, "/").is_err());
    }
}
