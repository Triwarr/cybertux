//! Adding a place: an address is enough, or the whole e-mail in which it came.

use super::*;

#[derive(Default)]
pub struct Adding {
    pub open: bool,
    pub text: String,
    /// An address on the clipboard, and when that was looked up.
    pub copied: Option<(Instant, Option<Found>)>,
}

/// What a text says about a server.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Found {
    pub address: String,
    pub user: String,
    pub password: String,
    pub port: Option<u16>,
    pub path: String,
    pub protocol: Option<Protocol>,
}

/// After "Password:" and the like.
fn after<'a>(line: &'a str, words: &[&str]) -> Option<&'a str> {
    let (label, value) = line.split_once([':', '=', '\t'])?;
    let l = label.trim().trim_start_matches(['*', '-', '•', '>', '|']).trim().to_lowercase();
    let value = value.trim().trim_matches(['*', '"', '“', '”', '|', '`']).trim();
    let known = words.iter().any(|w| l == *w || l.ends_with(&format!(" {w}")) || l.starts_with(&format!("{w} ")));
    (known && l.len() < 40 && !value.is_empty()).then_some(value)
}

fn is_host(s: &str) -> bool {
    let s = s.trim_end_matches('/');
    let name = s.split(['/', ':']).next().unwrap_or("");
    let parts: Vec<&str> = name.split('.').collect();
    let ok = |p: &&str| !p.is_empty() && p.chars().all(|c| c.is_alphanumeric() || c == '-' || c == '_');
    parts.len() >= 2 && parts.iter().all(ok) && parts.last().is_some_and(|t| t.len() >= 2 && t.chars().all(char::is_alphabetic) || parts.len() == 4 && t.parse::<u8>().is_ok())
}

const SCHEMES: [(&str, Protocol); 9] = [
    ("sftp://", Protocol::Sftp),
    ("ssh://", Protocol::Sftp),
    ("ftps://", Protocol::Ftps),
    ("ftpes://", Protocol::Ftps),
    ("ftp://", Protocol::Ftp),
    ("davs://", Protocol::WebDavs),
    ("dav://", Protocol::WebDav),
    ("s3://", Protocol::S3),
    ("https://", Protocol::WebDavs),
];

/// Find the server in a text.
pub fn read_text(text: &str) -> Option<Found> {
    let mut f = Found::default();
    let (mut said_sftp, mut said_ftps) = (false, false);
    for line in text.lines().map(str::trim) {
        let low = line.to_lowercase();
        said_sftp |= low.contains("sftp") || low.contains("ssh");
        said_ftps |= low.contains("ftps") || low.contains("ftp over tls") || low.contains("ftpes");
        if let Some(v) = after(line, &["password", "pass", "passwort", "kennwort", "wachtwoord", "mot de passe", "contraseña", "pwd"]) {
            f.password = v.to_string();
            continue;
        }
        if let Some(v) = after(line, &["port", "poort"]) {
            f.port = v.split_whitespace().next().and_then(|p| p.parse().ok());
            continue;
        }
        if let Some(v) = after(line, &["username", "user name", "user", "login", "benutzername", "benutzer", "gebruikersnaam", "utilisateur", "usuario", "account"]) {
            if !v.contains("://") {
                f.user = v.to_string();
                continue;
            }
        }
        if let Some(v) = after(line, &["folder", "path", "directory", "map", "verzeichnis"]) {
            if v.starts_with('/') {
                f.path = v.to_string();
                continue;
            }
        }
        let host = after(line, &["host", "hostname", "host name", "server", "address", "serveradres", "adresse", "servidor", "ip"]);
        let words = host.into_iter().chain(line.split_whitespace());
        for w in words.map(|w| w.trim_matches(['<', '>', '(', ')', ',', ';', '"', '“', '”', '.', '*'])) {
            let scheme = SCHEMES.iter().find(|(s, _)| w.to_lowercase().starts_with(s));
            // A link to a website is no place for files, unless there's nothing else.
            let web = w.starts_with("https://");
            let labelled = host.is_some_and(|h| h.contains(w));
            let about_files = low.contains("ftp") || low.contains("ssh");
            let good = scheme.is_some() || is_host(w.rsplit('@').next().unwrap_or(w)) && (labelled || about_files && !w.contains('@') || text.trim() == w);
            let weak = f.address.starts_with("https://");
            let better = f.address.is_empty() || (weak || f.protocol.is_none()) && scheme.is_some() && !web || weak && labelled;
            if good && better {
                f.address = w.to_string();
                f.protocol = scheme.map(|s| s.1);
            }
        }
    }
    if f.address.is_empty() {
        return None;
    }
    if f.protocol.is_none() {
        let name = f.address.to_lowercase();
        f.protocol = match f.port {
            Some(21) => Some(if said_ftps { Protocol::Ftps } else { Protocol::Ftp }),
            Some(22) => Some(Protocol::Sftp),
            _ if said_ftps => Some(Protocol::Ftps),
            _ if said_sftp => Some(Protocol::Sftp),
            _ if name.starts_with("ftp.") || text.to_lowercase().contains("ftp") => Some(Protocol::Ftp),
            _ => None,
        };
    }
    Some(f)
}

impl Found {
    fn bookmark(&self) -> Option<(Bookmark, String)> {
        let (mut bm, pw) = parse_url_secret(&self.address, self.protocol)?;
        if let Some(p) = self.protocol.filter(|_| !self.address.contains("://")) {
            if bm.protocol != p {
                bm.protocol = p;
                bm.port = p.default_port();
            }
        }
        if let Some(p) = self.port {
            bm.port = p;
        }
        if !self.user.is_empty() {
            bm.username = self.user.clone();
        }
        if !self.path.is_empty() {
            bm.path = self.path.clone();
        }
        let secret = if self.password.is_empty() { pw.unwrap_or_default() } else { self.password.clone() };
        Some((Bookmark { save_secret: false, ..bm }, secret))
    }
}

impl CyberTuxApp {
    /// The usual form, filled in with what's known. Nothing is sent before the user agrees.
    pub(super) fn add_place(&mut self, f: &Found) {
        match f.bookmark() {
            Some((bm, password)) => {
                self.future.add = Adding::default();
                self.connect_dlg = Some(ConnectDialog { port: port_text(bm.port), bm, password, anonymous: false, more: false, error: None });
            }
            None => self.error = Some((format!("“{}” doesn't look like the address of a server.", f.address), false)),
        }
    }

    /// Look at the clipboard, but only when the user is at the empty island.
    pub(super) fn look_at_clipboard(&mut self) {
        if self.future.add.copied.as_ref().is_some_and(|(t, _)| t.elapsed() < Duration::from_secs(2)) {
            return;
        }
        let text = arboard::Clipboard::new().and_then(|mut c| c.get_text()).unwrap_or_default();
        let found = Some(text).filter(|t| t.len() < 20_000).and_then(|t| read_text(&t));
        self.future.add.copied = Some((Instant::now(), found));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_whole_email() {
        let mail = "Hi Anna,\n\nwelcome to our hosting! Your website is https://www.mill.example\n\n  Server: ftp.mill.example\n  Username: anna@mill.example\n  Password: s3:cret=x\n  Port: 21\n\nBest, Tom <tom@host.example>";
        let f = read_text(mail).unwrap();
        assert_eq!((f.user.as_str(), f.password.as_str(), f.port, f.protocol), ("anna@mill.example", "s3:cret=x", Some(21), Some(Protocol::Ftp)));
        let (b, p) = f.bookmark().unwrap();
        assert!(b.host.contains("mill.example"), "{}", b.host);
        assert_eq!((b.username.as_str(), b.port, p.as_str()), ("anna@mill.example", 21, "s3:cret=x"));
        let f = read_text("SFTP access\nHost name: web.example.org\nPort: 2222\nLogin: deploy\nPath: /srv/www").unwrap();
        assert_eq!((f.address.as_str(), f.protocol, f.port, f.path.as_str()), ("web.example.org", Some(Protocol::Sftp), Some(2222), "/srv/www"));
    }

    #[test]
    fn just_an_address() {
        let f = read_text("sftp://anna@web.example:2222/srv").unwrap();
        let (b, _) = f.bookmark().unwrap();
        assert_eq!((b.protocol, b.host.as_str(), b.port, b.username.as_str(), b.path.as_str()), (Protocol::Sftp, "web.example", 2222, "anna", "/srv"));
        assert!(read_text("anna@web.example").is_some());
        assert!(read_text("192.168.1.20").is_some());
        for no in ["", "hello there", "one.two three", "3.14", "Dear Anna.\nThank you."] {
            assert_eq!(read_text(no).map(|f| f.address), None, "{no}");
        }
    }
}
