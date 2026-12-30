//! SFTP backend built on russh + russh-sftp.
//!
//! Connecting and logging in is in ssh.rs.

use crate::model::{file_name, join_path, norm_path, Bookmark, RemoteEntry, SshAuth};
use crate::names::Names;
use crate::net::{is_connection_error, lost};
use crate::remote::{guard, Progress, STALL};
use crate::ssh;
use anyhow::{bail, Result};
use futures::StreamExt;
use russh::keys::PublicKey;
use russh_sftp::client::error::Error as SftpError;
use russh_sftp::client::fs::File;
use russh_sftp::client::{RawSftpSession, SftpSession};
use russh_sftp::protocol::{FileAttributes, OpenFlags, Packet, SftpHandle, SftpString, StatusCode};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Host key problems surfaced to the UI so the user can decide.
#[derive(Debug, Clone)]
pub enum HostKeyIssue {
    Unknown { host: String, port: u16, fingerprint: String, key: PublicKey },
    /// `before`: the fingerprints that were known.
    Changed { host: String, port: u16, fingerprint: String, key: PublicKey, before: Vec<String> },
}

impl std::fmt::Display for HostKeyIssue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            HostKeyIssue::Unknown { host, fingerprint, .. } => {
                write!(f, "Unknown host key for {host} ({fingerprint})")
            }
            HostKeyIssue::Changed { host, fingerprint, .. } => write!(
                f,
                "WARNING: the host key for {host} has CHANGED ({fingerprint}). \
                 This could mean someone is intercepting the connection."
            ),
        }
    }
}

impl std::error::Error for HostKeyIssue {}

pub struct SftpRemote {
    sftp: SftpSession,
    line: ssh::Line,
    names: Names,
    pub home: String,
    /// `sftp://user@host:port`
    pub id: String,
    /// What's needed to connect again after the connection drops.
    login: (Bookmark, Option<String>, Option<PublicKey>),
    /// The server refused to set a modification date.
    pub no_dates: AtomicBool,
    /// Files can't be given their name after uploading them here.
    pub no_temp: AtomicBool,
    /// SSH may still be fine, but the channel for files isn't.
    dead: AtomicBool,
    /// The connection that replaced this one after it dropped.
    pub successor: tokio::sync::Mutex<Option<crate::remote::SharedRemote>>,
    /// Channel for copying on the server itself (None: the server can't).
    copier: tokio::sync::OnceCell<Option<RawSftpSession>>,
}

/// How much to copy per request, so there's progress to show and Stop works.
const COPY_PIECE: u64 = 32 * 1024 * 1024;

fn missing(e: &SftpError) -> bool {
    matches!(e, SftpError::Status(s) if s.status_code == StatusCode::NoSuchFile)
}

/// Not allowed, as opposed to not possible (a full disk, a lost connection).
pub fn denied(e: &anyhow::Error) -> bool {
    let is = |s: &SftpError| matches!(s, SftpError::Status(s) if matches!(s.status_code, StatusCode::PermissionDenied | StatusCode::OpUnsupported));
    e.chain().any(|c| c.downcast_ref::<SftpError>().is_some_and(is))
}

fn attrs() -> FileAttributes {
    FileAttributes::empty()
}

/// Whose file it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Owner {
    pub user: Option<u32>,
    pub group: Option<u32>,
}

impl SftpRemote {
    pub fn is_closed(&self) -> bool {
        self.line.handle.is_closed() || self.dead.load(Ordering::Relaxed)
    }

    pub async fn reconnect(&self) -> Result<SftpRemote> {
        let (bm, secret, trusted) = &self.login;
        connect(bm, secret.as_deref(), trusted.clone()).await
    }

    /// Close the connection.
    pub async fn close(&self) {
        let _ = tokio::time::timeout(Duration::from_secs(5), self.line.handle.disconnect(russh::Disconnect::ByApplication, "", "en")).await;
        self.dead.store(true, Ordering::Relaxed);
    }

    /// Does the server still answer?
    pub async fn answers(&self) -> bool {
        matches!(tokio::time::timeout(Duration::from_secs(10), self.sftp.canonicalize(".")).await, Ok(Ok(_)))
    }

    fn p(&self, path: &str) -> SftpString {
        self.names.encode(&norm_path(path)).into()
    }

    /// Pass on an error, and notice when the connection is gone.
    fn e(&self, e: SftpError) -> anyhow::Error {
        let e = anyhow::Error::from(e);
        if is_connection_error(&e) {
            self.dead.store(true, Ordering::Relaxed);
            return e.context("The connection to the server was lost");
        }
        e
    }

    fn entry(&self, path: String, name: String, md: &FileAttributes) -> RemoteEntry {
        let is_dir = md.is_dir();
        RemoteEntry {
            name,
            path,
            is_dir,
            size: if is_dir { None } else { md.size },
            modified: md.mtime.map(|t| t as i64),
            permissions: md.permissions.map(|p| p & 0o7777),
            is_link: md.is_symlink(),
            prec: 1,
        }
    }

    /// For a link: show what it points to. A link to nothing has no size.
    async fn follow(&self, e: &mut RemoteEntry) -> Result<()> {
        (e.size, e.permissions) = (None, None);
        match self.sftp.metadata(self.p(&e.path)).await {
            Ok(t) => {
                let real = self.entry(String::new(), String::new(), &t);
                (e.is_dir, e.size, e.modified, e.permissions) = (real.is_dir, real.size, real.modified, real.permissions);
            }
            Err(err) => {
                let err = self.e(err);
                if is_connection_error(&err) {
                    return Err(err);
                }
            }
        }
        Ok(())
    }

    pub async fn list(&self, dir: &str) -> Result<Vec<RemoteEntry>> {
        let dir = norm_path(dir);
        let mut out = Vec::new();
        for f in self.sftp.read_dir(self.p(&dir)).await.map_err(|e| self.e(e))? {
            let raw = f.file_name();
            if raw.as_bytes() == b"." || raw.as_bytes() == b".." {
                continue;
            }
            let name = self.names.decode(raw.as_bytes());
            out.push(self.entry(join_path(&dir, &name), name, &f.metadata()));
        }
        // Look where links lead, several at a time.
        let links: Vec<usize> = (0..out.len()).filter(|i| out[*i].is_link).collect();
        let mut found = futures::stream::iter(links)
            .map(|i| {
                let mut e = out[i].clone();
                async move { self.follow(&mut e).await.map(|_| (i, e)) }
            })
            .buffer_unordered(16)
            .collect::<Vec<_>>()
            .await;
        for r in found.drain(..) {
            let (i, e) = r?;
            out[i] = e;
        }
        Ok(out)
    }

    /// What's there with this name.
    pub async fn stat(&self, path: &str) -> Result<Option<RemoteEntry>> {
        let path = norm_path(path);
        let md = match self.sftp.symlink_metadata(self.p(&path)).await {
            Err(e) if missing(&e) => return Ok(None),
            r => r.map_err(|e| self.e(e))?,
        };
        let mut e = self.entry(path.clone(), file_name(&path), &md);
        if e.is_link {
            self.follow(&mut e).await?;
        }
        Ok(Some(e))
    }

    /// Is there anything with this name? (A link to nothing counts.)
    pub async fn in_use(&self, path: &str) -> Result<bool> {
        match self.sftp.symlink_metadata(self.p(path)).await {
            Ok(_) => Ok(true),
            Err(e) if missing(&e) => Ok(false),
            Err(e) => Err(self.e(e)),
        }
    }

    pub async fn owner(&self, path: &str) -> Result<Owner> {
        let m = self.sftp.metadata(self.p(path)).await.map_err(|e| self.e(e))?;
        Ok(Owner { user: m.uid, group: m.gid })
    }

    pub async fn set_owner(&self, path: &str, o: Owner) -> Result<()> {
        self.set(path, FileAttributes { uid: o.user, gid: o.group, ..attrs() }).await
    }

    /// The path of the file a link leads to.
    pub async fn real_path(&self, path: &str) -> Result<String> {
        let p = self.sftp.canonicalize(self.p(path)).await.map_err(|e| self.e(e))?;
        Ok(norm_path(&self.names.decode(p.as_bytes())))
    }

    pub async fn mkdir(&self, path: &str) -> Result<()> {
        self.sftp.create_dir(self.p(path)).await.map_err(|e| self.e(e))
    }

    pub async fn remove_dir(&self, path: &str) -> Result<()> {
        self.sftp.remove_dir(self.p(path)).await.map_err(|e| self.e(e))
    }

    pub async fn remove_file(&self, path: &str) -> Result<()> {
        self.sftp.remove_file(self.p(path)).await.map_err(|e| self.e(e))
    }

    /// Rename. OpenSSH refuses when the new name is in use; other servers may not.
    pub async fn rename(&self, from: &str, to: &str) -> Result<()> {
        self.sftp.rename(self.p(from), self.p(to)).await.map_err(|e| self.e(e))
    }

    /// Rename, replacing the file with that name in one go. False if the server can't.
    pub async fn rename_over(&self, from: &str, to: &str) -> Result<bool> {
        match self.sftp.posix_rename(self.p(from), self.p(to)).await {
            Ok(done) => Ok(done),
            Err(e) => {
                let e = self.e(e);
                if is_connection_error(&e) { Err(e) } else { Ok(false) }
            }
        }
    }

    async fn set(&self, path: &str, a: FileAttributes) -> Result<()> {
        self.sftp.set_metadata(self.p(path), a).await.map_err(|e| self.e(e))
    }

    pub async fn chmod(&self, path: &str, mode: u32) -> Result<()> {
        self.set(path, FileAttributes { permissions: Some(mode & 0o7777), ..attrs() }).await
    }

    /// Returns whether the server did it.
    pub async fn set_modified(&self, path: &str, t: i64) -> bool {
        let Ok(t) = u32::try_from(t) else { return false };
        match self.set(path, FileAttributes { atime: Some(t), mtime: Some(t), ..attrs() }).await {
            Ok(()) => true,
            Err(e) => {
                if !is_connection_error(&e) {
                    self.no_dates.store(true, Ordering::Relaxed);
                }
                false
            }
        }
    }

    pub async fn open(&self, path: &str) -> Result<File> {
        self.sftp.open(self.p(path)).await.map_err(|e| self.e(e))
    }

    /// Create a file that isn't there yet, with these permissions.
    pub async fn create_new(&self, path: &str, mode: Option<u32>) -> Result<File> {
        let flags = OpenFlags::CREATE | OpenFlags::EXCLUDE | OpenFlags::WRITE;
        let a = FileAttributes { permissions: mode.map(|m| m & 0o777), ..attrs() };
        self.sftp.open_with_flags_and_attributes(self.p(path), flags, a).await.map_err(|e| self.e(e))
    }

    /// Open a file to write it anew (`empty`), or to go on with it.
    pub async fn open_write(&self, path: &str, empty: bool) -> Result<File> {
        let flags = if empty { OpenFlags::CREATE | OpenFlags::TRUNCATE | OpenFlags::WRITE } else { OpenFlags::WRITE };
        self.sftp.open_with_flags(self.p(path), flags).await.map_err(|e| self.e(e))
    }

    /// OpenSSH 9 and later can copy files without sending them to us and back.
    async fn open_copier(&self) -> Option<RawSftpSession> {
        let open = async {
            let raw = RawSftpSession::new(session(&self.line, &self.login.0, self.login.1.as_deref()).await.ok()?);
            raw.set_timeout(120);
            let version = raw.init().await.ok()?;
            (version.extensions.get("copy-data").map(String::as_str) == Some("1")).then_some(raw)
        };
        tokio::time::timeout(Duration::from_secs(30), open).await.ok().flatten()
    }

    /// Whether this server can copy files by itself.
    pub async fn copies_files(&self) -> bool {
        self.copier.get_or_init(|| self.open_copier()).await.is_some()
    }

    /// Copy the contents of a file into `to` (which is ours to overwrite) on the server
    /// itself. Returns false if the server can't do that.
    pub async fn copy_on_server(&self, from: &str, to: &str, prog: &Progress) -> Result<bool> {
        let Some(raw) = self.copier.get_or_init(|| self.open_copier()).await else { return Ok(false) };
        let src = guard(prog, STALL, raw.open(self.p(from), OpenFlags::READ, attrs())).await?.handle;
        let flags = OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::TRUNCATE;
        let dst = match guard(prog, STALL, raw.open(self.p(to), flags, attrs())).await {
            Ok(h) => h.handle,
            Err(e) => {
                let _ = raw.close(&src).await;
                return Err(e);
            }
        };
        let res = Self::copy_pieces(raw, &src, &dst, prog).await;
        let closed = raw.close(&dst).await;
        let _ = raw.close(&src).await;
        let supported = res?;
        closed?;
        Ok(supported)
    }

    async fn copy_pieces(raw: &RawSftpSession, src: &SftpHandle, dst: &SftpHandle, prog: &Progress) -> Result<bool> {
        let size = raw.fstat(src).await?.attrs.size.unwrap_or(0);
        let mut at = 0;
        while at < size {
            if prog.cancelled() {
                bail!("Cancelled");
            }
            let n = COPY_PIECE.min(size - at);
            let mut msg = Vec::new();
            let handle = |msg: &mut Vec<u8>, h: &SftpHandle| {
                msg.extend((h.as_bytes().len() as u32).to_be_bytes());
                msg.extend(h.as_bytes());
            };
            handle(&mut msg, src);
            msg.extend(at.to_be_bytes());
            msg.extend(n.to_be_bytes());
            handle(&mut msg, dst);
            msg.extend(at.to_be_bytes());
            match raw.extended("copy-data", msg).await? {
                Packet::Status(s) if s.status_code == StatusCode::Ok => prog.add(n),
                Packet::Status(s) if s.status_code == StatusCode::Eof => break, // got shorter meanwhile
                Packet::Status(s) if s.status_code == StatusCode::OpUnsupported && at == 0 => return Ok(false),
                Packet::Status(s) => return Err(SftpError::Status(s).into()),
                _ => bail!("Unexpected answer from the server"),
            }
            at += n;
        }
        Ok(true)
    }
}

/// Log in. This can take a while when an agent asks for confirmation, but not for ever.
pub async fn connect(bm: &Bookmark, secret: Option<&str>, trusted: Option<PublicKey>) -> Result<SftpRemote> {
    let limit = if matches!(bm.ssh_auth, SshAuth::Agent | SshAuth::Auto) { 120 } else { 60 };
    match tokio::time::timeout(Duration::from_secs(limit), log_in(bm, secret, trusted)).await {
        Ok(r) => r,
        Err(_) => Err(lost(format!("{} doesn't answer: connection timed out", bm.host.trim()))),
    }
}

/// Start the server's SFTP program: as the user who logged in, or as root.
async fn session(line: &ssh::Line, bm: &Bookmark, secret: Option<&str>) -> Result<Box<dyn ssh::Io>> {
    if bm.root {
        return ssh::as_root(line, bm.host.trim(), secret).await;
    }
    let channel = line.handle.channel_open_session().await?;
    channel.request_subsystem(true, "sftp").await?;
    Ok(Box::new(channel.into_stream()))
}

async fn log_in(bm: &Bookmark, secret: Option<&str>, trusted: Option<PublicKey>) -> Result<SftpRemote> {
    let host = bm.host.trim();
    let line = ssh::open(bm, secret, trusted.clone()).await?;
    let sftp = SftpSession::new(session(&line, bm, secret).await?).await.map_err(|e| anyhow::Error::from(e).context("The server did not start SFTP"))?;
    sftp.set_timeout(120);
    let names = Names::default();
    let home = sftp.canonicalize(".").await.map(|p| norm_path(&names.decode(p.as_bytes()))).unwrap_or_else(|_| "/".into());
    let id = format!("sftp://{}@{host}:{}", line.user, if bm.port == 0 { 22 } else { bm.port });
    Ok(SftpRemote {
        sftp,
        line,
        names,
        home,
        id,
        login: (bm.clone(), secret.map(String::from), trusted),
        no_dates: Default::default(),
        no_temp: Default::default(),
        dead: Default::default(),
        successor: Default::default(),
        copier: Default::default(),
    })
}

pub fn expand_tilde(p: &str) -> String {
    if let Some(rest) = p.strip_prefix("~/") {
        if let Some(b) = directories::BaseDirs::new() {
            return b.home_dir().join(rest).to_string_lossy().into_owned();
        }
    }
    p.to_string()
}
