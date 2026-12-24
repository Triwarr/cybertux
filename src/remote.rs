//! A single interface over all protocols: SFTP (russh), FTP/FTPS, WebDAV (reqwest) and cloud
//! storage (bucket handling in cloud.rs, objects via OpenDAL).

use crate::cloud::CloudRemote;
use crate::files;
use crate::ftp::FtpRemote;
use crate::limits;
use crate::model::{file_name, join_path, norm_path, parent_path, Bookmark, Protocol, RemoteEntry};
use crate::net::{is_connection_error, lost, plain};
use crate::objects::is_bucket;
use crate::resume;
use crate::sftp::{self, SftpRemote};
use crate::webdav::DavRemote;
use anyhow::{anyhow, bail, Context, Result};
use futures::StreamExt;
use russh::keys::PublicKey;
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};

const CHUNK: usize = 256 * 1024;

/// Progress of a transfer. Each file in a folder transfer has its own, which also counts
/// towards the progress of the whole.
#[derive(Default)]
pub struct Progress {
    pub done: AtomicU64,
    pub total: AtomicU64,
    pub cancel: AtomicBool,
    /// Part of `done` that didn't have to be transferred (already there when resuming).
    pub skipped: AtomicU64,
    /// Journal key of the unfinished file this transfer left behind, if any.
    pub partial: std::sync::Mutex<Option<String>>,
    pub whole: Option<Arc<Progress>>,
    /// Stops together with the whole, but doesn't count towards it.
    silent: bool,
}

/// How to copy a file.
#[derive(Debug, Clone, Copy)]
pub struct CopyOpts {
    /// Give the copy the modification date of the original.
    pub keep_dates: bool,
    /// Continue an unfinished copy of the same file.
    pub resume: bool,
    /// Upload to a temporary name, and rename the file when it's complete.
    pub temp: bool,
}

impl Default for CopyOpts {
    fn default() -> Self {
        CopyOpts { keep_dates: false, resume: false, temp: true }
    }
}

impl Progress {
    /// Progress of one file that is part of `whole`.
    pub fn part_of(whole: &Arc<Progress>) -> Progress {
        Progress { whole: Some(whole.clone()), ..Default::default() }
    }
    pub fn silent_part_of(whole: &Arc<Progress>) -> Progress {
        Progress { silent: true, ..Progress::part_of(whole) }
    }
    fn counts_for(&self) -> Option<&Arc<Progress>> {
        self.whole.as_ref().filter(|_| !self.silent)
    }
    pub fn add(&self, n: u64) {
        self.done.fetch_add(n, Ordering::Relaxed);
        if let Some(w) = self.counts_for() {
            w.add(n);
        }
    }
    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed) || self.whole.as_ref().is_some_and(|w| w.cancelled())
    }
    /// Count bytes that are already there.
    pub fn skip(&self, n: u64) {
        self.done.fetch_add(n, Ordering::Relaxed);
        self.skipped.fetch_add(n, Ordering::Relaxed);
        if let Some(w) = self.counts_for() {
            w.skip(n);
        }
    }
    /// Start counting from zero again (a file or transfer is started over).
    pub fn reset(&self) {
        self.take_back(self.done.load(Ordering::Relaxed), self.skipped.load(Ordering::Relaxed));
    }
    fn take_back(&self, done: u64, skipped: u64) {
        let sub = |a: &AtomicU64, n: u64| {
            let _ = a.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |v| Some(v.saturating_sub(n)));
        };
        sub(&self.done, done);
        sub(&self.skipped, skipped);
        if let Some(w) = self.counts_for() {
            w.take_back(done, skipped);
        }
    }
}

/// Wait for the network, but give up when the transfer is stopped or nothing moves for
/// `limit` seconds (a lost connection doesn't always give an error).
pub async fn guard<T, E: Into<anyhow::Error>>(prog: &Progress, limit: u64, f: impl std::future::Future<Output = std::result::Result<T, E>>) -> Result<T> {
    tokio::pin!(f);
    let mut last = (prog.done.load(Ordering::Relaxed), std::time::Instant::now());
    // Data that only goes into a buffer never has to wait: look before doing that too.
    if prog.cancelled() {
        bail!("Cancelled");
    }
    loop {
        if let Ok(r) = tokio::time::timeout(std::time::Duration::from_millis(200), &mut f).await {
            return r.map_err(Into::into);
        }
        if prog.cancelled() {
            bail!("Cancelled");
        }
        let done = prog.done.load(Ordering::Relaxed);
        if done != last.0 {
            last = (done, std::time::Instant::now());
        } else if last.1.elapsed().as_secs() >= limit {
            return Err(lost(format!("Connection timed out: no data for {limit} seconds")));
        }
    }
}

/// Seconds without any data after which a transfer is considered stuck.
pub const STALL: u64 = 90;

/// What identifies the contents of a file on the server.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Version {
    pub size: Option<u64>,
    pub modified: Option<i64>,
    /// How exact `modified` is, in seconds.
    pub prec: u32,
    /// What the server calls this version (ETag).
    pub tag: String,
}

impl Version {
    pub fn of(e: &RemoteEntry) -> Version {
        Version { size: e.size, modified: e.modified, prec: e.prec, tag: String::new() }
    }

    /// Is this the same version, as far as both tell?
    pub fn same(&self, o: &Version) -> bool {
        let size = self.size == o.size || self.size.is_none() || o.size.is_none();
        let tag = self.tag == o.tag || self.tag.is_empty() || o.tag.is_empty();
        let date = match (self.modified, o.modified) {
            // A listing can leave out the seconds.
            (Some(a), Some(b)) => (a - b).abs() < self.prec.max(o.prec).max(1) as i64,
            _ => true,
        };
        size && tag && date
    }
}

/// Why sending a file failed.
pub struct SendError {
    /// Something may have been written (false: refused before that).
    pub started: bool,
    pub err: anyhow::Error,
}

/// The server can't continue in the middle of a file.
#[derive(Debug)]
pub struct NoResume;

impl std::fmt::Display for NoResume {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("The server can't continue in the middle of a file")
    }
}

impl std::error::Error for NoResume {}

pub enum Remote {
    Sftp(SftpRemote),
    Ftp(FtpRemote),
    Dav(DavRemote),
    Cloud(CloudRemote),
}

pub type SharedRemote = Arc<Remote>;

fn in_use_error() -> anyhow::Error {
    anyhow!("an item with this name already exists there")
}

/// A name that can't be part of a path: "..", or one with a slash in it (cloud storage and
/// strange servers have those). It's shown, but nothing can be done with it.
fn show_odd_name(e: &mut RemoteEntry, dir: &str) {
    let name = e.name.clone();
    if matches!(name.as_str(), "" | "." | "..") || name.contains(['/', '\0']) {
        e.path = format!("{}/\0{}", dir.trim_end_matches('/'), name.replace('/', "\0"));
        e.name = format!("‹{}›", name.replace(['/', '\0'], "∕"));
        (e.is_dir, e.is_link) = (false, false);
    }
}

/// Whether nothing can be done with this item, because of its name.
pub fn has_odd_name(path: &str) -> bool {
    path.contains('\0')
}

fn usable(path: &str) -> Result<()> {
    if has_odd_name(path) {
        bail!("an item with a name like that can't be used here");
    }
    Ok(())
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
            return Ok((Remote::Ftp(r), start));
        }
        if matches!(bm.protocol, Protocol::WebDav | Protocol::WebDavs) {
            let r = DavRemote::new(bm, secret.as_deref())?;
            let start = initial("/");
            r.list(&start).await?;
            return Ok((Remote::Dav(r), start));
        }
        let r = CloudRemote::new(bm, secret.as_deref())?;
        r.reach().await?;
        let remote = Remote::Cloud(r);
        let start = initial("/");
        // Verify credentials/connectivity up front by listing the start directory.
        tokio::time::timeout(std::time::Duration::from_secs(30), remote.list(&start))
            .await
            .map_err(|_| lost("Connection timed out"))?
            .map_err(|e| friendly_cloud_error(bm, e))?;
        Ok((remote, start))
    }

    pub async fn list(&self, dir: &str) -> Result<Vec<RemoteEntry>> {
        let mut v = self.list_raw(dir).await?;
        v.retain(|e| !files::is_temp_name(&e.name));
        Ok(v)
    }

    /// Like `list`, including CyberTux's own unfinished files.
    pub async fn list_raw(&self, dir: &str) -> Result<Vec<RemoteEntry>> {
        usable(dir)?;
        let dir = norm_path(dir);
        let mut v = match self {
            Remote::Sftp(r) => r.list(&dir).await,
            Remote::Ftp(f) => f.list(&dir).await,
            Remote::Dav(d) => d.list(&dir).await,
            Remote::Cloud(c) => c.list_dir(&dir).await,
        }?;
        v.iter_mut().for_each(|e| show_odd_name(e, &dir));
        Ok(v)
    }

    /// What's there with this name, if anything. For a link: what it points to. Not being
    /// able to tell is an error.
    pub async fn stat(&self, path: &str) -> Result<Option<RemoteEntry>> {
        usable(path)?;
        if norm_path(path) == "/" {
            return Ok(Some(RemoteEntry { name: "/".into(), path: "/".into(), is_dir: true, size: None, modified: None, permissions: None, is_link: false, prec: 1 }));
        }
        match self {
            Remote::Sftp(r) => r.stat(path).await,
            Remote::Ftp(f) => f.stat(path).await,
            Remote::Dav(d) => d.stat(path).await,
            Remote::Cloud(c) => c.stat_object(path).await,
        }
    }

    /// The version of a file there is now. None: no such file.
    pub async fn version(&self, path: &str) -> Result<Option<Version>> {
        usable(path)?;
        match self {
            Remote::Ftp(f) => f.version(path).await,
            Remote::Dav(d) => d.version(path).await,
            Remote::Cloud(c) => c.version(path).await,
            Remote::Sftp(r) => Ok(r.stat(path).await?.filter(|e| !e.is_dir).map(|e| Version::of(&e))),
        }
    }

    /// Whether a file has to be looked up before it can be downloaded.
    pub fn needs_version(&self) -> bool {
        matches!(self, Remote::Cloud(_))
    }

    pub async fn size(&self, path: &str) -> Result<Option<u64>> {
        match self {
            Remote::Ftp(f) => f.size(path).await,
            _ => Ok(self.version(path).await?.and_then(|v| v.size)),
        }
    }

    /// Is there something with this name? Not being able to tell is an error, never a "no":
    /// a file could get overwritten because of it.
    pub async fn in_use(&self, path: &str) -> Result<bool> {
        usable(path)?;
        match self {
            Remote::Sftp(r) => r.in_use(path).await,
            Remote::Ftp(f) => f.in_use(path).await,
            Remote::Dav(d) => Ok(d.stat(path).await?.is_some()),
            Remote::Cloud(c) if is_bucket(path) => Ok(c.stat_object(path).await?.is_some()),
            Remote::Cloud(c) => c.object_exists(path).await,
        }
    }

    pub async fn mkdir(&self, path: &str) -> Result<()> {
        usable(path)?;
        match self {
            Remote::Sftp(r) => r.mkdir(path).await,
            Remote::Ftp(f) => f.mkdir(path).await,
            Remote::Dav(d) => d.mkdir(path).await,
            Remote::Cloud(c) if is_bucket(path) => c.create_bucket(&file_name(path)).await,
            Remote::Cloud(c) => c.make_dir(path).await,
        }
    }

    /// Create an empty file. Never replaces another one.
    pub async fn new_file(self: &Arc<Self>, path: &str) -> Result<()> {
        use crate::upload::{Known, There, Upload};
        usable(path)?;
        let empty = crate::store::cache_dir().join(format!("new-{}", uuid::Uuid::new_v4()));
        std::fs::write(&empty, b"").context("Cannot make a temporary file")?;
        let taken = |_: String| -> futures::future::BoxFuture<'_, Result<Option<String>>> { Box::pin(async { Ok(None) }) };
        let up = Upload {
            local: &empty,
            to: norm_path(path),
            known: Known::Nothing,
            there: There::Keep,
            opts: CopyOpts { keep_dates: false, resume: false, temp: true },
            pick: &taken,
            begun: &Default::default(),
        };
        let res = crate::upload::upload(self, up, &Arc::new(Progress::default())).await;
        let _ = std::fs::remove_file(&empty);
        if res?.to.is_none() {
            return Err(in_use_error());
        }
        Ok(())
    }

    /// Rename or move an item. Never replaces another one.
    pub async fn rename(&self, from: &str, to: &str, is_dir: bool) -> Result<()> {
        usable(from)?;
        usable(to)?;
        let (from, to) = (norm_path(from), norm_path(to));
        if from == to {
            return Ok(());
        }
        // Readme.md → README.md: on many servers that's the same file, so the new name seems
        // to be in use.
        let only_case = from.to_lowercase() == to.to_lowercase();
        let taken = match self {
            Remote::Cloud(_) => false, // it looks for itself
            _ if only_case => self.list_raw(&parent_path(&to)).await?.iter().any(|e| e.path == to),
            Remote::Dav(_) => false,
            _ => self.in_use(&to).await?,
        };
        if taken {
            return Err(in_use_error());
        }
        let done = match self {
            Remote::Sftp(r) if only_case => match r.rename(&from, &to).await {
                Err(e) if !is_connection_error(&e) => r.rename_over(&from, &to).await?,
                r => r.map(|_| true)?,
            },
            Remote::Sftp(r) => match r.rename(&from, &to).await {
                Err(e) if !is_connection_error(&e) && r.in_use(&to).await? => false,
                r => r.map(|_| true)?,
            },
            Remote::Ftp(f) => f.rename(&from, &to).await.map(|_| true)?,
            Remote::Dav(d) if only_case => {
                let between = join_path(&parent_path(&to), &files::temp_name(&file_name(&to)));
                if !d.rename(&from, &between, is_dir, false).await? {
                    false
                } else if !matches!(d.rename(&between, &to, is_dir, false).await, Ok(true)) {
                    d.rename(&between, &from, is_dir, false).await?;
                    false
                } else {
                    true
                }
            }
            Remote::Dav(d) => d.rename(&from, &to, is_dir, false).await?,
            Remote::Cloud(c) => c.move_object(&from, &to, is_dir).await?,
        };
        if done { Ok(()) } else { Err(in_use_error()) }
    }

    /// Give a file another name in the same folder, or put it back. False: that name is in
    /// use.
    pub async fn rename_new(&self, from: &str, to: &str) -> Result<bool> {
        match self {
            Remote::Dav(d) => d.rename(from, to, false, false).await,
            Remote::Cloud(c) => c.move_object(from, to, false).await,
            Remote::Ftp(f) => {
                if f.in_use(to).await? {
                    return Ok(false);
                }
                f.rename(from, to).await.map(|_| true)
            }
            Remote::Sftp(r) => {
                if r.in_use(to).await? {
                    return Ok(false);
                }
                // OpenSSH makes sure itself that nothing is replaced.
                let Err(e) = r.rename(from, to).await else { return Ok(true) };
                if is_connection_error(&e) {
                    return Err(e);
                }
                if r.in_use(to).await? {
                    return Ok(false);
                }
                if r.rename_over(from, to).await? { Ok(true) } else { Err(e) }
            }
        }
    }

    /// Put a file in the place of another one, in one step. False: the server can't do that.
    pub async fn rename_over(&self, from: &str, to: &str) -> Result<bool> {
        let res = match self {
            Remote::Sftp(r) => return r.rename_over(from, to).await,
            Remote::Ftp(f) => f.rename(from, to).await,
            Remote::Dav(d) => d.rename(from, to, false, true).await.map(|_| ()),
            Remote::Cloud(_) => return Ok(false),
        };
        match res {
            Ok(()) => Ok(true),
            Err(e) if is_connection_error(&e) || crate::webdav::status_of(&e) == Some(reqwest::StatusCode::LOCKED) => Err(e),
            Err(e) => {
                crate::app::dbg_log(&format!("renaming over {to}: {e:#}"));
                Ok(false)
            }
        }
    }

    /// Delete an unfinished file. Returns whether it's gone.
    pub async fn remove_temp(&self, path: &str) -> bool {
        let gone = async {
            let res = match self {
                Remote::Dav(d) => return d.remove_unfinished(path).await,
                Remote::Sftp(r) => r.remove_file(path).await,
                Remote::Ftp(f) => f.remove_file(path).await,
                Remote::Cloud(c) => c.delete_object(path, false).await,
            };
            match res {
                Ok(()) => true,
                Err(e) if is_connection_error(&e) => false,
                Err(_) => matches!(self.in_use(path).await, Ok(false)),
            }
        };
        tokio::time::timeout(std::time::Duration::from_secs(20), gone).await.unwrap_or(false)
    }

    /// The path of the file that a link leads to, if that can be found out.
    pub async fn link_target(&self, path: &str) -> Result<Option<String>> {
        let found = match self {
            Remote::Sftp(r) => r.real_path(path).await.map(Some),
            Remote::Ftp(f) => f.link_target(path).await,
            _ => Ok(None),
        };
        match found {
            Err(e) if is_connection_error(&e) => Err(e),
            Err(_) => Ok(None),
            Ok(p) => Ok(p.filter(|p| *p != norm_path(path))),
        }
    }

    /// Files can't be given their name after uploading them here.
    pub fn no_temp(&self) -> bool {
        self.no_temp_flag().is_some_and(|f| f.load(Ordering::Relaxed))
    }

    pub fn set_no_temp(&self) {
        if let Some(f) = self.no_temp_flag() {
            f.store(true, Ordering::Relaxed);
        }
    }

    fn no_temp_flag(&self) -> Option<&AtomicBool> {
        match self {
            Remote::Sftp(r) => Some(&r.no_temp),
            Remote::Ftp(f) => Some(&f.no_temp),
            Remote::Dav(d) => Some(&d.no_temp),
            Remote::Cloud(_) => None,
        }
    }

    /// The server takes care itself that a file is only replaced by a complete one.
    pub fn replaces_safely(&self, path: &str) -> bool {
        match self {
            Remote::Dav(d) => d.replaces_safely(path),
            Remote::Cloud(_) => true,
            _ => false,
        }
    }

    /// Why an item can't be copied into `dest_dir`, if so.
    pub fn cannot_copy(&self, from: &str, dest_dir: &str) -> Option<String> {
        if has_odd_name(from) {
            return Some("an item with a name like that can't be used here".into());
        }
        let Remote::Cloud(c) = self else { return None };
        if is_bucket(from) {
            return Some(format!("a {} can't be copied", c.bucket_word()));
        }
        (dest_dir == "/").then(|| format!("open a {} first: files can't be stored at the top level", c.bucket_word()))
    }

    /// Move items into `dest_dir` on this same connection. Never overwrites: items whose
    /// name is in use there are skipped. Returns (moved count, skipped items + reason).
    pub async fn move_items(&self, items: &[RemoteEntry], dest_dir: &str) -> Result<(usize, Vec<(RemoteEntry, String)>)> {
        let dest_dir = norm_path(dest_dir);
        let mut names: HashSet<String> = self.list(&dest_dir).await?.into_iter().map(|e| e.name).collect();
        let mut moved = 0;
        let mut skipped = Vec::new();
        let mut gone = false;
        for e in items {
            let mut skip = |why: String| skipped.push((e.clone(), why));
            if gone {
                skip("the connection was lost".into());
                continue;
            }
            if has_odd_name(&e.path) {
                skip("an item with a name like that can't be used here".into());
                continue;
            }
            let from = norm_path(&e.path);
            if parent_path(&from) == dest_dir {
                continue; // already there
            }
            if e.is_dir && (dest_dir == from || dest_dir.starts_with(&format!("{from}/"))) {
                skip("a folder can't be moved into itself".into());
                continue;
            }
            if names.contains(&e.name) {
                skip(in_use_error().to_string());
                continue;
            }
            match self.rename(&from, &join_path(&dest_dir, &e.name), e.is_dir && !e.is_link).await {
                Ok(()) => {
                    moved += 1;
                    names.insert(e.name.clone());
                }
                Err(err) => {
                    gone = is_connection_error(&err);
                    skip(plain(&err));
                }
            }
        }
        Ok((moved, skipped))
    }

    /// Delete a file, or a folder with everything inside it. A symbolic link is removed
    /// as a link: the folder it points to is never touched.
    pub async fn delete(&self, path: &str, is_dir: bool, is_link: bool) -> Result<()> {
        usable(path)?;
        if norm_path(path) == "/" {
            bail!("this can't be deleted");
        }
        match self {
            Remote::Sftp(r) => {
                // Check the path itself, not what it points to.
                let folder = is_dir && !is_link && r.stat(path).await?.is_some_and(|e| e.is_dir && !e.is_link);
                if folder { Box::pin(self.sftp_rmdir_recursive(r, norm_path(path))).await } else { r.remove_file(path).await }
            }
            Remote::Dav(d) => d.delete(path, is_dir).await,
            Remote::Ftp(f) if is_dir && !is_link => f.remove_dir_recursive(path).await,
            Remote::Ftp(f) => f.remove_file(path).await,
            Remote::Cloud(c) if is_bucket(path) => c.delete_bucket(&file_name(path)).await,
            Remote::Cloud(c) => c.delete_object(path, is_dir).await,
        }
    }

    async fn sftp_rmdir_recursive(&self, r: &SftpRemote, dir: String) -> Result<()> {
        for e in r.list(&dir).await.with_context(|| format!("Cannot open {dir}"))? {
            if e.is_dir && !e.is_link {
                Box::pin(self.sftp_rmdir_recursive(r, e.path)).await?;
            } else {
                r.remove_file(&e.path).await.with_context(|| format!("Cannot delete {}", e.path))?;
            }
        }
        r.remove_dir(&dir).await.with_context(|| format!("Cannot delete the folder {dir}"))
    }

    /// Remove a folder only if nothing is left in it.
    pub async fn remove_dir_if_empty(&self, path: &str) -> Result<bool> {
        if !self.list_raw(path).await?.is_empty() {
            return Ok(false);
        }
        match self {
            Remote::Sftp(r) => r.remove_dir(path).await?,
            Remote::Ftp(f) => f.remove_dir(path).await?,
            Remote::Dav(d) => d.delete(path, true).await?,
            Remote::Cloud(c) => c.remove_empty_dir(path).await?,
        }
        Ok(true)
    }

    /// Whether links can be made that work without logging in.
    pub fn signs_urls(&self) -> bool {
        matches!(self, Remote::Cloud(_))
    }

    pub async fn signed_url(&self, path: &str, valid: std::time::Duration) -> Result<String> {
        usable(path)?;
        let Remote::Cloud(c) = self else { bail!("Only cloud storage has such links") };
        c.signed(path, valid).await
    }

    pub fn supports_permissions(&self) -> bool {
        matches!(self, Remote::Sftp(_) | Remote::Ftp(_))
    }

    pub async fn chmod(&self, path: &str, mode: u32) -> Result<()> {
        usable(path)?;
        match self {
            Remote::Sftp(r) => r.chmod(path, mode).await,
            Remote::Ftp(f) => f.chmod(path, mode).await,
            Remote::Dav(_) => bail!("WebDAV does not support Unix permissions"),
            Remote::Cloud(_) => bail!("Permissions are only supported over SFTP and FTP"),
        }
    }

    /// Identifies the server and account, to recognise unfinished transfers.
    pub fn server_id(&self) -> String {
        match self {
            Remote::Sftp(r) => r.id.clone(),
            Remote::Ftp(f) => f.id(),
            Remote::Dav(d) => d.id(),
            Remote::Cloud(c) => c.id(),
        }
    }

    /// A working connection to the same server: this one, or a new one when SSH has dropped.
    /// (FTP, WebDAV and cloud storage reconnect by themselves.) With `check`, a connection
    /// that looks open but doesn't answer is replaced too.
    pub async fn fresh(self: &Arc<Self>, check: bool) -> Result<SharedRemote> {
        let Remote::Sftp(r) = &**self else { return Ok(self.clone()) };
        async fn alive(r: &SftpRemote, check: bool) -> bool {
            !r.is_closed() && (!check || r.answers().await)
        }
        let mut next = r.successor.lock().await;
        if let Some(n) = &*next {
            if let Remote::Sftp(nr) = &**n {
                if alive(nr, check).await {
                    return Ok(n.clone());
                }
            }
        } else if alive(r, check).await {
            return Ok(self.clone());
        }
        crate::app::dbg_log("SSH connection lost: reconnecting");
        let n: SharedRemote = Arc::new(Remote::Sftp(r.reconnect().await.context("Could not reconnect")?));
        *next = Some(n.clone());
        Ok(n)
    }

    /// Close connections that aren't being used. If they're needed again after all, there
    /// will be new ones.
    pub async fn hang_up(&self) {
        match self {
            Remote::Sftp(r) => {
                r.close().await;
                if let Some(n) = &*r.successor.lock().await {
                    if let Remote::Sftp(n) = &**n {
                        n.close().await;
                    }
                }
            }
            Remote::Ftp(f) => f.close_idle(),
            _ => {}
        }
    }

    /// Delete what earlier uploads left here that won't be continued.
    pub async fn clean_leftovers(self: &Arc<Self>) {
        for k in resume::leftovers(&self.server_id()) {
            crate::upload::clean_up(self, &k).await;
        }
    }

    /// Delete what a stopped transfer left behind (when it's removed from the list).
    pub async fn discard_partial(self: &Arc<Self>, key: &str) {
        if !resume::is_upload(key) {
            return crate::download::discard(key);
        }
        if let Ok(r) = self.fresh(false).await {
            crate::upload::clean_up(&r, key).await;
        }
    }

    /// Visit a folder and its subfolders. `on` gets each folder's listing (or the error) and
    /// returns the subfolders to visit next; see `subfolders`.
    pub async fn crawl(
        self: &Arc<Self>,
        root: &str,
        cancel: &AtomicBool,
        mut on: impl FnMut(&str, Result<Vec<RemoteEntry>>) -> Result<Vec<String>>,
    ) -> Result<()> {
        // FTP servers often allow only a few connections per user, so go one by one there.
        let width = if matches!(**self, Remote::Ftp(_)) { 1 } else { 4 };
        let mut todo = vec![norm_path(root)];
        let mut running = futures::stream::FuturesUnordered::new();
        loop {
            if cancel.load(Ordering::Relaxed) {
                bail!("Cancelled");
            }
            while running.len() < width {
                let Some(dir) = todo.pop() else { break };
                let me = self.clone();
                running.push(async move {
                    let r = me.list(&dir).await;
                    (dir, r)
                });
            }
            if running.is_empty() {
                return Ok(());
            }
            // Wake up now and then so Stop doesn't have to wait for a slow server.
            if let Ok(Some((dir, r))) = tokio::time::timeout(std::time::Duration::from_millis(200), running.next()).await {
                let mut dirs = on(&dir, r)?;
                dirs.reverse();
                todo.extend(dirs);
            }
        }
    }

    /// Whether uploaded files keep the modification date they had (as far as is known).
    pub fn keeps_dates(&self) -> bool {
        match self {
            Remote::Sftp(r) => !r.no_dates.load(Ordering::Relaxed),
            Remote::Ftp(f) => f.keeps_dates(),
            Remote::Dav(d) => d.keeps_dates(),
            Remote::Cloud(_) => false,
        }
    }

    /// Before comparing dates: find out how the server tells the time, if it doesn't say.
    pub async fn learn_clock(&self, dir: &str) {
        if let Remote::Ftp(f) = self {
            f.measure_clock(dir).await;
        }
    }

    /// How far dates may be off, in seconds, because the server's time zone isn't known.
    pub fn date_doubt(&self) -> i64 {
        match self {
            Remote::Ftp(f) if !f.clock_known() => 14 * 3600,
            _ => 0,
        }
    }

    /// The exact modification date, for servers whose listings are imprecise (FTP).
    pub async fn exact_modified(&self, path: &str) -> Option<i64> {
        match self {
            Remote::Ftp(f) => f.mdtm(path).await.ok().flatten(),
            _ => None,
        }
    }

    /// Receive (the rest of) a file, of this version as far as the server can tell.
    pub async fn fetch(&self, remote: &str, out: &mut tokio::fs::File, offset: u64, v: &Version, prog: &Progress) -> Result<()> {
        usable(remote)?;
        match self {
            Remote::Ftp(f) => f.fetch(remote, out, offset, prog).await,
            Remote::Dav(d) => d.fetch(remote, out, offset, prog).await,
            Remote::Cloud(c) => c.fetch(remote, out, offset, v, prog).await,
            Remote::Sftp(r) => {
                let mut f = guard(prog, STALL, r.open(remote)).await?;
                if offset > 0 {
                    f.seek(std::io::SeekFrom::Start(offset)).await?;
                }
                let mut buf = vec![0u8; CHUNK];
                loop {
                    if prog.cancelled() {
                        bail!("Cancelled");
                    }
                    let piece = limits::DOWNLOAD.piece(CHUNK);
                    let n = guard(prog, STALL, f.read(&mut buf[..piece])).await?;
                    if n == 0 {
                        return Ok(());
                    }
                    limits::DOWNLOAD.wait(n, prog).await;
                    out.write_all(&buf[..n]).await.context("Cannot write the file")?;
                    prog.add(n as u64);
                }
            }
        }
    }

    /// Plain upload and download, for one-off things.
    pub async fn upload(self: &Arc<Self>, local: &std::path::Path, to: &str, prog: &Arc<Progress>) -> Result<()> {
        crate::upload::simple(self, local, to, prog).await
    }

    pub async fn download(self: &Arc<Self>, remote: &str, to: &std::path::Path, prog: &Progress) -> Result<()> {
        crate::download::simple(self, remote, to, prog).await
    }

    /// Whether the server makes copies by itself, or they go through this computer.
    pub async fn copies_by_itself(&self) -> bool {
        match self {
            Remote::Sftp(r) => r.copies_files().await,
            Remote::Ftp(_) => false,
            Remote::Dav(_) | Remote::Cloud(_) => true,
        }
    }

    /// All files under a remote folder: (absolute path, relative path, size). Empty dirs
    /// listed with size None. For the self-tests.
    pub async fn walk(&self, root: &str) -> Result<Vec<(String, String, Option<u64>)>> {
        let root = norm_path(root);
        let mut out = Vec::new();
        let mut stack = vec![root.clone()];
        while let Some(dir) = stack.pop() {
            let entries = self.list(&dir).await?;
            if entries.is_empty() {
                out.push((dir.clone(), crate::sync::rel_to(&root, &dir), None));
            }
            for e in entries {
                if e.is_dir && e.is_link {
                    // Following these can loop forever (`up -> ..`), or lead outside.
                    continue;
                }
                if e.is_dir {
                    stack.push(e.path);
                } else {
                    let rel = crate::sync::rel_to(&root, &e.path);
                    out.push((e.path, rel, Some(e.size.unwrap_or(0))));
                }
            }
        }
        Ok(out)
    }
}

/// Subfolders to visit next: linked folders are skipped, since following them can loop
/// forever or lead outside the folder.
pub fn subfolders(list: &[RemoteEntry]) -> Vec<String> {
    list.iter().filter(|e| e.is_dir && !e.is_link).map(|e| e.path.clone()).collect()
}

#[allow(dead_code)]
async fn _assert_send(r: SharedRemote) {
    let _ = r.list("/").await;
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
            opendal::ErrorKind::PermissionDenied => crate::net::LoginRefused(format!(
                "Authentication failed: the server rejected your {} / {} (permission denied).",
                bm.protocol.user_label(),
                bm.protocol.secret_label()
            ))
            .into(),
            opendal::ErrorKind::NotFound => anyhow!("The {what} in Path was not found."),
            opendal::ErrorKind::ConfigInvalid => anyhow!("Invalid settings: {}", plain(&e)),
            _ => e.context("Could not connect"),
        };
    }
    // Our own bucket-level errors are already readable.
    e
}
