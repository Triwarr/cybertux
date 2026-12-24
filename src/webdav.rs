//! Native WebDAV backend (HTTP and HTTPS) built on reqwest, with streaming
//! uploads/downloads, basic authentication and optional self-signed certificates.

use crate::limits;
use crate::model::{file_name, join_path, norm_path, pct_decode, pct_encode, Bookmark, Protocol, RemoteEntry};
use crate::net::{lost, root_cause, untrusted_certificate, LoginRefused};
use crate::remote::{guard, NoResume, Progress, SendError, Version, STALL};
use anyhow::{anyhow, bail, Context, Result};
use futures::StreamExt;
use quick_xml::events::Event as XmlEvent;
use reqwest::{header, Client, Method, Response, StatusCode};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::AsyncWriteExt;

pub struct DavRemote {
    client: Client,
    /// For what the server does by itself (copy, move, delete): with a lot of data its
    /// answer can take long.
    patient: Client,
    /// For uploads: the time without an answer counts from the start, so no limit here.
    uploads: Client,
    /// `https://host:port` (no trailing slash).
    origin: String,
    user: String,
    password: String,
    /// The server doesn't let us set dates: don't keep asking.
    no_dates: AtomicBool,
    /// Files can't be renamed after uploading them here.
    pub no_temp: AtomicBool,
}

const PROPFIND_BODY: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<d:propfind xmlns:d="DAV:"><d:prop><d:resourcetype/><d:getcontentlength/><d:getlastmodified/><d:getetag/></d:prop></d:propfind>"#;

/// The server said no.
#[derive(Debug)]
pub struct HttpError {
    pub status: StatusCode,
    message: String,
}

impl std::fmt::Display for HttpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for HttpError {}

pub fn status_of(e: &anyhow::Error) -> Option<StatusCode> {
    e.chain().find_map(|c| c.downcast_ref::<HttpError>()).map(|h| h.status)
}

fn refusal(st: StatusCode, what: &str, user: &str) -> anyhow::Error {
    if st == StatusCode::UNAUTHORIZED {
        return LoginRefused(format!("Authentication failed (401 Unauthorized) for {user}")).into();
    }
    let message = match st {
        StatusCode::FORBIDDEN => format!("{what}: permission denied (403 Forbidden)"),
        StatusCode::NOT_FOUND => format!("{what}: not found (404)"),
        StatusCode::METHOD_NOT_ALLOWED if what.starts_with("Creating") => format!("{what}: not allowed (405); does it already exist?"),
        StatusCode::METHOD_NOT_ALLOWED if what.starts_with("Listing") => format!(
            "{what}: the server doesn't allow it (405). Apache servers answer this for a folder with an index page (index.html), unless “DirectoryIndex disabled” is set for WebDAV."
        ),
        StatusCode::METHOD_NOT_ALLOWED => format!("{what}: not allowed (405)"),
        StatusCode::CONFLICT => format!("{what}: conflict (409); the parent folder may not exist"),
        StatusCode::PRECONDITION_FAILED => format!("{what}: the destination already exists (412)"),
        StatusCode::LOCKED => format!("{what}: it's locked by another program (423)"),
        StatusCode::INSUFFICIENT_STORAGE => format!("{what}: the server is out of space (507)"),
        other => format!("{what}: server returned {other}"),
    };
    // Something between us and the server can't reach it right now.
    if matches!(st, StatusCode::BAD_GATEWAY | StatusCode::SERVICE_UNAVAILABLE | StatusCode::GATEWAY_TIMEOUT) {
        return lost(message);
    }
    HttpError { status: st, message }.into()
}

fn method(name: &str) -> Method {
    Method::from_bytes(name.as_bytes()).unwrap()
}

impl DavRemote {
    pub fn new(bm: &Bookmark, secret: Option<&str>) -> Result<DavRemote> {
        let https = bm.protocol == Protocol::WebDavs;
        let port = if bm.port == 0 { bm.protocol.default_port() } else { bm.port };
        let default_port = if https { 443 } else { 80 };
        let host = bm.host.trim();
        let host = if host.contains(':') && !host.starts_with('[') { format!("[{host}]") } else { host.to_string() };
        let origin = if port == default_port {
            format!("{}://{}", if https { "https" } else { "http" }, host)
        } else {
            format!("{}://{}:{}", if https { "https" } else { "http" }, host, port)
        };
        let mut tls = crate::cert::config(bm.host.trim(), bm.pinned_cert(), rustls::DEFAULT_VERSIONS)?;
        tls.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
        let client = |wait: Option<u64>| {
            let mut b = Client::builder()
                .connect_timeout(Duration::from_secs(20))
                // Following a redirect would turn "delete this" into "delete that".
                .redirect(reqwest::redirect::Policy::none())
                .tls_backend_preconfigured(tls.clone())
                .user_agent(concat!("CyberTux/", env!("CARGO_PKG_VERSION")));
            #[cfg(target_os = "linux")]
            {
                b = b.tcp_user_timeout(None);
            }
            if let Some(w) = wait {
                b = b.read_timeout(Duration::from_secs(w));
            }
            b.build().map_err(|e| anyhow!("HTTP client setup failed: {e}"))
        };
        Ok(DavRemote {
            client: client(Some(120))?,
            patient: client(Some(1800))?,
            uploads: client(None)?,
            origin,
            user: bm.username.trim().to_string(),
            password: secret.unwrap_or("").to_string(),
            no_dates: AtomicBool::new(false),
            no_temp: AtomicBool::new(false),
        })
    }

    pub fn id(&self) -> String {
        format!("{}|{}", self.origin, self.user)
    }

    /// These keep versions and shared links with a file, which would be lost when it's
    /// replaced by another one. They also take care of unfinished uploads themselves.
    pub fn replaces_safely(&self, path: &str) -> bool {
        let host = self.origin.split("://").nth(1).unwrap_or("").split(':').next().unwrap_or("").to_lowercase();
        let p = norm_path(path);
        p.contains("/remote.php/")
            || p.contains("/public.php/")
            || ["pcloud.com", "yandex.ru", "yandex.com", "koofr.net", "strato.com", "box.com", "mail.ru", "mailbox.org", "sharepoint.com", "live.net", "gmx.net", "web.de", "1und1.de", "magentacloud.de"]
                .iter()
                .any(|h| host == *h || host.ends_with(&format!(".{h}")))
    }

    fn url(&self, path: &str, dir: bool) -> String {
        let p = norm_path(path);
        let mut enc = String::new();
        for seg in p.split('/').filter(|s| !s.is_empty()) {
            enc.push('/');
            enc.push_str(&pct_encode(seg));
        }
        if enc.is_empty() || dir {
            enc.push('/');
        }
        format!("{}{}", self.origin, enc)
    }

    fn login(&self, r: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        if self.user.is_empty() { r } else { r.basic_auth(&self.user, Some(&self.password)) }
    }

    fn net_err(e: reqwest::Error, what: &str) -> anyhow::Error {
        if let Some(i) = crate::net::cert_issue(&e) {
            return anyhow::Error::from(i).context(what.to_string());
        }
        let msg = root_cause(&e);
        if untrusted_certificate(&e) {
            anyhow!("{what}: the server's TLS certificate is not trusted ({msg}).")
        } else if e.is_timeout() {
            lost(format!("{what}: connection timed out"))
        } else if e.is_builder() {
            anyhow!("{what}: {msg}")
        } else {
            lost(format!("{what}: {msg}"))
        }
    }

    /// The address a redirect leads to.
    fn redirected(resp: &Response) -> Option<String> {
        if !resp.status().is_redirection() {
            return None;
        }
        let to = resp.headers().get(header::LOCATION)?.to_str().ok()?;
        resp.url().join(to).ok().map(|u| u.to_string())
    }

    fn check(&self, resp: Response, what: &str) -> Result<Response> {
        let st = resp.status();
        if let Some(to) = Self::redirected(&resp) {
            let https = to.strip_prefix("https://").is_some_and(|t| resp.url().as_str().strip_prefix("http://").is_some_and(|u| t.split('/').next().map(|h| h.trim_end_matches(":443")) == u.split('/').next().map(|h| h.trim_end_matches(":80"))));
            if https {
                bail!("{what}: this server only accepts encrypted connections. Choose WebDAV (HTTPS) as the protocol.");
            }
            bail!("{what}: the server refers to another address: {to}");
        }
        if st.is_success() { Ok(resp) } else { Err(refusal(st, what, &self.user)) }
    }

    /// The answer to DELETE, MOVE or COPY. With 207 a part of it went wrong.
    async fn check_all(&self, resp: Response, what: &str) -> Result<()> {
        let resp = self.check(resp, what)?;
        if resp.status() != StatusCode::MULTI_STATUS {
            return Ok(());
        }
        let body = resp.text().await.map_err(|e| Self::net_err(e, what))?;
        let failed: Vec<String> = parse_multistatus(&body)?
            .into_iter()
            .filter(|r| r.status.is_some_and(|s| s >= 400))
            .map(|r| format!("{} ({})", segments(&r.href).join("/"), r.status.unwrap_or(0)))
            .collect();
        match failed.len() {
            0 => Ok(()),
            n if n > 5 => bail!("{what}: the server refused this for {}, and {} more", failed[..5].join(", "), n - 5),
            _ => bail!("{what}: the server refused this for {}", failed.join(", ")),
        }
    }

    /// Ask for the properties of an item, or of everything in a folder.
    async fn propfind(&self, path: &str, dir: bool, depth: &str, what: &str) -> Result<Vec<DavEntry>> {
        let mut url = self.url(path, dir);
        let (mut again, mut tries) = (true, 0);
        let resp = loop {
            let req = self.login(self.client.request(method("PROPFIND"), &url));
            let req = req.header("Depth", depth).header(header::CONTENT_TYPE, "application/xml; charset=utf-8").body(PROPFIND_BODY);
            let resp = req.send().await.map_err(|e| Self::net_err(e, what))?;
            // For a folder many servers want a slash at the end.
            match Self::redirected(&resp) {
                Some(to) if again && to.trim_end_matches('/') == url.trim_end_matches('/') => (url, again) = (to, false),
                // Some servers stumble over files that come or go while they're looking.
                _ if tries < 2 && matches!(resp.status().as_u16(), 500 | 502..=504) => {
                    tries += 1;
                    tokio::time::sleep(Duration::from_millis(400 * tries)).await;
                }
                _ => break resp,
            }
        };
        let resp = self.check(resp, what)?;
        if resp.status() != StatusCode::MULTI_STATUS {
            bail!("{what}: this isn't a WebDAV address (the server answered with an ordinary web page)");
        }
        let body = resp.text().await.map_err(|e| Self::net_err(e, what))?;
        parse_multistatus(&body)
    }

    pub async fn list(&self, dir: &str) -> Result<Vec<RemoteEntry>> {
        let dir = norm_path(dir);
        let all = self.propfind(&dir, true, "1", &format!("Listing {dir}")).await?;
        let paths: Vec<Vec<String>> = all.iter().map(|r| segments(&r.href)).collect();
        let me = itself(&paths, &dir);
        let mut out = Vec::new();
        for (i, (r, p)) in all.iter().zip(&paths).enumerate() {
            let Some(name) = p.last().filter(|_| Some(i) != me) else { continue };
            out.push(RemoteEntry {
                path: join_path(&dir, name),
                name: name.clone(),
                is_dir: r.collection,
                size: if r.collection { None } else { r.length },
                modified: r.modified,
                permissions: None,
                is_link: false,
                prec: 1,
            });
        }
        Ok(out)
    }

    async fn find(&self, path: &str, what: &str) -> Result<Option<DavEntry>> {
        match self.propfind(path, false, "0", what).await {
            Ok(mut v) => Ok(if v.is_empty() { None } else { Some(v.swap_remove(0)) }),
            Err(e) if matches!(status_of(&e), Some(StatusCode::NOT_FOUND | StatusCode::GONE)) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// What's there with this name.
    pub async fn stat(&self, path: &str) -> Result<Option<RemoteEntry>> {
        let path = norm_path(path);
        let r = self.find(&path, &format!("Looking for {path}")).await?;
        Ok(r.map(|r| RemoteEntry {
            name: file_name(&path),
            path,
            is_dir: r.collection,
            size: if r.collection { None } else { r.length },
            modified: r.modified,
            permissions: None,
            is_link: false,
            prec: 1,
        }))
    }

    pub async fn version(&self, path: &str) -> Result<Option<Version>> {
        let path = norm_path(path);
        let r = self.find(&path, &format!("Looking for {path}")).await?;
        Ok(r.map(|r| Version { size: r.length, modified: r.modified, prec: 1, tag: r.etag }))
    }

    pub async fn mkdir(&self, path: &str) -> Result<()> {
        let what = format!("Creating folder {path}");
        let resp = self.login(self.client.request(method("MKCOL"), self.url(path, true))).send().await.map_err(|e| Self::net_err(e, &what))?;
        self.check(resp, &what)?;
        Ok(())
    }

    /// Rename or move. Without `replace`, false means that the name is in use.
    pub async fn rename(&self, from: &str, to: &str, is_dir: bool, replace: bool) -> Result<bool> {
        let what = format!("Renaming {from}");
        let resp = self
            .login(self.patient.request(method("MOVE"), self.url(from, is_dir)))
            .header("Destination", self.url(to, is_dir))
            .header("Overwrite", if replace { "T" } else { "F" })
            .send()
            .await
            .map_err(|e| Self::net_err(e, &what))?;
        if !replace && resp.status() == StatusCode::PRECONDITION_FAILED {
            return Ok(false);
        }
        self.check_all(resp, &what).await?;
        Ok(true)
    }

    /// Copy a file on the server itself, to a name that isn't in use. Returns false if the
    /// server can't do that.
    pub async fn copy(&self, from: &str, to: &str, prog: &Progress) -> Result<bool> {
        let what = format!("Copying {from}");
        let req = self
            .login(self.patient.request(method("COPY"), self.url(from, false)))
            .header("Destination", self.url(to, false))
            .header("Overwrite", "F");
        // The answer comes when the copy is ready: with a big file that can take a while.
        let resp = guard(prog, 1800, async { req.send().await.map_err(|e| Self::net_err(e, &what)) }).await?;
        // 502: the server doesn't recognise its own address (behind a proxy).
        if matches!(resp.status(), StatusCode::METHOD_NOT_ALLOWED | StatusCode::NOT_IMPLEMENTED | StatusCode::BAD_GATEWAY) {
            return Ok(false);
        }
        self.check_all(resp, &what).await?;
        Ok(true)
    }

    /// DELETE on a collection removes it with all contents (RFC 4918).
    pub async fn delete(&self, path: &str, is_dir: bool) -> Result<()> {
        let what = format!("Deleting {path}");
        let resp = self.login(self.patient.request(Method::DELETE, self.url(path, is_dir))).send().await.map_err(|e| Self::net_err(e, &what))?;
        self.check_all(resp, &what).await
    }

    /// Delete what a stopped upload left. The server may still be busy with it, so try again
    /// for a moment. Returns whether nothing is left.
    pub async fn remove_unfinished(&self, path: &str) -> bool {
        let mut last = false;
        for wait in [0, 300, 1000] {
            tokio::time::sleep(Duration::from_millis(wait)).await;
            let req = self.login(self.client.request(Method::DELETE, self.url(path, false))).timeout(Duration::from_secs(10));
            match req.send().await.map(|r| r.status()) {
                // Once more: the end of the upload may only arrive now.
                Ok(s) if s.is_success() || s == StatusCode::NOT_FOUND => {
                    if last {
                        return true;
                    }
                    last = true;
                }
                Ok(_) => last = false,
                Err(_) => return false,
            }
        }
        last
    }

    /// Receive a file from `offset` on.
    pub async fn fetch(&self, remote: &str, out: &mut tokio::fs::File, offset: u64, prog: &Progress) -> Result<()> {
        let what = format!("Downloading {remote}");
        let mut url = self.url(remote, false);
        let mut hops = 0;
        let resp = loop {
            let mut req = self.client.get(&url);
            // The password is only for this server.
            if url.starts_with(&format!("{}/", self.origin)) {
                req = self.login(req);
            }
            if offset > 0 {
                req = req.header(header::RANGE, format!("bytes={offset}-"));
            }
            let resp = guard(prog, STALL, async { req.send().await.map_err(|e| Self::net_err(e, &what)) }).await?;
            match Self::redirected(&resp) {
                Some(to) if hops < 5 && !(self.origin.starts_with("https:") && to.starts_with("http:")) => url = to,
                _ => break resp,
            }
            hops += 1;
        };
        let resp = self.check(resp, &what)?;
        if offset > 0 {
            let from = format!("bytes {offset}-");
            let continues = resp.status() == StatusCode::PARTIAL_CONTENT
                && resp.headers().get(header::CONTENT_RANGE).and_then(|v| v.to_str().ok()).is_some_and(|v| v.starts_with(&from));
            if !continues {
                return Err(NoResume.into());
            }
        }
        let mut stream = resp.bytes_stream();
        while let Some(chunk) = guard(prog, STALL, async { stream.next().await.transpose().map_err(|e| Self::net_err(e, &what)) }).await? {
            let mut rest = &chunk[..];
            while !rest.is_empty() {
                if prog.cancelled() {
                    bail!("Cancelled");
                }
                let n = limits::DOWNLOAD.piece(rest.len()).min(rest.len());
                limits::DOWNLOAD.wait(n, prog).await;
                out.write_all(&rest[..n]).await.context("Cannot write the file")?;
                prog.add(n as u64);
                rest = &rest[n..];
            }
        }
        Ok(())
    }

    /// Send a file. With `new`, the server refuses (412) if there's a file with that name.
    pub async fn send(&self, file: tokio::fs::File, len: u64, remote: &str, new: bool, date: Option<i64>, prog: &Arc<Progress>) -> std::result::Result<(), SendError> {
        let what = format!("Uploading {remote}");
        let p = prog.clone();
        let piece = limits::UPLOAD.piece(256 * 1024);
        let stream = tokio_util::io::ReaderStream::with_capacity(tokio::io::AsyncReadExt::take(file, len), piece).then(move |chunk| {
            let p = p.clone();
            async move {
                if let Ok(c) = &chunk {
                    limits::UPLOAD.wait(c.len(), &p).await;
                }
                if p.cancelled() {
                    return Err(std::io::Error::other("Cancelled"));
                }
                if let Ok(c) = &chunk {
                    p.add(c.len() as u64);
                }
                chunk
            }
        });
        let mut req = self
            .login(self.uploads.request(Method::PUT, self.url(remote, false)))
            .header(header::CONTENT_LENGTH, len)
            .header(header::CONTENT_TYPE, crate::mime::of(remote));
        if new {
            req = req.header(header::IF_NONE_MATCH, "*");
        }
        if let Some(t) = date {
            // Nextcloud, ownCloud and others keep the date sent this way.
            req = req.header("X-OC-Mtime", t.to_string());
        }
        // After the last byte some servers need minutes to store a large file.
        let sent = guard(prog, 600, async { req.body(reqwest::Body::wrap_stream(stream)).send().await.map_err(|e| Self::net_err(e, &what)) }).await;
        let resp = sent.map_err(|e| SendError { started: true, err: if prog.cancelled() { anyhow!("Cancelled") } else { e } })?;
        let early = |err| SendError { started: false, err };
        let resp = self.check(resp, &what).map_err(early)?;
        let html = resp.headers().get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).is_some_and(|t| t.contains("html"));
        if resp.status() == StatusCode::OK && html {
            return Err(early(anyhow!("{what}: this isn't a WebDAV address (the server answered with an ordinary web page)")));
        }
        let kept = resp.headers().get("X-OC-Mtime").and_then(|v| v.to_str().ok()).is_some_and(|v| v.eq_ignore_ascii_case("accepted"));
        if let (Some(t), false) = (date, kept) {
            self.set_modified(remote, t).await;
        }
        Ok(())
    }

    pub fn keeps_dates(&self) -> bool {
        !self.no_dates.load(Ordering::Relaxed)
    }

    /// Ask the server to change the file's date. Many servers refuse; that's remembered.
    async fn set_modified(&self, remote: &str, t: i64) {
        if !self.keeps_dates() {
            return;
        }
        let Some(stamp) = chrono::DateTime::from_timestamp(t, 0).map(|d| d.format("%a, %d %b %Y %H:%M:%S GMT").to_string()) else { return };
        let body = format!(
            r#"<?xml version="1.0" encoding="utf-8"?>
<d:propertyupdate xmlns:d="DAV:"><d:set><d:prop><d:getlastmodified>{stamp}</d:getlastmodified></d:prop></d:set></d:propertyupdate>"#
        );
        let req = self
            .login(self.client.request(method("PROPPATCH"), self.url(remote, false)))
            .header(header::CONTENT_TYPE, "application/xml; charset=utf-8")
            .body(body);
        let never = match req.send().await {
            Ok(r) if r.status() == StatusCode::MULTI_STATUS => match r.text().await {
                // Only this property was asked for, so any other status is about that.
                Ok(t) => !t.contains(" 200 "),
                Err(_) => false,
            },
            Ok(r) => !r.status().is_success() && !r.status().is_server_error() || r.status() == StatusCode::NOT_IMPLEMENTED,
            Err(_) => false,
        };
        if never {
            self.no_dates.store(true, Ordering::Relaxed);
        }
    }
}

/// The parts of a path in an answer: `https://host/a%20b/c%2Fd/` → "a b", "c/d".
fn segments(href: &str) -> Vec<String> {
    let path = match href.find("://") {
        Some(i) => match href[i + 3..].find('/') {
            Some(j) => &href[i + 3 + j..],
            None => "/",
        },
        None => href,
    };
    path.split('/').filter(|s| !s.is_empty() && *s != ".").map(pct_decode).collect()
}

/// Which of the listed items is the folder itself. Usually the one with its path, but some
/// servers spell that differently, or leave out a part of it.
fn itself(paths: &[Vec<String>], dir: &str) -> Option<usize> {
    let want: Vec<&str> = dir.split('/').filter(|s| !s.is_empty()).collect();
    if let Some(i) = paths.iter().position(|p| *p == want) {
        return Some(i);
    }
    let (i, shortest) = paths.iter().enumerate().min_by_key(|(_, p)| p.len())?;
    if paths.len() == 1 {
        // An empty folder, or a server that leaves the folder itself out.
        let same = match (shortest.last(), want.last()) {
            (Some(a), Some(b)) => a.to_lowercase() == b.to_lowercase(),
            (None, _) => true,
            (Some(_), None) => false,
        };
        return same.then_some(i);
    }
    let inside = |p: &Vec<String>| p.len() == shortest.len() + 1 && p.starts_with(shortest);
    paths.iter().enumerate().all(|(j, p)| j == i || inside(p)).then_some(i)
}

#[derive(Default)]
struct DavEntry {
    href: String,
    collection: bool,
    length: Option<u64>,
    modified: Option<i64>,
    etag: String,
    /// Status of the item as a whole, in answers to DELETE, MOVE and COPY.
    status: Option<u16>,
}

fn parse_multistatus(xml: &str) -> Result<Vec<DavEntry>> {
    let mut reader = quick_xml::Reader::from_str(xml);
    let mut out = Vec::new();
    let mut stack: Vec<String> = Vec::new();
    let mut cur: Option<DavEntry> = None;
    let mut text = String::new();
    // Only trust props from a 2xx propstat.
    let mut ok_props = true;
    let mut pending = DavEntry::default();
    loop {
        match reader.read_event().map_err(|e| anyhow!("Invalid WebDAV response: {e}"))? {
            XmlEvent::Start(e) => {
                let name = String::from_utf8_lossy(e.local_name().as_ref()).to_lowercase();
                match name.as_str() {
                    "response" => cur = Some(DavEntry::default()),
                    "propstat" => {
                        ok_props = true;
                        pending = DavEntry::default();
                    }
                    "collection" if stack.last().is_some_and(|s| s == "resourcetype") => pending.collection = true,
                    _ => {}
                }
                stack.push(name);
                text.clear();
            }
            XmlEvent::Empty(e) => {
                let name = String::from_utf8_lossy(e.local_name().as_ref()).to_lowercase();
                if name == "collection" && stack.last().is_some_and(|s| s == "resourcetype") {
                    pending.collection = true;
                }
            }
            XmlEvent::Text(t) => text.push_str(&t.decode().unwrap_or_default()),
            XmlEvent::CData(t) => text.push_str(&String::from_utf8_lossy(&t.into_inner())),
            XmlEvent::GeneralRef(r) => {
                let n = r.decode().unwrap_or_default();
                text.push_str(&match n.as_ref() {
                    "amp" => "&".to_string(),
                    "lt" => "<".to_string(),
                    "gt" => ">".to_string(),
                    "quot" => "\"".to_string(),
                    "apos" => "'".to_string(),
                    s if s.starts_with("#x") => u32::from_str_radix(&s[2..], 16).ok().and_then(char::from_u32).map(String::from).unwrap_or_default(),
                    s if s.starts_with('#') => s[1..].parse::<u32>().ok().and_then(char::from_u32).map(String::from).unwrap_or_default(),
                    _ => String::new(),
                });
            }
            XmlEvent::End(_) => {
                let name = stack.pop().unwrap_or_default();
                let t = text.trim().to_string();
                if let Some(c) = &mut cur {
                    match name.as_str() {
                        "href" if stack.last().map(|s| s == "response").unwrap_or(false) => c.href = t.clone(),
                        "getcontentlength" => pending.length = t.parse().ok(),
                        "getlastmodified" => pending.modified = chrono::DateTime::parse_from_rfc2822(&t).ok().map(|d| d.timestamp()),
                        "getetag" => pending.etag = t.clone(),
                        "status" if stack.last().is_some_and(|s| s == "response") => c.status = t.split_whitespace().nth(1).and_then(|s| s.parse().ok()),
                        "status" if stack.last().map(|s| s == "propstat").unwrap_or(false) => {
                            ok_props = t.split_whitespace().nth(1).map(|code| code.starts_with('2')).unwrap_or(true);
                        }
                        "propstat" => {
                            if ok_props {
                                let p = std::mem::take(&mut pending);
                                c.collection |= p.collection;
                                c.length = c.length.or(p.length);
                                c.modified = c.modified.or(p.modified);
                                if c.etag.is_empty() {
                                    c.etag = p.etag;
                                }
                            }
                        }
                        "response" => {
                            if let Some(c) = cur.take() {
                                out.push(c);
                            }
                        }
                        _ => {}
                    }
                }
                text.clear();
            }
            XmlEvent::Eof => break,
            _ => {}
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multistatus() {
        let xml = r#"<?xml version="1.0"?>
<D:multistatus xmlns:D="DAV:">
 <D:response><D:href>/dav/</D:href><D:propstat><D:prop><D:resourcetype><D:collection/></D:resourcetype></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>
 <D:response><D:href>/dav/My%20File%20%26%20more.txt</D:href><D:propstat><D:prop><D:resourcetype/><D:getcontentlength>42</D:getcontentlength><D:getlastmodified>Thu, 03 Dec 2026 14:25:24 GMT</D:getlastmodified></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat>
  <D:propstat><D:prop><D:getcontenttype/></D:prop><D:status>HTTP/1.1 404 Not Found</D:status></D:propstat></D:response>
 <D:response><D:href>https://example.com/dav/sub/</D:href><D:propstat><D:prop><D:resourcetype><D:collection/></D:resourcetype></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>
</D:multistatus>"#;
        let v = parse_multistatus(xml).unwrap();
        assert_eq!(v.len(), 3);
        assert!(v[0].collection);
        assert_eq!(segments(&v[1].href), ["dav", "My File & more.txt"]);
        assert_eq!(v[1].length, Some(42));
        assert!(v[1].modified.is_some());
        assert!(!v[1].collection);
        assert_eq!(segments(&v[2].href), ["dav", "sub"]);
        assert!(v[2].collection);
    }

    #[test]
    fn other_ways_to_say_it() {
        let v = parse_multistatus(r#"<multistatus xmlns="DAV:"><response><href>/a/</href><propstat><prop><resourcetype><collection></collection></resourcetype><getetag>"x&amp;1"</getetag></prop><status>HTTP/1.1 200 OK</status></propstat></response>
<response><href>/a/locked.txt</href><status>HTTP/1.1 423 Locked</status></response></multistatus>"#).unwrap();
        assert!(v[0].collection && v[0].etag == "\"x&1\"" && v[0].status.is_none());
        assert_eq!(v[1].status, Some(423));
        assert_eq!(segments("/a/b%2Fc/"), ["a", "b/c"]);
    }

    #[test]
    fn the_folder_itself() {
        let i = |hrefs: &[&str], dir: &str| itself(&hrefs.iter().map(|h| segments(h)).collect::<Vec<_>>(), dir);
        assert_eq!(i(&["/dav/", "/dav/a", "/dav/b/"], "/dav"), Some(0));
        assert_eq!(i(&["/Dav/a", "/Dav/"], "/dav"), Some(1));
        // Behind a proxy that changes the path.
        assert_eq!(i(&["/", "/a", "/b/"], "/files"), Some(0));
        assert_eq!(i(&["/FILES/"], "/files"), Some(0));
        assert_eq!(i(&["/files/only.txt"], "/files"), None);
        assert_eq!(i(&["/x/a", "/x/b"], "/files"), None);
        assert_eq!(i(&["/dav/a", "/dav/b"], "/dav"), None);
        assert_eq!(i(&["/"], "/"), Some(0));
    }

    #[test]
    fn encoding() {
        assert_eq!(pct_encode("a b&c.txt"), "a%20b%26c.txt");
        assert_eq!(pct_decode("a%20b%26c.txt"), "a b&c.txt");
        assert_eq!(pct_decode("100%"), "100%");
    }
}
