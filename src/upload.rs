//! Uploading one file without ever losing anything.
//!
//! - It's sent to a temporary name in the same folder, and only gets its real name when it's
//!   complete. So there's never half a file under a real name, and a file that's being
//!   replaced stays as it is until the new one is there.
//! - If there's something with that name that mustn't be replaced, nothing is overwritten,
//!   also when it only appeared during the upload.
//! - Only when a server doesn't allow this, the file is written directly.
//!
//! Cloud storage and some WebDAV servers do all this themselves.

use crate::files;
use crate::ftp_conn;
use crate::model::{file_name, join_path, norm_path, parent_path, RemoteEntry};
use crate::net::{is_connection_error, plain};
use crate::remote::{guard, CopyOpts, Progress, Remote, SendError, SharedRemote, Version, STALL};
use crate::resume::{self, Entry, Lock, Source, Ticket};
use crate::webdav;
use anyhow::{bail, Context, Result};
use futures::future::BoxFuture;
use std::collections::HashSet;
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};

/// Picks another name when one turns out to be in use. None: skip the file.
pub type Pick<'a> = dyn Fn(String) -> BoxFuture<'a, Result<Option<String>>> + Send + Sync + 'a;

/// What's known about the file on the server with that name.
#[derive(Debug, Clone)]
pub enum Known {
    Nothing,
    /// There isn't one.
    New,
    Exists(RemoteEntry),
}

/// What may happen to it.
#[derive(Debug, Clone)]
pub enum There {
    Replace,
    /// Leave it alone, whatever it is.
    Keep,
    /// Replace it if it's still this one (size and date).
    Only(Box<RemoteEntry>),
    /// Replace it if it's still the version somebody has open. That's updated afterwards.
    Same(Arc<Base>),
}

/// The version on the server that a copy on this computer was made from, or that came from it.
/// None: there's no such file.
#[derive(Debug, Default)]
pub struct Base(Mutex<Option<Version>>);

impl Base {
    pub fn new(v: Option<Version>) -> Arc<Base> {
        Arc::new(Base(Mutex::new(v)))
    }

    pub fn get(&self) -> Option<Version> {
        self.0.lock().unwrap().clone()
    }

    pub fn set(&self, v: Option<Version>) {
        *self.0.lock().unwrap() = v;
    }
}

/// The file on the server isn't the one that was expected anymore.
#[derive(Debug, Clone)]
pub struct ChangedThere {
    /// What's there now. None: it's gone.
    pub now: Option<Version>,
}

impl std::fmt::Display for ChangedThere {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("it changed on the server in the meantime, so it was left alone")
    }
}

impl std::error::Error for ChangedThere {}

pub struct Upload<'a> {
    pub local: &'a Path,
    pub to: String,
    pub known: Known,
    pub there: There,
    pub opts: CopyOpts,
    pub pick: &'a Pick<'a>,
    /// Files that this transfer has started to write directly. If they're there on another
    /// attempt, they're our own unfinished ones.
    pub begun: &'a Mutex<HashSet<String>>,
}

#[derive(Debug, Clone, Default)]
pub struct Done {
    /// The name it got. None: skipped.
    pub to: Option<String>,
    /// Size and date of the local file at the time.
    pub size: u64,
    pub modified: i64,
    pub remark: Option<String>,
}

const TRIES: u32 = 3;
/// When continuing an SFTP upload, resend this much of the end: data is sent in parallel
/// packets, so the last bit may be incomplete.
const SFTP_RESEND: u64 = 1024 * 1024;

/// There's no way to give a file its name after uploading it here.
#[derive(Debug)]
struct CannotRename(String);

impl std::fmt::Display for CannotRename {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "The server doesn't allow renaming: {}", self.0)
    }
}

impl std::error::Error for CannotRename {}

pub async fn upload(r: &SharedRemote, up: Upload<'_>, prog: &Arc<Progress>) -> Result<Done> {
    let mut to = norm_path(&up.to);
    // When a file is saved again while it's still being uploaded, the last version has to
    // be the one that stays: so one after the other, and only look at the file then.
    let _lock = Lock::take(format!("up|{}|{to}", r.server_id()), prog).await?;
    let mut known = up.known.clone();
    let mut remark = None;
    for round in 1.. {
        let md = std::fs::metadata(up.local).with_context(|| format!("Cannot read {}", up.local.display()))?;
        if md.is_dir() {
            bail!("{} is a folder", up.local.display());
        }
        let source = Source::of(up.local, &md);
        let mut one = One { r, up: &up, source: &source, round, last: remark.is_some(), prog };
        let sent = match &**r {
            Remote::Cloud(_) => one.to_cloud(&to, &known).await?,
            _ => one.to_server(&to, &known).await?,
        };
        match sent {
            Sent::Done(name) => {
                *prog.partial.lock().unwrap() = None;
                // Before the lock is gone: the next version is compared with this one.
                if let There::Same(b) = &up.there {
                    let now = guard(prog, STALL, r.version(&name)).await.ok().flatten();
                    b.set(Some(now.unwrap_or(Version { size: Some(source.size), ..Default::default() })));
                }
                return Ok(Done { to: Some(name), size: source.size, modified: source.modified, remark });
            }
            Sent::Skip => return Ok(Done { size: source.size, modified: source.modified, ..Default::default() }),
            Sent::Again(name) => (to, known) = (name, Known::New),
            Sent::Changed => {
                if round >= TRIES {
                    let now = std::fs::metadata(up.local).map(|m| m.len()).unwrap_or(0);
                    if now < source.size {
                        bail!("{} keeps changing: it can't be uploaded now", up.local.display());
                    }
                    // Something is written to it all the time, like a log: once more, and
                    // then it's as good as it gets.
                    remark = Some("it was being written to while it was uploaded".to_string());
                }
            }
        }
        prog.reset();
    }
    unreachable!()
}

enum Sent {
    /// It has this name now.
    Done(String),
    Skip,
    /// Take this name instead, and send it again.
    Again(String),
    /// The local file changed in the meantime.
    Changed,
}

/// Unfinished data on the server.
struct Part {
    place: String,
    ticket: Ticket,
    /// The last of it was sent just now.
    fresh: bool,
}

/// One attempt to upload one version of a file.
struct One<'a, 'u> {
    r: &'a SharedRemote,
    up: &'a Upload<'u>,
    source: &'a Source,
    round: u32,
    /// Take the file as it is, also when it's changing.
    last: bool,
    prog: &'a Arc<Progress>,
}

impl One<'_, '_> {
    fn may_replace(&self) -> bool {
        match &self.up.there {
            There::Keep => false,
            There::Same(b) => b.get().is_some(),
            _ => true,
        }
    }

    /// Has the local file stayed the same until now?
    fn same_source(&self) -> bool {
        self.last || std::fs::metadata(self.up.local).is_ok_and(|m| Source::of(self.up.local, &m) == *self.source)
    }

    async fn open(&self) -> Result<tokio::fs::File> {
        tokio::fs::File::open(self.up.local).await.with_context(|| format!("Cannot read {}", self.up.local.display()))
    }

    async fn to_cloud(&mut self, to: &str, known: &Known) -> Result<Sent> {
        let Remote::Cloud(c) = &**self.r else { unreachable!() };
        self.check_expected(to).await?;
        let mut file = self.open().await?;
        let new = !self.may_replace();
        let sent = c.send_file(&mut file, self.source.size, to, new, matches!(known, Known::New), self.prog).await.map_err(|e| e.err)?;
        if !sent {
            return self.other_name(to).await;
        }
        Ok(if self.same_source() { Sent::Done(to.to_string()) } else { Sent::Changed })
    }

    /// Is it still the file that may be replaced?
    async fn check_expected(&self, to: &str) -> Result<()> {
        let want = match &self.up.there {
            There::Only(e) => Some(Version::of(e)),
            There::Same(b) => b.get(),
            _ => return Ok(()),
        };
        // An earlier attempt of this same transfer wrote (half of) it.
        if self.up.begun.lock().unwrap().contains(to) {
            return Ok(());
        }
        let now = guard(self.prog, STALL, self.r.version(to)).await?;
        let same = match (&now, &want) {
            (Some(n), Some(w)) => n.same(w),
            (None, None) => true,
            _ => false,
        };
        if same {
            return Ok(());
        }
        // The connection may have been lost just after it got its name: then it's this very file.
        let ours = Version { size: Some(self.source.size), modified: Some(self.source.modified), prec: 1, tag: String::new() };
        if self.up.opts.keep_dates && now.as_ref().is_some_and(|n| n.size.is_some() && n.modified.is_some() && n.same(&ours)) {
            return Ok(());
        }
        Err(ChangedThere { now }.into())
    }

    async fn to_server(&mut self, to: &str, known: &Known) -> Result<Sent> {
        let r = &**self.r;
        self.check_expected(to).await?;
        let begun = self.up.begun.lock().unwrap().contains(to);
        let old = match known {
            Known::New if !begun => None,
            Known::Exists(e) => Some(e.clone()),
            _ => match guard(self.prog, STALL, r.stat(to)).await {
                Ok(e) => e,
                Err(e) if is_connection_error(&e) || self.prog.cancelled() => return Err(e),
                // Some upload-only folders can't be listed.
                Err(_) => None,
            },
        };
        if old.as_ref().is_some_and(|e| e.is_dir) {
            bail!("There is a folder named “{}” on the server", file_name(to));
        }
        // What this transfer wrote there itself may go.
        let replace = self.may_replace() || (begun && old.is_some());
        if !replace && old.is_some() {
            return self.other_name(to).await;
        }
        // A link stays a link: the file it points to gets replaced.
        let mut real = Some(to.to_string());
        if old.as_ref().is_some_and(|e| e.is_link) && replace {
            real = guard(self.prog, STALL, r.link_target(to)).await?;
        }
        let direct = !self.up.opts.temp || r.no_temp() || begun || real.is_none() || r.replaces_safely(to);
        if !direct {
            let real = real.unwrap_or_else(|| to.to_string());
            match self.through_temp(to, real, old.as_ref(), replace).await? {
                Some(s) => return Ok(s),
                None => self.prog.reset(),
            }
        }
        self.directly(to, old.as_ref(), replace).await
    }

    // ------------------------------------------------ with a temporary name

    /// None: this server doesn't allow it.
    async fn through_temp(&mut self, to: &str, real: String, old: Option<&RemoteEntry>, replace: bool) -> Result<Option<Sent>> {
        let r = &**self.r;
        let server = r.server_id();
        let folder = parent_path(&real);
        // Unfinished versions of what this file was before.
        for k in resume::outdated(&server, self.source, &folder, true) {
            clean_up(self.r, &k).await;
        }
        let part = if self.up.opts.resume || self.round > 1 { self.go_on(&server, &folder, to, &real).await? } else { None };
        let part = match part {
            Some(Ok(p)) => p,
            Some(Err(done)) => return Ok(Some(done)),
            None => match self.send_new(&server, &real, old, replace).await? {
                Some(p) => p,
                None => return Ok(None),
            },
        };
        if !self.same_source() {
            self.drop_part(part).await;
            return Ok(Some(Sent::Changed));
        }
        self.dress(&part, old).await;
        if self.prog.cancelled() {
            return Err(self.leave(part, anyhow::anyhow!("Cancelled")));
        }
        // Sending it can take long. Look once more, just before the old one goes.
        if let Err(e) = self.check_expected(to).await {
            if is_connection_error(&e) {
                return Err(self.leave(part, e));
            }
            self.drop_part(part).await;
            return Err(e);
        }
        let Part { place, ticket, fresh } = part;
        match self.name(to, real, &place, &ticket, old, replace).await {
            Ok(Some(name)) => {
                ticket.done();
                Ok(Some(Sent::Done(name)))
            }
            Ok(None) => {
                self.drop_part(Part { place, ticket, fresh }).await;
                Ok(Some(Sent::Skip))
            }
            Err(e) if e.is::<CannotRename>() => {
                crate::app::dbg_log(&format!("{e:#}: writing directly from now on"));
                r.set_no_temp();
                self.drop_part(Part { place, ticket, fresh }).await;
                Ok(None)
            }
            Err(e) => {
                let part = Part { place, ticket, fresh };
                if self.source.size < resume::MIN_SIZE && !is_connection_error(&e) {
                    self.drop_part(part).await;
                    return Err(e);
                }
                // It's all there: another attempt only has to give it its name.
                Err(self.leave(part, e))
            }
        }
    }

    /// Continue an earlier, unfinished upload of this version of the file. `Err`: it had
    /// already got its name.
    async fn go_on(&self, server: &str, folder: &str, to: &str, real: &str) -> Result<Option<std::result::Result<Part, Sent>>> {
        let r = &**self.r;
        let Some((ticket, e, _)) = Ticket::adopt(server, self.source, folder, true) else { return Ok(None) };
        let mut part = Part { place: e.place.clone(), ticket, fresh: false };
        let size = match guard(self.prog, STALL, repair(self.r, &part.ticket, &e)).await {
            Ok(n) => n,
            Err(err) => return Err(self.leave(part, err)),
        };
        if let (None, Some(name)) = (size, &e.naming) {
            // The connection was lost while it got its name. Did that work?
            let there = match r.size(name).await {
                Ok(n) => n,
                Err(err) => return Err(self.leave(part, err)),
            };
            if there == Some(self.source.size) {
                part.ticket.done();
                self.prog.skip(self.source.size);
                return Ok(Some(Err(Sent::Done(if name == real { to.to_string() } else { name.clone() }))));
            }
        }
        let have = size.unwrap_or(0);
        let from = match r {
            Remote::Sftp(_) if have == self.source.size && e.naming.is_some() => have,
            Remote::Sftp(_) => have.saturating_sub(SFTP_RESEND),
            Remote::Ftp(_) => have,
            _ => 0,
        };
        if !e.resumable || from == 0 || have > self.source.size {
            self.drop_part(part).await;
            return Ok(None);
        }
        if from == self.source.size {
            self.prog.skip(from);
            return Ok(Some(Ok(part)));
        }
        crate::app::dbg_log(&format!("resuming upload at {from} of {}", self.source.size));
        let mut file = self.open().await?;
        file.seek(std::io::SeekFrom::Start(from)).await?;
        self.prog.skip(from);
        let sent = match r {
            Remote::Sftp(s) => match s.open_write(&part.place, false).await {
                Ok(f) => sftp_write(f, &mut file, from, self.source.size, self.prog).await.map_err(|err| SendError { started: true, err }),
                Err(err) => Err(SendError { started: false, err }),
            },
            Remote::Ftp(f) => f.send(&mut file, &part.place, from, self.source.size - from, self.prog).await,
            _ => unreachable!(),
        };
        match sent {
            Ok(()) => match self.complete(&part).await {
                Ok(true) => {
                    part.fresh = true;
                    return Ok(Some(Ok(part)));
                }
                Ok(false) => crate::app::dbg_log("the continued upload doesn't add up: starting over"),
                Err(err) => return Err(self.leave(part, err)),
            },
            Err(e) if e.started || is_connection_error(&e.err) || self.prog.cancelled() => return Err(self.leave(part, e.err)),
            Err(e) => crate::app::dbg_log(&format!("can't continue the upload: {:#}", e.err)),
        }
        self.prog.reset();
        self.drop_part(part).await;
        Ok(None)
    }

    /// Send all of it to a temporary name. None: the server doesn't allow that.
    async fn send_new(&self, server: &str, real: &str, old: Option<&RemoteEntry>, replace: bool) -> Result<Option<Part>> {
        let r = &**self.r;
        let mut file = self.open().await?;
        let place = join_path(&parent_path(real), &files::temp_name(&file_name(real)));
        let size = self.source.size;
        let resumable = size >= resume::MIN_SIZE && matches!(r, Remote::Sftp(_) | Remote::Ftp(_));
        let part = Part { ticket: Ticket::begin(Entry::upload(server, self.source.clone(), &place, resumable)), place, fresh: true };
        let sent = match r {
            Remote::Sftp(s) => {
                // Not readable for others than the original was, from the start.
                match s.create_new(&part.place, old.and_then(|o| o.permissions)).await {
                    Ok(f) => sftp_write(f, &mut file, 0, size, self.prog).await.map_err(|err| SendError { started: true, err }),
                    Err(err) => Err(SendError { started: false, err }),
                }
            }
            Remote::Ftp(f) => f.send(&mut file, &part.place, 0, size, self.prog).await,
            Remote::Dav(d) => {
                let date = Some(self.source.modified).filter(|_| self.up.opts.keep_dates);
                d.send(file, size, &part.place, false, date, self.prog).await
            }
            Remote::Cloud(_) => unreachable!(),
        };
        match sent {
            Ok(()) => match self.complete(&part).await {
                Ok(true) => Ok(Some(part)),
                // It got shorter while it was being sent: the caller notices that.
                Ok(false) if !self.same_source() => Ok(Some(part)),
                Ok(false) => {
                    self.drop_part(part).await;
                    bail!("The server didn't store all of the file")
                }
                Err(err) => Err(self.leave(part, err)),
            },
            Err(SendError { started: false, err }) if !is_connection_error(&err) && !self.prog.cancelled() => {
                part.ticket.done();
                if is_full(&err) {
                    return Err(err);
                }
                // It may only be about the temporary name. But when a file would be
                // overwritten, this has to be certain: with a full disk, trying that would
                // destroy it.
                if old.is_none() || !replace || is_denied(&err) { Ok(None) } else { Err(err) }
            }
            Err(SendError { err, .. }) => {
                let sent = self.prog.done.load(Ordering::Relaxed);
                if resumable && sent > 0 && !is_full(&err) || is_connection_error(&err) {
                    return Err(self.leave(part, err));
                }
                self.drop_part(part).await;
                Err(err)
            }
        }
    }

    /// Has everything arrived?
    async fn complete(&self, part: &Part) -> Result<bool> {
        let r = &**self.r;
        // With WebDAV the server knows how much there is to come.
        if let Remote::Dav(_) = r {
            return Ok(true);
        }
        Ok(match guard(self.prog, STALL, r.size(&part.place)).await? {
            Some(n) => n == self.source.size,
            None => !matches!(r, Remote::Sftp(_)), // some FTP servers don't tell
        })
    }

    /// Leave an unfinished file for the next attempt.
    fn leave(&self, part: Part, e: anyhow::Error) -> anyhow::Error {
        *self.prog.partial.lock().unwrap() = Some(part.ticket.park());
        e
    }

    /// Delete an unfinished file. If that isn't possible now, it's done later.
    async fn drop_part(&self, part: Part) {
        if self.r.remove_temp(&part.place).await {
            part.ticket.done();
        } else {
            part.ticket.update(|e| e.resumable = false);
            *self.prog.partial.lock().unwrap() = Some(part.ticket.park());
        }
    }

    /// Permissions of the file that's replaced, and the date.
    async fn dress(&self, part: &Part, old: Option<&RemoteEntry>) {
        let place = &part.place;
        let date = Some(self.source.modified).filter(|_| self.up.opts.keep_dates);
        match &**self.r {
            Remote::Sftp(s) => {
                if let Some(p) = old.and_then(|o| o.permissions) {
                    let _ = s.chmod(place, p).await;
                }
                if let Some(t) = date {
                    s.set_modified(place, t).await;
                }
            }
            Remote::Ftp(f) => {
                if part.fresh {
                    f.learn_clock(place).await;
                }
                if let Some(p) = old.and_then(|o| o.permissions) {
                    let _ = f.chmod(place, p).await;
                }
                if let Some(t) = date {
                    f.set_modified(place, t).await;
                }
            }
            _ => {}
        }
    }

    /// Give the finished file its name. Returns the name, or None to skip it.
    async fn name(&self, to: &str, mut real: String, place: &str, ticket: &Ticket, old: Option<&RemoteEntry>, replace: bool) -> Result<Option<String>> {
        let r = &**self.r;
        let mut to = to.to_string();
        let mut old = old.cloned();
        loop {
            if old.is_none() || !replace {
                match rename_new(r, ticket, place, &real).await {
                    Ok(true) => return Ok(Some(to)),
                    Ok(false) => {}
                    Err(e) => return Err(e),
                }
                if replace {
                    // It's there after all, and may be replaced.
                    old = r.stat(&real).await?;
                    if old.as_ref().is_some_and(|e| e.is_dir) {
                        bail!("There is a folder named “{}” on the server", file_name(&real));
                    }
                    if old.is_none() {
                        return Err(CannotRename("it says the name is in use, but nothing is there".into()).into());
                    }
                    continue;
                }
                match (self.up.pick)(to.clone()).await? {
                    Some(n) => (to, real) = (n.clone(), n),
                    None => return Ok(None),
                }
                continue;
            }
            // Meanwhile somebody may have worked on it.
            self.check_expected(&to).await?;
            self.replace(place, &real, ticket).await?;
            return Ok(Some(to));
        }
    }

    /// Put the new file in the place of the old one.
    async fn replace(&self, place: &str, real: &str, ticket: &Ticket) -> Result<()> {
        let r = &**self.r;
        if let Remote::Sftp(s) = r {
            if !self.keep_owner(place, real).await? {
                // A new file would belong to somebody else: copy the contents instead. All
                // of it is on the server already, so this doesn't take long.
                let quiet = Progress::silent_part_of(self.prog);
                if s.copies_files().await && s.copy_on_server(place, real, &quiet).await? {
                    if r.size(real).await? != Some(self.source.size) {
                        bail!("The server didn't store all of the file");
                    }
                    if self.up.opts.keep_dates {
                        s.set_modified(real, self.source.modified).await;
                    }
                    r.remove_temp(place).await;
                    return Ok(());
                }
            }
        }
        swap_in(self.r, ticket, place, real).await
    }

    /// Let the new file belong to the same user and group as the old one. False if it can't.
    async fn keep_owner(&self, place: &str, real: &str) -> Result<bool> {
        let Remote::Sftp(s) = &**self.r else { return Ok(true) };
        let (new, old) = tokio::try_join!(s.owner(place), s.owner(real))?;
        if new == old || old.user.is_none() || new.user.is_none() {
            return Ok(true);
        }
        if s.set_owner(place, old).await.is_ok() {
            return Ok(true);
        }
        // With the same group, whoever could work with it still can.
        let group = crate::sftp::Owner { user: new.user, group: old.group };
        Ok(!s.copies_files().await && (new.group == old.group || s.set_owner(place, group).await.is_ok()))
    }

    // ------------------------------------------------ directly

    /// Write to the real name.
    async fn directly(&self, to: &str, old: Option<&RemoteEntry>, replace: bool) -> Result<Sent> {
        let r = &**self.r;
        let mut file = self.open().await?;
        let new = !replace;
        if new && !r.replaces_safely(to) && r.in_use(to).await? {
            return self.other_name(to).await;
        }
        let begun = |on: bool| {
            let mut b = self.up.begun.lock().unwrap();
            if on { b.insert(to.to_string()) } else { b.remove(to) };
        };
        begun(true);
        let (size, date) = (self.source.size, Some(self.source.modified).filter(|_| self.up.opts.keep_dates));
        let sent = match r {
            Remote::Sftp(s) => {
                let f = if new { s.create_new(to, None).await } else { s.open_write(to, true).await };
                match f {
                    Ok(f) => sftp_write(f, &mut file, 0, size, self.prog).await.map_err(|err| SendError { started: true, err }),
                    Err(err) => Err(SendError { started: false, err }),
                }
            }
            Remote::Ftp(f) => f.send(&mut file, to, 0, size, self.prog).await,
            Remote::Dav(d) => d.send(file, size, to, new, date, self.prog).await,
            Remote::Cloud(_) => unreachable!(),
        };
        if let Err(e) = sent {
            if !e.started {
                begun(false);
                if new && webdav::status_of(&e.err) == Some(reqwest::StatusCode::PRECONDITION_FAILED) {
                    return self.other_name(to).await;
                }
                return Err(e.err);
            }
            if r.replaces_safely(to) {
                begun(false);
                return Err(e.err);
            }
            // Don't leave half a file. What was there before is gone already, though.
            if old.is_none() && r.remove_temp(to).await {
                begun(false);
                return Err(e.err);
            }
            return Err(e.err.context(format!("“{}” on the server is incomplete now", file_name(to))));
        }
        match r {
            Remote::Sftp(s) => {
                if let Some(t) = date {
                    s.set_modified(to, t).await;
                }
            }
            Remote::Ftp(f) => {
                f.learn_clock(to).await;
                if let Some(t) = date {
                    f.set_modified(to, t).await;
                }
            }
            _ => {}
        }
        if !matches!(r, Remote::Dav(_)) && r.size(to).await?.is_some_and(|n| n != size) {
            bail!("The server didn't store all of the file: “{}” is incomplete now", file_name(to));
        }
        if !self.same_source() {
            return Ok(Sent::Changed); // it's marked as our own, so it may be replaced
        }
        begun(false);
        Ok(Sent::Done(to.to_string()))
    }

    async fn other_name(&self, to: &str) -> Result<Sent> {
        Ok(match (self.up.pick)(to.to_string()).await? {
            Some(n) => Sent::Again(n),
            None => Sent::Skip,
        })
    }
}

/// Refused for this name or folder (as opposed to: impossible right now).
fn is_denied(e: &anyhow::Error) -> bool {
    use reqwest::StatusCode as S;
    if is_full(e) {
        return false;
    }
    crate::sftp::denied(e)
        || ftp_conn::refused(e).is_some_and(|r| matches!(r.code, 550 | 553))
        || matches!(webdav::status_of(e), Some(S::FORBIDDEN | S::METHOD_NOT_ALLOWED | S::NOT_IMPLEMENTED | S::BAD_REQUEST | S::UNSUPPORTED_MEDIA_TYPE | S::UNPROCESSABLE_ENTITY))
}

/// No room for it.
fn is_full(e: &anyhow::Error) -> bool {
    let text = |t: &str| {
        let t = t.to_ascii_lowercase();
        t.contains("quota") || t.contains("no space") || t.contains("disk full")
    };
    ftp_conn::refused(e).is_some_and(|r| matches!(r.code, 452 | 552) || text(r.text())) || webdav::status_of(e) == Some(reqwest::StatusCode::INSUFFICIENT_STORAGE)
}

/// Copy `file` from where it is into an open remote file, up to `size` bytes, and close it.
async fn sftp_write(mut f: russh_sftp::client::fs::File, file: &mut tokio::fs::File, from: u64, size: u64, prog: &Progress) -> Result<()> {
    use crate::limits::UPLOAD;
    let res = async {
        if from > 0 {
            f.seek(std::io::SeekFrom::Start(from)).await?;
        }
        let mut left = size - from;
        let mut buf = vec![0u8; 256 * 1024];
        while left > 0 {
            if prog.cancelled() {
                bail!("Cancelled");
            }
            let piece = (UPLOAD.piece(buf.len()) as u64).min(left) as usize;
            let n = file.read(&mut buf[..piece]).await.context("Cannot read the file")?;
            if n == 0 {
                break; // got shorter: that's noticed afterwards
            }
            UPLOAD.wait(n, prog).await;
            guard(prog, STALL, f.write_all(&buf[..n])).await?;
            prog.add(n as u64);
            left -= n as u64;
        }
        Ok(())
    }
    .await;
    // Closing waits until everything has been written, and tells if that went wrong.
    let closed = tokio::time::timeout(std::time::Duration::from_secs(if res.is_ok() { 300 } else { 10 }), f.shutdown()).await;
    res?;
    match closed {
        Ok(r) => Ok(r?),
        Err(_) => Err(crate::net::lost("Connection timed out while closing the file")),
    }
}

/// Rename to a name that must not be in use. False if it is.
pub async fn rename_new(r: &Remote, ticket: &Ticket, from: &str, to: &str) -> Result<bool> {
    match r.rename_new(from, to).await {
        // Whether it worked can't be told now: the next attempt looks.
        Err(e) if is_connection_error(&e) => {
            ticket.update(|e| e.naming = Some(to.to_string()));
            Err(e)
        }
        Err(e) => Err(CannotRename(plain(&e)).into()),
        ok => ok,
    }
}

/// Put a finished file in the place of another one.
async fn swap_in(r: &SharedRemote, ticket: &Ticket, place: &str, real: &str) -> Result<()> {
    ticket.update(|e| e.naming = Some(real.to_string()));
    if r.rename_over(place, real).await? {
        return Ok(());
    }
    // This server doesn't rename over a file. Move the old one out of the way, and back if
    // anything goes wrong. The journal knows about it, in case the connection is lost.
    let aside = join_path(&parent_path(real), &files::aside_name(&file_name(real)));
    ticket.update(|e| e.aside = Some(aside.clone()));
    match r.rename_new(real, &aside).await {
        Ok(true) => {}
        Err(e) if is_connection_error(&e) => return Err(e),
        other => {
            ticket.update(|e| (e.aside, e.naming) = (None, None));
            let why = other.err().map(|e| plain(&e)).unwrap_or_default();
            return Err(CannotRename(why).into());
        }
    }
    match r.rename_new(place, real).await {
        Ok(true) => {
            if r.remove_temp(&aside).await {
                ticket.update(|e| e.aside = None);
            } else {
                // Only the old version is left to delete, some other time.
                let mut left = None;
                ticket.update(|e| left = Some(e.clone()));
                if let Some(e) = left {
                    Ticket::begin(Entry::upload(&e.server, e.source, &aside, false)).park();
                }
            }
            Ok(())
        }
        Err(e) if is_connection_error(&e) => Err(e),
        other => {
            let why = other.err().map(|e| plain(&e)).unwrap_or_else(|| "the name is in use".into());
            match r.rename_new(&aside, real).await {
                Ok(true) => {
                    ticket.update(|e| (e.aside, e.naming) = (None, None));
                    Err(CannotRename(why).into())
                }
                _ => bail!("Could not replace {real}: {why}. The original is now called {aside} (CyberTux puts it back when you connect again)"),
            }
        }
    }
}

/// If the connection was lost while a file was being replaced, finish that or undo it.
/// Returns the size of the unfinished file, if it's (still) there.
async fn repair(r: &SharedRemote, ticket: &Ticket, e: &Entry) -> Result<Option<u64>> {
    let size = if r.in_use(&e.place).await? { r.size(&e.place).await?.or(Some(0)) } else { None };
    let (Some(aside), Some(real)) = (&e.aside, &e.naming) else { return Ok(size) };
    if r.in_use(aside).await? {
        if r.in_use(real).await? {
            // The new file is in place, so the old one can go. If the unfinished file is
            // still there, somebody has put another one there: then leave both.
            if size.is_none() && !r.remove_temp(aside).await {
                bail!("{aside} could not be deleted");
            }
        } else if !r.rename_new(aside, real).await? {
            bail!("{aside} could not be renamed to {real}");
        }
    }
    ticket.update(|e| (e.aside, e.naming) = (None, None));
    Ok(size)
}

/// Clean up an unfinished upload that won't be continued.
pub async fn clean_up(r: &SharedRemote, key: &str) {
    let Some((ticket, e)) = resume::take(key) else { return };
    if e.aside.is_some() && repair(r, &ticket, &e).await.is_err() {
        return;
    }
    // Only ever names that CyberTux made up itself.
    if !files::is_temp_name(&file_name(&e.place)) || r.remove_temp(&e.place).await {
        ticket.done();
    }
}

/// Plain upload, for one-off things. Replaces what's there.
pub async fn simple(r: &SharedRemote, local: &Path, to: &str, prog: &Arc<Progress>) -> Result<()> {
    let begun = Mutex::default();
    let up = Upload {
        local,
        to: to.to_string(),
        known: Known::Nothing,
        there: There::Replace,
        opts: CopyOpts::default(),
        pick: &|_| Box::pin(async { Ok(None) }),
        begun: &begun,
    };
    upload(r, up, prog).await.map(|_| ())
}

#[allow(dead_code)]
fn _is_send<'a>(r: &'a SharedRemote, u: Upload<'a>, prog: &'a Arc<Progress>) -> BoxFuture<'a, Result<Done>> {
    Box::pin(upload(r, u, prog))
}
