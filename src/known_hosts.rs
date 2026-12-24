//! Is this really the server we know? Checks its key against ~/.ssh/known_hosts (which is
//! only read) and CyberTux's own file, the way `ssh` does.

use anyhow::Result;
use russh::keys::{parse_public_key_base64, Algorithm, PublicKey};
use std::path::PathBuf;

#[derive(Debug, PartialEq, Eq)]
pub enum Verdict {
    Known,
    /// Never seen this server before.
    Unknown,
    /// It had another key.
    Changed,
    /// This key is marked as not to be trusted anymore.
    Revoked,
}

struct Line {
    revoked: bool,
    hosts: String,
    kind: String,
    key: Option<PublicKey>,
}

fn parse(text: &str) -> Vec<Line> {
    let line = |l: &str| {
        let mut w = l.split_whitespace().peekable();
        let marker = w.next_if(|m| m.starts_with('@'));
        let revoked = match marker {
            None => false,
            Some("@revoked") => true,
            Some(_) => return None, // certificates aren't used
        };
        let (hosts, kind, key) = (w.next()?, w.next()?, w.next()?);
        Some(Line { revoked, hosts: hosts.into(), kind: kind.into(), key: parse_public_key_base64(key).ok() })
    };
    text.lines().filter(|l| !l.trim_start().starts_with('#')).filter_map(line).collect()
}

fn name(host: &str, port: u16) -> String {
    let host = host.to_lowercase();
    if port == 22 { host } else { format!("[{host}]:{port}") }
}

/// `*` and `?`, as in file names.
pub fn glob(p: &[u8], s: &[u8]) -> bool {
    match p.split_first() {
        None => s.is_empty(),
        Some((b'*', rest)) => (0..=s.len()).any(|i| glob(rest, &s[i..])),
        Some((c, rest)) => s.split_first().is_some_and(|(d, s)| (*c == b'?' || c == d) && glob(rest, s)),
    }
}

fn hashed(entry: &str, name: &str) -> bool {
    use base64::Engine;
    let mut parts = entry.split('|').skip(2).map(|p| base64::engine::general_purpose::STANDARD.decode(p).ok());
    let (Some(Some(salt)), Some(Some(hash))) = (parts.next(), parts.next()) else { return false };
    let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, &salt);
    ring::hmac::verify(&key, name.as_bytes(), &hash).is_ok()
}

fn matches(hosts: &str, name: &str) -> bool {
    let mut found = false;
    for h in hosts.split(',') {
        if h.starts_with("|1|") {
            found |= hashed(h, name);
        } else if let Some(not) = h.strip_prefix('!') {
            if glob(not.to_lowercase().as_bytes(), name.as_bytes()) {
                return false;
            }
        } else {
            found |= glob(h.to_lowercase().as_bytes(), name.as_bytes());
        }
    }
    found
}

fn own_file() -> PathBuf {
    crate::store::known_hosts_path()
}

/// The files of `ssh`.
fn ssh_files() -> Vec<PathBuf> {
    let mut v = vec![crate::store::dirs_home().join(".ssh/known_hosts"), crate::store::dirs_home().join(".ssh/known_hosts2")];
    v.push(match std::env::var_os("ProgramData").filter(|_| cfg!(windows)) {
        Some(p) => PathBuf::from(p).join("ssh/ssh_known_hosts"),
        None => "/etc/ssh/ssh_known_hosts".into(),
    });
    v
}

fn read(p: PathBuf) -> Vec<Line> {
    parse(&std::fs::read(p).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default())
}

fn judge(lines: &[Line], name: &str, key: &PublicKey) -> Verdict {
    let mut verdict = Verdict::Unknown;
    for l in lines.iter().filter(|l| matches(&l.hosts, name)) {
        let same = l.key.as_ref().is_some_and(|k| k.key_data() == key.key_data());
        match (l.revoked, same) {
            (true, true) => return Verdict::Revoked,
            (true, false) => {}
            (false, true) => verdict = Verdict::Known,
            (false, false) if verdict == Verdict::Unknown => verdict = Verdict::Changed,
            _ => {}
        }
    }
    verdict
}

fn all_lines() -> Vec<Line> {
    std::iter::once(own_file()).chain(ssh_files()).flat_map(read).collect()
}

pub fn check(host: &str, port: u16, key: &PublicKey) -> Verdict {
    judge(&all_lines(), &name(host, port), key)
}

/// Ask the server for a kind of key that we know first: it can have several.
pub fn preferred(host: &str, port: u16, all: &[Algorithm]) -> Vec<Algorithm> {
    let name = name(host, port);
    let known: Vec<String> = all_lines().into_iter().filter(|l| !l.revoked && matches(&l.hosts, &name)).map(|l| l.kind).collect();
    let is = |a: &Algorithm| known.iter().any(|k| *k == a.as_str() || (k == "ssh-rsa" && matches!(a, Algorithm::Rsa { .. })));
    let (mut first, rest): (Vec<_>, Vec<_>) = all.iter().cloned().partition(is);
    first.extend(rest);
    first
}

/// Remember a key, replacing any other for that server.
pub fn trust(host: &str, port: u16, key: &PublicKey) -> Result<()> {
    let name = name(host, port);
    let old = std::fs::read_to_string(own_file()).unwrap_or_default();
    let mut text: String = old.lines().filter(|l| !parse(l).iter().any(|l| matches(&l.hosts, &name))).map(|l| format!("{l}\n")).collect();
    let mut plain = key.clone();
    plain.set_comment("");
    text.push_str(&format!("{name} {}\n", plain.to_openssh()?.trim()));
    crate::store::write_atomic(own_file(), &text)
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAILM+rvN+ot98qgEN796jTiQfZfG1KaT0PtFDJ/XFSqti";
    const B: &str = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJdD7y3aLq454yWBdwLWbieU1ebz9/cu7/QEXn9OIeZJ";

    fn key(s: &str) -> PublicKey {
        parse_public_key_base64(s.split(' ').nth(1).unwrap()).unwrap()
    }

    fn v(file: &str, host: &str, port: u16, k: &str) -> Verdict {
        judge(&parse(file), &name(host, port), &key(k))
    }

    #[test]
    fn verdicts() {
        assert_eq!(v("", "h", 22, A), Verdict::Unknown);
        assert_eq!(v(&format!("h {A} me@home"), "H", 22, A), Verdict::Known);
        assert_eq!(v(&format!("h {A}"), "h", 2222, A), Verdict::Unknown);
        assert_eq!(v(&format!("[h]:2222 {A}"), "h", 2222, A), Verdict::Known);
        assert_eq!(v(&format!("h {A}"), "h", 22, B), Verdict::Changed);
        // The old and the new key of a server.
        assert_eq!(v(&format!("h {A}\nh {B}"), "h", 22, B), Verdict::Known);
        assert_eq!(v(&format!("# h {A}\nother {A}"), "h", 22, A), Verdict::Unknown);
        assert_eq!(v(&format!("*.example.com,!bad.example.com {A}"), "a.example.com", 22, A), Verdict::Known);
        assert_eq!(v(&format!("*.example.com,!bad.example.com {A}"), "bad.example.com", 22, A), Verdict::Unknown);
        assert_eq!(v(&format!("h {A}\n@revoked * {A}"), "h", 22, A), Verdict::Revoked);
        assert_eq!(v(&format!("h {A}\n@revoked * {B}"), "h", 22, A), Verdict::Known);
        // Another kind of key was known.
        assert_eq!(v("h ecdsa-sha2-nistp256 AAAAE2VjZHNhLXNoYTItbmlzdHAyNTYAAAAIbmlzdHAyNTYAAABBBEmKSENjQEezOmxkZMy7opKgwFB9nkt5YRrYMjNuG5N87uRgg6CLrbo5wAdT/y6v0mKV0U2w0WZ2YB/++Tpockg=", "h", 22, A), Verdict::Changed);
    }

    #[test]
    fn hashed_names() {
        use base64::Engine;
        let b64 = base64::engine::general_purpose::STANDARD;
        let salt = [7u8; 20];
        let k = ring::hmac::Key::new(ring::hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, &salt);
        let line = format!("|1|{}|{} {A}", b64.encode(salt), b64.encode(ring::hmac::sign(&k, b"h")));
        assert_eq!(v(&line, "h", 22, A), Verdict::Known);
        assert_eq!(v(&line, "i", 22, A), Verdict::Unknown);
    }
}
