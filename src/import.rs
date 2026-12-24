//! Taking over the sites of other programs: FileZilla, WinSCP, Cyberduck and ssh.
//!
//! Only the files they keep on this computer are read, nothing is changed in them.

use crate::model::{Bookmark, Protocol, SshAuth};
use crate::store::dirs_home;
use anyhow::{anyhow, bail, Context, Result};
use quick_xml::events::Event;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// A site as it was in the other program.
#[derive(Debug, Clone)]
pub struct Site {
    pub bm: Bookmark,
    pub password: Option<String>,
}

/// What was found in one place.
#[derive(Debug, Clone)]
pub struct Found {
    /// "FileZilla"
    pub program: &'static str,
    pub place: String,
    pub sites: Vec<Site>,
    /// Sites this program can't use, with the reason.
    pub left_out: Vec<String>,
    /// Passwords that can't be read.
    pub locked: usize,
}

impl Found {
    fn new(program: &'static str, place: &Path) -> Found {
        Found { program, place: place.display().to_string(), sites: vec![], left_out: vec![], locked: 0 }
    }
    pub fn passwords(&self) -> usize {
        self.sites.iter().filter(|s| s.password.is_some()).count()
    }
}

/// Look in the usual places.
pub fn look_around() -> Vec<Found> {
    let mut out = Vec::new();
    for p in filezilla_places() {
        out.extend(read(&p).ok());
    }
    #[cfg(windows)]
    out.extend(winscp_registry());
    for p in winscp_places() {
        out.extend(read(&p).ok());
    }
    for d in duck_places() {
        out.extend(duck_folder(&d));
    }
    out.extend(ssh_config());
    out.retain(|f| !f.sites.is_empty() || !f.left_out.is_empty());
    out
}

fn env_dir(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from)
}

fn existing(all: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut seen: Vec<PathBuf> = Vec::new();
    for p in all {
        if p.exists() && !seen.contains(&p) {
            seen.push(p);
        }
    }
    seen
}

fn filezilla_places() -> Vec<PathBuf> {
    let home = dirs_home();
    let mut dirs = vec![
        env_dir("XDG_CONFIG_HOME").unwrap_or_else(|| home.join(".config")).join("filezilla"),
        home.join(".config/filezilla"),
        home.join(".filezilla"),
        home.join(".var/app/org.filezillaproject.Filezilla/config/filezilla"),
    ];
    dirs.extend(env_dir("APPDATA").map(|d| d.join("FileZilla")));
    existing(dirs.into_iter().map(|d| d.join("sitemanager.xml")).collect())
}

fn winscp_places() -> Vec<PathBuf> {
    let mut all: Vec<PathBuf> = env_dir("APPDATA").map(|d| d.join("WinSCP.ini")).into_iter().collect();
    all.extend(["ProgramFiles(x86)", "ProgramFiles", "LOCALAPPDATA"].iter().filter_map(|n| env_dir(n)).map(|d| d.join("WinSCP").join("WinSCP.ini")));
    // Under Wine.
    let users = dirs_home().join(".wine/drive_c/users");
    all.extend(std::fs::read_dir(users).into_iter().flatten().flatten().map(|u| u.path().join("AppData/Roaming/WinSCP.ini")));
    existing(all)
}

fn duck_places() -> Vec<PathBuf> {
    let home = dirs_home();
    let mut all = vec![
        home.join("Library/Group Containers/G69SCX94XU.duck/Library/Application Support/duck/Bookmarks"),
        home.join("Library/Application Support/Cyberduck/Bookmarks"),
        home.join(".duck/Bookmarks"),
    ];
    all.extend(env_dir("APPDATA").map(|d| d.join("Cyberduck").join("Bookmarks")));
    existing(all)
}

/// Read a file the user chose, or that was found.
pub fn read(p: &Path) -> Result<Found> {
    if p.is_dir() {
        return duck_folder(p).ok_or_else(|| anyhow!("There are no Cyberduck bookmarks in this folder"));
    }
    let raw = std::fs::read(p).with_context(|| format!("Cannot read {}", p.display()))?;
    let text = decode(&raw);
    let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    if ext == "duck" || text.contains("<plist") && text.contains("<key>Hostname</key>") {
        let mut f = Found::new("Cyberduck", p);
        duck(&text, &mut f)?;
        return Ok(f);
    }
    if text.contains("<FileZilla3") || text.contains("<Servers") {
        return filezilla(&text, p);
    }
    if text.contains("[Sessions\\") || text.contains("\\Sessions\\") {
        return Ok(winscp(&text, p));
    }
    bail!("“{}” isn't a list of sites from FileZilla, WinSCP or Cyberduck", p.display())
}

/// Text files from Windows can have two bytes per letter.
fn decode(raw: &[u8]) -> String {
    match raw {
        [0xff, 0xfe, rest @ ..] => String::from_utf16_lossy(&rest.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<_>>()),
        [0xef, 0xbb, 0xbf, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        _ => String::from_utf8_lossy(raw).into_owned(),
    }
}

// ------------------------------------------------------------------ XML

#[derive(Debug, Default)]
struct Node {
    name: String,
    attrs: HashMap<String, String>,
    text: String,
    inside: Vec<Node>,
}

impl Node {
    fn get(&self, name: &str) -> Option<&Node> {
        self.inside.iter().find(|n| n.name == name)
    }
    fn text(&self, name: &str) -> String {
        self.get(name).map(|n| n.text.trim().to_string()).unwrap_or_default()
    }
}

fn parse_xml(s: &str) -> Result<Node> {
    let mut r = quick_xml::Reader::from_str(s);
    let mut open = vec![Node::default()];
    let start = |e: &quick_xml::events::BytesStart| {
        let mut n = Node { name: String::from_utf8_lossy(e.name().as_ref()).into_owned(), ..Default::default() };
        for a in e.attributes().flatten() {
            n.attrs.insert(String::from_utf8_lossy(a.key.as_ref()).into_owned(), String::from_utf8_lossy(&a.value).into_owned());
        }
        n
    };
    loop {
        match r.read_event()? {
            Event::Start(e) => {
                if open.len() > 200 {
                    bail!("The file is damaged");
                }
                open.push(start(&e));
            }
            Event::Empty(e) => open.last_mut().unwrap().inside.push(start(&e)),
            Event::End(_) => {
                let n = open.pop().unwrap();
                open.last_mut().ok_or_else(|| anyhow!("The file is damaged"))?.inside.push(n);
            }
            Event::Text(t) => open.last_mut().unwrap().text.push_str(&t.decode()?),
            Event::CData(t) => open.last_mut().unwrap().text.push_str(&t.decode()?),
            Event::GeneralRef(g) => {
                let name = g.decode()?.into_owned();
                let c = match g.resolve_char_ref()? {
                    Some(c) => c.to_string(),
                    None => quick_xml::escape::resolve_predefined_entity(&name).unwrap_or_default().to_string(),
                };
                open.last_mut().unwrap().text.push_str(&c);
            }
            Event::Eof => break,
            _ => {}
        }
    }
    if open.len() != 1 {
        bail!("The file isn't complete");
    }
    Ok(open.pop().unwrap())
}

// ------------------------------------------------------------------ FileZilla

fn filezilla(text: &str, p: &Path) -> Result<Found> {
    let root = parse_xml(text)?;
    let mut f = Found::new("FileZilla", p);
    let top = root.get("FileZilla3").unwrap_or(&root);
    let servers = top.get("Servers").ok_or_else(|| anyhow!("There are no sites in this file"))?;
    filezilla_folder(servers, "", &mut f);
    Ok(f)
}

fn filezilla_folder(n: &Node, folder: &str, f: &mut Found) {
    for c in &n.inside {
        match c.name.as_str() {
            "Folder" => {
                // Its name is the text next to what's inside.
                let name = c.text.trim().replace('/', "-");
                let sub = [folder, &name].iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join("/");
                filezilla_folder(c, &sub, f);
            }
            "Server" => filezilla_site(c, folder, f),
            _ => {}
        }
    }
}

fn filezilla_site(n: &Node, folder: &str, f: &mut Found) {
    let name = Some(n.text("Name")).filter(|t| !t.is_empty()).unwrap_or_else(|| n.text.trim().to_string());
    let host = n.text("Host");
    let protocol = match n.text("Protocol").as_str() {
        "" | "0" | "6" => Protocol::Ftp,
        "1" => Protocol::Sftp,
        "3" | "4" => Protocol::Ftps,
        "7" => Protocol::S3,
        "9" => Protocol::WebDavs,
        "11" => Protocol::AzureBlob,
        "17" => Protocol::B2,
        "19" => Protocol::WebDav,
        _ => {
            f.left_out.push(if name.is_empty() { host } else { name });
            return;
        }
    };
    let mut bm = Bookmark { name, protocol, folder: folder.into(), port: n.text("Port").parse().unwrap_or(protocol.default_port()), username: n.text("User"), ..site(&host) };
    let key = n.text("Keyfile");
    match n.text("Logontype").as_str() {
        "0" if matches!(protocol, Protocol::Ftp | Protocol::Ftps) => bm.username = "anonymous".into(),
        "5" if !key.is_empty() => (bm.ssh_auth, bm.key_path) = (SshAuth::PrivateKey, key),
        _ => {}
    }
    bm.path = filezilla_path(&n.text("RemoteDir"));
    let mut password = None;
    if let Some(p) = n.get("Pass").filter(|p| !p.text.trim().is_empty()) {
        password = match p.attrs.get("encoding").map(String::as_str) {
            None => Some(p.text.clone()),
            Some("base64") => {
                use base64::Engine;
                base64::engine::general_purpose::STANDARD.decode(p.text.trim()).ok().and_then(|b| String::from_utf8(b).ok())
            }
            // Behind a master password.
            _ => None,
        };
        f.locked += password.is_none() as usize;
    }
    f.sites.push(Site { bm, password });
}

/// "1 0 3 www 4 html" is /www/html: a kind, a prefix, and then each folder after its length.
fn filezilla_path(s: &str) -> String {
    let chars: Vec<char> = s.trim().chars().collect();
    let mut at = 0;
    let mut number = || -> Option<usize> {
        let from = at;
        while at < chars.len() && chars[at].is_ascii_digit() {
            at += 1;
        }
        let n = chars[from..at].iter().collect::<String>().parse().ok()?;
        at += 1; // the space
        Some(n)
    };
    let _kind = number();
    let Some(prefix) = number() else { return String::new() };
    let mut out = String::new();
    let mut at = at + if prefix > 0 { prefix + 1 } else { 0 };
    while at < chars.len() {
        let from = at;
        while at < chars.len() && chars[at].is_ascii_digit() {
            at += 1;
        }
        let Ok(n) = chars[from..at].iter().collect::<String>().parse::<usize>() else { return String::new() };
        let part: String = chars.iter().skip(at + 1).take(n).collect();
        if part.is_empty() {
            return String::new();
        }
        out.push('/');
        out.push_str(&part);
        at += n + 2;
    }
    if out.is_empty() && !s.trim().is_empty() { "/".into() } else { out }
}

fn site(host: &str) -> Bookmark {
    Bookmark { host: host.trim().to_string(), save_secret: false, ..Default::default() }
}

// ------------------------------------------------------------------ WinSCP

/// WinSCP.ini, or what the registry editor exports. Each session has a section.
fn winscp(text: &str, p: &Path) -> Found {
    let mut f = Found::new("WinSCP", p);
    let mut all: Vec<(String, HashMap<String, String>)> = Vec::new();
    for l in text.lines().map(str::trim) {
        if let Some(name) = l.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            let name = name.strip_prefix("Sessions\\").or_else(|| name.split_once("\\Sessions\\").map(|n| n.1)).unwrap_or("");
            all.push((name.to_string(), HashMap::new()));
        } else if let (Some((k, v)), Some(last)) = (l.split_once('='), all.last_mut()) {
            let k = k.trim_matches('"').to_string();
            let v = match v.strip_prefix("dword:") {
                Some(hex) => u32::from_str_radix(hex, 16).unwrap_or(0).to_string(),
                None => match v.strip_prefix('"').and_then(|v| v.strip_suffix('"')) {
                    // In a file from the registry.
                    Some(v) => v.replace("\\\\", "\\").replace("\\\"", "\""),
                    None => v.to_string(),
                },
            };
            last.1.insert(k, v);
        }
    }
    for (name, s) in all {
        if name.is_empty() || name == "Default%20Settings" {
            continue;
        }
        let get = |k: &str| s.get(k).map(|v| unescape(v)).unwrap_or_default();
        let num = |k: &str| s.get(k).and_then(|v| v.parse::<u32>().ok());
        let full = unescape(&name);
        let (folder, name) = full.rsplit_once('/').map(|(a, b)| (a.to_string(), b.to_string())).unwrap_or((String::new(), full));
        let host = get("HostName");
        if host.is_empty() {
            continue;
        }
        let ftps = num("Ftps").unwrap_or(0);
        let protocol = match num("FSProtocol") {
            None | Some(0..=2) => Protocol::Sftp,
            Some(5) if ftps > 0 => Protocol::Ftps,
            Some(5) => Protocol::Ftp,
            Some(6) if ftps > 0 => Protocol::WebDavs,
            Some(6) => Protocol::WebDav,
            Some(7) => Protocol::S3,
            _ => {
                f.left_out.push(name);
                continue;
            }
        };
        let port = num("PortNumber").and_then(|p| u16::try_from(p).ok()).unwrap_or(protocol.default_port());
        let mut bm = Bookmark { name, protocol, folder, port, username: get("UserName"), path: get("RemoteDirectory"), ..site(&host) };
        let key = get("PublicKeyFile");
        if protocol == Protocol::Sftp && !key.is_empty() {
            (bm.ssh_auth, bm.key_path) = (SshAuth::PrivateKey, key);
        }
        if num("Tunnel") == Some(1) && !get("TunnelHostName").is_empty() {
            let (u, p) = (get("TunnelUserName"), num("TunnelPortNumber").unwrap_or(22));
            bm.jump = format!("{}{}:{p}", if u.is_empty() { String::new() } else { format!("{u}@") }, get("TunnelHostName"));
        }
        let kept = s.get("Password").filter(|p| !p.is_empty());
        let password = kept.and_then(|p| winscp_password(p, &format!("{}{host}", bm.username)));
        f.locked += (kept.is_some() && password.is_none()) as usize;
        f.sites.push(Site { bm, password });
    }
    f
}

/// "%20" is a space.
fn unescape(s: &str) -> String {
    let b = s.as_bytes();
    let (mut out, mut i) = (Vec::new(), 0);
    while i < b.len() {
        let hex = (b[i] == b'%').then(|| s.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok())).flatten();
        match hex {
            Some(c) => {
                out.push(c);
                i += 3;
            }
            None => {
                out.push(b[i]);
                i += 1;
            }
        }
    }
    let out = String::from_utf8_lossy(&out).into_owned();
    out.strip_prefix('\u{feff}').map(String::from).unwrap_or(out)
}

/// Passwords are only written so that they can't be read at a glance. With a master password
/// they're encrypted, and stay where they are.
fn winscp_password(s: &str, prefix: &str) -> Option<String> {
    let bytes: Option<Vec<u8>> = (0..s.len() / 2).map(|i| s.get(2 * i..2 * i + 2).and_then(|h| u8::from_str_radix(h, 16).ok()).map(|b| !(b ^ 0xA3))).collect();
    let mut b = bytes?.into_iter();
    let flag = b.next()?;
    let long = flag == 0xff;
    let len = if long {
        match b.next()? {
            0 => b.next()? as usize,
            2 => (b.next()? as usize) << 8 | b.next()? as usize,
            _ => return None,
        }
    } else {
        flag as usize
    };
    let skip = b.next()? as usize;
    let text: Vec<u8> = b.skip(skip).take(len).collect();
    if text.len() != len {
        return None;
    }
    let text = String::from_utf8(text).ok()?;
    if long { text.strip_prefix(prefix).map(String::from) } else { Some(text) }
}

#[cfg(windows)]
fn winscp_registry() -> Option<Found> {
    use std::os::windows::process::CommandExt;
    let key = "HKCU\\Software\\Martin Prikryl\\WinSCP 2\\Sessions";
    let file = std::env::temp_dir().join(format!("cybertux-{}.reg", uuid::Uuid::new_v4()));
    let done = std::process::Command::new("reg.exe").args(["export", key]).arg(&file).arg("/y").creation_flags(0x0800_0000).output();
    let text = std::fs::read(&file).map(|b| decode(&b));
    let _ = std::fs::remove_file(&file);
    done.ok().filter(|d| d.status.success())?;
    Some(winscp(&text.ok()?, Path::new("Windows registry")))
}

// ------------------------------------------------------------------ Cyberduck

fn duck_folder(dir: &Path) -> Option<Found> {
    let mut f = Found::new("Cyberduck", dir);
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "duck")).collect();
    files.sort();
    for p in files {
        let ok = std::fs::read(&p).map_err(anyhow::Error::from).and_then(|b| duck(&decode(&b), &mut f));
        if ok.is_err() {
            f.left_out.push(p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
        }
    }
    (!f.sites.is_empty() || !f.left_out.is_empty()).then_some(f)
}

/// One bookmark is a small property list.
fn duck(text: &str, f: &mut Found) -> Result<()> {
    let root = parse_xml(text)?;
    let dict = root.get("plist").and_then(|p| p.get("dict")).ok_or_else(|| anyhow!("This isn't a Cyberduck bookmark"))?;
    let of = |d: &Node, k: &str| -> String {
        let i = d.inside.iter().position(|n| n.name == "key" && n.text.trim() == k);
        i.and_then(|i| d.inside.get(i + 1)).map(|n| n.text.trim().to_string()).unwrap_or_default()
    };
    let node = |k: &str| dict.inside.iter().position(|n| n.name == "key" && n.text.trim() == k).and_then(|i| dict.inside.get(i + 1));
    let get = |k: &str| of(dict, k);
    let host = get("Hostname");
    let name = get("Nickname");
    let protocol = match get("Protocol").as_str() {
        "sftp" => Protocol::Sftp,
        "ftp" => Protocol::Ftp,
        "ftps" => Protocol::Ftps,
        "dav" => Protocol::WebDav,
        "davs" => Protocol::WebDavs,
        "s3" => Protocol::S3,
        "azure" => Protocol::AzureBlob,
        "googlestorage" => Protocol::Gcs,
        "b2" => Protocol::B2,
        _ => {
            f.left_out.push(if name.is_empty() { host } else { name });
            return Ok(());
        }
    };
    let mut bm = Bookmark { name, protocol, port: get("Port").parse().unwrap_or(protocol.default_port()), username: get("Username"), path: get("Path"), ..site(&host) };
    if protocol == Protocol::Gcs {
        // There it's an account at Google; here it's a key file.
        bm.project = std::mem::take(&mut bm.username);
    }
    let key = node("Private Key File Dictionary").map(|d| of(d, "Path")).filter(|p| !p.is_empty()).unwrap_or_else(|| get("Private Key File"));
    if protocol == Protocol::Sftp && !key.is_empty() {
        (bm.ssh_auth, bm.key_path) = (SshAuth::PrivateKey, key);
    }
    // The first label becomes the folder.
    bm.folder = node("Labels").and_then(|l| l.inside.first()).map(|l| l.text.trim().to_string()).unwrap_or_default();
    f.sites.push(Site { bm, password: None });
    Ok(())
}

// ------------------------------------------------------------------ ssh

fn ssh_config() -> Option<Found> {
    let file = dirs_home().join(".ssh/config");
    let mut f = Found::new("SSH configuration", &file);
    // The name is enough: address, user and keys come from there every time.
    f.sites = crate::ssh_config::names().into_iter().map(|n| Site { bm: Bookmark { name: n.clone(), protocol: Protocol::Sftp, folder: String::new(), ..site(&n) }, password: None }).collect();
    (!f.sites.is_empty()).then_some(f)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ZILLA: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<FileZilla3 version="3.66.1" platform="*nix"><Servers>
  <Server><Host>ftp.mill.example</Host><Port>21</Port><Protocol>0</Protocol><Type>0</Type><User>anna</User><Pass encoding="base64">R2VoJiFtw7xobGU=</Pass><Logontype>1</Logontype><Name>Mill &amp; Son</Name><RemoteDir>1 0 3 www 9 html docs</RemoteDir></Server>
  <Folder expanded="1">Clients
    <Folder expanded="0">Shops<Server><Host>shop.example</Host><Port>2222</Port><Protocol>1</Protocol><User>deploy</User><Keyfile>/home/anna/.ssh/shop</Keyfile><Logontype>5</Logontype><Name>Shop</Name></Server></Folder>
    <Server><Host>box.example</Host><Port>990</Port><Protocol>3</Protocol><User>x</User><Pass encoding="crypt" pubkey="k">AAAA</Pass><Logontype>1</Logontype><Name>Box</Name></Server>
    <Server><Host>drive</Host><Protocol>14</Protocol><Name>My Drive</Name></Server>
  </Folder></Servers></FileZilla3>"#;

    #[test]
    fn from_filezilla() {
        let f = filezilla(ZILLA, Path::new("x")).unwrap();
        let s = |i: usize| &f.sites[i];
        assert_eq!((s(0).bm.name.as_str(), s(0).bm.protocol, s(0).bm.path.as_str(), s(0).password.as_deref()), ("Mill & Son", Protocol::Ftp, "/www/html docs", Some("Geh&!mühle")));
        assert_eq!((s(1).bm.name.as_str(), s(1).bm.folder.as_str(), s(1).bm.port, s(1).bm.ssh_auth, s(1).bm.key_path.as_str()), ("Shop", "Clients/Shops", 2222, SshAuth::PrivateKey, "/home/anna/.ssh/shop"));
        assert_eq!((s(2).bm.protocol, s(2).bm.folder.as_str(), &s(2).password), (Protocol::Ftps, "Clients", &None));
        assert_eq!((f.sites.len(), f.left_out.as_slice(), f.locked, f.passwords()), (3, &["My Drive".to_string()][..], 1, 1));
        assert_eq!(filezilla_path("1 0 3 www 4 html"), "/www/html");
        assert_eq!(filezilla_path(""), "");
        assert_eq!(filezilla_path("1 0"), "/");
        assert_eq!(filezilla_path("1 0 9 x"), "/x");
    }

    fn hidden(text: &str, long: bool) -> String {
        let mut b = if long { vec![0xff, 0, text.len() as u8] } else { vec![text.len() as u8] };
        b.extend([2, 7, 9]);
        b.extend(text.bytes());
        b.extend([1, 2, 3]);
        b.iter().map(|c| format!("{:02X}", !c ^ 0xA3)).collect()
    }

    #[test]
    fn from_winscp() {
        let ini = format!("[Configuration\\Interface]\nFoo=1\n[Sessions\\Default%20Settings]\nHostName=x\n[Sessions\\Clients/Web%20shop]\nHostName=web.example\nPortNumber=2222\nUserName=anna\nRemoteDirectory=/var/www%20x\nPassword={}\n[Sessions\\plain]\nHostName=ftp.example\nFSProtocol=5\nPortNumber=21\nUserName=bob\nPassword={}\n[Sessions\\tls]\nHostName=t.example\nFSProtocol=5\nFtps=3\nTunnel=1\nTunnelHostName=gate\nTunnelUserName=me\nPassword=0102\n", hidden("annaweb.exampleS3cret ü", true), hidden("pw", false));
        let f = winscp(&ini, Path::new("x"));
        assert_eq!(f.sites.len(), 3);
        let s = &f.sites[0];
        assert_eq!((s.bm.name.as_str(), s.bm.folder.as_str(), s.bm.port, s.bm.path.as_str(), s.password.as_deref()), ("Web shop", "Clients", 2222, "/var/www x", Some("S3cret ü")));
        assert_eq!((f.sites[1].bm.protocol, f.sites[1].password.as_deref()), (Protocol::Ftp, Some("pw")));
        assert_eq!((f.sites[2].bm.protocol, f.sites[2].bm.port, f.sites[2].bm.jump.as_str(), f.locked), (Protocol::Ftps, 21, "me@gate:22", 1));
        let reg = "Windows Registry Editor Version 5.00\r\n\r\n[HKEY_CURRENT_USER\\Software\\Martin Prikryl\\WinSCP 2\\Sessions]\r\n\r\n[HKEY_CURRENT_USER\\Software\\Martin Prikryl\\WinSCP 2\\Sessions\\A%20b]\r\n\"HostName\"=\"h.example\"\r\n\"PortNumber\"=dword:00000017\r\n\"PublicKeyFile\"=\"C:%5Ckeys%5Ca.ppk\"\r\n";
        let f = winscp(reg, Path::new("x"));
        assert_eq!((f.sites[0].bm.name.as_str(), f.sites[0].bm.port, f.sites[0].bm.key_path.as_str()), ("A b", 23, "C:\\keys\\a.ppk"));
    }

    #[test]
    fn from_cyberduck() {
        let x = r#"<?xml version="1.0"?><!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict><key>Protocol</key><string>sftp</string><key>Nickname</key><string>Mill</string><key>UUID</key><string>1</string><key>Hostname</key><string>mill.example</string><key>Port</key><string>2200</string><key>Username</key><string>anna</string><key>Path</key><string>/srv</string><key>Private Key File Dictionary</key><dict><key>Path</key><string>~/.ssh/mill</string></dict><key>Labels</key><array><string>Work</string></array></dict></plist>"#;
        let mut f = Found::new("Cyberduck", Path::new("x"));
        duck(x, &mut f).unwrap();
        let b = &f.sites[0].bm;
        assert_eq!((b.name.as_str(), b.host.as_str(), b.port, b.path.as_str(), b.key_path.as_str(), b.folder.as_str()), ("Mill", "mill.example", 2200, "/srv", "~/.ssh/mill", "Work"));
        duck(&x.replace("sftp", "onedrive"), &mut f).unwrap();
        assert_eq!(f.left_out, ["Mill"]);
        assert!(duck("<html></html>", &mut f).is_err());
    }
}
