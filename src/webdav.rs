//! Native WebDAV backend (HTTP and HTTPS) built on reqwest, with streaming
//! uploads/downloads, basic authentication and optional self-signed certificates.

use crate::model::{join_path, norm_path, Bookmark, Protocol, RemoteEntry};
use crate::remote::Progress;
use anyhow::{anyhow, bail, Context, Result};
use futures::StreamExt;
use quick_xml::events::Event as XmlEvent;
use reqwest::{header, Client, Method, StatusCode};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::AsyncWriteExt;

pub struct DavRemote {
    client: Client,
    /// `https://host:port` (no trailing slash).
    origin: String,
    user: String,
    password: String,
}

const PROPFIND_BODY: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<d:propfind xmlns:d="DAV:"><d:prop><d:resourcetype/><d:getcontentlength/><d:getlastmodified/></d:prop></d:propfind>"#;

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
        let client = Client::builder()
            .connect_timeout(Duration::from_secs(20))
            .read_timeout(Duration::from_secs(120))
            .tls_danger_accept_invalid_certs(bm.accept_invalid_certs)
            .user_agent(concat!("CyberTux/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|e| anyhow!("HTTP client setup failed: {e}"))?;
        Ok(DavRemote {
            client,
            origin,
            user: bm.username.trim().to_string(),
            password: secret.unwrap_or("").to_string(),
        })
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

    fn req(&self, method: Method, url: &str) -> reqwest::RequestBuilder {
        let r = self.client.request(method, url);
        if self.user.is_empty() { r } else { r.basic_auth(&self.user, Some(&self.password)) }
    }

    async fn check(&self, resp: reqwest::Response, what: &str) -> Result<reqwest::Response> {
        let st = resp.status();
        if st.is_success() || st == StatusCode::MULTI_STATUS {
            return Ok(resp);
        }
        Err(match st {
            StatusCode::UNAUTHORIZED => anyhow!("Authentication failed (401 Unauthorized) for {}", self.user),
            StatusCode::FORBIDDEN => anyhow!("{what}: permission denied (403 Forbidden)"),
            StatusCode::NOT_FOUND => anyhow!("{what}: not found (404)"),
            StatusCode::METHOD_NOT_ALLOWED => anyhow!("{what}: not allowed (405); does it already exist?"),
            StatusCode::CONFLICT => anyhow!("{what}: conflict (409); the parent folder may not exist"),
            StatusCode::PRECONDITION_FAILED => anyhow!("{what}: the destination already exists (412)"),
            StatusCode::INSUFFICIENT_STORAGE => anyhow!("{what}: the server is out of space (507)"),
            other => anyhow!("{what}: server returned {other}"),
        })
    }

    fn net_err(e: reqwest::Error, what: &str) -> anyhow::Error {
        let mut msg = format!("{e}");
        let mut src: Option<&dyn std::error::Error> = std::error::Error::source(&e);
        while let Some(s) = src {
            msg.push_str(&format!(": {s}"));
            src = s.source();
        }
        if msg.contains("certificate") || msg.contains("UnknownIssuer") {
            anyhow!("{what}: the server's TLS certificate is not trusted ({msg}). If you trust this server, enable “Accept untrusted certificates” under More Options.")
        } else if e.is_timeout() {
            anyhow!("{what}: connection timed out")
        } else {
            anyhow!("{what}: {msg}")
        }
    }

    pub async fn list(&self, dir: &str) -> Result<Vec<RemoteEntry>> {
        let dir = norm_path(dir);
        let what = format!("Listing {dir}");
        let resp = self
            .req(Method::from_bytes(b"PROPFIND").unwrap(), &self.url(&dir, true))
            .header("Depth", "1")
            .header(header::CONTENT_TYPE, "application/xml; charset=utf-8")
            .body(PROPFIND_BODY)
            .send()
            .await
            .map_err(|e| Self::net_err(e, &what))?;
        let resp = self.check(resp, &what).await?;
        let body = resp.text().await.map_err(|e| Self::net_err(e, &what))?;
        let mut out = Vec::new();
        for r in parse_multistatus(&body)? {
            let path = norm_path(&href_to_path(&r.href));
            if path == dir {
                continue;
            }
            let name = path.rsplit('/').next().unwrap_or("").to_string();
            if name.is_empty() {
                continue;
            }
            out.push(RemoteEntry {
                path: join_path(&dir, &name),
                name,
                is_dir: r.collection,
                size: if r.collection { None } else { r.length },
                modified: r.modified,
                permissions: None,
                is_link: false,
            });
        }
        Ok(out)
    }

    pub async fn mkdir(&self, path: &str) -> Result<()> {
        let what = format!("Creating folder {path}");
        let resp = self.req(Method::from_bytes(b"MKCOL").unwrap(), &self.url(path, true)).send().await.map_err(|e| Self::net_err(e, &what))?;
        self.check(resp, &what).await?;
        Ok(())
    }

    pub async fn rename(&self, from: &str, to: &str, is_dir: bool) -> Result<()> {
        let what = format!("Renaming {from}");
        let resp = self
            .req(Method::from_bytes(b"MOVE").unwrap(), &self.url(from, is_dir))
            .header("Destination", self.url(to, is_dir))
            .header("Overwrite", "F")
            .send()
            .await
            .map_err(|e| Self::net_err(e, &what))?;
        self.check(resp, &what).await?;
        Ok(())
    }

    /// DELETE on a collection removes it with all contents (RFC 4918).
    pub async fn delete(&self, path: &str, is_dir: bool) -> Result<()> {
        let what = format!("Deleting {path}");
        let resp = self.req(Method::DELETE, &self.url(path, is_dir)).send().await.map_err(|e| Self::net_err(e, &what))?;
        self.check(resp, &what).await?;
        Ok(())
    }

    pub async fn exists(&self, path: &str) -> bool {
        match self.req(Method::HEAD, &self.url(path, false)).send().await {
            Ok(r) => r.status().is_success(),
            Err(_) => false,
        }
    }

    pub async fn download(&self, remote: &str, out: &mut tokio::fs::File, prog: &Progress) -> Result<()> {
        let what = format!("Downloading {remote}");
        let resp = self.req(Method::GET, &self.url(remote, false)).send().await.map_err(|e| Self::net_err(e, &what))?;
        let resp = self.check(resp, &what).await?;
        let mut stream = resp.bytes_stream();
        while let Some(chunk) = stream.next().await {
            if prog.cancelled() {
                bail!("Cancelled");
            }
            let chunk = chunk.map_err(|e| Self::net_err(e, &what))?;
            out.write_all(&chunk).await?;
            prog.add(chunk.len() as u64);
        }
        Ok(())
    }

    pub async fn upload(&self, local: &Path, remote: &str, prog: &Arc<Progress>) -> Result<()> {
        let what = format!("Uploading {remote}");
        let file = tokio::fs::File::open(local).await.with_context(|| format!("Cannot read {}", local.display()))?;
        let len = file.metadata().await?.len();
        let p = prog.clone();
        let stream = tokio_util::io::ReaderStream::with_capacity(file, 256 * 1024).map(move |chunk| {
            if p.cancelled() {
                return Err(std::io::Error::other("Cancelled"));
            }
            if let Ok(c) = &chunk {
                p.add(c.len() as u64);
            }
            chunk
        });
        let resp = self
            .req(Method::PUT, &self.url(remote, false))
            .header(header::CONTENT_LENGTH, len)
            .header(header::CONTENT_TYPE, "application/octet-stream")
            .body(reqwest::Body::wrap_stream(stream))
            .send()
            .await
            .map_err(|e| {
                if prog.cancelled() { anyhow!("Cancelled") } else { Self::net_err(e, &what) }
            })?;
        self.check(resp, &what).await?;
        Ok(())
    }
}

struct DavEntry {
    href: String,
    collection: bool,
    length: Option<u64>,
    modified: Option<i64>,
}

fn parse_multistatus(xml: &str) -> Result<Vec<DavEntry>> {
    let mut reader = quick_xml::Reader::from_str(xml);
    let mut out = Vec::new();
    let mut stack: Vec<String> = Vec::new();
    let mut cur: Option<DavEntry> = None;
    let mut text = String::new();
    // Only trust props from a 2xx propstat.
    let mut ok_props = true;
    let mut pending = (false, None::<u64>, None::<i64>);
    loop {
        match reader.read_event().map_err(|e| anyhow!("Invalid WebDAV response: {e}"))? {
            XmlEvent::Start(e) => {
                let name = String::from_utf8_lossy(e.local_name().as_ref()).to_lowercase();
                match name.as_str() {
                    "response" => cur = Some(DavEntry { href: String::new(), collection: false, length: None, modified: None }),
                    "propstat" => {
                        ok_props = true;
                        pending = (false, None, None);
                    }
                    _ => {}
                }
                stack.push(name);
                text.clear();
            }
            XmlEvent::Empty(e) => {
                let name = String::from_utf8_lossy(e.local_name().as_ref()).to_lowercase();
                if name == "collection" && stack.iter().any(|s| s == "resourcetype") {
                    pending.0 = true;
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
                        "getcontentlength" => pending.1 = t.parse().ok(),
                        "getlastmodified" => pending.2 = chrono::DateTime::parse_from_rfc2822(&t).ok().map(|d| d.timestamp()),
                        "status" if stack.last().map(|s| s == "propstat").unwrap_or(false) => {
                            ok_props = t.split_whitespace().nth(1).map(|code| code.starts_with('2')).unwrap_or(true);
                        }
                        "propstat" => {
                            if ok_props {
                                c.collection |= pending.0;
                                c.length = c.length.or(pending.1);
                                c.modified = c.modified.or(pending.2);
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

/// `https://host/a%20b/` or `/a%20b/` → `/a b/`
fn href_to_path(href: &str) -> String {
    let path = match href.find("://") {
        Some(i) => match href[i + 3..].find('/') {
            Some(j) => &href[i + 3 + j..],
            None => "/",
        },
        None => href,
    };
    pct_decode(path)
}

fn pct_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn pct_decode(s: &str) -> String {
    crate::model::pct_decode(s)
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
        assert_eq!(href_to_path(&v[1].href), "/dav/My File & more.txt");
        assert_eq!(v[1].length, Some(42));
        assert!(v[1].modified.is_some());
        assert!(!v[1].collection);
        assert_eq!(href_to_path(&v[2].href), "/dav/sub/");
        assert!(v[2].collection);
    }

    #[test]
    fn encoding() {
        assert_eq!(pct_encode("a b&c.txt"), "a%20b%26c.txt");
        assert_eq!(pct_decode("a%20b%26c.txt"), "a b&c.txt");
        assert_eq!(pct_decode("100%"), "100%");
    }
}
