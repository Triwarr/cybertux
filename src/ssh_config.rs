//! What `ssh` would do for a server: reads ~/.ssh/config (and the one of the system), the way
//! `ssh` does. Nothing is ever written there.

use std::path::{Path, PathBuf};

/// The settings for one server. Empty or None: not mentioned.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HostConfig {
    pub host_name: Option<String>,
    pub user: Option<String>,
    pub port: Option<u16>,
    pub identity_files: Vec<String>,
    pub certificate_files: Vec<String>,
    pub identity_agent: Option<String>,
    pub identities_only: bool,
    pub host_key_alias: Option<String>,
    pub proxy_jump: Option<String>,
    pub proxy_command: Option<String>,
}

impl HostConfig {
    #[cfg(test)]
    fn is_empty(&self) -> bool {
        *self == HostConfig::default()
    }
}

fn ssh_dir() -> PathBuf {
    crate::store::dirs_home().join(".ssh")
}

fn files() -> [(PathBuf, PathBuf); 2] {
    let system = match std::env::var_os("ProgramData").filter(|_| cfg!(windows)) {
        Some(p) => PathBuf::from(p).join("ssh"),
        None => "/etc/ssh".into(),
    };
    [(ssh_dir().join("config"), ssh_dir()), (system.join("ssh_config"), system)]
}

/// One line: the keyword in lower case, and its arguments.
fn split(line: &str) -> Option<(String, Vec<String>)> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let at = line.find(|c: char| c.is_whitespace() || c == '=')?;
    let (key, rest) = line.split_at(at);
    let rest = rest.trim_start();
    let rest = rest.strip_prefix('=').unwrap_or(rest).trim();
    let mut args = Vec::new();
    let (mut now, mut quoted, mut some) = (String::new(), false, false);
    for c in rest.chars() {
        match c {
            '"' => (quoted, some) = (!quoted, true),
            '#' if !quoted && now.is_empty() && !some => break,
            c if c.is_whitespace() && !quoted => {
                if some || !now.is_empty() {
                    args.push(std::mem::take(&mut now));
                }
                some = false;
            }
            c => now.push(c),
        }
    }
    if some || !now.is_empty() {
        args.push(now);
    }
    Some((key.to_lowercase(), args))
}

/// Does a list of patterns fit? `!` excludes, whatever else fits.
fn fits(patterns: &[String], name: &str) -> bool {
    let name = name.to_lowercase();
    let mut yes = false;
    for p in patterns.iter().flat_map(|p| p.split(',')).map(str::to_lowercase) {
        match p.strip_prefix('!') {
            Some(not) if crate::known_hosts::glob(not.as_bytes(), name.as_bytes()) => return false,
            Some(_) => {}
            None => yes |= crate::known_hosts::glob(p.as_bytes(), name.as_bytes()),
        }
    }
    yes
}

/// Files that fit the pattern of an Include, in order. Only the last parts can have wildcards.
fn included(pattern: &str, base: &Path) -> Vec<PathBuf> {
    let p = PathBuf::from(crate::sftp::expand_tilde(pattern));
    let p = if p.is_absolute() { p } else { base.join(p) };
    let mut found: Vec<PathBuf> = vec![PathBuf::new()];
    for part in p.components() {
        let name = part.as_os_str().to_string_lossy().into_owned();
        if !name.contains(['*', '?']) {
            found.iter_mut().for_each(|f| f.push(part));
            continue;
        }
        let inside = |dir: PathBuf| {
            let list = std::fs::read_dir(&dir).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned());
            let mut v: Vec<String> = list.filter(|n| !n.starts_with('.') && crate::known_hosts::glob(name.as_bytes(), n.as_bytes())).collect();
            v.sort();
            v.into_iter().map(move |n| dir.join(n))
        };
        found = found.into_iter().flat_map(inside).collect();
    }
    found.retain(|f| f.is_file());
    found
}

struct Reader<'a> {
    /// The name as the user gave it, and the user name if there is one already.
    host: &'a str,
    user: &'a str,
    out: HostConfig,
}

impl Reader<'_> {
    fn read(&mut self, file: &Path, base: &Path, depth: usize) {
        let Ok(text) = std::fs::read(file) else { return };
        self.text(&String::from_utf8_lossy(&text), base, depth);
    }

    fn text(&mut self, text: &str, base: &Path, depth: usize) {
        let mut on = true;
        for (key, args) in text.lines().filter_map(split) {
            match key.as_str() {
                "host" => on = fits(&args, self.host),
                "match" => on = self.matches(&args),
                "include" if on && depth < 16 => {
                    for f in args.iter().flat_map(|a| included(a, base)) {
                        self.read(&f, base, depth + 1);
                    }
                }
                _ if on => self.set(&key, args),
                _ => {}
            }
        }
    }

    /// `Match host …`, `originalhost`, `user`, `all`. Others (`exec`) need things that only
    /// `ssh` itself can do: then the block isn't used.
    fn matches(&self, args: &[String]) -> bool {
        let mut a = args.iter();
        let mut any = false;
        while let Some(what) = a.next() {
            let (not, what) = match what.strip_prefix('!') {
                Some(w) => (true, w),
                None => (false, what.as_str()),
            };
            let ok = match what.to_lowercase().as_str() {
                "all" => true,
                "host" => a.next().is_some_and(|p| fits(std::slice::from_ref(p), self.out.host_name.as_deref().unwrap_or(self.host))),
                "originalhost" => a.next().is_some_and(|p| fits(std::slice::from_ref(p), self.host)),
                "user" => a.next().is_some_and(|p| fits(std::slice::from_ref(p), self.out.user.as_deref().unwrap_or(self.user))),
                _ => return false,
            };
            if ok == not {
                return false;
            }
            any = true;
        }
        any
    }

    /// The first value counts, except for keys and certificates: those add up.
    fn set(&mut self, key: &str, args: Vec<String>) {
        let Some(first) = args.first().cloned() else { return };
        let all = args.join(" ");
        let o = &mut self.out;
        let once = |place: &mut Option<String>, v: String| {
            place.get_or_insert(v);
        };
        match key {
            "hostname" => once(&mut o.host_name, first),
            "user" => once(&mut o.user, first),
            "port" => o.port = o.port.or(first.parse().ok()),
            "identityfile" => o.identity_files.push(first),
            "certificatefile" => o.certificate_files.push(first),
            "identityagent" => once(&mut o.identity_agent, first),
            "identitiesonly" => o.identities_only |= first.eq_ignore_ascii_case("yes"),
            "hostkeyalias" => once(&mut o.host_key_alias, first),
            // Whichever of the two comes first.
            "proxyjump" if o.proxy_command.is_none() => once(&mut o.proxy_jump, first),
            "proxycommand" if o.proxy_jump.is_none() => once(&mut o.proxy_command, all),
            _ => {}
        }
    }
}

/// %h and the like.
fn expand(s: &str, host: &str, original: &str, port: u16, user: &str) -> String {
    let mut out = String::new();
    let mut c = s.chars();
    while let Some(x) = c.next() {
        if x != '%' {
            out.push(x);
            continue;
        }
        match c.next() {
            Some('h') => out.push_str(host),
            Some('n') => out.push_str(original),
            Some('p') => out.push_str(&port.to_string()),
            Some('r') => out.push_str(user),
            Some('d') => out.push_str(&crate::store::dirs_home().to_string_lossy()),
            Some('u') => out.push_str(&me()),
            Some('%') | None => out.push('%'),
            Some(other) => out.extend(['%', other]),
        }
    }
    out
}

/// The name of the user of this computer.
pub fn me() -> String {
    std::env::var("USER").or_else(|_| std::env::var("USERNAME")).unwrap_or_else(|_| "root".into())
}

/// Everything that's set for this server.
pub fn lookup(host: &str, user: &str) -> HostConfig {
    let mut r = Reader { host, user, out: HostConfig::default() };
    for (f, base) in files() {
        r.read(&f, &base, 0);
    }
    finish(r.out, host, user)
}

fn finish(mut o: HostConfig, host: &str, user: &str) -> HostConfig {
    let port = o.port.unwrap_or(22);
    let user = if user.is_empty() { o.user.clone().unwrap_or_else(me) } else { user.to_string() };
    o.host_name = o.host_name.map(|h| expand(&h, host, host, port, &user));
    let real = o.host_name.clone().unwrap_or_else(|| host.to_string());
    let e = |s: &String| expand(s, &real, host, port, &user);
    o.identity_files = o.identity_files.iter().map(e).collect();
    o.certificate_files = o.certificate_files.iter().map(e).collect();
    o.proxy_command = o.proxy_command.as_ref().map(e).filter(|c| !c.eq_ignore_ascii_case("none"));
    o.proxy_jump = o.proxy_jump.as_ref().map(e).filter(|c| !c.eq_ignore_ascii_case("none"));
    o.identity_agent = o.identity_agent.as_ref().map(e);
    o
}

/// The servers that have a name of their own in the user's file (no wildcards).
pub fn names() -> Vec<String> {
    fn go(file: &Path, base: &Path, depth: usize, out: &mut Vec<String>) {
        let Ok(text) = std::fs::read(file) else { return };
        for (key, args) in String::from_utf8_lossy(&text).lines().filter_map(split) {
            match key.as_str() {
                "host" => out.extend(args.into_iter().filter(|a| !a.contains(['*', '?', '!']))),
                "include" if depth < 16 => args.iter().flat_map(|a| included(a, base)).for_each(|f| go(&f, base, depth + 1, out)),
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    let (file, base) = &files()[0];
    go(file, base, 0, &mut out);
    let mut seen = std::collections::HashSet::new();
    out.retain(|n| seen.insert(n.to_lowercase()));
    out
}

/// "user@host:port", as in ProxyJump.
pub fn parse_hop(s: &str) -> Option<(String, String, Option<u16>)> {
    let s = s.trim();
    let s = s.strip_prefix("ssh://").unwrap_or(s).trim_end_matches('/');
    let (user, rest) = s.rsplit_once('@').unwrap_or(("", s));
    let (host, port) = match rest.strip_prefix('[').and_then(|r| r.split_once(']')) {
        Some((h, p)) => (h, p.strip_prefix(':')),
        None if rest.matches(':').count() > 1 => (rest, None),
        None => rest.split_once(':').map_or((rest, None), |(h, p)| (h, Some(p))),
    };
    let port = match port {
        Some(p) => Some(p.parse().ok()?),
        None => None,
    };
    (!host.is_empty()).then(|| (user.to_string(), host.to_string(), port))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn look(text: &str, host: &str, user: &str) -> HostConfig {
        let mut r = Reader { host, user, out: HostConfig::default() };
        r.text(text, Path::new("/nowhere"), 0);
        finish(r.out, host, user)
    }

    const CONFIG: &str = r#"
# My servers
Host shop
    HostName shop.example.com
    User=sam
    Port 2200
    IdentityFile ~/.ssh/shop
    IdentityFile "~/.ssh/other key"
    ProxyJump gate

Host gate
    HostName 10.0.0.%h
Host *.example.com !old.example.com
    ProxyCommand nc -X connect %h %p
    ForwardAgent yes
Match host shop.example.com user sam
    IdentityAgent ~/agent.sock
Match exec "test -f x"
    User nobody
Host *
    User everyone
    Port 22
    IdentitiesOnly yes
"#;

    #[test]
    fn like_ssh() {
        let s = look(CONFIG, "shop", "");
        assert_eq!(s.host_name.as_deref(), Some("shop.example.com"));
        assert_eq!((s.user.as_deref(), s.port), (Some("sam"), Some(2200)), "the first value counts");
        assert_eq!(s.identity_files, ["~/.ssh/shop", "~/.ssh/other key"]);
        assert_eq!((s.proxy_jump.as_deref(), s.proxy_command), (Some("gate"), None));
        assert_eq!(s.identity_agent.as_deref(), Some("~/agent.sock"));
        assert!(s.identities_only);

        assert_eq!(look(CONFIG, "gate", "").host_name.as_deref(), Some("10.0.0.gate"));
        assert_eq!(look(CONFIG, "WWW.example.com", "").proxy_command.as_deref(), Some("nc -X connect WWW.example.com 22"));
        assert_eq!(look(CONFIG, "old.example.com", "").proxy_command, None);
        assert_eq!(look(CONFIG, "old.example.com", "").user.as_deref(), Some("everyone"));
        assert!(look("Host a\nUser x", "b", "").is_empty());
        assert_eq!(look("ProxyJump none\nHost *\nProxyJump gate", "x", "").proxy_jump, None);
    }

    #[test]
    fn lines() {
        let s = |l: &str| split(l).map(|(k, a)| format!("{k}|{}", a.join("|")));
        assert_eq!(s("  Host  a b  # comment").as_deref(), Some("host|a|b"));
        assert_eq!(s("Port = 22").as_deref(), Some("port|22"));
        assert_eq!(s("IdentityFile=\"/a b/c\"").as_deref(), Some("identityfile|/a b/c"));
        assert_eq!(s("# x"), None);
        assert_eq!(s(""), None);
    }

    #[test]
    fn hops() {
        let h = |s: &str| parse_hop(s).map(|(u, h, p)| format!("{u}|{h}|{}", p.unwrap_or(0)));
        assert_eq!(h("gate").as_deref(), Some("|gate|0"));
        assert_eq!(h("me@gate:2222").as_deref(), Some("me|gate|2222"));
        assert_eq!(h("ssh://me@[::1]:22/").as_deref(), Some("me|::1|22"));
        assert_eq!(h("fe80::1").as_deref(), Some("|fe80::1|0"));
        assert_eq!(h("gate:x"), None);
        assert_eq!(h(""), None);
    }

    #[test]
    fn includes() {
        let d = std::env::temp_dir().join(format!("cybertux-config-{}", std::process::id()));
        std::fs::create_dir_all(d.join("conf.d")).unwrap();
        std::fs::write(d.join("conf.d/b.conf"), "Host two\nPort 2").unwrap();
        std::fs::write(d.join("conf.d/a.conf"), "Host one two\nPort 1").unwrap();
        std::fs::write(d.join("conf.d/.hidden"), "Port 9").unwrap();
        std::fs::write(d.join("config"), "Include conf.d/*\nHost *\nPort 3").unwrap();
        let port = |host: &str| {
            let mut r = Reader { host, user: "", out: HostConfig::default() };
            r.read(&d.join("config"), &d, 0);
            r.out.port
        };
        assert_eq!((port("one"), port("two"), port("x")), (Some(1), Some(1), Some(3)));
        std::fs::remove_dir_all(d).unwrap();
    }
}
