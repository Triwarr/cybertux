//! Downloading one file.
//!
//! It's written to a temporary name next to its destination, and only gets its real name
//! when it's complete and certainly one version of the file on the server.

use crate::files;
use crate::model::norm_path;
use crate::net::is_connection_error;
use crate::remote::{guard, CopyOpts, NoResume, Progress, Remote, SharedRemote, Version, STALL};
use crate::resume::{self, Entry, Source, Ticket};
use anyhow::{bail, Context, Result};
use futures::future::BoxFuture;
use std::path::{Path, PathBuf};
use std::time::Instant;
use tokio::io::{AsyncSeekExt, AsyncWriteExt};

/// The file on the server isn't the one we started with anymore.
#[derive(Debug)]
pub struct Changed;

impl std::fmt::Display for Changed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("The file on the server changed while it was being downloaded")
    }
}

impl std::error::Error for Changed {}

/// Picks another local name when one turns out to be in use. None: skip the file.
pub type PickLocal<'a> = dyn Fn(PathBuf) -> Option<PathBuf> + Send + Sync + 'a;

/// What may happen to a local file with that name.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum There {
    Replace,
    /// Leave it alone, whatever it is.
    Keep,
    /// Replace it if it's still this one (size and date).
    Only(u64, Option<i64>),
}

pub struct Download<'a> {
    pub remote: &'a str,
    /// Size and date, if they're known already.
    pub known: Option<Version>,
    pub to: PathBuf,
    pub there: There,
    pub opts: CopyOpts,
    pub pick: &'a PickLocal<'a>,
}

/// What came of it.
#[derive(Debug, Clone, Default)]
pub struct Done {
    /// Where the file is now. None: skipped.
    pub to: Option<PathBuf>,
    /// The version that was downloaded.
    pub version: Version,
    pub remark: Option<String>,
}

const TRIES: u32 = 3;

pub async fn download(r: &SharedRemote, d: Download<'_>, prog: &Progress) -> Result<Done> {
    if let Some(parent) = d.to.parent() {
        tokio::fs::create_dir_all(parent).await.with_context(|| format!("Cannot create {}", parent.display()))?;
    }
    let to = if d.there == There::Keep { d.to.clone() } else { files::real_place(&d.to) };
    if to.is_dir() {
        bail!("There is a folder named “{}” there", d.to.file_name().unwrap_or_default().to_string_lossy());
    }
    let remote = norm_path(d.remote);
    let server = r.server_id();
    let folder = to.parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    let large = |v: &Version| v.size.is_some_and(|s| s >= resume::MIN_SIZE);
    // What a listing says may be a while ago, which matters for large files; and it can
    // leave out the seconds.
    let good = |v: &Version| v.size.is_some() && !large(v) && !r.needs_version() && (v.prec <= 1 || !d.opts.keep_dates);
    let mut v = match d.known.clone().filter(good) {
        Some(v) => v,
        None => now(r, &remote, prog).await?,
    };
    let mut may_resume = d.opts.resume;
    let mut remark = None;
    for round in 1.. {
        let source = Source { path: remote.clone(), size: v.size.unwrap_or(0), modified: v.modified.unwrap_or(0), tag: v.tag.clone() };
        let resumable = large(&v) && v.modified.is_some();
        for k in resume::outdated(&server, &source, &folder, false) {
            discard(&k);
        }
        let mut part = None;
        if may_resume && resumable {
            part = reopen(&server, &source, &folder);
        }
        may_resume = true;
        let (place, file, ticket, offset) = match part {
            Some(p) => p,
            None => {
                let (place, file) = files::create_part(&to).with_context(|| format!("Cannot write in {}", to.parent().unwrap_or(&to).display()))?;
                let _ = file.try_lock();
                let ticket = Ticket::begin(Entry::download(&server, source.clone(), &place, resumable));
                (place, file, ticket, 0)
            }
        };
        let began = Instant::now();
        let mut out = tokio::fs::File::from_std(file);
        let res = receive(r, &remote, &v, &mut out, offset, prog).await;
        let file = out.into_std().await;
        let len = file.metadata().map(|m| m.len()).unwrap_or(0);

        // What has arrived is kept for Resume if that's possible, otherwise it goes.
        let leave = |ticket: Ticket, file: std::fs::File, keep: bool| {
            drop(file);
            if keep {
                *prog.partial.lock().unwrap() = Some(ticket.park());
            } else {
                let _ = std::fs::remove_file(&place);
                ticket.done();
            }
        };
        if let Err(e) = res {
            let changed = e.is::<Changed>();
            leave(ticket, file, !changed && resumable && len > 0 && !e.chain().any(|c| c.downcast_ref::<std::io::Error>().is_some_and(files::no_space)));
            if changed && round < TRIES {
                (v, _) = (now(r, &remote, prog).await?, prog.reset());
                continue;
            }
            return Err(e);
        }

        // Is it complete, and one version? Small files are read in one go.
        let quick = len < resume::MIN_SIZE && began.elapsed().as_secs() < 2 && round == 1;
        let after = if quick && v.size == Some(len) { Ok(v.clone()) } else { now(r, &remote, prog).await };
        let after = match after {
            Ok(a) => a,
            Err(e) => {
                leave(ticket, file, resumable);
                return Err(e);
            }
        };
        let complete = after.size.is_none_or(|s| s == len);
        if !(complete && after.same(&v)) {
            crate::app::dbg_log(&format!("{remote}: {len} bytes arrived, before: {v:?}, now: {after:?}"));
            let was = std::mem::replace(&mut v, after.clone());
            if round < TRIES {
                leave(ticket, file, false);
                prog.reset();
                continue;
            }
            // Something is written to it all the time, like a log: then what there was at
            // the start is as good as it gets.
            let grows = after.size > was.size && was.size.is_some_and(|s| len >= s);
            if !grows {
                leave(ticket, file, false);
                if after.same(&was) {
                    bail!("Only {len} of {} bytes arrived", after.size.unwrap_or(0));
                }
                return Err(Changed.into());
            }
            v = was;
            remark = Some("it was being written to while it was downloaded".to_string());
        }

        if let Some(t) = v.modified.filter(|_| d.opts.keep_dates) {
            if let Err(e) = file.set_modified(resume::system_time(t)) {
                crate::app::dbg_log(&format!("could not set the date of {}: {e}", place.display()));
            }
        }
        if d.there != There::Keep {
            files::like(&to, &file);
        }
        let _ = file.unlock();
        drop(file);
        let named = name(&d, &to, &place);
        return match named {
            Ok(to) => {
                if to.is_none() {
                    let _ = std::fs::remove_file(&place);
                }
                ticket.done();
                *prog.partial.lock().unwrap() = None;
                Ok(Done { to, version: v, remark })
            }
            Err(e) => {
                // Everything is there: another attempt only has to give it its name.
                let file = std::fs::File::open(&place)?;
                leave(ticket, file, resumable);
                Err(e)
            }
        };
    }
    unreachable!()
}

/// The version of the file there is now.
async fn now(r: &SharedRemote, remote: &str, prog: &Progress) -> Result<Version> {
    match guard(prog, STALL, r.version(remote)).await {
        Ok(Some(v)) => Ok(v),
        Ok(None) => bail!("“{}” doesn't exist on the server (anymore)", crate::model::file_name(remote)),
        Err(e) => Err(e),
    }
}

/// Continue an earlier download, if there is one that nobody else is working on.
fn reopen(server: &str, source: &Source, folder: &str) -> Option<(PathBuf, std::fs::File, Ticket, u64)> {
    let (ticket, e, crashed) = Ticket::adopt(server, source, folder, false)?;
    let place = PathBuf::from(&e.place);
    let file = std::fs::OpenOptions::new().read(true).write(true).open(&place).ok();
    let Some(file) = file.filter(|f| !matches!(f.try_lock(), Err(std::fs::TryLockError::WouldBlock))) else {
        ticket.done();
        return None;
    };
    let mut len = file.metadata().map(|m| m.len()).unwrap_or(0);
    if crashed {
        // After a power failure the end may be missing or empty.
        len = len.saturating_sub(4 * 1024 * 1024);
    }
    if len > source.size || file.set_len(len).is_err() {
        drop(file);
        let _ = std::fs::remove_file(&place);
        ticket.done();
        return None;
    }
    Some((place, file, ticket, len))
}

/// Fetch the file into `out`, which has `offset` bytes already.
async fn receive(r: &SharedRemote, remote: &str, v: &Version, out: &mut tokio::fs::File, offset: u64, prog: &Progress) -> Result<()> {
    if offset > 0 {
        out.seek(std::io::SeekFrom::Start(offset)).await?;
        prog.skip(offset);
        crate::app::dbg_log(&format!("resuming download at {offset} of {:?}", v.size));
        if Some(offset) == v.size {
            return Ok(());
        }
    }
    let mut res = r.fetch(remote, out, offset, v, prog).await;
    if res.as_ref().is_err_and(|e| e.is::<NoResume>()) {
        crate::app::dbg_log("the server can't continue in the middle of a file: starting over");
        out.set_len(0).await?;
        out.rewind().await?;
        prog.reset();
        res = r.fetch(remote, out, 0, v, prog).await;
    }
    // Also after an error: what has arrived is kept for Resume.
    let flushed = out.flush().await;
    res?;
    flushed.context("Cannot write the file")
}

/// Give the finished file its name.
fn name(d: &Download<'_>, to: &Path, place: &Path) -> Result<Option<PathBuf>> {
    let cannot = |p: &Path| format!("Cannot write {}", p.display());
    let mut to = to.to_path_buf();
    match d.there {
        There::Replace => files::replace(place, &to).with_context(|| cannot(&to))?,
        There::Only(size, modified) => {
            if !unchanged(&to, size, modified) {
                bail!("it changed on this computer in the meantime, so it was left alone");
            }
            files::replace(place, &to).with_context(|| cannot(&to))?;
        }
        There::Keep => {
            while !files::rename_new(place, &to).with_context(|| cannot(&to))? {
                match (d.pick)(to) {
                    Some(p) => to = p,
                    None => return Ok(None),
                }
            }
        }
    }
    // For a link, the name that was asked for.
    Ok(Some(if d.there == There::Keep { to } else { d.to.clone() }))
}

/// Is a local file still the one that was seen before?
pub fn unchanged(p: &Path, size: u64, modified: Option<i64>) -> bool {
    std::fs::metadata(p).is_ok_and(|m| m.len() == size && (modified.is_none() || resume::mtime(&m) == modified))
}

/// Delete an unfinished download that isn't needed anymore.
pub fn discard(key: &str) {
    if let Some((t, e)) = resume::take(key) {
        if files::is_temp_name(&e.place) {
            let _ = std::fs::remove_file(&e.place);
        }
        t.done();
    }
}

/// Plain download, for one-off things.
pub async fn simple(r: &SharedRemote, remote: &str, to: &Path, prog: &Progress) -> Result<()> {
    let d = Download { remote, known: None, to: to.to_path_buf(), there: There::Replace, opts: CopyOpts::default(), pick: &|_| None };
    download(r, d, prog).await.map(|_| ())
}

#[allow(dead_code)]
fn _is_send<'a>(r: &'a SharedRemote, d: Download<'a>, prog: &'a Progress) -> BoxFuture<'a, Result<Done>> {
    let _ = is_connection_error;
    let _: Option<&Remote> = None;
    Box::pin(download(r, d, prog))
}
