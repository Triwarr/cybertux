//! Native FTP / FTPS (explicit AUTH TLS) backend built on suppaftp.
//!
//! Keeps a small pool of logged-in control connections so browsing and several
//! transfers can run at the same time.

use crate::model::{join_path, norm_path, Bookmark, Protocol, RemoteEntry};
use crate::remote::Progress;
use anyhow::{anyhow, bail, Context, Result};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};
use suppaftp::list::{File as FtpFile, ListParser, PosixPexQuery};
use suppaftp::tokio_rustls::rustls::{self, ClientConfig, RootCertStore};
use suppaftp::tokio_rustls::TlsConnector;
use suppaftp::types::FileType;
use suppaftp::tokio::{AsyncDataStream, AsyncRustlsConnector, AsyncRustlsFtpStream, AsyncRustlsStream};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::Mutex;

const CHUNK: usize = 256 * 1024;

pub struct FtpRemote {
    host: String,
    port: u16,
    user: String,
    password: String,
    secure: bool,
    insecure_certs: bool,
    use_mlsd: bool,
    pool: Mutex<Vec<AsyncRustlsFtpStream>>,
    pub home: String,
}

impl FtpRemote {
    pub async fn connect(bm: &Bookmark, secret: Option<&str>) -> Result<FtpRemote> {
        let anonymous = bm.username.trim().is_empty() || bm.username.trim() == "anonymous";
        let mut r = FtpRemote {
            host: bm.host.trim().to_string(),
            port: if bm.port == 0 { 21 } else { bm.port },
            user: if anonymous { "anonymous".into() } else { bm.username.trim().to_string() },
            password: match secret {
                Some(s) if !s.is_empty() => s.to_string(),
                _ if anonymous => "anonymous@".into(),
                _ => String::new(),
            },
            secure: bm.protocol == Protocol::Ftps,
            insecure_certs: bm.accept_invalid_certs,
            use_mlsd: false,
            pool: Mutex::new(Vec::new()),
            home: "/".into(),
        };
        let mut c = r.open().await?;
        r.home = c.pwd().await.unwrap_or_else(|_| "/".into());
        if let Ok(f) = c.feat().await {
            r.use_mlsd = f.keys().any(|k| k.eq_ignore_ascii_case("MLSD") || k.eq_ignore_ascii_case("MLST"));
        }
        r.pool.lock().await.push(c);
        Ok(r)
    }

    async fn open(&self) -> Result<AsyncRustlsFtpStream> {
        let addr = format!("{}:{}", self.host, self.port);
        let mut s = tokio::time::timeout(Duration::from_secs(20), AsyncRustlsFtpStream::connect(addr.as_str()))
            .await
            .map_err(|_| anyhow!("Connection to {addr} timed out"))?
            .map_err(|e| anyhow!("Could not connect to {addr}: {e}"))?;
        s.set_passive_nat_workaround(true);
        if self.secure {
            let cfg = tls_config(self.insecure_certs)?;
            s = s
                .into_secure(AsyncRustlsConnector::from(TlsConnector::from(Arc::new(cfg))), &self.host)
                .await
                .map_err(|e| {
                    let m = e.to_string();
                    if m.contains("certificate") || m.contains("UnknownIssuer") {
                        anyhow!("The server's TLS certificate is not trusted ({m}). If you trust this server, enable “Accept untrusted certificates” under More Options.")
                    } else {
                        anyhow!("TLS negotiation failed: {m}")
                    }
                })?;
        }
        s.login(&self.user, &self.password)
            .await
            .map_err(|e| anyhow!("Authentication failed for {}@{}: {e}", self.user, self.host))?;
        s.transfer_type(FileType::Binary).await?;
        Ok(s)
    }

    /// Get a pooled connection (verified with NOOP) or open a fresh one.
    async fn get(&self) -> Result<AsyncRustlsFtpStream> {
        loop {
            let c = self.pool.lock().await.pop();
            match c {
                Some(mut c) => {
                    if c.noop().await.is_ok() {
                        return Ok(c);
                    }
                }
                None => return self.open().await,
            }
        }
    }

    async fn put(&self, c: AsyncRustlsFtpStream) {
        let mut p = self.pool.lock().await;
        if p.len() < 6 {
            p.push(c);
        }
    }

    /// Run a simple command on a pooled connection.
    async fn with<T, F>(&self, f: F) -> Result<T>
    where
        F: for<'a> FnOnce(&'a mut AsyncRustlsFtpStream) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<T>> + Send + 'a>>,
    {
        let mut c = self.get().await?;
        let r = f(&mut c).await;
        if r.is_ok() || c.noop().await.is_ok() {
            self.put(c).await;
        }
        r
    }

    pub async fn list(&self, dir: &str) -> Result<Vec<RemoteEntry>> {
        let dir = norm_path(dir);
        let use_mlsd = self.use_mlsd;
        let d2 = dir.clone();
        let (lines, mlsd) = self
            .with(move |c| {
                Box::pin(async move {
                    // LIST carries Unix permissions; MLSD is the fallback for odd LIST formats.
                    let list = c.list(Some(&d2)).await;
                    if let Ok(l) = &list {
                        let parsed = l.iter().filter(|x| x.parse::<FtpFile>().is_ok()).count();
                        if !use_mlsd || parsed > 0 || l.is_empty() {
                            return Ok((l.clone(), false));
                        }
                    }
                    if use_mlsd {
                        if let Ok(l) = c.mlsd(Some(&d2)).await {
                            return Ok((l, true));
                        }
                    }
                    Ok((list.with_context(|| format!("LIST {d2}"))?, false))
                })
            })
            .await?;
        let mut out = Vec::new();
        let mut symlinks = Vec::new();
        for line in lines.iter() {
            let parsed = if mlsd { FtpFile::from_mlsd_line(line) } else { line.parse::<FtpFile>().ok() };
            let Some(f) = parsed else { continue };
            let name = f.name().trim_end_matches('/').to_string();
            if name.is_empty() || name == "." || name == ".." {
                continue;
            }
            let path = join_path(&dir, &name);
            let modified = f.modified().duration_since(UNIX_EPOCH).ok().map(|d| d.as_secs() as i64).filter(|t| *t > 0);
            let permissions = if mlsd { mlsd_mode(line) } else { Some(perm_bits(&f)) };
            let facts = line.to_ascii_lowercase();
            let is_link = f.is_symlink() || (mlsd && (facts.contains("type=os.unix=slink") || facts.contains("type=os.unix=symlink")));
            if is_link {
                symlinks.push(out.len());
            }
            out.push(RemoteEntry {
                is_dir: f.is_directory(),
                size: if f.is_directory() { None } else { Some(f.size() as u64) },
                name,
                path,
                modified,
                permissions,
                is_link,
            });
        }
        // Symlinks: treat as folder if we can change into them.
        if !symlinks.is_empty() {
            let paths: Vec<String> = symlinks.iter().map(|&i| out[i].path.clone()).collect();
            let dirs = self
                .with(move |c| {
                    Box::pin(async move {
                        let mut res = Vec::new();
                        for p in &paths {
                            res.push(c.cwd(p).await.is_ok());
                        }
                        let _ = c.cwd("/").await;
                        Ok(res)
                    })
                })
                .await
                .unwrap_or_default();
            for (k, is_dir) in dirs.into_iter().enumerate() {
                if is_dir {
                    out[symlinks[k]].is_dir = true;
                    out[symlinks[k]].size = None;
                }
            }
        }
        Ok(out)
    }

    pub async fn mkdir(&self, path: &str) -> Result<()> {
        let p = norm_path(path);
        self.with(move |c| Box::pin(async move { Ok(c.mkdir(&p).await?) })).await
    }

    pub async fn rename(&self, from: &str, to: &str) -> Result<()> {
        let (f, t) = (norm_path(from), norm_path(to));
        self.with(move |c| Box::pin(async move { Ok(c.rename(&f, &t).await?) })).await
    }

    pub async fn remove_file(&self, path: &str) -> Result<()> {
        let p = norm_path(path);
        self.with(move |c| Box::pin(async move { Ok(c.rm(&p).await?) })).await
    }

    pub async fn remove_dir_recursive(&self, path: &str) -> Result<()> {
        let path = norm_path(path);
        // Depth-first: delete files, then folders from the deepest up.
        let mut dirs = vec![path.clone()];
        let mut i = 0;
        while i < dirs.len() {
            let d = dirs[i].clone();
            for e in self.list(&d).await? {
                if e.is_dir && !e.is_link {
                    dirs.push(e.path);
                } else {
                    self.remove_file(&e.path).await?;
                }
            }
            i += 1;
        }
        for d in dirs.into_iter().rev() {
            let p = d.clone();
            self.with(move |c| Box::pin(async move { Ok(c.rmdir(&p).await?) })).await.with_context(|| format!("rmdir {d}"))?;
        }
        Ok(())
    }

    pub async fn chmod(&self, path: &str, mode: u32) -> Result<()> {
        let p = norm_path(path);
        self.with(move |c| {
            Box::pin(async move {
                c.site(format!("CHMOD {:o} {}", mode & 0o7777, p)).await.map_err(|e| anyhow!("The server refused SITE CHMOD: {e}"))?;
                Ok(())
            })
        })
        .await
    }

    pub async fn exists(&self, path: &str) -> bool {
        let p = norm_path(path);
        let parent = crate::model::parent_path(&p);
        match self.list(&parent).await {
            Ok(l) => l.iter().any(|e| e.path == p),
            Err(_) => false,
        }
    }

    pub async fn download(&self, remote: &str, out: &mut tokio::fs::File, prog: &Progress) -> Result<()> {
        let p = norm_path(remote);
        let mut c = self.get().await?;
        let mut stream = c.retr_as_stream(&p).await.with_context(|| format!("RETR {p}"))?;
        let mut buf = vec![0u8; CHUNK];
        loop {
            if prog.cancelled() {
                // Dropping the control connection aborts the transfer.
                crate::app::dbg_log("ftp download: saw cancel");
                bail!("Cancelled");
            }
            let n = stream.read(&mut buf).await?;
            if n == 0 {
                break;
            }
            out.write_all(&buf[..n]).await?;
            prog.add(n as u64);
        }
        c.finalize_retr_stream(stream).await?;
        self.put(c).await;
        Ok(())
    }

    /// Upload without ever losing data (same rules as SFTP):
    /// - new file: STOR directly; a stopped upload removes only its own partial file;
    /// - existing file: STOR to `<name>.cybertux-part`, keep its permissions, rename over
    ///   the target. If the server won't rename over a file, the original is moved aside
    ///   and put back on failure; it is deleted only after the new file is in place.
    /// - Overwrite in place when the target is a symlink or the server refuses the temp file.
    pub async fn upload(&self, local: &Path, remote: &str, prog: &Progress) -> Result<()> {
        let target = norm_path(remote);
        let existing = self
            .list(&crate::model::parent_path(&target))
            .await
            .ok()
            .and_then(|l| l.into_iter().find(|e| e.path == target));
        let Some(old) = existing.clone().filter(|e| !e.is_dir && !e.is_link) else {
            if let Err(e) = self.upload_to(local, &target, prog).await {
                // Only a file this upload created itself is removed.
                if existing.is_none() && e.started {
                    let _ = self.remove_file(&target).await;
                }
                return Err(e.err);
            }
            return Ok(());
        };
        let tmp = format!("{target}.cybertux-part");
        match self.upload_to(local, &tmp, prog).await {
            Ok(()) => {}
            // The server refused to create the temp file: overwrite in place instead.
            Err(e) if !e.started => return self.upload_to(local, &target, prog).await.map_err(|e| e.err),
            Err(e) => {
                let _ = self.remove_file(&tmp).await;
                return Err(e.err);
            }
        }
        if let Some(p) = old.permissions {
            let _ = self.chmod(&tmp, p).await;
        }
        if self.rename(&tmp, &target).await.is_ok() {
            return Ok(());
        }
        let backup = format!("{target}.cybertux-old-{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
        self.rename(&target, &backup)
            .await
            .map_err(|e| anyhow!("Could not replace {target}: {}. The original is unchanged; your upload was kept as {tmp}", e.to_string().trim_end_matches('.')))?;
        if let Err(e) = self.rename(&tmp, &target).await {
            let _ = self.rename(&backup, &target).await;
            bail!("Could not replace {target}: {}. The original is unchanged; your upload was kept as {tmp}", e.to_string().trim_end_matches('.'));
        }
        let _ = self.remove_file(&backup).await;
        Ok(())
    }

    /// STOR one file. `UploadError::started` tells whether the server accepted the file
    /// (false = refused before anything was written, e.g. no permission to create it).
    async fn upload_to(&self, local: &Path, remote: &str, prog: &Progress) -> std::result::Result<(), UploadError> {
        let p = norm_path(remote);
        let early = |e: anyhow::Error| UploadError { started: false, err: e };
        let mut file = tokio::fs::File::open(local).await.with_context(|| format!("Cannot read {}", local.display())).map_err(early)?;
        let mut c = self.get().await.map_err(early)?;
        let stream = c.put_with_stream(&p).await.with_context(|| format!("STOR {p}")).map_err(early)?;
        self.upload_stream(c, stream, &mut file, prog).await.map_err(|e| UploadError { started: true, err: e })
    }

    async fn upload_stream(
        &self,
        mut c: AsyncRustlsFtpStream,
        mut stream: AsyncDataStream<AsyncRustlsStream>,
        file: &mut tokio::fs::File,
        prog: &Progress,
    ) -> Result<()> {
        let mut buf = vec![0u8; CHUNK];
        loop {
            if prog.cancelled() {
                drop(stream);
                drop(c);
                bail!("Cancelled");
            }
            let n = file.read(&mut buf).await?;
            if n == 0 {
                break;
            }
            stream.write_all(&buf[..n]).await?;
            prog.add(n as u64);
        }
        stream.flush().await?;
        // Send TLS close_notify / TCP FIN, then drain whatever the server still sends
        // (TLS 1.3 session tickets, its close_notify). Closing with unread data would
        // make the kernel send a RST, and servers then lose the end of the upload.
        stream.shutdown().await?;
        let mut sink = [0u8; 4096];
        loop {
            match tokio::time::timeout(Duration::from_secs(10), stream.read(&mut sink)).await {
                Ok(Ok(n)) if n > 0 => continue,
                _ => break,
            }
        }
        c.close_data_connection(stream).await?;
        self.put(c).await;
        Ok(())
    }
}

pub struct UploadError {
    pub started: bool,
    pub err: anyhow::Error,
}

fn mlsd_mode(line: &str) -> Option<u32> {
    line.split(';').find_map(|fact| {
        let (k, v) = fact.trim().split_once('=')?;
        if k.eq_ignore_ascii_case("unix.mode") { u32::from_str_radix(v.trim(), 8).ok() } else { None }
    })
}

fn perm_bits(f: &FtpFile) -> u32 {
    let mut m = 0;
    for (who, shift) in [(PosixPexQuery::Owner, 6), (PosixPexQuery::Group, 3), (PosixPexQuery::Others, 0)] {
        if f.can_read(who) {
            m |= 4 << shift;
        }
        if f.can_write(who) {
            m |= 2 << shift;
        }
        if f.can_execute(who) {
            m |= 1 << shift;
        }
    }
    m
}

trait MlsdExt {
    fn from_mlsd_line(line: &str) -> Option<FtpFile>;
}

impl MlsdExt for FtpFile {
    fn from_mlsd_line(line: &str) -> Option<FtpFile> {
        ListParser::parse_mlsd(line).ok()
    }
}

fn tls_config(insecure: bool) -> Result<ClientConfig> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let builder = ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .map_err(|e| anyhow!("TLS setup failed: {e}"))?;
    if insecure {
        return Ok(builder
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(AcceptAny(provider)))
            .with_no_client_auth());
    }
    let mut roots = RootCertStore::empty();
    for cert in rustls_native_certs::load_native_certs().certs {
        let _ = roots.add(cert);
    }
    Ok(builder.with_root_certificates(roots).with_no_client_auth())
}

/// Certificate verifier used only when the user explicitly accepts untrusted certificates.
#[derive(Debug)]
struct AcceptAny(Arc<rustls::crypto::CryptoProvider>);

impl rustls::client::danger::ServerCertVerifier for AcceptAny {
    fn verify_server_cert(
        &self,
        _end_entity: &rustls::pki_types::CertificateDer<'_>,
        _intermediates: &[rustls::pki_types::CertificateDer<'_>],
        _server_name: &rustls::pki_types::ServerName<'_>,
        _ocsp_response: &[u8],
        _now: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.0.signature_verification_algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.0.signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}
