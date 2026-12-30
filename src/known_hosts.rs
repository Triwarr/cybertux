//! Is this really the server we know? Checks its key against ~/.ssh/known_hosts (which is
//! only read) and CyberTux's own file, the way `ssh` does.

use anyhow::Result;
use russh::keys::ssh_key::certificate::CertType;
use russh::keys::{parse_public_key_base64, Algorithm, Certificate, HashAlg, PublicKey};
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
    /// "@cert-authority": this key signs the keys of these servers.
    authority: bool,
    hosts: String,
    kind: String,
    key: Option<PublicKey>,
}

fn parse(text: &str) -> Vec<Line> {
    let line = |l: &str| {
        let mut w = l.split_whitespace().peekable();
        let marker = w.next_if(|m| m.starts_with('@'));
        let (revoked, authority) = match marker {
            None => (false, false),
            Some("@revoked") => (true, false),
            Some("@cert-authority") => (false, true),
            Some(_) => return None,
        };
        let (hosts, kind, key) = (w.next()?, w.next()?, w.next()?);
        Some(Line { revoked, authority, hosts: hosts.into(), kind: kind.into(), key: parse_public_key_base64(key).ok() })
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
    for l in lines.iter().filter(|l| !l.authority && matches(&l.hosts, name)) {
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

/// What counts for this server. Once the user chose a key in CyberTux, only that one does: after
/// replacing a key, the old one may still be in the files of `ssh`, and it's not to be trusted
/// anymore. What's revoked, is revoked everywhere.
fn about(own: Vec<Line>, ssh: Vec<Line>, name: &str) -> Vec<Line> {
    let chosen = own.iter().any(|l| !l.revoked && !l.authority && matches(&l.hosts, name));
    own.into_iter().chain(ssh.into_iter().filter(|l| !chosen || l.revoked)).collect()
}

fn lines_about(name: &str) -> Vec<Line> {
    about(read(own_file()), ssh_files().into_iter().flat_map(read).collect(), name)
}

pub fn check(host: &str, port: u16, key: &PublicKey) -> Verdict {
    let name = name(host, port);
    judge(&lines_about(&name), &name, key)
}

/// The fingerprints of the keys this server had until now.
pub fn before(host: &str, port: u16) -> Vec<String> {
    let name = name(host, port);
    let mut v: Vec<String> = lines_about(&name).iter().filter(|l| !l.revoked && !l.authority && matches(&l.hosts, &name)).filter_map(|l| l.key.as_ref()).map(|k| k.fingerprint(HashAlg::Sha256).to_string()).collect();
    v.sort();
    v.dedup();
    v
}

/// The keys that may sign the key of this server (`@cert-authority`). As with `ssh`, a line for the
/// name of the server is also about its other ports.
fn authorities_in(lines: &[Line], host: &str, port: u16) -> Vec<PublicKey> {
    let names = [name(host, port), name(host, 22)];
    let of = |l: &&Line| names.iter().any(|n| matches(&l.hosts, n));
    let revoked: Vec<&PublicKey> = lines.iter().filter(|l| l.revoked).filter(of).filter_map(|l| l.key.as_ref()).collect();
    let keys = lines.iter().filter(|l| l.authority).filter(of).filter_map(|l| l.key.clone());
    keys.filter(|k| !revoked.iter().any(|r| r.key_data() == k.key_data())).collect()
}

/// Whether to ask the server for a certificate at all.
pub fn has_authority(host: &str, port: u16) -> bool {
    !authorities_in(&all_lines(), host, port).is_empty()
}

/// What a certificate that the server shows is worth. None: it's signed by someone we don't
/// know, so only the key itself counts.
pub fn check_certificate(host: &str, port: u16, cert: &Certificate) -> Option<Result<()>> {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    judge_certificate(&all_lines(), host, port, cert, now)
}

fn judge_certificate(lines: &[Line], host: &str, port: u16, cert: &Certificate, now: u64) -> Option<Result<()>> {
    let by = authorities_in(lines, host, port).into_iter().find(|k| k.key_data() == cert.signature_key())?;
    let bad = |why: String| Some(Err(anyhow::anyhow!("The certificate of {host} can't be trusted: {why}")));
    if judge(lines, &name(host, port), &PublicKey::from(cert.public_key().clone())) == Verdict::Revoked {
        return bad("its key is marked as revoked in known_hosts".into());
    }
    if cert.cert_type() != CertType::Host {
        return bad("it's meant for a user, not for a server".into());
    }
    if !cert.critical_options().is_empty() {
        return bad("it has conditions that CyberTux doesn't know".into());
    }
    if now < cert.valid_after() {
        return bad("it isn't valid yet. Is the clock of this computer right?".into());
    }
    if now >= cert.valid_before() {
        return bad("it has expired. The administrator of the server has to renew it.".into());
    }
    // The signature last: that's what the others hang on.
    if cert.validate_at(now, [&by.fingerprint(HashAlg::Sha256)]).is_err() {
        return bad("its signature isn't right".into());
    }
    let host_name = host.to_lowercase();
    let names = cert.valid_principals();
    // Without names it's for every server of this authority, says the protocol.
    if !names.is_empty() && !names.iter().any(|n| glob(n.to_lowercase().as_bytes(), host_name.as_bytes())) {
        return bad(format!("it's for {}, not for this name", names.join(", ")));
    }
    Some(Ok(()))
}

/// Ask the server for a kind of key that we know first: it can have several.
pub fn preferred(host: &str, port: u16, all: &[Algorithm]) -> Vec<Algorithm> {
    let name = name(host, port);
    let known: Vec<String> = lines_about(&name).into_iter().filter(|l| !l.revoked && !l.authority && matches(&l.hosts, &name)).map(|l| l.kind).collect();
    let is = |a: &Algorithm| known.iter().any(|k| *k == a.as_str() || (k == "ssh-rsa" && matches!(a, Algorithm::Rsa { .. })));
    let (mut first, rest): (Vec<_>, Vec<_>) = all.iter().cloned().partition(is);
    first.extend(rest);
    first
}

/// What's in CyberTux's own file. Only when there is no file, there's nothing in it: after any other
/// trouble, writing it again would lose the servers that are in there.
fn read_own(p: &std::path::Path) -> Result<String> {
    match std::fs::read(p) {
        // The bytes stay as they are, also in a line nobody can read.
        Ok(b) => String::from_utf8(b).map_err(|_| anyhow::anyhow!("{} is damaged, so nothing was added to it", p.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(anyhow::Error::from(e).context(format!("{} can't be read, so nothing was added to it", p.display()))),
    }
}

/// Remember a key, replacing any other for that server.
pub fn trust(host: &str, port: u16, key: &PublicKey) -> Result<()> {
    let name = name(host, port);
    let old = read_own(&own_file())?;
    let mut text: String = old.lines().filter(|l| !parse(l).iter().any(|l| !l.authority && !l.revoked && matches(&l.hosts, &name))).map(|l| format!("{l}\n")).collect();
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
    fn a_replaced_key_is_gone() {
        let v = |own: &str, ssh: &str, k: &str| judge(&about(parse(own), parse(ssh), "h"), "h", &key(k));
        // Only `ssh` knows it, or nobody.
        assert_eq!(v("", &format!("h {A}"), A), Verdict::Known);
        assert_eq!(v(&format!("other {B}"), &format!("h {A}"), B), Verdict::Changed);
        // Replaced by B in CyberTux: A isn't good anymore, though `ssh` still has it.
        assert_eq!(v(&format!("h {B}"), &format!("h {A}"), B), Verdict::Known);
        assert_eq!(v(&format!("h {B}"), &format!("h {A}"), A), Verdict::Changed);
        // But what `ssh` calls revoked, is.
        assert_eq!(v(&format!("h {B}"), &format!("@revoked * {B}"), B), Verdict::Revoked);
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

    // Made with ssh-keygen. The private keys are gone.
    const CA: &str = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIA3UHVq7+6EqEtf5QGBDQ5rhBLDXnPpPWrn/gJfSBX8v";
    const GOOD: &str = "ssh-ed25519-cert-v01@openssh.com AAAAIHNzaC1lZDI1NTE5LWNlcnQtdjAxQG9wZW5zc2guY29tAAAAIMBqKYVOP/PB/ZXT5Apbryr+5Cww4vZQD7e9EXoE4mUHAAAAIM4A3e/tlsBnsAvUGcEIb12JZyHqZTBekfgimEhTF6O0AAAAAAAAAAEAAAACAAAAAXQAAAAcAAAAD3dlYi5leGFtcGxlLmNvbQAAAAUqLmxhbgAAAAAAAAAA//////////8AAAAAAAAAAAAAAAAAAAAzAAAAC3NzaC1lZDI1NTE5AAAAIA3UHVq7+6EqEtf5QGBDQ5rhBLDXnPpPWrn/gJfSBX8vAAAAUwAAAAtzc2gtZWQyNTUxOQAAAECZipM5/9U0XT4FODjhyJW3tc7cWL8iEDWarqExcQObQ5JZ3jCHTM2VKRcKnOGlLoJHleXfXpzITluMGf8083wA";
    const OTHER: &str = "ssh-ed25519-cert-v01@openssh.com AAAAIHNzaC1lZDI1NTE5LWNlcnQtdjAxQG9wZW5zc2guY29tAAAAIAaBB59hdlk6CsktYjpYx0lczs8jNXcBWWTFmUI4PfwyAAAAIM4A3e/tlsBnsAvUGcEIb12JZyHqZTBekfgimEhTF6O0AAAAAAAAAAEAAAACAAAAAXQAAAATAAAAD3dlYi5leGFtcGxlLmNvbQAAAAAAAAAA//////////8AAAAAAAAAAAAAAAAAAAAzAAAAC3NzaC1lZDI1NTE5AAAAIHazRxSQVYqrDxBmbo2mZDAcjhqW18Cd5DH1lpp1t7egAAAAUwAAAAtzc2gtZWQyNTUxOQAAAECWxQsUZf6yAxcL31ixZxiDCMXO7zxblanJ/xBb1CF9RlZzZI5fwW//hp3mk4RRi+TS1gXJNVnPsvGkMA0NeRwK";
    const USER: &str = "ssh-ed25519-cert-v01@openssh.com AAAAIHNzaC1lZDI1NTE5LWNlcnQtdjAxQG9wZW5zc2guY29tAAAAIGhH0VbV9XNaMcNXl2vzMxW0kryWYBn/bAeb1NI0M014AAAAIM4A3e/tlsBnsAvUGcEIb12JZyHqZTBekfgimEhTF6O0AAAAAAAAAAEAAAABAAAAAXQAAAATAAAAD3dlYi5leGFtcGxlLmNvbQAAAAAAAAAA//////////8AAAAAAAAAggAAABVwZXJtaXQtWDExLWZvcndhcmRpbmcAAAAAAAAAF3Blcm1pdC1hZ2VudC1mb3J3YXJkaW5nAAAAAAAAABZwZXJtaXQtcG9ydC1mb3J3YXJkaW5nAAAAAAAAAApwZXJtaXQtcHR5AAAAAAAAAA5wZXJtaXQtdXNlci1yYwAAAAAAAAAAAAAAMwAAAAtzc2gtZWQyNTUxOQAAACAN1B1au/uhKhLX+UBgQ0Oa4QSw15z6T1q5/4CX0gV/LwAAAFMAAAALc3NoLWVkMjU1MTkAAABAU4di21PiDn1nLbn2pULBPxwWH4jAB6otfWNlmWGqEckWiH4m2qHC/8yOdNhpJCyY6H9Yws2b2b5bW+zI3sirAg==";
    const OLD: &str = "ssh-ed25519-cert-v01@openssh.com AAAAIHNzaC1lZDI1NTE5LWNlcnQtdjAxQG9wZW5zc2guY29tAAAAIBP4S0sM8DbZWJ7iC01L6fFZ0vRakOVW5SANFv3ddSmQAAAAIM4A3e/tlsBnsAvUGcEIb12JZyHqZTBekfgimEhTF6O0AAAAAAAAAAEAAAACAAAAAXQAAAATAAAAD3dlYi5leGFtcGxlLmNvbQAAAABeC9LwAAAAAF/uV/AAAAAAAAAAAAAAAAAAAAAzAAAAC3NzaC1lZDI1NTE5AAAAIA3UHVq7+6EqEtf5QGBDQ5rhBLDXnPpPWrn/gJfSBX8vAAAAUwAAAAtzc2gtZWQyNTUxOQAAAECbAmfLvrfQAeWplU9P7rVIEGFduO9xIgvZDo632kVJoh5DBUb9DwlXtVrQCpulWijZG4mH1UAnpXEFZ69ms9IO";

    #[test]
    fn certificates() {
        let cert = |s: &str| Certificate::from_openssh(s).unwrap();
        let now = 1_800_000_000;
        let ca = parse(&format!("@cert-authority *.example.com,*.lan {CA}"));
        let ask = |lines: &[Line], host: &str, port: u16, c: &str| judge_certificate(lines, host, port, &cert(c), now).map(|r| r.map_err(|e| e.to_string()));
        assert_eq!(ask(&ca, "web.example.com", 22, GOOD), Some(Ok(())));
        assert_eq!(ask(&ca, "WEB.example.com", 2222, GOOD), Some(Ok(())));
        assert_eq!(ask(&ca, "nas.lan", 22, GOOD), Some(Ok(())));
        let no = |r: Option<Result<(), String>>, why: &str| assert!(matches!(&r, Some(Err(e)) if e.contains(why)), "{why}: {r:?}");
        no(ask(&ca, "mail.example.com", 22, GOOD), "not for this name");
        no(ask(&ca, "web.example.com", 22, USER), "meant for a user");
        no(ask(&ca, "web.example.com", 22, OLD), "expired");
        // Not the one we know, or not for this server: then only the key counts.
        assert_eq!(ask(&ca, "web.example.com", 22, OTHER), None);
        assert_eq!(ask(&ca, "web.example.org", 22, GOOD), None);
        assert_eq!(ask(&parse(&format!("web.example.com {CA}")), "web.example.com", 22, GOOD), None);
        // The authority isn't trusted anymore, or this one key isn't.
        assert_eq!(ask(&parse(&format!("@cert-authority * {CA}\n@revoked * {CA}")), "web.example.com", 22, GOOD), None);
        let key = PublicKey::from(cert(GOOD).public_key().clone()).to_openssh().unwrap();
        no(ask(&parse(&format!("@cert-authority * {CA}\n@revoked * {key}")), "web.example.com", 22, GOOD), "revoked");
        // Changed on the way.
        let c = cert(GOOD);
        let mut b = c.to_bytes().unwrap();
        let at = b.windows(4).position(|w| w == b"*.la").unwrap();
        b[at + 2] = b'w';
        let forged = Certificate::from_bytes(&b).unwrap();
        assert!(judge_certificate(&ca, "nas.lan", 22, &forged, now).unwrap().is_err());
        assert!(judge_certificate(&ca, "web.example.com", 22, &forged, now).unwrap().unwrap_err().to_string().contains("signature"));
        // The authority's own key isn't the key of a server.
        assert_eq!(v(&format!("@cert-authority * {CA}"), "h", 22, CA), Verdict::Unknown);
    }

    #[test]
    fn trouble_with_the_file_is_no_empty_file() {
        let d = std::env::temp_dir().join(format!("cybertux-known-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        assert_eq!(read_own(&d.join("none")).unwrap(), "");
        std::fs::write(d.join("some"), "h ssh-ed25519 AAAA").unwrap();
        assert_eq!(read_own(&d.join("some")).unwrap(), "h ssh-ed25519 AAAA");
        // A folder can't be read, and bytes that aren't text would get lost.
        assert!(read_own(&d).is_err());
        std::fs::write(d.join("odd"), b"h\xff").unwrap();
        assert!(read_own(&d.join("odd")).is_err());
        std::fs::remove_dir_all(&d).unwrap();
    }
}
