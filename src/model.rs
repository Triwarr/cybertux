//! Core data types: protocols, bookmarks and remote directory entries.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Hash)]
pub enum Protocol {
    Sftp,
    Ftp,
    Ftps,
    WebDav,
    WebDavs,
    S3,
    AzureBlob,
    Gcs,
    B2,
}

impl Protocol {
    pub const ALL: [Protocol; 9] = [
        Protocol::Sftp,
        Protocol::Ftp,
        Protocol::Ftps,
        Protocol::WebDav,
        Protocol::WebDavs,
        Protocol::S3,
        Protocol::AzureBlob,
        Protocol::Gcs,
        Protocol::B2,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Protocol::Sftp => "SFTP (SSH File Transfer)",
            Protocol::Ftp => "FTP",
            Protocol::Ftps => "FTPS (FTP over TLS)",
            Protocol::WebDav => "WebDAV (HTTP)",
            Protocol::WebDavs => "WebDAV (HTTPS)",
            Protocol::S3 => "Amazon S3 / S3-compatible",
            Protocol::AzureBlob => "Azure Blob Storage",
            Protocol::Gcs => "Google Cloud Storage",
            Protocol::B2 => "Backblaze B2",
        }
    }

    pub fn short(self) -> &'static str {
        match self {
            Protocol::Sftp => "SFTP",
            Protocol::Ftp => "FTP",
            Protocol::Ftps => "FTPS",
            Protocol::WebDav => "WebDAV",
            Protocol::WebDavs => "WebDAVS",
            Protocol::S3 => "S3",
            Protocol::AzureBlob => "Azure",
            Protocol::Gcs => "GCS",
            Protocol::B2 => "B2",
        }
    }

    pub fn default_port(self) -> u16 {
        match self {
            Protocol::Sftp => 22,
            Protocol::Ftp | Protocol::Ftps => 21,
            Protocol::WebDav => 80,
            Protocol::WebDavs => 443,
            _ => 443,
        }
    }

    /// Cloud object storage: buckets are shown as top-level folders.
    pub fn is_cloud(self) -> bool {
        matches!(self, Protocol::S3 | Protocol::AzureBlob | Protocol::Gcs | Protocol::B2)
    }

    /// Label for the "username" field.
    pub fn user_label(self) -> &'static str {
        match self {
            Protocol::S3 => "Access Key ID",
            Protocol::AzureBlob => "Account name",
            Protocol::Gcs => "Service account JSON file",
            Protocol::B2 => "Application Key ID",
            _ => "Username",
        }
    }

    /// Label for the secret field.
    pub fn secret_label(self) -> &'static str {
        match self {
            Protocol::S3 => "Secret Access Key",
            Protocol::AzureBlob => "Account key",
            Protocol::Gcs => "OAuth token",
            Protocol::B2 => "Application Key",
            _ => "Password",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum SshAuth {
    /// Like `ssh`: the keys there are, then a password.
    Auto,
    #[default]
    Password,
    PrivateKey,
    Agent,
}

impl SshAuth {
    pub fn label(self) -> &'static str {
        match self {
            SshAuth::Auto => "Automatic (key or password)",
            SshAuth::Password => "Password",
            SshAuth::PrivateKey => "Private key file",
            SshAuth::Agent => "SSH agent",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Bookmark {
    pub id: Uuid,
    pub name: String,
    pub protocol: Protocol,
    #[serde(default)]
    pub host: String,
    #[serde(default)]
    pub port: u16,
    #[serde(default)]
    pub username: String,
    /// Initial remote directory, e.g. `/var/www`.
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub ssh_auth: SshAuth,
    #[serde(default)]
    pub key_path: String,
    /// S3 region (optional; detected automatically on AWS).
    #[serde(default)]
    pub region: String,
    /// Google Cloud project ID (needed to list / create buckets; read from the JSON key if empty).
    #[serde(default)]
    pub project: String,
    /// Old (0.1.x) cloud fields, converted by `migrate()` and no longer written.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub bucket: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub endpoint: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub bucket_id: String,
    /// FTPS and WebDAV: the certificate the user trusts, though no authority vouches for it:
    /// "host:port SHA-256", and behind it what he also accepted about its dates, see `Trouble`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub cert: String,
    /// Store the password / key passphrase in the system keyring.
    #[serde(default = "yes")]
    pub save_secret: bool,
    /// FTP: time zone of the dates the server shows. Empty: find out; "here": the same as
    /// this computer's; otherwise minutes ahead of UTC.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub timezone: String,
    /// SFTP: servers to go through ("user@gate:22", several with a comma). Empty: what
    /// ~/.ssh/config says; "none": go there directly.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub jump: String,
    /// SFTP: work as root, with sudo.
    #[serde(default, skip_serializing_if = "is_false")]
    pub root: bool,
    /// The folder of the list of bookmarks that it's in ("Clients/Shops").
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub folder: String,
}

fn is_false(b: &bool) -> bool {
    !*b
}

fn yes() -> bool {
    true
}

impl Default for Bookmark {
    fn default() -> Self {
        Self {
            id: Uuid::new_v4(),
            name: String::new(),
            protocol: Protocol::Sftp,
            host: String::new(),
            port: 22,
            username: String::new(),
            path: String::new(),
            ssh_auth: SshAuth::Auto,
            key_path: String::new(),
            region: String::new(),
            project: String::new(),
            bucket: String::new(),
            endpoint: String::new(),
            bucket_id: String::new(),
            cert: String::new(),
            // Whoever wants it kept, ticks the box. (A bookmark in a file without this field is from
            // before there was one: that one was kept.)
            save_secret: false,
            timezone: String::new(),
            jump: String::new(),
            root: false,
            folder: String::new(),
        }
    }
}

impl Bookmark {
    fn place(&self) -> String {
        let port = if self.port == 0 { self.protocol.default_port() } else { self.port };
        format!("{}:{port}", self.host.trim().to_lowercase())
    }

    /// The certificate that was trusted for this server.
    pub fn pinned_cert(&self) -> Option<crate::cert::Pin> {
        let mut parts = self.cert.split(' ');
        // Another server has its own.
        let print = parts.next().filter(|p| *p == self.place()).and_then(|_| parts.next())?;
        Some(crate::cert::Pin { fingerprint: print.to_string(), despite: parts.next().and_then(crate::cert::Trouble::from_word) })
    }

    pub fn pin_cert(&mut self, pin: &crate::cert::Pin) {
        self.cert = format!("{} {}", self.place(), pin.fingerprint);
        if let Some(t) = pin.despite {
            self.cert += &format!(" {}", t.word());
        }
    }

    pub fn display_name(&self) -> String {
        if !self.name.trim().is_empty() {
            return self.name.clone();
        }
        if self.protocol.is_cloud() {
            return format!("{} – {}", self.host_display(), self.protocol.short());
        }
        if self.username.is_empty() { self.host.clone() } else { format!("{}@{}", self.username, self.host) }
    }

    /// Server as shown to people (no scheme for emulator-style `http://…` hosts).
    pub fn host_display(&self) -> String {
        let h = self.host.trim();
        let h = h.split_once("://").map(|(_, r)| r).unwrap_or(h);
        if h.is_empty() && self.protocol == Protocol::AzureBlob {
            format!("{}.blob.core.windows.net", self.username.trim())
        } else {
            h.trim_end_matches('/').to_string()
        }
    }

    pub fn subtitle(&self) -> String {
        if self.protocol.is_cloud() {
            format!("{} · {}", self.protocol.short(), self.host_display())
        } else {
            let port = if self.port == 0 || self.port == self.protocol.default_port() { String::new() } else { format!(":{}", self.port) };
            format!("{} · {}{port}", self.protocol.short(), self.host)
        }
    }

    /// Convert bookmarks from 0.1.x (separate Bucket / Endpoint fields) to the
    /// Cyberduck-style layout (server + bucket as first folder of Path).
    pub fn migrate(&mut self) {
        if !self.protocol.is_cloud() {
            return;
        }
        if !self.endpoint.trim().is_empty() {
            self.host = self.endpoint.trim().trim_end_matches('/').to_string();
        }
        if !self.bucket.trim().is_empty() {
            let rest = self.path.trim().trim_start_matches('/');
            self.path = if rest.is_empty() { format!("/{}", self.bucket.trim()) } else { format!("/{}/{}", self.bucket.trim(), rest) };
        }
        if self.host.trim().is_empty() && self.protocol != Protocol::AzureBlob {
            self.host = crate::cloud::default_host(self.protocol).to_string();
        }
        if self.port == 0 || self.port == 22 {
            self.port = 443;
        }
        self.endpoint.clear();
        self.bucket.clear();
        self.bucket_id.clear();
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.host.trim().is_empty() && !(self.protocol == Protocol::AzureBlob && !self.username.trim().is_empty()) {
            return Err("Server is required".into());
        }
        if self.protocol == Protocol::Sftp && self.ssh_auth == SshAuth::PrivateKey && self.key_path.trim().is_empty() {
            return Err("Choose a private key file".into());
        }
        if self.protocol == Protocol::AzureBlob && self.username.trim().is_empty() {
            return Err("Account name is required".into());
        }
        Ok(())
    }

    /// The connection as a URL, like the clickable URL in Cyberduck's bookmark window.
    pub fn url(&self) -> String {
        let path = if self.path.trim().is_empty() { "/".to_string() } else { norm_path(self.path.trim()) };
        if self.protocol.is_cloud() {
            let base = crate::cloud::base_url(self);
            return format!("{}{}", base, if path == "/" { String::new() } else { path });
        }
        let scheme = match self.protocol {
            Protocol::Sftp => "sftp",
            Protocol::Ftp => "ftp",
            Protocol::Ftps => "ftps",
            Protocol::WebDav => "http",
            _ => "https",
        };
        let user = if self.username.trim().is_empty() || matches!(self.protocol, Protocol::WebDav | Protocol::WebDavs) {
            String::new()
        } else {
            format!("{}@", self.username.trim())
        };
        let host = if self.host.contains(':') && !self.host.starts_with('[') { format!("[{}]", self.host) } else { self.host.clone() };
        let port = if self.port == 0 || self.port == self.protocol.default_port() { String::new() } else { format!(":{}", self.port) };
        format!("{scheme}://{user}{}{port}{path}", if host.is_empty() { "host".into() } else { host })
    }
}

#[derive(Debug, Clone)]
pub struct RemoteEntry {
    pub name: String,
    /// Absolute remote path, always starting with `/`. Directories have no trailing slash.
    pub path: String,
    pub is_dir: bool,
    pub size: Option<u64>,
    /// Unix seconds.
    pub modified: Option<i64>,
    /// Unix permission bits, when the protocol provides them.
    pub permissions: Option<u32>,
    /// A symbolic link (SFTP/FTP). Links are deleted as links and never recursed into.
    pub is_link: bool,
    /// How exact `modified` is, in seconds (some FTP servers only report minutes or days).
    pub prec: u32,
}

/// Normalise a remote path to `/a/b` form (no trailing slash, `/` for root).
pub fn norm_path(p: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for seg in p.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            s => parts.push(s),
        }
    }
    format!("/{}", parts.join("/"))
}

pub fn join_path(dir: &str, name: &str) -> String {
    norm_path(&format!("{}/{}", dir, name))
}

pub fn parent_path(p: &str) -> String {
    let p = norm_path(p);
    match p.rfind('/') {
        Some(0) | None => "/".into(),
        Some(i) => p[..i].to_string(),
    }
}

pub fn file_name(p: &str) -> String {
    let p = norm_path(p);
    p.rsplit('/').next().unwrap_or("").to_string()
}

/// A server file name made safe to use as one local file name: never a path
/// separator, never `.`/`..`, and on Windows none of the characters or device
/// names Windows forbids (they become `_`).
pub fn local_name(name: &str) -> String {
    let bad = |c: char| c == '/' || c == '\0' || (cfg!(windows) && (c < ' ' || matches!(c, '\\' | '<' | '>' | ':' | '"' | '|' | '?' | '*')));
    let mut s: String = name.chars().map(|c| if bad(c) { '_' } else { c }).collect();
    if cfg!(windows) {
        // Windows silently drops trailing dots and spaces ("a." would become "a").
        let keep = s.trim_end_matches(['.', ' ']).len();
        let tail = s.len() - keep;
        s.truncate(keep);
        s.push_str(&"_".repeat(tail));
        let stem = s.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
        let number = |s: &str| s.chars().count() == 1 && s.chars().all(|c| c.is_ascii_digit() || matches!(c, '¹' | '²' | '³'));
        let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
            || stem.strip_prefix("COM").or(stem.strip_prefix("LPT")).is_some_and(number);
        if reserved {
            s.insert(0, '_');
        }
    }
    if s.is_empty() || s == "." || s == ".." {
        s = format!("_{s}");
    }
    s
}

/// `file (3).txt`
pub fn numbered(name: &str, i: u32) -> String {
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 => name.split_at(i),
        _ => (name, ""),
    };
    format!("{stem} ({i}){ext}")
}

/// The first of `file.txt`, `file (1).txt`, `file (2).txt`, … that isn't taken.
pub fn unique_name(name: &str, taken: impl Fn(&str) -> bool) -> String {
    if !taken(name) {
        return name.to_string();
    }
    (1u32..).map(|i| numbered(name, i)).find(|n| !taken(n)).unwrap()
}

/// Like `unique_name`, for a folder: `v1.2` becomes `v1.2 (1)`.
pub fn unique_dir_name(name: &str, taken: impl Fn(&str) -> bool) -> String {
    if !taken(name) {
        return name.to_string();
    }
    (1u32..).map(|i| format!("{name} ({i})")).find(|n| !taken(n)).unwrap()
}

/// A server-relative path (`a/b/c`) as a safe local relative path.
pub fn local_rel(rel: &str) -> std::path::PathBuf {
    rel.split('/').filter(|c| !c.is_empty()).map(local_name).collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn unique_names() {
        let taken = ["a.txt", "a (1).txt", "noext", ".hidden", "x.tar.gz"];
        let f = |n: &str| unique_name(n, |c| taken.contains(&c));
        assert_eq!(f("b.txt"), "b.txt");
        assert_eq!(f("a.txt"), "a (2).txt");
        assert_eq!(f("noext"), "noext (1)");
        assert_eq!(f(".hidden"), ".hidden (1)");
        assert_eq!(f("x.tar.gz"), "x.tar (1).gz");
    }

    #[test]
    fn local_names_are_safe() {
        assert_eq!(local_name("report.pdf"), "report.pdf");
        // Windows can't store names ending in dots, so there they become underscores.
        assert_eq!(local_name(".."), if cfg!(windows) { "__" } else { "_.." });
        assert_eq!(local_name("."), if cfg!(windows) { "_" } else { "_." });
        assert_eq!(local_name(""), "_");
        assert_eq!(local_name("a/b"), "a_b");
        let p = local_rel("dir/../x/./y");
        assert!(p.components().all(|c| matches!(c, std::path::Component::Normal(_))), "{p:?}");
        if cfg!(windows) {
            assert_eq!(local_name("..\\..\\evil.exe"), ".._.._evil.exe");
            assert_eq!(local_name("a:b?c*.txt"), "a_b_c_.txt");
            assert_eq!(local_name("con.txt"), "_con.txt");
            assert_eq!(local_name("COM1"), "_COM1");
            assert_eq!(local_name("name. "), "name__");
            assert_eq!(local_name("COM10"), "COM10");
        } else {
            assert_eq!(local_name("a:b?c*.txt"), "a:b?c*.txt");
            assert_eq!(local_name("..\\evil"), "..\\evil");
        }
    }

    use super::*;

    #[test]
    fn paths() {
        assert_eq!(norm_path(""), "/");
        assert_eq!(norm_path("a/b/"), "/a/b");
        assert_eq!(norm_path("/a/./b/../c"), "/a/c");
        assert_eq!(join_path("/", "x"), "/x");
        assert_eq!(parent_path("/a/b"), "/a");
        assert_eq!(parent_path("/a"), "/");
        assert_eq!(file_name("/a/b.txt"), "b.txt");
    }
}

/// Parse a URL or Quick Connect string into a bookmark.
///
/// Understands `sftp://user@host:2222/var/www`, `ftp://host`, `ftps://…`, `davs://host/dav`,
/// a bare `user@host` (SFTP), and cloud links such as `s3://bucket/dir`,
/// `https://s3.amazonaws.com/bucket`, `https://bucket.s3.eu-west-1.amazonaws.com/dir`,
/// `https://account.blob.core.windows.net/container`, `gs://bucket`, `b2://bucket`.
/// `current` is the protocol already selected in a form: an `http(s)://` URL keeps it
/// when it's a cloud protocol (so a MinIO URL stays S3).
pub fn parse_url(input: &str, current: Option<Protocol>) -> Option<Bookmark> {
    let s = input.trim();
    if s.is_empty() {
        return None;
    }
    let (scheme, rest) = match s.find("://") {
        Some(i) => (s[..i].to_ascii_lowercase(), &s[i + 3..]),
        None => ("sftp".to_string(), s),
    };
    let (authority, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, ""),
    };
    let path = path.split(['?', '#']).next().unwrap_or("");
    let (user, hostport) = match authority.rfind('@') {
        Some(i) => (&authority[..i], &authority[i + 1..]),
        None => ("", authority),
    };
    let (host, port): (&str, Option<u16>) = if let Some(stripped) = hostport.strip_prefix('[') {
        match stripped.find(']') {
            Some(e) => (&stripped[..e], stripped[e + 1..].strip_prefix(':').and_then(|p| p.parse().ok())),
            None => (hostport, None),
        }
    } else {
        match hostport.rfind(':') {
            Some(i) => (&hostport[..i], hostport[i + 1..].parse().ok()),
            None => (hostport, None),
        }
    };
    let host_l = host.to_ascii_lowercase();

    // Cloud schemes: the authority is the bucket (Azure: the account).
    let cloud_scheme = match scheme.as_str() {
        "s3" => Some(Protocol::S3),
        "gs" | "gcs" => Some(Protocol::Gcs),
        "b2" => Some(Protocol::B2),
        "azure" | "azblob" => Some(Protocol::AzureBlob),
        _ => None,
    };
    if let Some(p) = cloud_scheme {
        if authority.is_empty() {
            return None;
        }
        let mut bm = Bookmark { protocol: p, port: 443, ..Default::default() };
        if p == Protocol::AzureBlob {
            bm.username = authority.to_string();
            bm.host = format!("{authority}.blob.core.windows.net");
            bm.path = path.to_string();
        } else {
            bm.host = crate::cloud::default_host(p).to_string();
            bm.path = format!("/{authority}{path}");
        }
        bm.path = if bm.path.trim_matches('/').is_empty() { String::new() } else { norm_path(&bm.path) };
        return Some(bm);
    }

    // http(s) links to cloud services.
    if scheme == "http" || scheme == "https" {
        let detected = if host_l.ends_with(".amazonaws.com") || host_l == "amazonaws.com" {
            Some(Protocol::S3)
        } else if host_l.ends_with(".blob.core.windows.net") {
            Some(Protocol::AzureBlob)
        } else if host_l == "storage.googleapis.com" {
            Some(Protocol::Gcs)
        } else if host_l.ends_with("backblazeb2.com") {
            Some(Protocol::B2)
        } else {
            current.filter(|c| c.is_cloud())
        };
        if let Some(p) = detected {
            if host.is_empty() {
                return None;
            }
            let mut bm = Bookmark { protocol: p, port: 443, ..Default::default() };
            let mut path = path.to_string();
            let mut host = host.to_string();
            if p == Protocol::S3 && host_l.ends_with(".amazonaws.com") {
                // bucket.s3.amazonaws.com / bucket.s3.region.amazonaws.com / s3.region.amazonaws.com
                let labels: Vec<&str> = host_l.trim_end_matches(".amazonaws.com").split('.').collect();
                if let Some(pos) = labels.iter().position(|l| *l == "s3" || l.starts_with("s3-")) {
                    if pos > 0 {
                        let bucket = labels[..pos].join(".");
                        path = format!("/{bucket}{path}");
                    }
                    if let Some(region) = labels.get(pos + 1) {
                        if *region != "dualstack" {
                            bm.region = region.to_string();
                        }
                    }
                    host = "s3.amazonaws.com".into();
                }
            }
            if p == Protocol::AzureBlob {
                bm.username = host.split('.').next().unwrap_or_default().to_string();
            }
            match (scheme.as_str(), port) {
                ("http", Some(80) | None) => bm.port = 80,
                ("http", Some(pt)) => host = format!("http://{host}:{pt}"),
                (_, Some(pt)) => bm.port = pt,
                _ => {}
            }
            bm.host = host;
            bm.path = if path.trim_matches('/').is_empty() { String::new() } else { norm_path(&pct_decode(&path)) };
            return Some(bm);
        }
    }

    let protocol = match scheme.as_str() {
        "sftp" | "ssh" | "scp" => Protocol::Sftp,
        "ftp" => Protocol::Ftp,
        "ftps" => Protocol::Ftps,
        "dav" | "webdav" | "http" => Protocol::WebDav,
        "davs" | "webdavs" | "https" => Protocol::WebDavs,
        _ => return None,
    };
    if host.is_empty() {
        return None;
    }
    Some(Bookmark {
        protocol,
        host: host.to_string(),
        port: port.unwrap_or(protocol.default_port()),
        username: pct_decode(user),
        path: if path.trim_matches('/').is_empty() { String::new() } else { pct_decode(path) },
        ..Default::default()
    })
}

pub fn parse_quick_connect(input: &str) -> Option<Bookmark> {
    parse_url_secret(input, None).map(|(b, _)| b)
}

/// Like `parse_url`, but also returns a password given as `user:password@host`
/// (any scheme, including `s3://KEY:SECRET@bucket`). The password is split off so it never
/// ends up in the (saved, plain-text) username. A `/` or `@` inside a password must be
/// written percent-encoded (`%2F`, `%40`), as in any URL.
pub fn parse_url_secret(input: &str, current: Option<Protocol>) -> Option<(Bookmark, Option<String>)> {
    let s = input.trim();
    let (prefix, rest) = match s.find("://") {
        Some(i) => (&s[..i + 3], &s[i + 3..]),
        None => ("", s),
    };
    let auth_end = rest.find('/').unwrap_or(rest.len());
    let authority = &rest[..auth_end];
    let (user, pass, cleaned) = match authority.rfind('@') {
        Some(a) => {
            let info = &authority[..a];
            let (u, p) = match info.split_once(':') {
                Some((u, p)) => (u, Some(pct_decode(p))),
                None => (info, None),
            };
            (Some(pct_decode(u)), p, format!("{prefix}{}{}", &authority[a + 1..], &rest[auth_end..]))
        }
        None => (None, None, s.to_string()),
    };
    let mut bm = parse_url(&cleaned, current)?;
    if let Some(u) = user.filter(|u| !u.is_empty()) {
        bm.username = u;
    }
    Some((bm, pass.filter(|p| !p.is_empty())))
}

pub fn pct_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

pub fn pct_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        // Work on bytes: slicing the &str here could split a multi-byte character and panic.
        if b[i] == b'%' && i + 2 < b.len() {
            if let Some(v) = std::str::from_utf8(&b[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod qc_tests {
    use super::*;
    #[test]
    fn quick_connect() {
        let b = parse_quick_connect("sftp://bob@example.com:2222/var/www").unwrap();
        assert_eq!((b.protocol, b.host.as_str(), b.port, b.username.as_str(), b.path.as_str()),
            (Protocol::Sftp, "example.com", 2222, "bob", "/var/www"));
        let b = parse_quick_connect("alice@10.0.0.5").unwrap();
        assert_eq!((b.protocol, b.port, b.username.as_str()), (Protocol::Sftp, 22, "alice"));
        let b = parse_quick_connect("ftps://ftp.example.org").unwrap();
        assert_eq!((b.protocol, b.port), (Protocol::Ftps, 21));
        let b = parse_quick_connect("s3://my-bucket/photos").unwrap();
        assert_eq!((b.protocol, b.host.as_str(), b.path.as_str()), (Protocol::S3, "s3.amazonaws.com", "/my-bucket/photos"));
        // The URL from the Cyberduck bookmark window.
        let b = parse_quick_connect("https://s3.amazonaws.com/example-bucket").unwrap();
        assert_eq!((b.protocol, b.host.as_str(), b.port, b.path.as_str()), (Protocol::S3, "s3.amazonaws.com", 443, "/example-bucket"));
        assert_eq!(b.url(), "https://s3.amazonaws.com/example-bucket");
        let b = parse_quick_connect("https://photos.s3.eu-west-1.amazonaws.com/2024").unwrap();
        assert_eq!((b.host.as_str(), b.region.as_str(), b.path.as_str()), ("s3.amazonaws.com", "eu-west-1", "/photos/2024"));
        let b = parse_quick_connect("https://acct.blob.core.windows.net/cont").unwrap();
        assert_eq!((b.protocol, b.username.as_str(), b.path.as_str()), (Protocol::AzureBlob, "acct", "/cont"));
        // MinIO-style URL typed while S3 is selected stays S3.
        let b = parse_url("http://127.0.0.1:9000/bkt", Some(Protocol::S3)).unwrap();
        assert_eq!((b.protocol, b.host.as_str(), b.path.as_str()), (Protocol::S3, "http://127.0.0.1:9000", "/bkt"));
        assert_eq!(b.url(), "http://127.0.0.1:9000/bkt");
        // …but the same URL with WebDAV selected is WebDAV.
        assert_eq!(parse_url("http://127.0.0.1:9000/bkt", Some(Protocol::WebDav)).unwrap().protocol, Protocol::WebDav);
        let b = parse_quick_connect("sftp://bob@example.com:2222/var/www").unwrap();
        assert_eq!(b.url(), "sftp://bob@example.com:2222/var/www");
        // Old 0.1.x bookmark with a separate Bucket field.
        let mut old = Bookmark { protocol: Protocol::S3, host: "s3.amazonaws.com".into(), port: 443, bucket: "example-bucket".into(), ..Default::default() };
        old.migrate();
        assert_eq!((old.path.as_str(), old.bucket.as_str()), ("/example-bucket", ""));
        assert!(parse_quick_connect("gopher://x").is_none());
    }
}

#[cfg(test)]
mod review_tests {
    use super::*;
    #[test]
    fn percent_decode_never_panics() {
        assert_eq!(pct_decode("/docs/50%aü.txt"), "/docs/50%aü.txt");
        assert_eq!(pct_decode("a%20b"), "a b");
        assert_eq!(pct_decode("100%"), "100%");
    }
    #[test]
    fn url_password_is_split_off() {
        let (b, pw) = parse_url_secret("sftp://bob:hunter2@host/x", None).unwrap();
        assert_eq!((b.username.as_str(), pw.as_deref(), b.path.as_str()), ("bob", Some("hunter2"), "/x"));
        let (b, pw) = parse_url_secret("s3://AKID:SeCrEt@my-bucket/dir", None).unwrap();
        assert_eq!((b.username.as_str(), pw.as_deref(), b.path.as_str()), ("AKID", Some("SeCrEt"), "/my-bucket/dir"));
        let (b, pw) = parse_url_secret("ftp://u:pa%2Fss@h/", None).unwrap();
        assert_eq!((b.username.as_str(), pw.as_deref(), b.host.as_str()), ("u", Some("pa/ss"), "h"));
        // Never in the username, whichever parser is used.
        assert_eq!(parse_quick_connect("sftp://bob:hunter2@host").unwrap().username, "bob");
        let (b, pw) = parse_url_secret("alice@10.0.0.5", None).unwrap();
        assert_eq!((b.username.as_str(), pw), ("alice", None));
    }
}
