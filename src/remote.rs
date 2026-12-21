//! A single interface over all protocols: SFTP (russh), FTP/FTPS (suppaftp), WebDAV (reqwest)
//! and cloud storage (bucket handling in cloud.rs, objects via OpenDAL).

use crate::model::{file_name, join_path, norm_path, Bookmark, Protocol, RemoteEntry};
use crate::cloud::CloudRemote;
use crate::ftp::FtpRemote;
use crate::webdav::DavRemote;
use crate::sftp::{self, SftpRemote};
use anyhow::{anyhow, bail, Context, Result};
use futures::{StreamExt, TryStreamExt};
use opendal::{EntryMode, Operator};
use russh::keys::PublicKey;
use russh_sftp::protocol::{FileAttributes, OpenFlags};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const CHUNK: usize = 256 * 1024;

#[derive(Default)]
pub struct Progress {
    pub done: AtomicU64,
    pub total: AtomicU64,
    pub cancel: AtomicBool,
}

impl Progress {
    pub fn add(&self, n: u64) {
        self.done.fetch_add(n, Ordering::Relaxed);
    }
    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
}

pub enum Remote {
    Sftp(SftpRemote),
    Ftp(FtpRemote),
    Dav(DavRemote),
    Cloud(CloudRemote),
}

pub type SharedRemote = Arc<Remote>;

/// Build the OpenDAL path for an absolute remote path.
fn dal(path: &str, dir: bool) -> String {
    let p = norm_path(path);
    let p = p.trim_start_matches('/');
    if dir {
        if p.is_empty() { "/".into() } else { format!("{p}/") }
    } else {
        p.to_string()
    }
}

impl Remote {
    /// Connect and return the remote plus the directory to open first.
    pub async fn connect(bm: &Bookmark, secret: Option<String>, trusted: Option<PublicKey>) -> Result<(Remote, String)> {
        let initial = |home: &str| {
            if bm.path.trim().is_empty() { norm_path(home) } else { norm_path(bm.path.trim()) }
        };
        if bm.protocol == Protocol::Sftp {
            let r = sftp::connect(bm, secret.as_deref(), trusted).await?;
            let start = initial(&r.home);
            return Ok((Remote::Sftp(r), start));
        }
        if matches!(bm.protocol, Protocol::Ftp | Protocol::Ftps) {
            let r = FtpRemote::connect(bm, secret.as_deref()).await?;
            let start = initial(&r.home);
            r.list(&start).await.map_err(|e| anyhow!("Could not open {start}: {e}"))?;
            return Ok((Remote::Ftp(r), start));
        }
        if matches!(bm.protocol, Protocol::WebDav | Protocol::WebDavs) {
            let r = DavRemote::new(bm, secret.as_deref())?;
            let start = initial("/");
            r.list(&start).await?;
            return Ok((Remote::Dav(r), start));
        }
        let r = CloudRemote::new(bm, secret.as_deref())?;
        let remote = Remote::Cloud(r);
        let start = initial("/");
        // Verify credentials/connectivity up front by listing the start directory.
        tokio::time::timeout(std::time::Duration::from_secs(30), remote.list(&start))
            .await
            .map_err(|_| anyhow!("Connection timed out"))?
            .map_err(|e| friendly_cloud_error(bm, e))?;
        Ok((remote, start))
    }

    /// For cloud storage: the bucket operator and the path inside the bucket.
    async fn cloud_split(c: &CloudRemote, path: &str) -> Result<(Operator, String)> {
        let (bucket, inner) = CloudRemote::split(path).ok_or_else(|| anyhow!("Open a {} first: files can't be stored at the top level", c.bucket_word()))?;
        Ok((c.op(&bucket).await?, inner))
    }

    /// Whether `path` is a bucket itself (`/name`).
    fn is_bucket_path(path: &str) -> bool {
        matches!(CloudRemote::split(path), Some((_, inner)) if inner == "/")
    }

    pub async fn list(&self, dir: &str) -> Result<Vec<RemoteEntry>> {
        let mut v = self.list_raw(dir).await?;
        v.retain(|e| !is_temp_name(&e.name));
        Ok(v)
    }

    async fn list_raw(&self, dir: &str) -> Result<Vec<RemoteEntry>> {
        let dir = norm_path(dir);
        let mut out = Vec::new();
        match self {
            Remote::Sftp(r) => {
                for e in r.sftp.read_dir(dir.clone()).await? {
                    let name = e.file_name();
                    if name == "." || name == ".." {
                        continue;
                    }
                    let md = e.metadata();
                    let path = join_path(&dir, &name);
                    let mut is_dir = md.is_dir();
                    if md.is_symlink() {
                        // Follow symlinks so linked folders can be opened.
                        if let Ok(t) = r.sftp.metadata(path.clone()).await {
                            is_dir = t.is_dir();
                        }
                    }
                    out.push(RemoteEntry {
                        name,
                        path,
                        is_dir,
                        size: if is_dir { None } else { md.size },
                        modified: md.mtime.map(|t| t as i64),
                        permissions: md.permissions.map(|p| p & 0o7777),
                        is_link: md.is_symlink(),
                    });
                }
            }
            Remote::Ftp(f) => return f.list(&dir).await,
            Remote::Dav(d) => return d.list(&dir).await,
            Remote::Cloud(c) => {
                if dir == "/" {
                    return c.list_buckets().await;
                }
                let (op, inner) = Self::cloud_split(c, &dir).await?;
                let base = dal(&inner, true);
                let entries = op.list(&base).await?;
                for e in entries {
                    let p = e.path();
                    if p == base || p.is_empty() || p == "/" {
                        continue;
                    }
                    let md = e.metadata();
                    let is_dir = md.mode() == EntryMode::DIR || p.ends_with('/');
                    let name = e.name().trim_end_matches('/').to_string();
                    if name.is_empty() {
                        continue;
                    }
                    out.push(RemoteEntry {
                        path: join_path(&dir, &name),
                        name,
                        is_dir,
                        size: if is_dir { None } else { Some(md.content_length()) },
                        modified: md.last_modified().map(|t| t.into_inner().as_second()),
                        permissions: None,
                        is_link: false,
                    });
                }
            }
        }
        Ok(out)
    }

    pub async fn mkdir(&self, path: &str) -> Result<()> {
        match self {
            Remote::Sftp(r) => r.sftp.create_dir(norm_path(path)).await?,
            Remote::Ftp(f) => f.mkdir(path).await?,
            Remote::Dav(d) => d.mkdir(path).await?,
            Remote::Cloud(c) => {
                if Self::is_bucket_path(path) {
                    c.create_bucket(&crate::model::file_name(path)).await?;
                } else {
                    let (op, inner) = Self::cloud_split(c, path).await?;
                    op.create_dir(&dal(&inner, true)).await?;
                }
            }
        }
        Ok(())
    }

    pub async fn rename(&self, from: &str, to: &str, is_dir: bool) -> Result<()> {
        match self {
            Remote::Sftp(r) => r.sftp.rename(norm_path(from), norm_path(to)).await?,
            Remote::Ftp(f) => f.rename(from, to).await?,
            Remote::Dav(d) => d.rename(from, to, is_dir).await?,
            Remote::Cloud(c) => {
                if Self::is_bucket_path(from) {
                    bail!("{}s can't be renamed", c.bucket_word());
                }
                let (from_bucket, _) = CloudRemote::split(from).unwrap_or_default();
                let (to_bucket, _) = CloudRemote::split(to).ok_or_else(|| anyhow!("Can't move items to the top level"))?;
                if from_bucket != to_bucket {
                    bail!("Moving between {}s isn't supported. Download and upload instead.", c.bucket_word());
                }
                let (op, from_in) = Self::cloud_split(c, from).await?;
                let (_, to_in) = Self::cloud_split(c, to).await?;
                let cap = op.info().capability();
                if cap.rename {
                    op.rename(&dal(&from_in, is_dir), &dal(&to_in, is_dir)).await?
                } else if !cap.copy {
                    bail!("This server does not support renaming or moving");
                } else if !is_dir {
                    if op.exists(&dal(&to_in, false)).await.unwrap_or(false) {
                        bail!("an item with this name already exists there");
                    }
                    copy_verified(&op, &dal(&from_in, false), &dal(&to_in, false)).await?;
                    op.delete(&dal(&from_in, false)).await?;
                } else {
                    // Object storage has no folders to rename: copy every object, then delete
                    // exactly the objects that were copied. Anything added to the folder while
                    // this runs is left alone, and a failed copy is undone, so nothing is lost.
                    let files = self.walk(from).await?;
                    let mut copied: Vec<(String, String)> = Vec::new();
                    let mut dirs: Vec<(String, String)> = Vec::new();
                    for (_, rel, size) in &files {
                        let src = format!("{}/{}", from_in.trim_end_matches('/'), rel);
                        let dst = format!("{}/{}", to_in.trim_end_matches('/'), rel);
                        if size.is_some() {
                            if let Err(e) = copy_verified(&op, &dal(&src, false), &dal(&dst, false)).await {
                                for (_, d) in &copied {
                                    let _ = op.delete(d).await;
                                }
                                return Err(e.context(format!("copying {rel} (the move was undone; nothing was deleted)")));
                            }
                            copied.push((dal(&src, false), dal(&dst, false)));
                        } else {
                            let _ = op.create_dir(&dal(&dst, true)).await;
                            dirs.push((dal(&src, true), dal(&dst, true)));
                        }
                    }
                    op.create_dir(&dal(&to_in, true)).await?;
                    for (s, _) in &copied {
                        op.delete(s).await.context("removing an original after copying")?;
                    }
                    for (s, _) in &dirs {
                        let _ = op.delete(s).await;
                    }
                    // The folder marker itself (if it's now empty, the folder disappears).
                    let _ = op.delete(&dal(&from_in, true)).await;
                }
            }
        }
        Ok(())
    }

    /// Move items into `dest_dir` on this same connection. Never overwrites: items whose
    /// name already exists there are skipped. Returns (moved count, skipped items + reason).
    pub async fn move_items(&self, items: &[RemoteEntry], dest_dir: &str) -> Result<(usize, Vec<(String, String)>)> {
        let dest_dir = norm_path(dest_dir);
        let existing: std::collections::HashSet<String> = self.list(&dest_dir).await?.into_iter().map(|e| e.name).collect();
        let mut moved = 0;
        let mut skipped = Vec::new();
        for e in items {
            let from = norm_path(&e.path);
            if crate::model::parent_path(&from) == dest_dir {
                continue; // already there
            }
            if e.is_dir && (dest_dir == from || dest_dir.starts_with(&format!("{from}/"))) {
                skipped.push((e.name.clone(), "a folder can't be moved into itself".into()));
                continue;
            }
            if let Remote::Cloud(c) = self {
                if Self::is_bucket_path(&from) {
                    skipped.push((e.name.clone(), format!("{}s can't be moved", c.bucket_word())));
                    continue;
                }
            }
            if existing.contains(&e.name) {
                skipped.push((e.name.clone(), "an item with this name already exists there".into()));
                continue;
            }
            match self.rename(&from, &join_path(&dest_dir, &e.name), e.is_dir && !e.is_link).await {
                Ok(()) => moved += 1,
                Err(err) => skipped.push((e.name.clone(), format!("{err:#}"))),
            }
        }
        Ok((moved, skipped))
    }

    /// Delete a file, or a folder with everything inside it. A symbolic link is removed
    /// as a link: the folder it points to is never touched.
    pub async fn delete(&self, path: &str, is_dir: bool, is_link: bool) -> Result<()> {
        match self {
            Remote::Sftp(r) => {
                // Check the path itself (lstat), not what it points to.
                let link = is_link || r.sftp.symlink_metadata(norm_path(path)).await.map(|m| m.is_symlink()).unwrap_or(false);
                if is_dir && !link {
                    Box::pin(self.sftp_rmdir_recursive(r, norm_path(path))).await?;
                } else {
                    r.sftp.remove_file(norm_path(path)).await?;
                }
            }
            Remote::Dav(d) => d.delete(path, is_dir).await?,
            Remote::Ftp(f) => {
                if is_dir && !is_link {
                    f.remove_dir_recursive(path).await?;
                } else {
                    f.remove_file(path).await?;
                }
            }
            Remote::Cloud(c) => {
                if Self::is_bucket_path(path) {
                    c.delete_bucket(&crate::model::file_name(path)).await?;
                } else {
                    let (op, inner) = Self::cloud_split(c, path).await?;
                    if is_dir {
                        op.delete_with(&dal(&inner, true)).recursive(true).await?;
                    } else {
                        op.delete(&dal(&inner, false)).await?;
                    }
                }
            }
        }
        Ok(())
    }

    async fn sftp_rmdir_recursive(&self, r: &SftpRemote, dir: String) -> Result<()> {
        for e in r.sftp.read_dir(dir.clone()).await? {
            let name = e.file_name();
            if name == "." || name == ".." {
                continue;
            }
            let p = join_path(&dir, &name);
            let md = e.metadata();
            if md.is_dir() && !md.is_symlink() {
                Box::pin(self.sftp_rmdir_recursive(r, p)).await?;
            } else {
                r.sftp.remove_file(p).await?;
            }
        }
        r.sftp.remove_dir(dir).await?;
        Ok(())
    }

    pub fn supports_permissions(&self) -> bool {
        matches!(self, Remote::Sftp(_) | Remote::Ftp(_))
    }

    pub async fn chmod(&self, path: &str, mode: u32) -> Result<()> {
        match self {
            Remote::Sftp(r) => {
                let attrs = FileAttributes { permissions: Some(mode & 0o7777), ..FileAttributes::empty() };
                r.sftp.set_metadata(norm_path(path), attrs).await?;
                Ok(())
            }
            Remote::Ftp(f) => f.chmod(path, mode).await,
            Remote::Dav(_) => bail!("WebDAV does not support Unix permissions"),
            Remote::Cloud(_) => bail!("Permissions are only supported over SFTP and FTP"),
        }
    }

    /// All files under a remote folder: (absolute path, relative path, size). Empty dirs listed with size None.
    pub async fn walk(&self, root: &str) -> Result<Vec<(String, String, Option<u64>)>> {
        let root = norm_path(root);
        let mut out = Vec::new();
        let mut stack = vec![root.clone()];
        while let Some(dir) = stack.pop() {
            let entries = self.list(&dir).await?;
            let rel_dir = dir[root.len()..].trim_start_matches('/').to_string();
            if entries.is_empty() {
                out.push((dir.clone(), rel_dir.clone(), None));
            }
            for e in entries {
                if e.is_dir && e.is_link {
                    // Linked folders are skipped: following them can loop forever (`up -> ..`)
                    // or pull in files from outside the folder being transferred.
                    continue;
                }
                if e.is_dir {
                    stack.push(e.path);
                } else {
                    let rel = e.path[root.len()..].trim_start_matches('/').to_string();
                    out.push((e.path, rel, Some(e.size.unwrap_or(0))));
                }
            }
        }
        Ok(out)
    }

    pub async fn download(&self, remote: &str, local: &Path, prog: &Progress) -> Result<()> {
        if let Some(parent) = local.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        let part = part_path(local);
        let res = self.download_inner(remote, &part, prog).await;
        match res {
            Ok(()) => {
                tokio::fs::rename(&part, local).await?;
                Ok(())
            }
            Err(e) => {
                crate::app::dbg_log("download failed/cancelled: removing partial file");
                let _ = tokio::fs::remove_file(&part).await;
                crate::app::dbg_log("partial file removed");
                Err(e)
            }
        }
    }

    async fn download_inner(&self, remote: &str, local: &Path, prog: &Progress) -> Result<()> {
        let mut out = tokio::fs::File::create(local)
            .await
            .with_context(|| format!("Cannot write {}", local.display()))?;
        match self {
            Remote::Sftp(r) => {
                let mut f = r.sftp.open(norm_path(remote)).await?;
                let mut buf = vec![0u8; CHUNK];
                loop {
                    if prog.cancelled() {
                        bail!("Cancelled");
                    }
                    let n = f.read(&mut buf).await?;
                    if n == 0 {
                        break;
                    }
                    out.write_all(&buf[..n]).await?;
                    prog.add(n as u64);
                }
            }
            Remote::Ftp(f) => f.download(remote, &mut out, prog).await?,
            Remote::Dav(d) => d.download(remote, &mut out, prog).await?,
            Remote::Cloud(c) => {
                let (op, inner) = Self::cloud_split(c, remote).await?;
                let rpath = dal(&inner, false);
                let rd = op.reader_with(&rpath).chunk(8 * 1024 * 1024).concurrent(4);
                let mut stream = rd.await?.into_bytes_stream(..).await?;
                while let Some(chunk) = stream.next().await {
                    if prog.cancelled() {
                        bail!("Cancelled");
                    }
                    let chunk = chunk?;
                    out.write_all(&chunk).await?;
                    prog.add(chunk.len() as u64);
                }
            }
        }
        out.flush().await?;
        Ok(())
    }

    pub async fn upload(&self, local: &Path, remote: &str, prog: &Arc<Progress>) -> Result<()> {
        let mut file = tokio::fs::File::open(local)
            .await
            .with_context(|| format!("Cannot read {}", local.display()))?;
        match self {
            Remote::Sftp(r) => {
                drop(file);
                sftp_upload(r, local, &norm_path(remote), prog).await?;
            }
            Remote::Ftp(f) => {
                drop(file);
                f.upload(local, remote, prog).await?;
            }
            Remote::Dav(d) => {
                drop(file);
                d.upload(local, remote, prog).await?;
            }
            Remote::Cloud(c) => {
                let (op, inner) = Self::cloud_split(c, remote).await?;
                let wpath = dal(&inner, false);
                let size = 8 * 1024 * 1024;
                let wr = op.writer_with(&wpath).chunk(size).concurrent(4);
                let mut w = wr.await?;
                let mut buf = vec![0u8; size];
                loop {
                    if prog.cancelled() {
                        let _ = w.abort().await;
                        bail!("Cancelled");
                    }
                    let n = read_full(&mut file, &mut buf).await?;
                    if n == 0 {
                        break;
                    }
                    w.write(buf[..n].to_vec()).await?;
                    prog.add(n as u64);
                }
                w.close().await?;
            }
        }
        Ok(())
    }

    pub async fn exists(&self, path: &str) -> bool {
        match self {
            Remote::Sftp(r) => r.sftp.try_exists(norm_path(path)).await.unwrap_or(false),
            Remote::Ftp(f) => f.exists(path).await,
            Remote::Dav(d) => d.exists(path).await,
            Remote::Cloud(c) => {
                if Self::is_bucket_path(path) {
                    c.bucket_exists(&crate::model::file_name(path)).await
                } else {
                    match Self::cloud_split(c, path).await {
                        Ok((op, inner)) => op.exists(&dal(&inner, false)).await.unwrap_or(false),
                        Err(_) => false,
                    }
                }
            }
        }
    }
}

/// Copy an object and confirm the copy is complete (same size) before the caller deletes
/// the original. Some services (Azure) may finish copies in the background.
async fn copy_verified(op: &Operator, src: &str, dst: &str) -> Result<()> {
    let want = op.stat(src).await?.content_length();
    op.copy(src, dst).await?;
    for _ in 0..30 {
        if let Ok(m) = op.stat(dst).await {
            if m.content_length() == want {
                return Ok(());
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }
    let _ = op.delete(dst).await;
    bail!("the copy of {src} didn't complete; the original was kept")
}

/// Copy a local file into an open remote SFTP file.
async fn sftp_stream(f: &mut russh_sftp::client::fs::File, local: &Path, prog: &Progress) -> Result<()> {
    let mut file = tokio::fs::File::open(local).await.with_context(|| format!("Cannot read {}", local.display()))?;
    let mut buf = vec![0u8; CHUNK];
    loop {
        if prog.cancelled() {
            bail!("Cancelled");
        }
        let n = file.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        f.write_all(&buf[..n]).await?;
        prog.add(n as u64);
    }
    f.flush().await?;
    Ok(())
}

/// Upload over SFTP without ever losing data:
/// - new file: written directly (a stopped upload removes only its own partial file);
/// - existing file: written to `<name>.cybertux-part` and swapped in, so a stopped or
///   failed upload leaves the original untouched. If the swap can't be done atomically,
///   the original is moved aside and put back on failure; it is deleted only once the
///   new file is in place.
/// - Falls back to overwriting in place (like other clients) when a temp file can't be
///   created here or would end up with a different owner/group. A symlinked target is
///   resolved first, so the link stays a link.
async fn sftp_upload(r: &SftpRemote, local: &Path, target: &str, prog: &Progress) -> Result<()> {
    let s = &r.sftp;
    let flags = OpenFlags::CREATE | OpenFlags::TRUNCATE | OpenFlags::WRITE;
    let mut target = target.to_string();
    if s.symlink_metadata(target.clone()).await.map(|m| m.is_symlink()).unwrap_or(false) {
        if let Ok(real) = s.canonicalize(target.clone()).await {
            target = real;
        }
    }
    let Some(old) = s.metadata(target.clone()).await.ok().filter(|m| !m.is_dir()) else {
        let mut f = s.open_with_flags(target.clone(), flags).await?;
        let res = sftp_stream(&mut f, local, prog).await;
        let _ = f.shutdown().await;
        if res.is_err() {
            let _ = s.remove_file(target.clone()).await;
        }
        return res;
    };
    let tmp = format!("{target}.cybertux-part");
    let mut tmp_file = None;
    if let Ok(f) = s.open_with_flags(tmp.clone(), flags).await {
        let same_owner = match f.metadata().await {
            Ok(m) => old.uid.is_none() || (m.uid == old.uid && m.gid == old.gid),
            Err(_) => false,
        };
        if same_owner {
            tmp_file = Some(f);
        } else {
            drop(f);
            let _ = s.remove_file(tmp.clone()).await;
        }
    }
    let Some(mut f) = tmp_file else {
        // In-place overwrite: no temp file possible here.
        let mut f = s.open_with_flags(target.clone(), flags).await?;
        let res = sftp_stream(&mut f, local, prog).await;
        let _ = f.shutdown().await;
        return res;
    };
    let res = sftp_stream(&mut f, local, prog).await;
    let _ = f.shutdown().await;
    if let Err(e) = res {
        let _ = s.remove_file(tmp.clone()).await;
        return Err(e);
    }
    if let Some(p) = old.permissions {
        let attrs = FileAttributes { permissions: Some(p & 0o7777), ..FileAttributes::empty() };
        let _ = s.set_metadata(tmp.clone(), attrs).await;
    }
    if matches!(s.posix_rename(tmp.clone(), target.clone()).await, Ok(true)) || s.rename(tmp.clone(), target.clone()).await.is_ok() {
        return Ok(());
    }
    let backup = format!("{target}.cybertux-old-{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
    s.rename(target.clone(), backup.clone())
        .await
        .map_err(|e| anyhow!("Could not replace {target}: {}. The original is unchanged; your upload was kept as {tmp}", e.to_string().trim_end_matches('.')))?;
    if let Err(e) = s.rename(tmp.clone(), target.clone()).await {
        let _ = s.rename(backup.clone(), target.clone()).await;
        bail!("Could not replace {target}: {}. The original is unchanged; your upload was kept as {tmp}", e.to_string().trim_end_matches('.'));
    }
    let _ = s.remove_file(backup).await;
    Ok(())
}

/// Names CyberTux uses for its own temporary files; hidden from listings and folder transfers.
pub fn is_temp_name(name: &str) -> bool {
    name.ends_with(".cybertux-part") || name.contains(".cybertux-old-")
}

async fn read_full(f: &mut tokio::fs::File, buf: &mut [u8]) -> Result<usize> {
    let mut filled = 0;
    while filled < buf.len() {
        let n = f.read(&mut buf[filled..]).await?;
        if n == 0 {
            break;
        }
        filled += n;
    }
    Ok(filled)
}

fn part_path(local: &Path) -> PathBuf {
    let mut s = local.as_os_str().to_owned();
    s.push(".cybertux-part");
    PathBuf::from(s)
}

/// Pick a non-clashing local name: "file (1).txt".
pub fn unique_local(path: &Path) -> PathBuf {
    if !path.exists() {
        return path.to_path_buf();
    }
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let ext = path.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    for i in 1.. {
        let cand = path.with_file_name(format!("{stem} ({i}){ext}"));
        if !cand.exists() {
            return cand;
        }
    }
    unreachable!()
}

/// Pick a non-clashing remote name.
pub async fn unique_remote(remote: &Remote, path: &str) -> String {
    if !remote.exists(path).await {
        return path.to_string();
    }
    let name = file_name(path);
    let parent = crate::model::parent_path(path);
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 => (name[..i].to_string(), name[i..].to_string()),
        _ => (name.clone(), String::new()),
    };
    for i in 1..1000 {
        let cand = join_path(&parent, &format!("{stem} ({i}){ext}"));
        if !remote.exists(&cand).await {
            return cand;
        }
    }
    path.to_string()
}

/// Local files under a folder: (absolute path, relative path). Empty folders included with is_dir=true.
pub fn walk_local(root: &Path) -> Vec<(PathBuf, String, bool)> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        let mut any = false;
        for e in rd.flatten() {
            if is_temp_name(&e.file_name().to_string_lossy()) {
                continue; // a CyberTux download still in progress
            }
            any = true;
            let p = e.path();
            let rel = p.strip_prefix(root).unwrap_or(&p).to_string_lossy().replace('\\', "/");
            match e.file_type() {
                Ok(t) if t.is_dir() => stack.push(p),
                Ok(_) => out.push((p, rel, false)),
                Err(_) => {}
            }
        }
        if !any {
            let rel = dir.strip_prefix(root).unwrap_or(&dir).to_string_lossy().replace('\\', "/");
            out.push((dir.clone(), rel, true));
        }
    }
    out
}

#[allow(dead_code)]
async fn _assert_send(r: SharedRemote) {
    let _ = r.list("/").await;
    let _ = futures::stream::empty::<Result<()>>().try_collect::<Vec<_>>().await;
}

/// Turn verbose cloud API errors into short messages for the UI.
fn friendly_cloud_error(bm: &Bookmark, e: anyhow::Error) -> anyhow::Error {
    if let Some(oe) = e.downcast_ref::<opendal::Error>() {
        let what = if bm.protocol == Protocol::AzureBlob { "container" } else { "bucket" };
        let msg = format!("{e:#} {oe:?}");
        if ["NoSuchBucket", "ContainerNotFound", "does not exist", "bucket_not_found"].iter().any(|k| msg.contains(k)) {
            let b = CloudRemote::split(&bm.path).map(|(b, _)| b).unwrap_or_default();
            return anyhow!("The {what} “{b}” was not found.");
        }
        return match oe.kind() {
            opendal::ErrorKind::PermissionDenied => anyhow!(
                "Authentication failed: the server rejected your {} / {} (permission denied).",
                bm.protocol.user_label(),
                bm.protocol.secret_label()
            ),
            opendal::ErrorKind::NotFound => anyhow!("The {what} in Path was not found."),
            opendal::ErrorKind::ConfigInvalid => anyhow!("Invalid settings: {}", first_msg(oe)),
            _ => anyhow!("Could not connect: {}", first_msg(oe)),
        };
    }
    // Our own bucket-level errors are already readable.
    e
}

fn first_msg(e: &opendal::Error) -> String {
    let m = e.message().to_string();
    if m.is_empty() { format!("{:?}", e.kind()) } else { m }
}
