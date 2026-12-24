//! Remembers unfinished transfers, so Resume (also after a restart) continues where it
//! stopped instead of starting over, and so nothing unfinished stays behind.
//!
//! An unfinished file always has a name of its own (`files::temp_name`). It's only
//! continued when it is certain to be the same file: same server, path, size and
//! modification date. Anything else starts from the beginning.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Smaller files just start over: that's quicker than checking what's there.
pub const MIN_SIZE: u64 = 1_000_000;
/// Continue unfinished transfers for this long; after that, clean up what's left of them.
const KEEP_DAYS: u64 = 60;
/// Forget about them when that wasn't possible either.
const FORGET_DAYS: u64 = 365;

/// The file being copied, to recognise it later.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Source {
    pub path: String,
    pub size: u64,
    pub modified: i64,
    /// More about this version: the exact time, or what the server calls it (ETag).
    #[serde(default)]
    pub tag: String,
}

impl Source {
    pub fn of(local: &Path, m: &std::fs::Metadata) -> Source {
        let exact = m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.subsec_nanos()).unwrap_or(0);
        Source { path: local.to_string_lossy().into_owned(), size: m.len(), modified: mtime(m).unwrap_or(0), tag: exact.to_string() }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Entry {
    pub server: String,
    pub source: Source,
    /// Where the unfinished data is: a path on the server (upload) or a local one (download).
    pub place: String,
    pub upload: bool,
    /// Can be continued. Otherwise it only has to be cleaned up.
    #[serde(default)]
    pub resumable: bool,
    /// While a file is being replaced: where the original is.
    #[serde(default)]
    pub aside: Option<String>,
    /// All data was sent, and the file was being given this name.
    #[serde(default)]
    pub naming: Option<String>,
    /// A transfer is working on it, in this program.
    #[serde(default)]
    busy: bool,
    #[serde(default)]
    owner: String,
    #[serde(default)]
    at: u64,
}

impl Entry {
    pub fn upload(server: &str, source: Source, place: &str, resumable: bool) -> Entry {
        Entry { server: server.into(), source, place: place.into(), upload: true, resumable, aside: None, naming: None, busy: false, owner: String::new(), at: 0 }
    }
    pub fn download(server: &str, source: Source, place: &Path, resumable: bool) -> Entry {
        Entry { upload: false, ..Entry::upload(server, source, &place.to_string_lossy(), resumable) }
    }
    /// The folder it's in.
    fn folder(&self) -> String {
        if self.upload {
            return crate::model::parent_path(&self.place);
        }
        Path::new(&self.place).parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default()
    }
    fn key(&self) -> String {
        if self.upload { format!("up|{}|{}", self.server, self.place) } else { format!("down|{}", self.place) }
    }
    fn in_use(&self) -> bool {
        self.busy && alive(&self.owner)
    }
}

type Map = BTreeMap<String, Entry>;

/// The journal as last read, and the file's date and size at that time.
static JOURNAL: Mutex<(Map, Option<Stamp>)> = Mutex::new((Map::new(), None));

type Stamp = (SystemTime, u64);

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

fn file() -> PathBuf {
    crate::store::config_dir().join("resume.json")
}

fn stamp() -> Option<Stamp> {
    let m = std::fs::metadata(file()).ok()?;
    Some((m.modified().ok()?, m.len()))
}

/// Use the journal. Other CyberTux windows (each a program of its own) use it too, so it's
/// read again when it has changed, and locked while changing it.
fn with<T>(save: bool, f: impl FnOnce(&mut Map) -> T) -> T {
    let mut g = JOURNAL.lock().unwrap_or_else(|e| e.into_inner());
    let lock = save.then(|| File::create(file().with_extension("lock")).ok()).flatten();
    if let Some(l) = &lock {
        let _ = l.lock();
    }
    let now_there = stamp();
    if g.1 != now_there || (g.1.is_none() && g.0.is_empty()) {
        let mut m: Map = std::fs::read_to_string(file()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        let old = now().saturating_sub(FORGET_DAYS * 86_400);
        m.retain(|_, e| e.at > old);
        *g = (m, now_there);
    }
    let r = f(&mut g.0);
    if save {
        if let Ok(s) = serde_json::to_string_pretty(&g.0) {
            let _ = crate::store::write_atomic(file(), &s);
        }
        g.1 = stamp();
    }
    r
}

/// Every running CyberTux has a file of its own that it keeps locked, so the others can tell
/// whether it's still there.
static ME: LazyLock<(String, Option<File>)> = LazyLock::new(|| {
    let id = uuid::Uuid::new_v4().simple().to_string();
    let _ = std::fs::create_dir_all(running_dir());
    let f = File::create(running_dir().join(&id)).ok();
    if let Some(f) = &f {
        let _ = f.try_lock();
    }
    (id, f)
});

fn running_dir() -> PathBuf {
    crate::store::cache_dir().join("running")
}

/// Identifies this window.
pub fn me() -> &'static str {
    &ME.0
}

pub fn alive(owner: &str) -> bool {
    if owner == ME.0 {
        return true;
    }
    if owner.is_empty() || owner.contains(['/', '\\', '.']) {
        return false;
    }
    let p = running_dir().join(owner);
    let Ok(f) = File::open(&p) else { return false };
    match f.try_lock() {
        Ok(()) => {
            drop(f);
            let _ = std::fs::remove_file(p);
            false
        }
        // Locked by its owner, or this file system can't lock: then be careful.
        Err(_) => true,
    }
}

/// When the program ends.
pub fn leave() {
    if ME.1.is_some() {
        let _ = std::fs::remove_file(running_dir().join(&ME.0));
    }
}

/// An unfinished file that a transfer is working on.
pub struct Ticket {
    key: String,
    done: bool,
}

impl Ticket {
    pub fn begin(mut e: Entry) -> Ticket {
        (e.busy, e.owner, e.at) = (true, ME.0.clone(), now());
        let key = e.key();
        with(true, |m| m.insert(key.clone(), e));
        Ticket { key, done: false }
    }

    /// Continue an earlier transfer of the same file to the same folder, unless another
    /// transfer (or window) already does. Also returns whether it was cut off by a crash.
    pub fn adopt(server: &str, source: &Source, folder: &str, upload: bool) -> Option<(Ticket, Entry, bool)> {
        let fits = |e: &Entry| e.upload == upload && e.server == server && e.source == *source && e.folder() == folder && !e.in_use();
        if !with(false, |m| m.values().any(fits)) {
            return None;
        }
        with(true, |m| {
            // The latest one, if there are more.
            let e = m.values_mut().filter(|e| fits(e)).max_by_key(|e| e.at)?;
            let crashed = e.busy;
            (e.busy, e.owner, e.at) = (true, ME.0.clone(), now());
            Some((Ticket { key: e.key(), done: false }, e.clone(), crashed))
        })
    }

    pub fn update(&self, f: impl FnOnce(&mut Entry)) {
        with(true, |m| {
            if let Some(e) = m.get_mut(&self.key) {
                f(e);
            }
        });
    }

    /// It's finished, or nothing is left of it.
    pub fn done(mut self) {
        self.done = true;
        with(true, |m| m.remove(&self.key));
    }

    /// Leave it for later. Returns the key to find it again.
    pub fn park(mut self) -> String {
        self.release();
        std::mem::take(&mut self.key)
    }

    fn release(&mut self) {
        if !std::mem::replace(&mut self.done, true) {
            self.update(|e| (e.busy, e.at) = (false, now()));
        }
    }
}

impl Drop for Ticket {
    fn drop(&mut self) {
        self.release();
    }
}

/// Take an unfinished file to clean it up. None if it's gone, or being worked on.
pub fn take(key: &str) -> Option<(Ticket, Entry)> {
    with(true, |m| {
        let e = m.get_mut(key).filter(|e| !e.in_use())?;
        (e.busy, e.owner) = (true, ME.0.clone());
        Some((Ticket { key: key.to_string(), done: false }, e.clone()))
    })
}

/// Where the original is of a file that was being replaced when the connection was lost, and
/// what it's called normally.
pub fn set_aside(key: &str) -> Option<(String, String)> {
    with(false, |m| m.get(key).and_then(|e| Some((e.aside.clone()?, e.naming.clone()?))))
}

pub fn is_upload(key: &str) -> bool {
    key.starts_with("up|")
}

/// What's left on a server of uploads that won't be continued: too long ago, small files,
/// and files that were being replaced.
pub fn leftovers(server: &str) -> Vec<String> {
    let old = now().saturating_sub(KEEP_DAYS * 86_400);
    let is = |e: &Entry| e.upload && e.server == server && (!e.resumable || e.at < old || e.aside.is_some()) && !e.in_use();
    with(false, |m| m.iter().filter(|(_, e)| is(e)).map(|(k, _)| k.clone()).collect())
}

/// Unfinished transfers of an older version of this file, which can't be continued.
pub fn outdated(server: &str, source: &Source, folder: &str, upload: bool) -> Vec<String> {
    let is = |e: &Entry| e.upload == upload && e.server == server && e.source.path == source.path && e.source != *source && e.folder() == folder && !e.in_use();
    with(false, |m| m.iter().filter(|(_, e)| is(e)).map(|(k, _)| k.clone()).collect())
}

/// Unfinished downloads that won't be continued, because they're small or from long ago:
/// delete them.
pub fn clean_old_downloads() {
    let old = now().saturating_sub(KEEP_DAYS * 86_400);
    let is = |e: &Entry| !e.upload && (!e.resumable || e.at < old) && !e.in_use();
    let keys: Vec<String> = with(false, |m| m.iter().filter(|(_, e)| is(e)).map(|(k, _)| k.clone()).collect());
    for k in keys {
        if let Some((t, e)) = take(&k) {
            if crate::files::is_temp_name(&e.place) {
                let _ = std::fs::remove_file(&e.place);
            }
            t.done();
        }
    }
}

pub fn mtime(m: &std::fs::Metadata) -> Option<i64> {
    Some(match m.modified().ok()?.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_secs() as i64,
        Err(e) => -(e.duration().as_secs() as i64),
    })
}

pub fn system_time(secs: i64) -> SystemTime {
    if secs >= 0 { UNIX_EPOCH + Duration::from_secs(secs as u64) } else { UNIX_EPOCH - Duration::from_secs(secs.unsigned_abs()) }
}

/// Files being written right now. A second transfer to the same file waits for the first
/// one, so the last version is the one that stays.
static BUSY: Mutex<Option<HashSet<String>>> = Mutex::new(None);

pub struct Lock(String);

impl Lock {
    fn try_take(key: &str) -> Option<Lock> {
        BUSY.lock().unwrap().get_or_insert_with(HashSet::new).insert(key.to_string()).then(|| Lock(key.to_string()))
    }

    pub async fn take(key: String, prog: &crate::remote::Progress) -> anyhow::Result<Lock> {
        loop {
            if let Some(l) = Lock::try_take(&key) {
                return Ok(l);
            }
            if prog.cancelled() {
                anyhow::bail!("Cancelled");
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        if let Some(b) = BUSY.lock().unwrap().as_mut() {
            b.remove(&self.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_continues_the_same_file() {
        let server = format!("test-{}", uuid::Uuid::new_v4());
        let src = Source { path: "/tmp/a".into(), size: 5_000_000, modified: 7, tag: "1".into() };
        let e = Entry::upload(&server, src.clone(), "/a.1.cybertux-part", true);
        let t = Ticket::begin(e);
        assert!(Ticket::adopt(&server, &src, "/", true).is_none(), "being used");
        let key = t.park();
        let changed = Source { modified: 8, ..src.clone() };
        assert!(Ticket::adopt(&server, &changed, "/", true).is_none(), "changed since");
        assert!(Ticket::adopt(&server, &src, "/b", true).is_none(), "another place");
        assert!(Ticket::adopt("elsewhere", &src, "/", true).is_none(), "another server");
        assert_eq!(outdated(&server, &changed, "/", true), [key.clone()]);
        let (t, e, crashed) = Ticket::adopt(&server, &src, "/", true).unwrap();
        assert!(!crashed && e.place == "/a.1.cybertux-part");
        assert!(take(&key).is_none(), "being used");
        drop(t);
        assert!(leftovers(&server).is_empty(), "still worth continuing");
        take(&key).unwrap().0.done();
        assert!(Ticket::adopt(&server, &src, "/", true).is_none(), "finished");
        // Something small only has to be cleaned up.
        let k = Ticket::begin(Entry::upload(&server, src, "/s.1.cybertux-part", false)).park();
        assert_eq!(leftovers(&server), [k.clone()]);
        take(&k).unwrap().0.done();
    }
}
