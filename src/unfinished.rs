//! Transfers that weren't finished when CyberTux was closed (or crashed), so they can be
//! continued the next time.
//!
//! Each window writes its own list. Another one takes it over when that window is gone.

use crate::model::Bookmark;
use crate::store::{cache_dir, write_atomic, OverwriteMode};
use crate::transfers::{Finished, Job, Status, Transfer};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use uuid::Uuid;

/// What there is to do, without the parts of a job that only make sense while running.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum What {
    Download { remote: String, is_dir: bool, local_dir: PathBuf, exact: Option<PathBuf> },
    Upload { local: PathBuf, remote_dir: String, exact: Option<String> },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Saved {
    pub id: Uuid,
    /// Where it was going on. There's no password in it.
    pub server: Bookmark,
    pub what: What,
    pub overwrite: OverwriteMode,
    pub keep_dates: bool,
    /// Files that are finished, and unfinished ones that can be continued.
    pub done: Finished,
    pub partials: HashSet<String>,
}

impl Saved {
    /// None: it's finished, or it can't be continued later.
    pub fn of(t: &Transfer, server: &Bookmark) -> Option<Saved> {
        if !matches!(t.status(), Status::Queued | Status::Running | Status::Failed(_)) {
            return None;
        }
        let what = match &t.job {
            Job::Download { remote, is_dir, local_dir, exact, .. } => What::Download { remote: remote.clone(), is_dir: *is_dir, local_dir: local_dir.clone(), exact: exact.clone() },
            Job::Upload { local, remote_dir, exact, .. } => What::Upload { local: local.clone(), remote_dir: remote_dir.clone(), exact: exact.clone() },
            // What's left of these depends on how things are by then.
            Job::Copy(_) | Job::Relay(_) | Job::Sync(_) => return None,
        };
        Some(Saved { id: Uuid::new_v4(), server: server.clone(), what, overwrite: t.overwrite, keep_dates: t.keep_dates, done: t.done(), partials: t.partials() })
    }

    pub fn job(&self) -> Job {
        match self.what.clone() {
            What::Download { remote, is_dir, local_dir, exact } => Job::Download { remote, is_dir, local_dir, exact, known: None, numbered: false },
            What::Upload { local, remote_dir, exact } => Job::Upload { local, remote_dir, exact, numbered: false },
        }
    }

    pub fn is_upload(&self) -> bool {
        matches!(self.what, What::Upload { .. })
    }
}

fn dir() -> PathBuf {
    cache_dir().join("unfinished")
}

/// Write down what isn't finished in this window.
pub fn save(list: &[Saved]) {
    save_to(&dir(), crate::resume::me(), list)
}

fn save_to(dir: &Path, me: &str, list: &[Saved]) {
    let file = dir.join(format!("{me}.json"));
    if list.is_empty() {
        let _ = std::fs::remove_file(file);
        return;
    }
    let _ = std::fs::create_dir_all(dir);
    if let Ok(s) = serde_json::to_string(list) {
        let _ = write_atomic(file, &s);
    }
}

/// What other windows left behind when they were closed.
pub fn take() -> Vec<Saved> {
    take_from(&dir(), &|owner| crate::resume::alive(owner))
}

fn take_from(dir: &Path, alive: &dyn Fn(&str) -> bool) -> Vec<Saved> {
    let mut out: Vec<Saved> = Vec::new();
    for f in std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()) {
        let owner = f.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        if f.extension().is_none_or(|e| e != "json") || alive(&owner) {
            continue;
        }
        // Another window may be doing the same: only one of them can rename it.
        let mine = f.with_extension("taken");
        if std::fs::rename(&f, &mine).is_ok() {
            let list: Vec<Saved> = std::fs::read_to_string(&mine).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
            out.extend(list);
            let _ = std::fs::remove_file(&mine);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handed_over() {
        let dir = std::env::temp_dir().join(format!("cybertux-unfinished-{}", std::process::id()));
        let what = What::Upload { local: "/a/b".into(), remote_dir: "/www".into(), exact: None };
        let s = Saved { id: Uuid::new_v4(), server: Bookmark { host: "h".into(), ..Default::default() }, what: what.clone(), overwrite: OverwriteMode::Ask, keep_dates: true, done: [("f:x".to_string(), (3, 4))].into(), partials: Default::default() };
        save_to(&dir, "one", &[s.clone()]);
        save_to(&dir, "two", &[s.clone(), s]);
        // The first one is still running.
        let got = take_from(&dir, &|o| o == "one");
        assert_eq!((got.len(), &got[0].what, got[0].done.len()), (2, &what, 1));
        assert!(take_from(&dir, &|o| o == "one").is_empty());
        assert_eq!(take_from(&dir, &|_| false).len(), 1);
        save_to(&dir, "one", &[]);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
