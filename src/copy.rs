//! Copying one file to another place on the same server.
//!
//! The server does it itself if it can, otherwise the file goes through this computer. Like
//! an upload, the copy only gets its name when it's complete, and never replaces anything.

use crate::download;
use crate::files;
use crate::limits;
use crate::model::{file_name, join_path, norm_path, parent_path, RemoteEntry};
use crate::net::is_connection_error;
use crate::remote::{guard, CopyOpts, Progress, Remote, SharedRemote, Version, STALL};
use crate::resume::{Entry, Source, Ticket};
use crate::sftp::SftpRemote;
use crate::upload::{self, Known, Pick, Upload};
use anyhow::{bail, Result};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// Where files are kept for a moment when a server can't copy by itself.
pub fn copies_dir() -> PathBuf {
    crate::store::cache_dir().join("copy")
}

/// Copy a file. Returns the path of the copy, or None if it was skipped.
pub async fn copy_file(r: &SharedRemote, e: &RemoteEntry, to: &str, opts: CopyOpts, pick: &Pick<'_>, prog: &Arc<Progress>) -> Result<Option<String>> {
    let (from, mut to) = (norm_path(&e.path), norm_path(to));
    let mut known = Version::of(e);
    match &**r {
        Remote::Sftp(_) | Remote::Dav(_) => match on_server(r, &from, &known, &to, opts, pick, prog).await? {
            Some(done) => return Ok(done),
            None => prog.reset(),
        },
        Remote::Cloud(c) => {
            while c.object_exists(&to).await? {
                match pick(to).await? {
                    Some(n) => to = n,
                    None => return Ok(None),
                }
            }
            if c.copy_object(&from, &to, prog).await? {
                return Ok(Some(to));
            }
        }
        Remote::Ftp(_) => {}
    }
    through_here(r, &from, &mut known, &to, opts, pick, prog).await
}

/// None: the server can't do it.
async fn on_server(r: &SharedRemote, from: &str, known: &Version, to: &str, opts: CopyOpts, pick: &Pick<'_>, prog: &Arc<Progress>) -> Result<Option<Option<String>>> {
    let (folder, server) = (parent_path(to), r.server_id());
    let source = Source { path: format!("{server}{from}"), size: known.size.unwrap_or(0), modified: known.modified.unwrap_or(0), tag: String::new() };
    // What's left of an earlier attempt.
    if let Some((ticket, e, _)) = Ticket::adopt(&server, &source, &folder, true) {
        if let Some(name) = &e.naming {
            // The connection was lost while the copy got its name. Did that work?
            if !r.in_use(&e.place).await? && r.size(name).await? == Some(source.size) {
                ticket.done();
                prog.skip(source.size);
                return Ok(Some(Some(name.clone())));
            }
        }
        if r.remove_temp(&e.place).await {
            ticket.done();
        }
    }
    let place = join_path(&folder, &files::temp_name(&file_name(to)));
    let ticket = Ticket::begin(Entry::upload(&server, source, &place, false));
    let res = async {
        let done = match &**r {
            Remote::Sftp(s) => copy_sftp(s, from, &place, opts.keep_dates, prog).await?,
            Remote::Dav(d) => d.copy(from, &place, prog).await?,
            _ => false,
        };
        if !done {
            return Ok(None);
        }
        // Complete, and still the same?
        let (old, new) = (r.version(from).await?, r.size(&place).await?);
        if old.as_ref().is_none_or(|o| o.size != new) {
            bail!("the copy isn't complete (did the file change while it was being copied?)");
        }
        prog.add(new.unwrap_or(0).saturating_sub(prog.done.load(Ordering::Relaxed)));
        let mut to = to.to_string();
        loop {
            if upload::rename_new(r, &ticket, &place, &to).await? {
                return Ok(Some(Some(to)));
            }
            match pick(to).await? {
                Some(n) => to = n,
                None => return Ok(Some(None)),
            }
        }
    }
    .await;
    match &res {
        Ok(Some(Some(_))) => ticket.done(),
        Err(e) if is_connection_error(e) => {
            // The next attempt sees what's left.
            *prog.partial.lock().unwrap() = Some(ticket.park());
        }
        _ => {
            if r.remove_temp(&place).await {
                ticket.done();
            }
        }
    }
    res
}

/// Copy over SFTP into a new file, with the same permissions and date.
async fn copy_sftp(s: &SftpRemote, from: &str, place: &str, keep_dates: bool, prog: &Progress) -> Result<bool> {
    let old = s.stat(from).await?;
    // Not readable for others than the original is, from the start.
    drop(s.create_new(place, old.as_ref().and_then(|o| o.permissions)).await?);
    let by_server = match s.copy_on_server(from, place, prog).await {
        // Only the channel for copying is gone.
        Err(e) if is_connection_error(&e) && !s.is_closed() && !prog.cancelled() => {
            prog.reset();
            false
        }
        other => other?,
    };
    if !by_server {
        let (mut src, mut dst) = (s.open(from).await?, s.open_write(place, true).await?);
        let mut buf = vec![0u8; 256 * 1024];
        loop {
            if prog.cancelled() {
                bail!("Cancelled");
            }
            let piece = limits::DOWNLOAD.piece(buf.len()).min(limits::UPLOAD.piece(buf.len()));
            let n = guard(prog, STALL, src.read(&mut buf[..piece])).await?;
            if n == 0 {
                break;
            }
            limits::DOWNLOAD.wait(n, prog).await;
            limits::UPLOAD.wait(n, prog).await;
            guard(prog, STALL, dst.write_all(&buf[..n])).await?;
            prog.add(n as u64);
        }
        guard(prog, STALL, dst.shutdown()).await?;
    }
    if let Some(p) = old.as_ref().and_then(|o| o.permissions) {
        let _ = s.chmod(place, p & 0o777).await;
    }
    if let (true, Some(t)) = (keep_dates, old.and_then(|o| o.modified)) {
        s.set_modified(place, t).await;
    }
    Ok(true)
}

/// Download and upload again.
async fn through_here(r: &SharedRemote, from: &str, known: &mut Version, to: &str, opts: CopyOpts, pick: &Pick<'_>, prog: &Arc<Progress>) -> Result<Option<String>> {
    let tmp = copies_dir().join(uuid::Uuid::new_v4().to_string());
    let res = async {
        let once = CopyOpts { resume: false, ..opts };
        let down = Progress::part_of(prog);
        let d = download::Download { remote: from, known: Some(known.clone()), to: tmp.clone(), there: download::There::Replace, opts: once, pick: &|_| None };
        let got = download::download(r, d, &down).await;
        if let Some(key) = down.partial.lock().unwrap().take() {
            download::discard(&key);
        }
        *known = got?.version;
        // It goes over the line twice.
        if let Some(w) = &prog.whole {
            w.total.fetch_add(known.size.unwrap_or(0), Ordering::Relaxed);
        }
        let up = Arc::new(Progress::part_of(prog));
        let begun = Mutex::default();
        let pick = |taken: String| -> futures::future::BoxFuture<'_, Result<Option<String>>> { pick(taken) };
        let u = Upload { local: &tmp, to: to.to_string(), known: Known::Nothing, there: upload::There::Keep, opts: once, pick: &pick, begun: &begun };
        let sent = upload::upload(r, u, &up).await;
        // An unfinished copy isn't continued: what's behind it is gone. If it can't be
        // deleted now, it's remembered, so Remove or another attempt cleans it up.
        let left = up.partial.lock().unwrap().take();
        if let Some(key) = left {
            upload::clean_up(r, &key).await;
            *prog.partial.lock().unwrap() = Some(key);
        }
        Ok(sent?.to)
    }
    .await;
    let _ = tokio::fs::remove_file(&tmp).await;
    res
}
