//! Transfer queue: uploads and downloads of files and whole folders, run in parallel.

use crate::model::{file_name, join_path, local_name, local_rel, parent_path};
use crate::remote::{unique_local, unique_remote, walk_local, Progress, SharedRemote};
use crate::store::OverwriteMode;
use anyhow::Result;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Instant;
use tokio::sync::Semaphore;

/// Transfer tasks that haven't finished yet (including cleanup after being stopped).
/// On quit, the process waits briefly for this to reach zero after the window closes.
pub static RUNNING: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

struct RunningGuard;
impl Drop for RunningGuard {
    fn drop(&mut self) {
        RUNNING.fetch_sub(1, Ordering::SeqCst);
    }
}

#[derive(Debug, Clone)]
pub enum Job {
    /// Download a remote file or folder into a local directory (or exact local file path when `exact`).
    Download { remote: String, is_dir: bool, local_dir: PathBuf, exact: Option<PathBuf> },
    /// Upload a local file or folder into a remote directory (or exact remote path when `exact`).
    Upload { local: PathBuf, remote_dir: String, exact: Option<String> },
}

impl Job {
    pub fn is_upload(&self) -> bool {
        matches!(self, Job::Upload { .. })
    }
    pub fn label(&self) -> String {
        match self {
            Job::Download { remote, .. } => file_name(remote),
            Job::Upload { local, .. } => local.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default(),
        }
    }
    pub fn detail(&self) -> String {
        match self {
            Job::Download { remote, local_dir, exact, .. } => {
                format!("{remote}  to  {}", exact.as_ref().unwrap_or(local_dir).display())
            }
            Job::Upload { local, remote_dir, exact } => {
                format!("{}  to  {}", local.display(), exact.as_ref().unwrap_or(remote_dir))
            }
        }
    }
    /// Remote directory affected by this job (to refresh the browser afterwards).
    pub fn remote_dir(&self) -> String {
        match self {
            Job::Download { remote, .. } => parent_path(remote),
            Job::Upload { remote_dir, exact, .. } => exact.as_ref().map(|e| parent_path(e)).unwrap_or_else(|| remote_dir.clone()),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Status {
    Queued,
    Running,
    Done,
    Failed(String),
    Cancelled,
}

pub struct Transfer {
    pub id: u64,
    pub job: Job,
    /// The connection this transfer belongs to (retries reuse it).
    pub remote: SharedRemote,
    pub progress: Arc<Progress>,
    pub status: Mutex<Status>,
    pub files_total: Mutex<usize>,
    pub files_done: Mutex<usize>,
    pub started: Mutex<Option<Instant>>,
    pub finished: Mutex<Option<Instant>>,
    /// Open the downloaded file when complete (used by "Open"/"Edit").
    pub on_done: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

impl Transfer {
    pub fn status(&self) -> Status {
        self.status.lock().unwrap().clone()
    }
    pub fn is_active(&self) -> bool {
        matches!(self.status(), Status::Queued | Status::Running)
    }
    pub fn speed(&self) -> f64 {
        let start = *self.started.lock().unwrap();
        let end = self.finished.lock().unwrap().unwrap_or_else(Instant::now);
        match start {
            Some(s) => {
                let secs = end.duration_since(s).as_secs_f64().max(0.001);
                self.progress.done.load(Ordering::Relaxed) as f64 / secs
            }
            None => 0.0,
        }
    }
}

pub struct Queue {
    pub items: Vec<Arc<Transfer>>,
    next_id: u64,
    sem: Arc<Semaphore>,
    limit: usize,
}

impl Queue {
    pub fn new(limit: usize) -> Self {
        let limit = limit.clamp(1, 16);
        Self { items: Vec::new(), next_id: 1, sem: Arc::new(Semaphore::new(limit)), limit }
    }

    pub fn set_limit(&mut self, limit: usize) {
        let limit = limit.clamp(1, 16);
        if limit > self.limit {
            self.sem.add_permits(limit - self.limit);
        } else if limit < self.limit {
            let sem = self.sem.clone();
            let n = (self.limit - limit) as u32;
            tokio::spawn(async move {
                if let Ok(p) = sem.acquire_many(n).await {
                    p.forget();
                }
            });
        }
        self.limit = limit;
    }

    pub fn clear_finished(&mut self) {
        self.items.retain(|t| t.is_active());
    }

    pub fn active_count(&self) -> usize {
        self.items.iter().filter(|t| t.is_active()).count()
    }

    /// Queue a job. `notify` is called (from a worker thread) when it finishes.
    pub fn push(
        &mut self,
        rt: &tokio::runtime::Handle,
        remote: SharedRemote,
        job: Job,
        overwrite: OverwriteMode,
        on_done: Option<Box<dyn FnOnce() + Send>>,
        notify: Arc<dyn Fn(&Job, bool) + Send + Sync>,
    ) -> Arc<Transfer> {
        let t = Arc::new(Transfer {
            id: self.next_id,
            job,
            remote: remote.clone(),
            progress: Arc::new(Progress::default()),
            status: Mutex::new(Status::Queued),
            files_total: Mutex::new(0),
            files_done: Mutex::new(0),
            started: Mutex::new(None),
            finished: Mutex::new(None),
            on_done: Mutex::new(on_done),
        });
        self.next_id += 1;
        self.items.push(t.clone());
        let sem = self.sem.clone();
        let tc = t.clone();
        RUNNING.fetch_add(1, Ordering::SeqCst);
        rt.spawn(async move {
            let _running = RunningGuard;
            let _permit = match sem.acquire_owned().await {
                Ok(p) => p,
                Err(_) => return,
            };
            if tc.progress.cancelled() {
                *tc.status.lock().unwrap() = Status::Cancelled;
                notify(&tc.job, false);
                return;
            }
            *tc.status.lock().unwrap() = Status::Running;
            *tc.started.lock().unwrap() = Some(Instant::now());
            let res = run(&remote, &tc, overwrite).await;
            crate::app::dbg_log(&format!("transfer {} finished: ok={}", tc.id, res.is_ok()));
            *tc.finished.lock().unwrap() = Some(Instant::now());
            let ok = res.is_ok();
            *tc.status.lock().unwrap() = match res {
                Ok(()) => Status::Done,
                Err(_) if tc.progress.cancelled() => Status::Cancelled,
                Err(e) => Status::Failed(format!("{e:#}")),
            };
            if ok {
                if let Some(f) = tc.on_done.lock().unwrap().take() {
                    f();
                }
            }
            notify(&tc.job, ok);
        });
        t
    }
}

async fn run(remote: &SharedRemote, t: &Transfer, ow: OverwriteMode) -> Result<()> {
    match &t.job {
        Job::Download { remote: rpath, is_dir, local_dir, exact } => {
            if *is_dir {
                let base = local_dir.join(local_name(&file_name(rpath)));
                let files = remote.walk(rpath).await?;
                let total: u64 = files.iter().filter_map(|f| f.2).sum();
                t.progress.total.store(total, Ordering::Relaxed);
                *t.files_total.lock().unwrap() = files.iter().filter(|f| f.2.is_some()).count();
                tokio::fs::create_dir_all(&base).await?;
                for (abs, rel, size) in files {
                    if t.progress.cancelled() {
                        anyhow::bail!("Cancelled");
                    }
                    let dest = base.join(local_rel(&rel));
                    if size.is_none() {
                        tokio::fs::create_dir_all(&dest).await?;
                        continue;
                    }
                    if let Some(dest) = resolve_local(dest, ow) {
                        remote.download(&abs, &dest, &t.progress).await?;
                    } else {
                        t.progress.add(size.unwrap_or(0));
                    }
                    *t.files_done.lock().unwrap() += 1;
                }
            } else {
                *t.files_total.lock().unwrap() = 1;
                if let Some(sz) = remote.list(&parent_path(rpath)).await.ok().and_then(|l| {
                    l.into_iter().find(|e| e.path == *rpath).and_then(|e| e.size)
                }) {
                    t.progress.total.store(sz, Ordering::Relaxed);
                }
                let dest = match exact {
                    Some(p) => Some(p.clone()),
                    None => resolve_local(local_dir.join(local_name(&file_name(rpath))), ow),
                };
                if let Some(dest) = dest {
                    remote.download(rpath, &dest, &t.progress).await?;
                }
                *t.files_done.lock().unwrap() = 1;
            }
        }
        Job::Upload { local, remote_dir, exact } => {
            let name = local.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            if local.is_dir() {
                let base = join_path(remote_dir, &name);
                let files = walk_local(local);
                let total: u64 = files.iter().filter(|f| !f.2).filter_map(|f| f.0.metadata().ok()).map(|m| m.len()).sum();
                t.progress.total.store(total, Ordering::Relaxed);
                *t.files_total.lock().unwrap() = files.iter().filter(|f| !f.2).count();
                let _ = remote.mkdir(&base).await;
                let mut made = std::collections::HashSet::new();
                made.insert(base.clone());
                for (abs, rel, is_dir) in files {
                    if t.progress.cancelled() {
                        anyhow::bail!("Cancelled");
                    }
                    let dest = join_path(&base, &rel);
                    let dir = if is_dir { dest.clone() } else { parent_path(&dest) };
                    // Create each missing parent folder once (some protocols need it explicitly).
                    let mut chain = Vec::new();
                    let mut d = dir.clone();
                    while !made.contains(&d) && d != "/" {
                        chain.push(d.clone());
                        d = parent_path(&d);
                    }
                    for d in chain.into_iter().rev() {
                        let _ = remote.mkdir(&d).await;
                        made.insert(d);
                    }
                    if is_dir {
                        continue;
                    }
                    let size = abs.metadata().map(|m| m.len()).unwrap_or(0);
                    match resolve_remote(remote, dest, ow).await {
                        Some(dest) => remote.upload(&abs, &dest, &t.progress).await?,
                        None => t.progress.add(size),
                    }
                    *t.files_done.lock().unwrap() += 1;
                }
            } else {
                *t.files_total.lock().unwrap() = 1;
                t.progress.total.store(local.metadata().map(|m| m.len()).unwrap_or(0), Ordering::Relaxed);
                let dest = match exact {
                    Some(e) => Some(e.clone()),
                    None => resolve_remote(remote, join_path(remote_dir, &name), ow).await,
                };
                if let Some(dest) = dest {
                    remote.upload(local, &dest, &t.progress).await?;
                }
                *t.files_done.lock().unwrap() = 1;
            }
        }
    }
    Ok(())
}

fn resolve_local(dest: PathBuf, ow: OverwriteMode) -> Option<PathBuf> {
    if !dest.exists() {
        return Some(dest);
    }
    match ow {
        OverwriteMode::Overwrite => Some(dest),
        OverwriteMode::Skip => None,
        OverwriteMode::Rename => Some(unique_local(&dest)),
    }
}

async fn resolve_remote(remote: &SharedRemote, dest: String, ow: OverwriteMode) -> Option<String> {
    match ow {
        OverwriteMode::Overwrite => Some(dest),
        OverwriteMode::Skip => {
            if remote.exists(&dest).await { None } else { Some(dest) }
        }
        OverwriteMode::Rename => Some(unique_remote(remote, &dest).await),
    }
}
