//! Transfer queue: uploads and downloads of files and whole folders, and synchronizing.
//!
//! Every transfer is first turned into a list of steps (create this folder, copy that
//! file), which are then carried out, several files at a time. Files that are finished are
//! remembered, so Resume only does what's left.

use crate::claims;
use crate::copy;
use crate::download::{self, Download};
use crate::files;
use crate::model::{file_name, join_path, local_name, local_rel, norm_path, numbered, parent_path, unique_dir_name, unique_name, RemoteEntry};
use crate::net::{is_connection_error, plain};
use crate::remote::{guard, has_odd_name, subfolders, CopyOpts, Progress, Remote, SharedRemote, Version, STALL};
use crate::resume;
use crate::store::OverwriteMode;
use crate::sync::{self, Act, Filter};
use crate::upload::{self, Known, Upload};
use anyhow::{anyhow, bail, Context, Result};
use futures::stream::{FuturesUnordered, StreamExt};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// A file as it's shown when asking about it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Looks {
    pub size: Option<u64>,
    pub modified: Option<i64>,
}

/// A file with this name exists already: what should happen?
pub struct Question {
    pub name: String,
    /// The folder it's in.
    pub folder: String,
    /// The one that exists is on the server.
    pub on_server: bool,
    pub there: Looks,
    pub new: Looks,
    /// More files can follow, so "do this for all" makes sense.
    pub more: bool,
    pub transfer: Arc<Transfer>,
    pub answer: tokio::sync::oneshot::Sender<Answer>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Answer {
    /// Never `Ask`.
    pub mode: OverwriteMode,
    pub all: bool,
}

/// Shows a question to the user.
pub type Asker = Arc<dyn Fn(Question) + Send + Sync>;

/// What the user answered. Transfers that were started together share this, so "do this for
/// all" is about all of them.
#[derive(Default)]
pub struct Answers {
    /// None: nobody can be asked.
    asker: Option<Asker>,
    /// How many transfers share this.
    transfers: usize,
    given: Mutex<HashMap<String, OverwriteMode>>,
    all: Mutex<Option<OverwriteMode>>,
    /// One question at a time.
    turn: tokio::sync::Mutex<()>,
}

impl Answers {
    pub fn new(asker: Asker, transfers: usize) -> Arc<Answers> {
        Arc::new(Answers { asker: Some(asker), transfers, ..Default::default() })
    }
}

/// Transfer tasks that haven't finished yet (including cleanup after being stopped).
/// On quit, the process waits briefly for this to reach zero after the window closes.
pub static RUNNING: AtomicUsize = AtomicUsize::new(0);

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

struct RunningGuard;
impl Drop for RunningGuard {
    fn drop(&mut self) {
        RUNNING.fetch_sub(1, Ordering::SeqCst);
    }
}

#[derive(Debug, Clone)]
pub enum Job {
    /// Download a remote file or folder into a local directory (or exact local file path when `exact`).
    Download {
        remote: String,
        is_dir: bool,
        local_dir: PathBuf,
        exact: Option<PathBuf>,
        /// Size and date, if they're known already.
        known: Option<RemoteEntry>,
        /// Another transfer of the same action uses this name: take "name (1)".
        numbered: bool,
    },
    /// Upload a local file or folder into a remote directory (or exact remote path when `exact`).
    Upload { local: PathBuf, remote_dir: String, exact: Option<String>, numbered: bool },
    /// Copy files and folders to another place on the same server.
    Copy(Arc<CopyJob>),
    /// Copy files and folders from another server.
    Relay(Arc<RelayJob>),
    /// Carry out a list of changes made by Synchronize.
    Sync(Arc<SyncJob>),
}

/// Copying from one server to another. Each file is kept on this computer for a moment.
pub struct RelayJob {
    pub from: SharedRemote,
    /// How the server it comes from is called.
    pub from_name: String,
    pub items: Vec<RemoteEntry>,
    /// The folder on the other server.
    pub dest: String,
    /// Delete the originals when everything has arrived.
    pub cut: bool,
    /// Where the files are on the way. Another attempt uses what's there already.
    temp: PathBuf,
}

impl std::fmt::Debug for RelayJob {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} items from {} to {}", self.items.len(), self.from_name, self.dest)
    }
}

impl RelayJob {
    pub fn new(from: SharedRemote, from_name: String, items: Vec<RemoteEntry>, dest: String, cut: bool) -> RelayJob {
        RelayJob { from, from_name, items, dest, cut, temp: copy::copies_dir().join(uuid::Uuid::new_v4().to_string()) }
    }
}

impl Drop for RelayJob {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.temp);
    }
}

#[derive(Debug, Default)]
pub struct CopyJob {
    pub items: Vec<RemoteEntry>,
    /// The folder to copy them into.
    pub dest: String,
    /// The name for the copy (of one item). Otherwise the same name, or "name (1)" when
    /// that's in use.
    pub name: Option<String>,
    /// The paths the copies got, so another attempt uses the same.
    pub places: Mutex<HashMap<String, String>>,
}

#[derive(Debug)]
pub struct SyncJob {
    pub local: PathBuf,
    pub remote: String,
    pub items: Vec<sync::Item>,
    /// Folders known to exist on the server.
    pub remote_dirs: HashSet<String>,
    /// Set for changes made by "keep the server up to date".
    pub watch: Option<u64>,
    /// Files that are deleted on the server go to this folder there.
    pub trash: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Upload,
    Download,
    Copy,
    Sync,
}

impl Job {
    pub fn download(e: &RemoteEntry, local_dir: &Path) -> Job {
        Job::Download { remote: e.path.clone(), is_dir: e.is_dir, local_dir: local_dir.into(), exact: None, known: Some(e.clone()), numbered: false }
    }
    pub fn upload(local: &Path, remote_dir: &str) -> Job {
        Job::Upload { local: local.into(), remote_dir: remote_dir.into(), exact: None, numbered: false }
    }
    pub fn kind(&self) -> Kind {
        match self {
            Job::Upload { .. } => Kind::Upload,
            Job::Download { .. } => Kind::Download,
            Job::Copy(_) | Job::Relay(_) => Kind::Copy,
            Job::Sync(_) => Kind::Sync,
        }
    }
    /// "Upload", "Download", "Copy", "Synchronization": for messages.
    pub fn noun(&self) -> &'static str {
        match self.kind() {
            Kind::Upload => "Upload",
            Kind::Download => "Download",
            Kind::Copy => "Copy",
            Kind::Sync => "Synchronization",
        }
    }
    /// What's copied, between servers or on one.
    pub fn items(&self) -> &[RemoteEntry] {
        match self {
            Job::Copy(c) => &c.items,
            Job::Relay(c) => &c.items,
            _ => &[],
        }
    }
    pub fn label(&self) -> String {
        match self {
            Job::Download { remote, .. } => file_name(remote),
            Job::Upload { local, .. } => files::name_of(local),
            Job::Copy(_) | Job::Relay(_) => match self.items() {
                [one] => one.name.clone(),
                many => format!("{} items", many.len()),
            },
            Job::Sync(s) => match (&s.items[..], s.watch) {
                ([one], Some(_)) => one.rel.clone(),
                (many, Some(_)) => format!("{} changes in “{}”", many.len(), folder_label(&s.local)),
                _ => format!("Synchronize “{}”", folder_label(&s.local)),
            },
        }
    }
    pub fn detail(&self) -> String {
        match self {
            Job::Download { remote, local_dir, exact, .. } => {
                format!("{remote}  to  {}", exact.as_ref().unwrap_or(local_dir).display())
            }
            Job::Upload { local, remote_dir, exact, .. } => {
                format!("{}  to  {}", local.display(), exact.as_ref().unwrap_or(remote_dir))
            }
            Job::Copy(c) => match (&c.items[..], &c.name) {
                ([one], Some(name)) => format!("{}  to  {}", one.path, join_path(&c.dest, name)),
                ([one], None) => format!("{}  to  {}", one.path, c.dest),
                (many, _) => format!("{}  to  {}", many.first().map(|e| parent_path(&e.path)).unwrap_or_default(), c.dest),
            },
            Job::Relay(c) => {
                let from = match &c.items[..] {
                    [one] => one.path.clone(),
                    many => many.first().map(|e| parent_path(&e.path)).unwrap_or_default(),
                };
                format!("{}: {from}  to  {}", c.from_name, c.dest)
            }
            Job::Sync(s) => format!("{}  with  {}", s.local.display(), s.remote),
        }
    }
    /// Remote directory affected by this job (to refresh the browser afterwards).
    pub fn remote_dir(&self) -> String {
        match self {
            Job::Download { remote, .. } => parent_path(remote),
            Job::Upload { remote_dir, exact, .. } => exact.as_ref().map(|e| parent_path(e)).unwrap_or_else(|| remote_dir.clone()),
            Job::Copy(c) => c.dest.clone(),
            Job::Relay(c) => c.dest.clone(),
            Job::Sync(s) => s.remote.clone(),
        }
    }
    /// Whether this changes anything on the server.
    pub fn changes_remote(&self) -> bool {
        match self {
            Job::Download { .. } => false,
            Job::Upload { .. } | Job::Copy(_) | Job::Relay(_) => true,
            Job::Sync(s) => s.items.iter().any(|i| i.act.changes_remote()),
        }
    }
    /// Local folder that changes, if any.
    pub fn local_dir(&self) -> Option<PathBuf> {
        match self {
            Job::Download { local_dir, exact, .. } => Some(exact.as_ref().and_then(|e| e.parent()).unwrap_or(local_dir).to_path_buf()),
            Job::Upload { .. } | Job::Copy(_) | Job::Relay(_) => None,
            Job::Sync(s) => s.items.iter().any(|i| !i.act.changes_remote()).then(|| s.local.clone()),
        }
    }
}

fn folder_label(p: &Path) -> String {
    p.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| p.display().to_string())
}

#[derive(Debug, Clone, PartialEq)]
pub enum Status {
    Queued,
    Running,
    Done,
    Failed(String),
    Cancelled,
}

/// Smoothed current speed.
#[derive(Default)]
struct Meter {
    last: Option<(Instant, u64)>,
    rate: f64,
}

/// Finished files and folders, with the size and date a file had.
pub type Finished = HashMap<String, (u64, i64)>;

/// One file that was transferred.
#[derive(Debug, Clone, PartialEq)]
pub struct MovedFile {
    /// Its path within the transfer.
    pub name: String,
    pub bytes: u64,
    /// How long it took. None: part of it was there already, so that says nothing.
    pub secs: Option<f32>,
}

/// More files than this of one transfer aren't kept for the statistics.
const MOVED: usize = 5000;

pub struct Transfer {
    pub id: u64,
    pub job: Job,
    /// "If file exists", and whether copies keep their date: Resume does the same.
    pub overwrite: OverwriteMode,
    pub answers: Arc<Answers>,
    pub keep_dates: bool,
    pub base: Option<Arc<upload::Base>>,
    /// With `base`: it was another version, which was left alone.
    changed: Mutex<Option<upload::ChangedThere>>,
    /// The connection this transfer belongs to (retries reuse it).
    pub remote: SharedRemote,
    pub progress: Arc<Progress>,
    status: Mutex<Status>,
    pub files_total: AtomicUsize,
    pub files_done: AtomicUsize,
    started: Mutex<Option<Instant>>,
    finished: Mutex<Option<Instant>>,
    /// What's going on, when it isn't simply transferring.
    note: Mutex<Option<String>>,
    /// Finished files, for Resume.
    done: Mutex<Finished>,
    /// Journal keys of unfinished files that were left behind.
    partials: Mutex<HashSet<String>>,
    /// Names picked for files whose own name was in use. Another attempt uses the same.
    picked: Mutex<HashMap<String, String>>,
    /// Files on the server that are being written directly (see `upload::Upload`).
    begun: Mutex<HashSet<String>>,
    /// Files that were left out because they exist, and their sizes.
    skipped: Mutex<HashMap<String, u64>>,
    /// Worth telling when it's done.
    remarks: Mutex<Vec<String>>,
    /// Synchronized files whose state on both sides still has to be remembered.
    learned: Mutex<Vec<Learned>>,
    /// Files that went over the line, for the statistics.
    moved_files: Mutex<Vec<MovedFile>>,
    /// Questions that were asked: waiting for an answer isn't transferring.
    asked: AtomicUsize,
    /// Where a downloaded file went (it may have got another name).
    saved_as: Mutex<Option<PathBuf>>,
    meter: Mutex<Meter>,
    /// Open the downloaded file when complete (used by "Open"/"Edit").
    on_done: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

impl Transfer {
    /// A copy to look at or to edit, not one the user keeps.
    pub fn for_opening(&self) -> bool {
        matches!(&self.job, Job::Download { local_dir, .. } if local_dir.starts_with(crate::app::edit_copies()))
    }

    /// Somebody else changed the file on the server.
    pub fn changed_there(&self) -> Option<upload::ChangedThere> {
        self.changed.lock().unwrap().clone()
    }

    pub fn status(&self) -> Status {
        self.status.lock().unwrap().clone()
    }
    pub fn take_moved_files(&self) -> Vec<MovedFile> {
        std::mem::take(&mut *self.moved_files.lock().unwrap())
    }
    pub fn is_active(&self) -> bool {
        matches!(self.status(), Status::Queued | Status::Running)
    }
    pub fn note(&self) -> Option<String> {
        self.note.lock().unwrap().clone()
    }
    fn set_note(&self, n: Option<String>) {
        *self.note.lock().unwrap() = n;
    }
    pub fn saved_as(&self) -> Option<PathBuf> {
        self.saved_as.lock().unwrap().clone()
    }
    /// What was to happen after a transfer that didn't complete.
    pub fn take_on_done(&self) -> Option<Box<dyn FnOnce() + Send>> {
        self.on_done.lock().unwrap().take()
    }
    pub fn partials(&self) -> HashSet<String> {
        self.partials.lock().unwrap().clone()
    }
    /// The files that are finished.
    pub fn done(&self) -> Finished {
        self.done.lock().unwrap().clone()
    }
    /// The synchronized items that are finished.
    pub fn done_items(&self) -> HashSet<(Act, String)> {
        let Job::Sync(s) = &self.job else { return HashSet::new() };
        let done = self.done.lock().unwrap();
        s.items.iter().filter(|i| done.contains_key(&item_key(i))).map(|i| (i.act, i.rel.clone())).collect()
    }
    /// Nothing was transferred, because everything exists already.
    pub fn all_skipped(&self) -> bool {
        let n = self.skipped.lock().unwrap().len();
        n > 0 && n >= self.files_total.load(Ordering::Relaxed)
    }
    /// Bytes that are where they should be now, without those of files that were left out.
    pub fn moved(&self) -> u64 {
        self.progress.done.load(Ordering::Relaxed).saturating_sub(self.skipped.lock().unwrap().values().sum()) / self.times()
    }
    /// How often a file goes over the line.
    fn times(&self) -> u64 {
        if matches!(self.job, Job::Relay(_)) { 2 } else { 1 }
    }
    /// Bytes that are done, and all of them (0: not known yet).
    pub fn bytes(&self) -> (u64, u64) {
        let p = &self.progress;
        (p.done.load(Ordering::Relaxed) / self.times(), p.total.load(Ordering::Relaxed) / self.times())
    }
    /// Stop. One that hasn't started yet is stopped at once.
    pub fn stop(&self) {
        self.progress.cancel.store(true, Ordering::Relaxed);
        let mut s = self.status.lock().unwrap();
        if *s == Status::Queued {
            *s = Status::Cancelled;
        }
    }

    /// Current speed in bytes per second; for a finished transfer the average.
    pub fn speed(&self) -> f64 {
        let moved = self.progress.done.load(Ordering::Relaxed).saturating_sub(self.progress.skipped.load(Ordering::Relaxed)) / self.times();
        if let (Some(s), Some(e)) = (*self.started.lock().unwrap(), *self.finished.lock().unwrap()) {
            return moved as f64 / e.duration_since(s).as_secs_f64().max(0.001);
        }
        let mut m = self.meter.lock().unwrap();
        let now = Instant::now();
        match m.last {
            None => m.last = Some((now, moved)),
            Some((t, before)) => {
                let secs = now.duration_since(t).as_secs_f64();
                if secs >= 0.5 {
                    let current = moved.saturating_sub(before) as f64 / secs;
                    m.rate = if m.rate == 0.0 { current } else { m.rate * 0.7 + current * 0.3 };
                    m.last = Some((now, moved));
                }
            }
        }
        m.rate
    }

    /// Seconds left at the current speed.
    pub fn time_left(&self) -> Option<u64> {
        let rate = self.speed();
        let (done, total) = self.bytes();
        let left = total.saturating_sub(done);
        (rate > 1.0 && left > 0 && self.status() == Status::Running).then(|| (left as f64 / rate).ceil() as u64)
    }

    /// Delete the unfinished files this transfer left behind.
    pub async fn discard(&self) {
        let keys = std::mem::take(&mut *self.partials.lock().unwrap());
        for k in keys {
            self.remote.discard_partial(&k).await;
        }
    }
}

pub type Notify = Arc<dyn Fn(&Transfer, bool) + Send + Sync>;

/// A transfer to be queued.
pub struct Request {
    pub remote: SharedRemote,
    pub job: Job,
    pub overwrite: OverwriteMode,
    pub answers: Arc<Answers>,
    /// Copies get the modification date of the original.
    pub keep_dates: bool,
    /// Upload to a temporary name first.
    pub temp: bool,
    /// How often to try again after the connection is lost.
    pub retries: u32,
    /// Files finished by an earlier run (Resume).
    pub done: Finished,
    /// Unfinished files an earlier run left behind.
    pub partials: HashSet<String>,
    /// Start over instead of continuing unfinished files (Reload).
    pub start_over: bool,
    /// One file that's being edited: only replace the version it was made from.
    pub base: Option<Arc<upload::Base>>,
    pub on_done: Option<Box<dyn FnOnce() + Send>>,
    /// Called (from a worker thread) when it finishes.
    pub notify: Notify,
}

pub struct Queue {
    pub items: Vec<Arc<Transfer>>,
    line: Arc<Line>,
}

/// The transfers that are waiting for their turn.
#[derive(Default)]
struct Line {
    inner: Mutex<Inner>,
}

#[derive(Default)]
struct Inner {
    limit: usize,
    running: usize,
    waiting: VecDeque<Start>,
}

struct Start {
    t: Arc<Transfer>,
    how: How,
    retries: u32,
    notify: Notify,
}

impl Line {
    /// Start as many as may run at the same time.
    fn go_on(self: &Arc<Self>, rt: &tokio::runtime::Handle) {
        let mut g = self.inner.lock().unwrap();
        while g.running < g.limit {
            let Some(next) = g.waiting.pop_front() else { return };
            let queued = {
                let mut s = next.t.status.lock().unwrap();
                let q = *s == Status::Queued;
                if q {
                    *s = Status::Running;
                }
                q
            };
            if !queued {
                // Stopped while it was still waiting.
                (next.notify)(&next.t, false);
                continue;
            }
            g.running += 1;
            RUNNING.fetch_add(1, Ordering::SeqCst);
            let (me, rt2) = (self.clone(), rt.clone());
            rt.spawn(async move {
                let guard = RunningGuard;
                carry_out(next).await;
                drop(guard);
                me.inner.lock().unwrap().running -= 1;
                me.go_on(&rt2);
            });
        }
    }
}

impl Queue {
    pub fn new(limit: usize) -> Self {
        let q = Self { items: Vec::new(), line: Default::default() };
        q.line.inner.lock().unwrap().limit = limit.clamp(1, 16);
        q
    }

    pub fn set_limit(&mut self, rt: &tokio::runtime::Handle, limit: usize) {
        self.line.inner.lock().unwrap().limit = limit.clamp(1, 16);
        self.line.go_on(rt);
    }

    pub fn active_count(&self) -> usize {
        self.items.iter().filter(|t| t.is_active()).count()
    }

    pub fn push(&mut self, rt: &tokio::runtime::Handle, req: Request) -> Arc<Transfer> {
        let t = Arc::new(Transfer {
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            job: req.job,
            overwrite: req.overwrite,
            answers: req.answers,
            keep_dates: req.keep_dates,
            base: req.base,
            changed: Mutex::default(),
            remote: req.remote,
            progress: Arc::new(Progress::default()),
            status: Mutex::new(Status::Queued),
            files_total: AtomicUsize::new(0),
            files_done: AtomicUsize::new(0),
            started: Mutex::new(None),
            finished: Mutex::new(None),
            note: Mutex::new(None),
            done: Mutex::new(req.done),
            partials: Mutex::new(req.partials),
            picked: Mutex::default(),
            begun: Mutex::default(),
            skipped: Mutex::default(),
            remarks: Mutex::default(),
            learned: Mutex::default(),
            saved_as: Mutex::default(),
            moved_files: Mutex::default(),
            asked: AtomicUsize::new(0),
            meter: Mutex::new(Meter::default()),
            on_done: Mutex::new(req.on_done),
        });
        self.items.push(t.clone());
        let numbered = matches!(t.job, Job::Download { numbered: true, .. } | Job::Upload { numbered: true, .. });
        let how = How {
            overwrite: if matches!(t.job, Job::Sync(_)) {
                OverwriteMode::Overwrite
            } else if numbered && matches!(req.overwrite, OverwriteMode::Overwrite | OverwriteMode::Ask) {
                OverwriteMode::Rename
            } else {
                req.overwrite
            },
            // Synchronizing relies on dates.
            copy: CopyOpts { keep_dates: req.keep_dates || matches!(t.job, Job::Sync(_)), resume: !req.start_over, temp: req.temp },
        };
        if let Job::Copy(c) = &t.job {
            // When resuming, only finished copies and folders keep their place. The other
            // names may have been used for something else in the meantime.
            let done = t.done.lock().unwrap();
            c.places.lock().unwrap().retain(|from, _| done.contains_key(&file_key(from)) || done.contains_key(&dir_key(from)));
        }
        self.line.inner.lock().unwrap().waiting.push_back(Start { t: t.clone(), how, retries: req.retries, notify: req.notify });
        self.line.go_on(rt);
        t
    }
}

/// Run a transfer, again and again if the connection gets lost.
async fn carry_out(start: Start) {
    let Start { t: tc, mut how, retries, notify } = start;
    claims::enter(tc.id);
    *tc.started.lock().unwrap() = Some(Instant::now());
    let mut attempt = 0;
    let mut furthest = (0, 0);
    let res = loop {
        let connect = async {
            tokio::select! {
                r = tc.remote.fresh(attempt > 0) => r,
                _ = stopped(&tc.progress) => bail!("Cancelled"),
            }
        };
        let res = match connect.await {
            Ok(r) => {
                // Until now, the progress bar showed how far it was when the connection got lost.
                if attempt > 0 {
                    tc.progress.reset();
                    *tc.meter.lock().unwrap() = Meter::default();
                }
                // After Stop there's some time to clean up, but not for ever.
                let res = tokio::select! {
                    r = run(&r, &tc, how, attempt > 0) => r,
                    _ = async { stopped(&tc.progress).await; tokio::time::sleep(Duration::from_secs(25)).await } => Err(anyhow!("Cancelled")),
                };
                let _ = tokio::time::timeout(Duration::from_secs(20), remember(&r, &tc)).await;
                if res.is_ok() {
                    // Unfinished files of an earlier run that weren't needed after all.
                    tc.discard().await;
                }
                res
            }
            Err(e) => Err(e),
        };
        how.copy.resume = true;
        let Err(e) = &res else { break res };
        crate::app::dbg_log(&format!("transfer {}: {e:#}", tc.id));
        if tc.progress.cancelled() || !is_connection_error(e) {
            break res;
        }
        // As long as every attempt gets further, keep going. (Bytes only count where they
        // aren't lost with the connection.)
        let kept = matches!(tc.job.kind(), Kind::Download) || matches!(*tc.remote, Remote::Sftp(_) | Remote::Ftp(_));
        let reached = (tc.done.lock().unwrap().len(), if kept { tc.progress.done.load(Ordering::Relaxed) } else { 0 });
        if reached.0 > furthest.0 || reached.1 > furthest.1 + 1_000_000 {
            furthest = (reached.0.max(furthest.0), reached.1.max(furthest.1));
            attempt = 0;
        }
        if attempt >= retries {
            break res;
        }
        attempt += 1;
        let mut wait = (attempt * 5).min(30);
        while wait > 0 && !tc.progress.cancelled() {
            tc.set_note(Some(format!("Connection lost. Trying again in {wait} s (attempt {attempt} of {retries})")));
            tokio::time::sleep(Duration::from_secs(1)).await;
            wait -= 1;
        }
        if tc.progress.cancelled() {
            break res;
        }
        tc.set_note(Some("Reconnecting…".into()));
    };
    crate::app::dbg_log(&format!("transfer {} finished: ok={}", tc.id, res.is_ok()));
    claims::leave(tc.id);
    *tc.finished.lock().unwrap() = Some(Instant::now());
    let ok = res.is_ok();
    tc.set_note(res.as_ref().ok().and_then(|r| r.clone()));
    *tc.status.lock().unwrap() = match res {
        Ok(_) => Status::Done,
        Err(_) if tc.progress.cancelled() => Status::Cancelled,
        Err(e) => {
            // Where the original is, if the connection was lost at the worst moment.
            let aside: Vec<(String, String)> = tc.partials().iter().filter_map(|k| resume::set_aside(k)).collect();
            let more = aside.iter().map(|(now, name)| format!("\n“{}” on the server is called “{}” for now. CyberTux puts that right when you connect again.", file_name(name), file_name(now)));
            Status::Failed(reason(&e) + &more.collect::<String>())
        }
    };
    if ok {
        if let Some(f) = tc.on_done.lock().unwrap().take() {
            f();
        }
    }
    notify(&tc, ok);
}

/// An error as it's shown. What a lost connection leads to can be hard to recognise as such.
fn reason(e: &anyhow::Error) -> String {
    let text = plain(e);
    if is_connection_error(e) && !text.to_lowercase().contains("connect") {
        return format!("The connection was lost ({text})");
    }
    text
}

async fn stopped(p: &Progress) {
    while !p.cancelled() {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[derive(Debug, Clone, Copy)]
struct How {
    overwrite: OverwriteMode,
    copy: CopyOpts,
}

fn file_key(k: &str) -> String {
    format!("f:{k}")
}

fn dir_key(k: &str) -> String {
    format!("d:{k}")
}

fn item_key(i: &sync::Item) -> String {
    format!("{:?}:{}", i.act, i.rel)
}

/// One thing to do.
#[derive(Debug, Clone)]
struct Step {
    /// Identifies this step when resuming.
    key: String,
    /// For error messages.
    name: String,
    size: u64,
    /// Date of the file that's copied, to notice that it changed since it was finished.
    date: i64,
    what: What,
}

/// How a file has to look for it to be replaced or deleted (synchronizing: as it was when it
/// was compared).
#[derive(Debug, Clone)]
enum Expect {
    /// Whatever "If file exists" says.
    Setting,
    Anything,
    Nothing,
    Local(u64, Option<i64>),
    Remote(Box<RemoteEntry>),
}

#[derive(Debug, Clone)]
enum What {
    MkLocal(PathBuf),
    MkRemote(String),
    Get { from: Box<RemoteEntry>, to: PathBuf, over: Expect },
    Put { from: PathBuf, to: String, over: Expect },
    /// `named`: the user chose this name.
    Copy { from: Box<RemoteEntry>, to: String, named: bool },
    TrashLocal { path: PathBuf, is_dir: bool, only: Expect },
    RemoveRemote { path: String, is_dir: bool, only: Expect },
    /// From another server.
    Relay { from: Box<RemoteEntry>, to: String },
    /// Cut, and pasted on another server: the original can go. `key`: the copy.
    RemoveSource { from: Box<RemoteEntry>, key: String },
}

#[derive(Default)]
struct Work {
    /// Things in the way of what's created.
    early: Vec<Step>,
    /// Folders to create, parents first.
    dirs: Vec<Step>,
    files: Vec<Step>,
    /// Only done when everything else went well.
    deletes: Vec<Step>,
    /// Part of a folder: worth reading the server's folders once instead of file by file.
    many: bool,
    /// Parts of the job that can't be done.
    problems: Vec<String>,
    /// Shown when finished.
    remark: Option<String>,
    remote_dirs: HashSet<String>,
}

/// Carry out a transfer. Returns a remark to show when it's done.
async fn run(remote: &SharedRemote, t: &Arc<Transfer>, how: How, again: bool) -> Result<Option<String>> {
    t.set_note(Some("Preparing…".into()));
    t.remarks.lock().unwrap().clear();
    let work = plan(remote, t, again).await?;
    t.set_note(None);
    let all = || work.early.iter().chain(&work.dirs).chain(&work.files).chain(&work.deletes);
    t.progress.total.store(all().map(|s| s.size).sum(), Ordering::Relaxed);
    let count = |s: &&Step| !work.many || !matches!(s.what, What::MkLocal(_) | What::MkRemote(_)) || matches!(t.job, Job::Sync(_));
    t.files_total.store(all().filter(count).count(), Ordering::Relaxed);
    t.files_done.store(0, Ordering::Relaxed);

    // The destination itself exists. Never create it: on cloud storage it can be a bucket.
    let mut made = work.remote_dirs.clone();
    made.insert(t.job.remote_dir());
    let ctx = Ctx {
        remote,
        t,
        how,
        many: work.many,
        made: tokio::sync::Mutex::new(made),
        names: tokio::sync::Mutex::new(HashMap::new()),
        memory: tokio::sync::OnceCell::new(),
        trash: tokio::sync::OnceCell::new(),
    };
    let mut problems = work.problems.clone();
    let mut failed = 0;

    // Servers handle several files at once over one SSH or HTTP connection; with FTP each
    // would need its own login.
    let one = matches!(**remote, Remote::Ftp(_)) || matches!(&t.job, Job::Relay(r) if matches!(*r.from, Remote::Ftp(_)));
    let width = if one { 1 } else { 4 };
    for (steps, width) in [(&work.early, 1), (&work.dirs, 1), (&work.files, width), (&work.deletes, 1)] {
        let deleting = std::ptr::eq(steps, &work.deletes);
        if deleting && !steps.is_empty() && !problems.is_empty() {
            problems.push("Nothing was deleted, because not everything could be copied.".into());
            break;
        }
        let mut todo = steps.iter();
        let mut running = FuturesUnordered::new();
        let mut fatal: Option<anyhow::Error> = None;
        loop {
            while running.len() < width && fatal.is_none() && !t.progress.cancelled() {
                let Some(s) = todo.next() else { break };
                let counts = count(&s);
                // Finished before, and the file is still the same?
                if t.done.lock().unwrap().get(&s.key) == Some(&(s.size, s.date)) {
                    t.progress.skip(s.size);
                    if counts {
                        t.files_done.fetch_add(1, Ordering::Relaxed);
                    }
                    continue;
                }
                let ctx = &ctx;
                running.push(async move {
                    let prog = Arc::new(Progress::part_of(&ctx.t.progress));
                    let (began, asked) = (Instant::now(), ctx.t.asked.load(Ordering::Relaxed));
                    let r = ctx.step(s, &prog).await;
                    let took = (asked == ctx.t.asked.load(Ordering::Relaxed)).then(|| began.elapsed().as_secs_f32());
                    (s, counts, prog, r, took)
                });
            }
            let Some((s, counts, prog, r, took)) = running.next().await else { break };
            if let Some(k) = prog.partial.lock().unwrap().take() {
                t.partials.lock().unwrap().insert(k);
            }
            match r {
                Ok(()) => {
                    t.done.lock().unwrap().insert(s.key.clone(), (s.size, s.date));
                    if counts {
                        t.files_done.fetch_add(1, Ordering::Relaxed);
                        let left_out = t.skipped.lock().unwrap().contains_key(&s.key);
                        let mut all = t.moved_files.lock().unwrap();
                        if !left_out && all.len() < MOVED {
                            let whole = prog.skipped.load(Ordering::Relaxed) == 0;
                            all.push(MovedFile { name: s.name.clone(), bytes: s.size, secs: took.filter(|_| whole) });
                        }
                    }
                    if t.learned.lock().unwrap().len() >= 200 {
                        remember(remote, t).await;
                    }
                }
                Err(e) => {
                    if t.progress.cancelled() || is_connection_error(&e) {
                        fatal.get_or_insert(e);
                        continue;
                    }
                    failed += 1;
                    // Count it as handled, so the progress bar still reaches the end.
                    prog.skip(s.size.saturating_sub(prog.done.load(Ordering::Relaxed)));
                    problems.push(if work.many { format!("{}: {}", s.name, plain(&e)) } else { plain(&e) });
                }
            }
        }
        if t.progress.cancelled() {
            bail!("Cancelled");
        }
        if let Some(e) = fatal {
            return Err(e);
        }
    }
    let skipped = match t.skipped.lock().unwrap().len() {
        0 => None,
        1 if !work.many => Some("skipped: a file with this name exists".to_string()),
        n => Some(format!("skipped {n} file{} that exist{} already", if n == 1 { "" } else { "s" }, if n == 1 { "s" } else { "" })),
    };
    let remarks = std::mem::take(&mut *t.remarks.lock().unwrap());
    let more = (remarks.len() > 3).then(|| format!("{} other remarks", remarks.len() - 3));
    if problems.is_empty() {
        let all: Vec<String> = work.remark.into_iter().chain(skipped).chain(remarks.into_iter().take(3)).chain(more).collect();
        return Ok((!all.is_empty()).then(|| all.join(" · ")));
    }
    if !work.many {
        bail!("{}", problems.join("\n"));
    }
    let total = t.files_total.load(Ordering::Relaxed);
    let head = if failed > 0 { format!("{failed} of {total} item(s) could not be transferred:") } else { "Not everything could be transferred:".to_string() };
    let more = problems.len().saturating_sub(50);
    let mut lines: Vec<String> = problems.into_iter().take(50).map(|p| format!("• {p}")).collect();
    if more > 0 {
        lines.push(format!("… and {more} more"));
    }
    bail!("{head}\n{}", lines.join("\n"))
}

/// Collects what's found while going through a folder on the server.
#[derive(Default)]
struct Found {
    files: Vec<RemoteEntry>,
    dirs: Vec<String>,
    empty: Vec<String>,
    links: usize,
    problems: Vec<String>,
}

async fn look_through(remote: &SharedRemote, t: &Transfer, root: &str) -> Result<Found> {
    let mut f = Found::default();
    remote
        .crawl(root, &t.progress.cancel, |dir, listing| {
            let list = match listing {
                Ok(l) => l,
                Err(e) if dir == root || is_connection_error(&e) => return Err(e),
                Err(e) => {
                    f.problems.push(format!("{dir}: {}", plain(&e)));
                    return Ok(vec![]);
                }
            };
            f.dirs.push(dir.to_string());
            if list.is_empty() {
                f.empty.push(dir.to_string());
            }
            for e in &list {
                if has_odd_name(&e.path) {
                    f.problems.push(format!("{dir}/{}: an item with a name like that can't be used here", e.name));
                } else if e.is_dir {
                    f.links += e.is_link as usize;
                } else {
                    f.files.push(e.clone());
                }
            }
            t.set_note(Some(format!("Listing files… {} found", f.files.len())));
            Ok(subfolders(&list))
        })
        .await?;
    f.files.sort_by(|a, b| a.path.cmp(&b.path));
    f.dirs.sort();
    f.empty.sort();
    Ok(f)
}

/// Work out the steps of a job.
async fn plan(remote: &SharedRemote, t: &Transfer, again: bool) -> Result<Work> {
    let mut w = Work::default();
    match &t.job {
        Job::Download { remote: path, is_dir: false, local_dir, exact, known, .. } => {
            // Size and date, for the progress bar and to recognise the file when resuming.
            let e = match known.clone().filter(|_| !again) {
                Some(e) => e,
                None => match guard(&t.progress, STALL, remote.stat(path)).await {
                    Ok(Some(e)) if !e.is_dir => e,
                    Ok(_) => bail!("“{}” doesn't exist on the server (anymore)", file_name(path)),
                    Err(e) if is_connection_error(&e) || t.progress.cancelled() => return Err(e),
                    // Some folders can't be listed; their files can still be fetched.
                    Err(_) => RemoteEntry { name: file_name(path), path: path.clone(), is_dir: false, size: None, modified: None, permissions: None, is_link: false, prec: 1 },
                },
            };
            if has_odd_name(&e.path) {
                bail!("An item with a name like that can't be used here");
            }
            let to = exact.clone().unwrap_or_else(|| local_dir.join(local_name(&file_name(path))));
            w.files.push(get(e, to, file_name(path), Expect::Setting));
        }
        Job::Download { remote: path, local_dir, numbered, .. } => {
            w.many = true;
            let mut base = local_dir.join(local_name(&file_name(path)));
            if *numbered {
                base = pick_dir(t, &base.to_string_lossy(), |n| files::in_use(Path::new(n))).into();
            }
            *t.saved_as.lock().unwrap() = Some(base.clone());
            let f = look_through(remote, t, path).await?;
            w.problems = f.problems;
            w.remark = skipped_links(f.links);
            // Different names on the server can be the same name on Windows and macOS.
            let mut taken: HashSet<PathBuf> = HashSet::new();
            let same = |p: &Path| PathBuf::from(files::name_key(&p.to_string_lossy()));
            for e in f.files {
                let rel = sync::rel_to(path, &e.path);
                let mut to = base.join(local_rel(&rel));
                if taken.contains(&same(&to)) {
                    let name = to.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    let name = unique_name(&name, |n| taken.contains(&same(&to.with_file_name(n))));
                    to.set_file_name(name);
                }
                taken.insert(same(&to));
                w.files.push(get(e, to, rel, Expect::Setting));
            }
            for d in f.empty {
                let rel = sync::rel_to(path, &d);
                let to = base.join(local_rel(&rel));
                w.dirs.push(Step { key: dir_key(&d), name: rel, size: 0, date: 0, what: What::MkLocal(to) });
            }
        }
        Job::Upload { local, remote_dir, exact, numbered } => {
            let name = files::name_of(local);
            let md = std::fs::metadata(local).with_context(|| format!("Cannot read {}", local.display()))?;
            if !md.is_dir() {
                let to = exact.clone().unwrap_or_else(|| join_path(remote_dir, &name));
                let what = What::Put { from: local.clone(), to, over: Expect::Setting };
                w.files.push(Step { key: file_key(&local.to_string_lossy()), name, size: md.len(), date: resume::mtime(&md).unwrap_or(0), what });
                return Ok(w);
            }
            w.many = true;
            let mut base = join_path(remote_dir, &name);
            if *numbered {
                let there: HashSet<String> = guard(&t.progress, STALL, remote.list(remote_dir)).await?.into_iter().map(|e| e.path).collect();
                base = pick_dir(t, &base, |n| there.contains(n));
            }
            let (root, t2) = (local.clone(), t.progress.clone());
            let scan = tokio::task::spawn_blocking(move || sync::scan_local(&root, &Filter::default(), &t2.cancel, &AtomicUsize::new(0)))
                .await
                .context("Reading the folder failed")??;
            w.remark = skipped_links(scan.blocked.iter().filter(|b| b.link).count());
            w.problems = scan.blocked.iter().filter(|b| !b.link).map(|b| format!("{} {}", b.rel, b.why)).collect();
            w.dirs.push(Step { key: dir_key(""), name: name.clone(), size: 0, date: 0, what: What::MkRemote(base.clone()) });
            // Parents sort before what's inside them.
            for i in scan.items.values() {
                let to = join_path(&base, &i.rel);
                if i.is_dir {
                    w.dirs.push(Step { key: dir_key(&i.rel), name: i.rel.clone(), size: 0, date: 0, what: What::MkRemote(to) });
                } else {
                    let from = i.rel.split('/').fold(local.clone(), |p, c| p.join(c));
                    let what = What::Put { from, to, over: Expect::Setting };
                    w.files.push(Step { key: file_key(&i.rel), name: i.rel.clone(), size: i.size, date: i.modified.unwrap_or(0), what });
                }
            }
        }
        Job::Copy(c) => plan_copy(remote, t, c, &mut w).await?,
        Job::Relay(c) => plan_relay(t, c, again, &mut w).await?,
        Job::Sync(s) => plan_sync(s, &mut w),
    }
    Ok(w)
}

/// "name (1)" for a folder; another attempt gets the same one.
fn pick_dir(t: &Transfer, base: &str, taken: impl Fn(&str) -> bool) -> String {
    let mut picked = t.picked.lock().unwrap();
    if let Some(p) = picked.get(base) {
        return p.clone();
    }
    let p = (1..).map(|i| format!("{base} ({i})")).find(|n| !taken(n) && claims::claim(n, t.id)).unwrap();
    picked.insert(base.to_string(), p.clone());
    p
}

fn plan_sync(s: &SyncJob, w: &mut Work) {
    w.many = true;
    w.remote_dirs = s.remote_dirs.clone();
    for i in &s.items {
        let step = |size, date: Option<i64>, what| Step { key: item_key(i), name: i.rel.clone(), size, date: date.unwrap_or(0), what };
        let there = RemoteEntry {
            name: file_name(&i.remote),
            path: i.remote.clone(),
            is_dir: i.is_dir,
            size: Some(i.rsize),
            modified: i.rmod,
            permissions: None,
            is_link: false,
            prec: i.prec,
        };
        // Changes found by "keep the server up to date" weren't compared with the server:
        // there, this computer is always right.
        let seen = i.rmod.is_some() || i.rsize > 0;
        let on_server = match (i.replaces || i.act.is_delete(), seen) {
            (true, true) => Expect::Remote(Box::new(there.clone())),
            _ if s.watch.is_some() => Expect::Anything,
            (true, false) => Expect::Remote(Box::new(there.clone())),
            (false, _) => Expect::Nothing,
        };
        let here = if i.replaces || i.act.is_delete() { Expect::Local(i.lsize, i.lmod) } else { Expect::Nothing };
        match i.act {
            Act::Upload => w.files.push(step(i.lsize, i.lmod, What::Put { from: i.local.clone(), to: i.remote.clone(), over: on_server })),
            Act::Download => w.files.push(step(i.rsize, i.rmod, What::Get { from: Box::new(there), to: i.local.clone(), over: here })),
            Act::MkdirRemote => w.dirs.push(step(0, None, What::MkRemote(i.remote.clone()))),
            Act::MkdirLocal => w.dirs.push(step(0, None, What::MkLocal(i.local.clone()))),
            Act::DeleteRemote => w.deletes.push(step(0, None, What::RemoveRemote { path: i.remote.clone(), is_dir: i.is_dir, only: on_server })),
            Act::DeleteLocal => w.deletes.push(step(0, None, What::TrashLocal { path: i.local.clone(), is_dir: i.is_dir, only: here })),
        }
    }
    // What's inside a folder goes before the folder itself.
    w.deletes.sort_by(|a, b| b.name.cmp(&a.name));
    // A file that has become a folder, or the other way round: the old one has to go first.
    // The same for one whose name is only written differently, which can be the same file.
    if !w.deletes.is_empty() {
        let new: std::collections::BTreeSet<String> = s.items.iter().filter(|i| matches!(i.act, Act::Upload | Act::MkdirRemote)).map(|i| sync::fold(&i.remote)).collect();
        let in_the_way = |p: &str| {
            let p = sync::fold(p);
            let inside = format!("{p}/");
            new.contains(&p) || new.range(inside.clone()..).next().is_some_and(|n| n.starts_with(&inside)) || p.match_indices('/').any(|(i, _)| i > 0 && new.contains(&p[..i]))
        };
        let (early, late) = std::mem::take(&mut w.deletes).into_iter().partition(|d| matches!(&d.what, What::RemoveRemote { path, .. } if in_the_way(path)));
        (w.early, w.deletes) = (early, late);
    }
}

/// A path on a server, as a name to claim.
fn there(server: &str, path: &str) -> String {
    format!("{server}|{path}")
}

async fn plan_copy(remote: &SharedRemote, t: &Transfer, c: &CopyJob, w: &mut Work) -> Result<()> {
    w.many = c.items.len() > 1 || c.items.iter().any(|e| e.is_dir);
    let mut names: HashSet<String> = guard(&t.progress, STALL, remote.list(&c.dest)).await?.into_iter().map(|e| e.name).collect();
    let mut links = 0;
    let server = remote.server_id();
    for e in &c.items {
        if let Some(why) = remote.cannot_copy(&e.path, &c.dest) {
            w.problems.push(format!("{}: {why}", e.name));
            continue;
        }
        let from = norm_path(&e.path);
        if e.is_dir && e.is_link {
            links += 1;
            continue;
        }
        if e.is_dir && (c.dest == from || c.dest.starts_with(&format!("{from}/"))) {
            w.problems.push(format!("{}: a folder can't be copied into itself", e.name));
            continue;
        }
        let earlier = c.places.lock().unwrap().get(&from).cloned();
        let to = match earlier {
            Some(p) => p,
            None => {
                let taken = |n: &str| names.contains(n) || !claims::claim(&there(&server, &join_path(&c.dest, n)), t.id);
                let name = match &c.name {
                    Some(n) if taken(n) => bail!("“{n}” already exists"),
                    Some(n) => n.clone(),
                    None if e.is_dir => unique_dir_name(&e.name, taken),
                    None => unique_name(&e.name, taken),
                };
                let to = join_path(&c.dest, &name);
                names.insert(name);
                c.places.lock().unwrap().insert(from.clone(), to.clone());
                to
            }
        };
        let step = |f: &RemoteEntry, name: String, to: String, named| Step {
            key: file_key(&f.path),
            name,
            size: f.size.unwrap_or(0),
            date: f.modified.unwrap_or(0),
            what: What::Copy { from: Box::new(f.clone()), to, named },
        };
        if !e.is_dir {
            w.files.push(step(e, e.name.clone(), to, c.name.is_some()));
            continue;
        }
        let f = look_through(remote, t, &from).await?;
        w.problems.extend(f.problems);
        links += f.links;
        for d in f.dirs {
            let rel = sync::rel_to(&from, &d);
            let path = if rel.is_empty() { to.clone() } else { join_path(&to, &rel) };
            let name = if rel.is_empty() { e.name.clone() } else { format!("{}/{rel}", e.name) };
            w.dirs.push(Step { key: dir_key(&d), name, size: 0, date: 0, what: What::MkRemote(path) });
        }
        for f in f.files {
            let rel = sync::rel_to(&from, &f.path);
            w.files.push(step(&f, format!("{}/{rel}", e.name), join_path(&to, &rel), true));
        }
    }
    w.remark = skipped_links(links);
    if w.files.is_empty() && w.dirs.is_empty() && w.problems.is_empty() && links > 0 {
        bail!("Linked folders can't be copied");
    }
    Ok(())
}

/// Like an upload, of what's on another server.
async fn plan_relay(t: &Transfer, c: &RelayJob, again: bool, w: &mut Work) -> Result<()> {
    w.many = c.items.len() > 1 || c.items.iter().any(|e| e.is_dir);
    let source = guard(&t.progress, STALL, c.from.fresh(again)).await.with_context(|| format!("The connection to {}", c.from_name))?;
    let mut links = 0;
    let mut folders = Vec::new();
    let add = |w: &mut Work, e: RemoteEntry, name: String, to: String| {
        let key = file_key(&e.path);
        if c.cut {
            w.deletes.push(Step { key: format!("x:{}", e.path), name: name.clone(), size: 0, date: 0, what: What::RemoveSource { from: Box::new(e.clone()), key: key.clone() } });
        }
        w.files.push(Step { key, name, size: e.size.unwrap_or(0) * 2, date: e.modified.unwrap_or(0), what: What::Relay { from: Box::new(e), to } });
    };
    for e in &c.items {
        let to = join_path(&c.dest, &e.name);
        if has_odd_name(&e.path) {
            w.problems.push(format!("{}: an item with a name like that can't be used here", e.name));
        } else if e.is_dir && e.is_link {
            links += 1;
        } else if !e.is_dir {
            add(w, e.clone(), e.name.clone(), to);
        } else {
            let f = look_through(&source, t, &e.path).await?;
            w.problems.extend(f.problems);
            links += f.links;
            for d in f.dirs {
                let rel = sync::rel_to(&e.path, &d);
                let (path, name) = if rel.is_empty() { (to.clone(), e.name.clone()) } else { (join_path(&to, &rel), format!("{}/{rel}", e.name)) };
                w.dirs.push(Step { key: dir_key(&d), name: name.clone(), size: 0, date: 0, what: What::MkRemote(path) });
                if c.cut {
                    let from = RemoteEntry { path: d.clone(), ..e.clone() };
                    folders.push(Step { key: format!("x:{d}"), name, size: 0, date: 0, what: What::RemoveSource { from: Box::new(from), key: dir_key(&d) } });
                }
            }
            for f in f.files {
                let rel = sync::rel_to(&e.path, &f.path);
                add(w, f, format!("{}/{rel}", e.name), join_path(&to, &rel));
            }
        }
    }
    // What's inside a folder goes first.
    folders.reverse();
    w.deletes.extend(folders);
    w.remark = skipped_links(links);
    if w.files.is_empty() && w.dirs.is_empty() && w.problems.is_empty() && links > 0 {
        bail!("Linked folders can't be copied");
    }
    Ok(())
}

fn get(e: RemoteEntry, to: PathBuf, name: String, over: Expect) -> Step {
    Step { key: file_key(&e.path), name, size: e.size.unwrap_or(0), date: e.modified.unwrap_or(0), what: What::Get { from: Box::new(e), to, over } }
}

fn skipped_links(n: usize) -> Option<String> {
    (n > 0).then(|| format!("skipped {n} linked folder{}", if n == 1 { "" } else { "s" }))
}

/// A question before it's put to the user.
struct Asked {
    key: String,
    name: String,
    folder: String,
    there: Looks,
    new: Looks,
    on_server: bool,
}

struct Ctx<'a> {
    remote: &'a SharedRemote,
    t: &'a Arc<Transfer>,
    how: How,
    many: bool,
    /// Folders that exist on the server.
    made: tokio::sync::Mutex<HashSet<String>>,
    /// Contents of folders on the server, read once per transfer.
    names: tokio::sync::Mutex<HashMap<String, HashMap<String, RemoteEntry>>>,
    /// What's known from earlier synchronizations.
    memory: tokio::sync::OnceCell<sync::Memory>,
    /// The folder on the server for files that are deleted, once it's there.
    trash: tokio::sync::OnceCell<String>,
}

const CHANGED_THERE: &str = "it changed on the server after comparing, so it was left alone";
const CHANGED_HERE: &str = "it changed on this computer after comparing, so it was left alone";

impl Ctx<'_> {
    fn skip(&self, s: &Step, prog: &Progress) -> Result<()> {
        self.t.skipped.lock().unwrap().insert(s.key.clone(), s.size);
        prog.reset();
        prog.skip(s.size);
        Ok(())
    }

    fn remark(&self, name: &str, r: Option<String>) {
        if let Some(r) = r {
            self.t.remarks.lock().unwrap().push(if self.many { format!("{name}: {r}") } else { r });
        }
    }

    fn there(&self, path: &str) -> String {
        there(&self.remote.server_id(), path)
    }

    /// Ask the server something, but not after Stop or without an end.
    async fn ask<T>(&self, f: impl std::future::Future<Output = Result<T>>) -> Result<T> {
        guard(&self.t.progress, STALL, f).await
    }

    async fn step(&self, s: &Step, prog: &Arc<Progress>) -> Result<()> {
        match &s.what {
            What::MkLocal(p) => tokio::fs::create_dir_all(p).await.with_context(|| format!("Cannot create {}", p.display())),
            What::MkRemote(p) => {
                // Creating a folder that exists gives an error too, so look whether it's there.
                if let Some(e) = self.make_dir(p).await {
                    match self.ask(self.remote.stat(p)).await {
                        Ok(Some(x)) if x.is_dir => {}
                        Ok(Some(_)) => bail!("Cannot create the folder: there's a file with that name"),
                        Err(lost) if is_connection_error(&lost) || self.t.progress.cancelled() => return Err(lost),
                        _ => return Err(e.context("Cannot create the folder")),
                    }
                }
                claims::used(&self.there(p), self.t.id);
                Ok(())
            }
            What::Get { from, to, over } => self.get(s, from, to, over, prog).await,
            What::Put { from, to, over } => self.put(s, from, to, over, prog).await,
            What::Copy { from, to, named } => {
                if self.many {
                    self.make_dir(&parent_path(to)).await;
                }
                let pick = |_| -> futures::future::BoxFuture<'_, Result<Option<String>>> {
                    Box::pin(async move { if *named { bail!("“{}” already exists", file_name(to)) } else { self.next_remote(to).await.map(Some) } })
                };
                let done = copy::copy_file(self.remote, from, to, self.how.copy, &pick, prog).await?;
                if let Some(p) = done {
                    claims::used(&self.there(&p), self.t.id);
                }
                Ok(())
            }
            What::Relay { from, to } => self.relay(s, from, to, prog).await,
            What::RemoveSource { from, key } => {
                let Job::Relay(c) = &self.t.job else { return Ok(()) };
                let source = self.ask(c.from.fresh(false)).await?;
                if from.is_dir {
                    // Files that were left out may still be in there.
                    return match self.ask(source.remove_dir_if_empty(&from.path)).await {
                        Err(e) if !is_connection_error(&e) && matches!(self.ask(source.stat(&from.path)).await, Ok(None)) => Ok(()),
                        r => r.map(|_| ()),
                    };
                }
                if self.t.skipped.lock().unwrap().contains_key(key) {
                    return Ok(());
                }
                let Some(now) = self.ask(source.version(&from.path)).await? else { return Ok(()) };
                if !now.same(&Version::of(from)) {
                    bail!("it changed on {} after copying, so it was left there", c.from_name);
                }
                self.ask(source.delete(&from.path, false, false)).await
            }
            What::TrashLocal { path, is_dir, only } => {
                if let (Expect::Local(size, date), false) = (only, *is_dir) {
                    if files::in_use(path) && !download::unchanged(path, *size, *date) {
                        bail!("{CHANGED_HERE}");
                    }
                }
                let (path, is_dir) = (path.clone(), *is_dir);
                tokio::task::spawn_blocking(move || trash_local(&path, is_dir)).await?
            }
            What::RemoveRemote { path, is_dir: true, .. } => {
                // Files that were left out on purpose may still be in there.
                match self.ask(self.remote.remove_dir_if_empty(path)).await {
                    Err(e) if !is_connection_error(&e) && matches!(self.ask(self.remote.stat(path)).await, Ok(None)) => Ok(()), // already gone
                    r => r.map(|_| ()),
                }
            }
            What::RemoveRemote { path, is_dir: false, only } => {
                let Some(now) = self.ask(self.remote.version(path)).await? else { return Ok(()) };
                let same = match only {
                    Expect::Remote(e) => now.same(&Version::of(e)),
                    // Not compared, but we know how it was left.
                    _ => match self.memory().await.on_server(path) {
                        Some((size, date)) => now.size == Some(size) && now.modified.is_none_or(|m| (m - date).abs() <= now.prec as i64),
                        None => true,
                    },
                };
                if !same {
                    bail!("{CHANGED_THERE}");
                }
                match &self.t.job {
                    Job::Sync(j) if j.trash.is_some() => self.to_trash(j, path).await?,
                    _ => self.ask(self.remote.delete(path, false, false)).await?,
                }
                self.t.learned.lock().unwrap().push(Learned::Gone(path.clone()));
                Ok(())
            }
        }
    }

    /// Move a file to the trash folder on the server. If that doesn't work, it stays where it is.
    async fn to_trash(&self, j: &SyncJob, path: &str) -> Result<()> {
        let beside = j.trash.clone().unwrap_or_default();
        let place = self
            .trash
            .get_or_try_init(|| async {
                for p in [beside.clone(), sync::trash_inside(&j.remote, &beside)] {
                    let refused = self.make_dir(&p).await;
                    if refused.as_ref().is_some_and(is_connection_error) || self.t.progress.cancelled() {
                        return Err(refused.unwrap_or_else(|| anyhow!("Cancelled")));
                    }
                    let there = matches!(**self.remote, Remote::Cloud(_)) || self.ask(self.remote.stat(&p)).await.is_ok_and(|e| e.is_some_and(|e| e.is_dir));
                    if there {
                        return Ok(p);
                    }
                }
                bail!("No folder can be made on the server for deleted files, so nothing was deleted")
            })
            .await?;
        let to = join_path(place, &sync::rel_to(&j.remote, path));
        if let Some(e) = self.make_dir(&parent_path(&to)).await.filter(|e| is_connection_error(e) || self.t.progress.cancelled()) {
            return Err(e);
        }
        self.ask(self.remote.rename(path, &to, false)).await.with_context(|| format!("It couldn't be moved to {}", parent_path(&to)))
    }

    async fn memory(&self) -> &sync::Memory {
        self.memory.get_or_init(|| async { sync::Memory::load(&self.remote.server_id()) }).await
    }

    // ------------------------------------------------ downloads

    async fn get(&self, s: &Step, from: &RemoteEntry, to: &Path, over: &Expect, prog: &Arc<Progress>) -> Result<()> {
        use download::There;
        let first = self.t.picked.lock().unwrap().get(&*to.to_string_lossy()).map(PathBuf::from);
        let mode = match over {
            Expect::Setting if self.how.overwrite == OverwriteMode::Ask => self.ask_local(s, from, to, first.is_some()).await?,
            _ => self.how.overwrite,
        };
        let claim = |p: &Path| claims::claim(&p.to_string_lossy(), self.t.id);
        let (mut there, mut target) = match over {
            Expect::Local(size, date) => {
                if !download::unchanged(to, *size, *date) {
                    bail!("{CHANGED_HERE}");
                }
                (There::Only(*size, *date), to.to_path_buf())
            }
            Expect::Setting if mode == OverwriteMode::Overwrite => (There::Replace, to.to_path_buf()),
            _ => (There::Keep, first.clone().unwrap_or_else(|| to.to_path_buf())),
        };
        if there == There::Replace && claims::spelled_differently(&to.to_string_lossy()) && !listed(to) && files::in_use(to) {
            // A file of this same transfer, on a disk that ignores upper and lower case.
            there = There::Keep;
        }
        let free = claim(&target);
        if there == There::Keep && (!free || files::in_use(&target) || (self.numbered() && first.is_none())) {
            match self.next_local(to, over, mode) {
                Ok(Some(p)) => target = p,
                Ok(None) => return self.skip(s, prog),
                Err(e) => return Err(e),
            }
        }
        let failed = Mutex::new(None);
        let pick = |_| self.next_local(to, over, mode).unwrap_or_else(|e| {
            *failed.lock().unwrap() = Some(e);
            None
        });
        let d = Download { remote: &from.path, known: from.size.map(|_| Version::of(from)), to: target, there, opts: self.how.copy, pick: &pick };
        let done = download::download(self.remote, d, prog).await?;
        if let Some(e) = failed.lock().unwrap().take() {
            return Err(e);
        }
        let Some(to) = done.to else { return self.skip(s, prog) };
        claims::used(&to.to_string_lossy(), self.t.id);
        self.remark(&s.name, done.remark);
        if matches!(self.t.job, Job::Sync(_)) {
            self.t.learned.lock().unwrap().push(Learned::Downloaded(to.clone(), from.path.clone(), done.version));
        }
        if !self.many {
            *self.t.saved_as.lock().unwrap() = Some(to);
        }
        Ok(())
    }

    /// If the file exists, ask what to do. If it doesn't, one that appears after all is kept.
    async fn ask_local(&self, s: &Step, from: &RemoteEntry, to: &Path, picked: bool) -> Result<OverwriteMode> {
        if picked || self.numbered() || !files::in_use(to) || claims::spelled_differently(&to.to_string_lossy()) && !listed(to) {
            return Ok(OverwriteMode::Rename);
        }
        let md = std::fs::metadata(to).ok();
        let q = Asked {
            key: to.to_string_lossy().into_owned(),
            name: files::name_of(to),
            folder: to.parent().map(|p| p.display().to_string()).unwrap_or_default(),
            there: Looks { size: md.as_ref().map(|m| m.len()), modified: md.as_ref().and_then(resume::mtime) },
            new: Looks { size: from.size, modified: from.modified },
            on_server: false,
        };
        self.answer(s, q).await
    }

    async fn ask_remote(&self, s: &Step, to: &str, picked: bool) -> Result<OverwriteMode> {
        // A file that's being continued is ours.
        if picked || self.numbered() || self.t.begun.lock().unwrap().contains(to) {
            return Ok(OverwriteMode::Rename);
        }
        let known = match self.known(to).await? {
            Known::Exists(e) => Some(e),
            Known::New => None,
            Known::Nothing => match self.ask(self.remote.stat(to)).await {
                Ok(e) => e,
                Err(e) if is_connection_error(&e) || self.t.progress.cancelled() => return Err(e),
                // Then nothing is replaced, whatever is there.
                Err(_) => None,
            },
        };
        let Some(e) = known else { return Ok(OverwriteMode::Rename) };
        let q = Asked {
            key: self.there(to),
            name: file_name(to),
            folder: parent_path(to),
            there: Looks { size: e.size, modified: e.modified },
            new: Looks { size: Some(s.size), modified: Some(s.date).filter(|d| *d != 0) },
            on_server: true,
        };
        self.answer(s, q).await
    }

    /// The user's answer. It stays the same when the transfer is tried again.
    async fn answer(&self, s: &Step, q: Asked) -> Result<OverwriteMode> {
        let a = &self.t.answers;
        let known = || a.given.lock().unwrap().get(&q.key).copied().or(*a.all.lock().unwrap());
        if let Some(m) = known() {
            return Ok(m);
        }
        let turn = tokio::select! {
            t = a.turn.lock() => t,
            _ = stopped(&self.t.progress) => bail!("Cancelled"),
        };
        // It may have been answered for all of them while this one was waiting.
        if let Some(m) = known() {
            return Ok(m);
        }
        let Some(asker) = &a.asker else { return Ok(OverwriteMode::Rename) };
        self.t.asked.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.t.set_note(Some(format!("“{}” exists already. What should happen?", s.name)));
        let Asked { key, name, folder, there, new, on_server } = q;
        asker(Question { name, folder, on_server, there, new, more: self.many || a.transfers > 1, transfer: self.t.clone(), answer: tx });
        let got = tokio::select! {
            r = rx => r.map_err(|_| anyhow!("Cancelled")),
            _ = stopped(&self.t.progress) => Err(anyhow!("Cancelled")),
        };
        self.t.set_note(None);
        let got = got?;
        a.given.lock().unwrap().insert(key, got.mode);
        if got.all {
            *a.all.lock().unwrap() = Some(got.mode);
        }
        drop(turn);
        Ok(got.mode)
    }

    fn numbered(&self) -> bool {
        !self.many && matches!(self.t.job, Job::Download { numbered: true, .. } | Job::Upload { numbered: true, .. })
    }

    /// Another name for a download whose own is in use. None: skip it.
    fn next_local(&self, to: &Path, over: &Expect, mode: OverwriteMode) -> Result<Option<PathBuf>> {
        if matches!(over, Expect::Nothing) {
            bail!("{CHANGED_HERE}");
        }
        if mode == OverwriteMode::Skip {
            return Ok(None);
        }
        let name = to.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let free = |p: &PathBuf| !files::in_use(p) && claims::claim(&p.to_string_lossy(), self.t.id);
        let p = (1..).map(|i| to.with_file_name(numbered(&name, i))).find(free).unwrap();
        self.t.picked.lock().unwrap().insert(to.to_string_lossy().into_owned(), p.to_string_lossy().into_owned());
        Ok(Some(p))
    }

    // ------------------------------------------------ from another server

    async fn relay(&self, s: &Step, from: &RemoteEntry, to: &str, prog: &Arc<Progress>) -> Result<()> {
        let Job::Relay(c) = &self.t.job else { bail!("Not a copy between servers") };
        let real = Step { size: from.size.unwrap_or(0), ..s.clone() };
        // Don't fetch what won't be used.
        let picked = self.t.picked.lock().unwrap().contains_key(to);
        let mode = if self.how.overwrite == OverwriteMode::Ask { self.ask_remote(&real, to, picked).await? } else { self.how.overwrite };
        if mode == OverwriteMode::Skip {
            let there = match self.known(to).await? {
                Known::Exists(_) => true,
                Known::New => false,
                Known::Nothing => self.ask(self.remote.in_use(to)).await?,
            };
            if there {
                return self.skip(s, prog);
            }
        }
        // Named after the version, so it isn't mistaken when the file changes in between.
        let mark = format!("{}|{:?}|{:?}", from.path, from.size, from.modified);
        let mark: String = ring::digest::digest(&ring::digest::SHA256, mark.as_bytes()).as_ref().iter().take(16).map(|b| format!("{b:02x}")).collect();
        let dir = c.temp.join(mark);
        let tmp = dir.join(local_name(&from.name));
        let done = std::fs::metadata(&tmp).ok().filter(|m| from.size.is_none_or(|s| s == m.len()));
        if let Some(m) = done {
            prog.skip(m.len());
        } else {
            std::fs::create_dir_all(&dir).with_context(|| format!("Cannot use {}", dir.display()))?;
            #[cfg(unix)]
            let _ = std::fs::set_permissions(&c.temp, std::os::unix::fs::PermissionsExt::from_mode(0o700));
            let source = self.ask(c.from.fresh(false)).await?;
            let down = Progress::part_of(prog);
            let d = Download { remote: &from.path, known: from.size.map(|_| Version::of(from)), to: tmp.clone(), there: download::There::Replace, opts: self.how.copy, pick: &|_| None };
            let got = download::download(&source, d, &down).await;
            if let Some(k) = down.partial.lock().unwrap().take() {
                self.t.partials.lock().unwrap().insert(k);
            }
            got.with_context(|| format!("From {}", c.from_name))?;
        }
        let up = Arc::new(Progress::part_of(prog));
        let sent = self.put(&real, &tmp, to, &Expect::Setting, &up).await;
        if let Some(k) = up.partial.lock().unwrap().take() {
            *prog.partial.lock().unwrap() = Some(k);
        }
        if sent.is_ok() {
            let _ = std::fs::remove_dir_all(&dir);
        }
        sent
    }

    // ------------------------------------------------ uploads

    async fn put(&self, s: &Step, from: &Path, to: &str, over: &Expect, prog: &Arc<Progress>) -> Result<()> {
        use upload::There;
        if self.many {
            if let Some(e) = self.make_dir(&parent_path(to)).await.filter(|e| is_connection_error(e) || self.t.progress.cancelled()) {
                return Err(e);
            }
        }
        if let Some(b) = self.t.base.clone().filter(|_| !self.many) {
            return self.put_edited(from, to, b, prog).await;
        }
        let first = self.t.picked.lock().unwrap().get(to).cloned();
        let mode = match over {
            Expect::Setting if self.how.overwrite == OverwriteMode::Ask => self.ask_remote(s, to, first.is_some()).await?,
            _ => self.how.overwrite,
        };
        let mut there = match over {
            Expect::Remote(e) => There::Only(e.clone()),
            Expect::Anything => There::Replace,
            Expect::Setting if mode == OverwriteMode::Overwrite => There::Replace,
            _ => There::Keep,
        };
        let mut target = if matches!(there, There::Keep) { first.clone().unwrap_or_else(|| to.to_string()) } else { to.to_string() };
        let mut known = if matches!(over, Expect::Setting | Expect::Anything) { self.known(&target).await? } else { Known::Nothing };
        let free = claims::claim(&self.there(&target), self.t.id);
        let begun = self.t.begun.lock().unwrap().contains(&target);
        if matches!(there, There::Replace) && !begun && !matches!(known, Known::Exists(_)) && claims::spelled_differently(&self.there(to)) && !self.is_listed(to).await && self.ask(self.remote.in_use(to)).await? {
            // A file of this same transfer, on a server that ignores upper and lower case.
            there = There::Keep;
            known = Known::Nothing;
        }
        if matches!(there, There::Keep) && !begun && (!free || matches!(known, Known::Exists(_)) || (self.numbered() && first.is_none())) {
            match self.other_remote(to, over, mode).await? {
                Some(p) => (target, known) = (p, Known::New),
                None => return self.skip(s, prog),
            }
        }
        let pick = |_| -> futures::future::BoxFuture<'_, Result<Option<String>>> { Box::pin(self.other_remote(to, over, mode)) };
        let up = Upload { local: from, to: target, known, there, opts: self.how.copy, pick: &pick, begun: &self.t.begun };
        let done = upload::upload(self.remote, up, prog).await?;
        let Some(to) = done.to else { return self.skip(s, prog) };
        claims::used(&self.there(&to), self.t.id);
        self.remark(&s.name, done.remark);
        if matches!(self.t.job, Job::Sync(_)) {
            self.t.learned.lock().unwrap().push(Learned::Uploaded(from.to_path_buf(), (done.size, done.modified), to));
        }
        Ok(())
    }

    /// A file that was changed on this computer. Somebody else may have changed the one on the server.
    async fn put_edited(&self, from: &Path, to: &str, base: Arc<upload::Base>, prog: &Arc<Progress>) -> Result<()> {
        // With a new name, that appeared on the server in the meantime.
        let pick = |p: String| -> futures::future::BoxFuture<'_, Result<Option<String>>> {
            Box::pin(async move {
                let now = self.ask(self.remote.version(&p)).await?;
                Err(upload::ChangedThere { now }.into())
            })
        };
        let up = Upload { local: from, to: to.to_string(), known: Known::Nothing, there: upload::There::Same(base), opts: self.how.copy, pick: &pick, begun: &self.t.begun };
        let done = upload::upload(self.remote, up, prog).await;
        if let Some(c) = done.as_ref().err().and_then(|e| e.chain().find_map(|c| c.downcast_ref::<upload::ChangedThere>())) {
            *self.t.changed.lock().unwrap() = Some(c.clone());
        }
        done.map(|_| ())
    }

    /// What's known about a file on the server, from the list of its folder.
    async fn known(&self, path: &str) -> Result<Known> {
        // For single files it's quicker to ask for just that one. The same goes for cloud
        // storage, where a folder can hold very many.
        if !self.many || matches!(**self.remote, Remote::Cloud(_)) {
            return Ok(Known::Nothing);
        }
        let (dir, name) = (parent_path(path), file_name(path));
        let mut all = self.names.lock().await;
        if !all.contains_key(&dir) {
            match self.ask(self.remote.list(&dir)).await {
                Ok(l) => all.insert(dir.clone(), l.into_iter().map(|e| (e.name.clone(), e)).collect()),
                Err(e) if is_connection_error(&e) || self.t.progress.cancelled() || self.how.overwrite != OverwriteMode::Overwrite => return Err(e.context(format!("Cannot list {dir}"))),
                Err(_) => return Ok(Known::Nothing),
            };
        }
        Ok(all[&dir].get(&name).cloned().map(Known::Exists).unwrap_or(Known::New))
    }

    /// Is there a file with exactly this name?
    async fn is_listed(&self, path: &str) -> bool {
        self.ask(self.remote.list(&parent_path(path))).await.is_ok_and(|l| l.iter().any(|e| e.path == path))
    }

    /// Another name for an upload whose own is in use. None: skip it.
    async fn other_remote(&self, to: &str, over: &Expect, mode: OverwriteMode) -> Result<Option<String>> {
        if matches!(over, Expect::Nothing) {
            bail!("a file with this name has appeared on the server after comparing, so it was left alone");
        }
        if mode == OverwriteMode::Skip {
            return Ok(None);
        }
        self.next_remote(to).await.map(Some)
    }

    async fn next_remote(&self, to: &str) -> Result<String> {
        let (dir, name) = (parent_path(to), file_name(to));
        for i in 1.. {
            let p = join_path(&dir, &numbered(&name, i));
            if !matches!(self.known(&p).await?, Known::Exists(_)) && claims::claim(&self.there(&p), self.t.id) && !self.ask(self.remote.in_use(&p)).await? {
                self.t.picked.lock().unwrap().insert(to.to_string(), p.clone());
                return Ok(p);
            }
        }
        unreachable!()
    }

    /// Make sure a folder and its parents exist on the server. Returns the server's answer
    /// if it refused to create `dir` (usually because it exists already).
    async fn make_dir(&self, dir: &str) -> Option<anyhow::Error> {
        let mut made = self.made.lock().await;
        let mut missing = Vec::new();
        let mut d = dir.to_string();
        while d != "/" && !made.contains(&d) {
            missing.push(d.clone());
            d = parent_path(&d);
        }
        let mut refused = None;
        for d in missing.into_iter().rev() {
            refused = match self.ask(self.remote.mkdir(&d)).await {
                Ok(()) => {
                    // It's new, so it's empty. (Cloud storage also says OK when it exists.)
                    if !matches!(**self.remote, Remote::Cloud(_)) {
                        self.names.lock().await.insert(d.clone(), HashMap::new());
                    }
                    None
                }
                Err(e) if is_connection_error(&e) || self.t.progress.cancelled() => return Some(e),
                Err(e) => Some(e),
            };
            made.insert(d);
        }
        refused
    }
}

/// Is there a local file with exactly this name?
fn listed(p: &Path) -> bool {
    let (Some(dir), Some(name)) = (p.parent(), p.file_name()) else { return false };
    std::fs::read_dir(dir).is_ok_and(|mut d| d.any(|e| e.is_ok_and(|e| e.file_name() == name)))
}

/// Move a local file to the trash (Recycle Bin). Folders are only removed when empty.
pub fn trash_local(path: &Path, only_if_empty_dir: bool) -> Result<()> {
    if only_if_empty_dir {
        return match std::fs::remove_dir(path) {
            Err(e) if std::fs::read_dir(path).map(|mut d| d.next().is_none()).unwrap_or(false) => Err(e).with_context(|| format!("Cannot delete {}", path.display())),
            _ => Ok(()), // still has files in it that were left out on purpose, or already gone
        };
    }
    if !files::in_use(path) {
        return Ok(()); // already gone
    }
    #[cfg(target_os = "macos")]
    let done = {
        // The usual way asks Finder to do it, for which macOS wants the user's permission.
        use trash::macos::{DeleteMethod, TrashContextExtMacos};
        let mut c = trash::TrashContext::new();
        c.set_delete_method(DeleteMethod::NsFileManager);
        c.delete(path)
    };
    #[cfg(not(target_os = "macos"))]
    let done = trash::delete(path);
    done.map_err(|e| anyhow!("Cannot move {} to the trash: {e}", path.display()))
}

/// How a synchronized file ended up on both sides.
enum Learned {
    Uploaded(PathBuf, (u64, i64), String),
    Downloaded(PathBuf, String, Version),
    Gone(String),
}

/// Remember how synchronized files look on both sides now, so the next synchronization
/// knows which side has changed since, whatever the clocks say.
async fn remember(remote: &SharedRemote, t: &Transfer) {
    let learned = std::mem::take(&mut *t.learned.lock().unwrap());
    if learned.is_empty() {
        return;
    }
    // What does the server say about the uploaded files?
    let up: Vec<String> = learned.iter().filter_map(|l| if let Learned::Uploaded(_, _, p) = l { Some(p.clone()) } else { None }).collect();
    let mut now: HashMap<String, (u64, i64)> = HashMap::new();
    let mut by_dir: HashMap<String, Vec<String>> = HashMap::new();
    for p in up {
        by_dir.entry(parent_path(&p)).or_default().push(p);
    }
    let cloud = matches!(**remote, Remote::Cloud(_));
    let mut lost = false;
    for (dir, paths) in by_dir {
        if lost {
            break;
        }
        if paths.len() > if cloud { 50 } else { 3 } {
            match remote.list(&dir).await {
                Ok(l) => now.extend(l.into_iter().filter_map(|e| Some((e.path, (e.size?, e.modified?))))),
                Err(e) => lost = is_connection_error(&e),
            }
            continue;
        }
        for p in paths {
            match remote.version(&p).await {
                Ok(Some(Version { size: Some(s), modified: Some(m), .. })) => {
                    now.insert(p, (s, m));
                }
                Ok(_) => {}
                Err(e) => lost |= is_connection_error(&e),
            }
        }
    }
    let mut later = Vec::new();
    let server = remote.server_id();
    sync::Memory::update(&server, |m| {
        for l in learned {
            match l {
                Learned::Uploaded(local, here, path) => match now.get(&path) {
                    // Changed again on the server already? Then it isn't the same.
                    Some(r) if r.0 == here.0 => m.synced(&local, here, &path, *r),
                    None if lost => later.push(Learned::Uploaded(local, here, path)),
                    _ => m.forget(&path),
                },
                Learned::Downloaded(local, path, v) => {
                    let here = std::fs::metadata(&local).ok().and_then(|md| Some((md.len(), resume::mtime(&md)?)));
                    if let (Some(here), Some(size), Some(date)) = (here, v.size, v.modified) {
                        m.synced(&local, here, &path, (size, date));
                    }
                }
                Learned::Gone(path) => m.forget(&path),
            }
        }
    });
    t.learned.lock().unwrap().extend(later);
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn to_the_trash() {
        let name = format!("cybertux trash test {}.txt", std::process::id());
        let f = crate::store::dirs_home().join(&name);
        std::fs::write(&f, "x").unwrap();
        trash_local(&f, false).unwrap();
        assert!(!f.exists());
        // (Looking in the trash itself isn't always allowed.)
        let _ = std::fs::remove_file(crate::store::dirs_home().join(".Trash").join(&name));
        trash_local(&f, false).unwrap(); // already gone
    }
}
