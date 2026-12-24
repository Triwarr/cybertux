//! Synchronize: compare a local folder with a folder on the server, and work out what to
//! copy (or delete) to bring them in line. Nothing here changes any file: the result is a
//! list the user can review, which the transfer queue then carries out.

use crate::model::{file_name, join_path, local_name, norm_path, parent_path, RemoteEntry};
use crate::files::is_temp_name;
use crate::net::is_connection_error;
use crate::remote::{has_odd_name, SharedRemote};
use crate::resume::mtime;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Direction {
    #[default]
    Upload,
    Download,
    Mirror,
}

/// The folder on the server for files that a synchronization would delete.
pub const TRASH: &str = ".cybertux-trash";

/// Where files go that are deleted now: next to the synchronized folder, so a website doesn't
/// show them.
pub fn trash_place(root: &str, cloud: bool) -> String {
    let root = norm_path(root);
    let when = chrono::Local::now().format("%Y-%m-%d %H.%M.%S");
    // Nothing is beside the top of the server, or beside a bucket.
    let top = root == "/" || cloud && root.matches('/').count() == 1;
    let dir = if top { join_path(&root, TRASH) } else { join_path(&join_path(&parent_path(&root), TRASH), &file_name(&root)) };
    join_path(&dir, &when.to_string())
}

/// When nothing can be made there: in the folder itself.
pub fn trash_inside(root: &str, place: &str) -> String {
    join_path(&join_path(&norm_path(root), TRASH), &file_name(place))
}

/// Names to leave out, such as `.git; *.tmp; node_modules`.
#[derive(Debug, Clone, Default)]
pub struct Filter(Vec<String>);

impl Filter {
    pub fn new(s: &str) -> Filter {
        Filter(s.split([';', ',', '\n']).map(|p| p.trim().trim_matches('/').to_string()).filter(|p| !p.is_empty()).collect())
    }

    /// Whether to leave out the item with this path (relative to the synchronized folder).
    pub fn skips(&self, rel: &str) -> bool {
        let name = rel.rsplit('/').next().unwrap_or(rel);
        is_temp_name(name) || rel.split('/').any(|p| p == TRASH) || cfg!(target_os = "macos") && name == ".DS_Store" || self.0.iter().any(|p| glob(p, if p.contains('/') { rel } else { name }))
    }
}

/// Match a name against a pattern with `*` and `?`, ignoring case.
pub fn glob(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.to_lowercase().chars().collect();
    let t: Vec<char> = text.to_lowercase().chars().collect();
    let (mut i, mut j) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while j < t.len() {
        if i < p.len() && p[i] == '*' {
            star = Some((i, j));
            i += 1;
        } else if i < p.len() && (p[i] == '?' || p[i] == t[j]) {
            i += 1;
            j += 1;
        } else if let Some((si, sj)) = star {
            // Let the last * swallow one more character.
            i = si + 1;
            j = sj + 1;
            star = Some((si, sj + 1));
        } else {
            return false;
        }
    }
    p[i..].iter().all(|c| *c == '*')
}

/// Does a file name match what was typed in the search field? With `*` or `?` the whole
/// name has to match, otherwise any part of it.
pub fn name_matches(query: &str, name: &str) -> bool {
    if query.contains(['*', '?']) {
        glob(query, name)
    } else {
        name.to_lowercase().contains(&query.to_lowercase())
    }
}

use crate::files::name_key as key;

/// For names that may be the same file on another computer: without the difference between
/// upper and lower case, and between the two ways to store an accent.
pub fn fold(name: &str) -> String {
    compose(name).to_lowercase()
}

/// The usual way to store accents.
pub fn compose(name: &str) -> String {
    icu_normalizer::ComposingNormalizerBorrowed::new_nfc().normalize(name).into_owned()
}

// ---------------------------------------------------------------- scanning

#[derive(Debug, Clone, PartialEq)]
pub struct LocalItem {
    /// Path relative to the scanned folder, with `/` between the parts.
    pub rel: String,
    pub is_dir: bool,
    pub size: u64,
    pub modified: Option<i64>,
    /// For a file the rest of its date (nanoseconds); for a folder the disk it's on.
    pub extra: u64,
}

fn extra(md: &std::fs::Metadata) -> u64 {
    if !md.is_dir() {
        return md.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.subsec_nanos() as u64).unwrap_or(0);
    }
    #[cfg(unix)]
    return std::os::unix::fs::MetadataExt::dev(md);
    #[cfg(not(unix))]
    0
}

#[derive(Debug, Clone)]
pub struct RemoteItem {
    pub rel: String,
    pub is_dir: bool,
    pub size: u64,
    pub modified: Option<i64>,
    pub prec: u32,
}

/// Something that couldn't be looked at. It's left alone on both sides, together with
/// everything inside it.
#[derive(Debug, Clone, PartialEq)]
pub struct Blocked {
    pub rel: String,
    pub why: String,
    /// Not an error, just something that is never followed (a linked folder).
    pub link: bool,
}

#[derive(Debug, Clone, Default)]
pub struct LocalScan {
    pub items: BTreeMap<String, LocalItem>,
    pub blocked: Vec<Blocked>,
    /// The disk that the folder is on.
    pub disk: u64,
}

#[derive(Debug, Clone, Default)]
pub struct RemoteScan {
    pub items: BTreeMap<String, RemoteItem>,
    pub blocked: Vec<Blocked>,
}

/// List everything in a local folder. Fails only if the folder itself can't be read.
pub fn scan_local(root: &Path, filter: &Filter, cancel: &AtomicBool, count: &AtomicUsize) -> Result<LocalScan> {
    let mut out = LocalScan { disk: std::fs::metadata(root).map(|m| extra(&m)).unwrap_or(0), ..Default::default() };
    let mut stack = vec![(root.to_path_buf(), String::new())];
    while let Some((dir, rel_dir)) = stack.pop() {
        if cancel.load(Ordering::Relaxed) {
            bail!("Cancelled");
        }
        let entries = match std::fs::read_dir(&dir).and_then(|r| r.collect::<std::io::Result<Vec<_>>>()) {
            Ok(v) => v,
            Err(e) if rel_dir.is_empty() => return Err(e).with_context(|| format!("Cannot read {}", dir.display())),
            Err(e) => {
                out.blocked.push(Blocked { rel: rel_dir, why: format!("can't be read: {e}"), link: false });
                continue;
            }
        };
        for e in entries {
            let Some(name) = e.file_name().to_str().map(|_| crate::files::name_of(&e.path())) else {
                let shown = e.file_name().to_string_lossy().into_owned();
                out.blocked.push(Blocked { rel: join_rel(&rel_dir, &shown), why: "its name isn't valid text".into(), link: false });
                continue;
            };
            let rel = join_rel(&rel_dir, &name);
            if filter.skips(&rel) {
                continue;
            }
            let link = e.file_type().map(|t| t.is_symlink()).unwrap_or(false);
            // Follows links: a linked file is treated as the file it points to.
            let md = match std::fs::metadata(e.path()) {
                Ok(m) => m,
                Err(_) if link => {
                    out.blocked.push(Blocked { rel, why: "the link points to nothing".into(), link: true });
                    continue;
                }
                Err(err) => {
                    out.blocked.push(Blocked { rel, why: format!("can't be read: {err}"), link: false });
                    continue;
                }
            };
            if md.is_dir() && link {
                out.blocked.push(Blocked { rel, why: "linked folder".into(), link: true });
                continue;
            }
            if !md.is_dir() && !md.is_file() {
                continue; // sockets, pipes, devices
            }
            if md.is_dir() {
                stack.push((e.path(), rel.clone()));
            }
            count.fetch_add(1, Ordering::Relaxed);
            let size = if md.is_dir() { 0 } else { md.len() };
            out.items.insert(key(&rel), LocalItem { rel, is_dir: md.is_dir(), size, modified: mtime(&md), extra: extra(&md) });
        }
    }
    Ok(out)
}

fn join_rel(dir: &str, name: &str) -> String {
    if dir.is_empty() { name.to_string() } else { format!("{dir}/{name}") }
}

/// Path of `path` relative to `root`.
pub fn rel_to(root: &str, path: &str) -> String {
    path.strip_prefix(root.trim_end_matches('/')).unwrap_or(path).trim_start_matches('/').to_string()
}

/// List everything in a folder on the server.
pub async fn scan_remote(remote: &SharedRemote, root: &str, filter: &Filter, cancel: &AtomicBool, count: &AtomicUsize) -> Result<RemoteScan> {
    let root = norm_path(root);
    let mut out = RemoteScan::default();
    remote
        .crawl(&root, cancel, |dir, listing| {
            let list = match listing {
                Ok(l) => l,
                Err(e) if dir == root || is_connection_error(&e) => return Err(e.context(format!("Cannot list {dir}"))),
                Err(e) => {
                    out.blocked.push(Blocked { rel: rel_to(&root, dir), why: format!("can't be listed: {}", crate::net::plain(&e)), link: false });
                    return Ok(vec![]);
                }
            };
            let mut dirs = Vec::new();
            for e in &list {
                let rel = rel_to(&root, &e.path);
                if filter.skips(&rel) {
                    continue;
                }
                count.fetch_add(1, Ordering::Relaxed);
                if has_odd_name(&e.path) {
                    out.blocked.push(Blocked { rel: join_rel(&rel_to(&root, dir), &e.name), why: "a name like that can't be used".into(), link: false });
                    continue;
                }
                if out.add(rel, e) {
                    dirs.push(e.path.clone());
                }
            }
            Ok(dirs)
        })
        .await?;
    Ok(out)
}

impl RemoteScan {
    /// Add one item. Returns true when it's a folder to look into.
    pub fn add(&mut self, rel: String, e: &RemoteEntry) -> bool {
        if e.is_link && (e.is_dir || e.size.is_none()) {
            let why = if e.is_dir { "linked folder" } else { "the link points to nothing" };
            self.blocked.push(Blocked { rel, why: why.into(), link: true });
            return false;
        }
        // The name this item has (or would get) on this computer.
        let key = key(&rel.split('/').map(local_name).collect::<Vec<_>>().join("/"));
        if let Some(other) = self.items.get(&key) {
            let why = if other.rel == rel {
                "is both a file and a folder on the server".to_string()
            } else {
                format!("this computer can't tell it apart from “{}”", other.rel)
            };
            self.blocked.push(Blocked { rel, why, link: false });
            return false;
        }
        let item = RemoteItem { rel, is_dir: e.is_dir, size: e.size.unwrap_or(0), modified: e.modified, prec: e.prec.max(1) };
        self.items.insert(key, item);
        e.is_dir
    }
}

// ---------------------------------------------------------------- what's known from before

/// How a file looked on both sides when it was last synchronized. Whichever side is
/// different now has changed since: that doesn't depend on any clock being right, or on
/// whether the server keeps the dates of files.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Synced {
    local: String,
    lsize: u64,
    lmod: i64,
    rsize: u64,
    rmod: i64,
}

#[derive(Debug, Default)]
pub struct Memory {
    /// By path on the server.
    map: HashMap<String, Synced>,
}

impl Memory {
    fn file(server: &str) -> PathBuf {
        // FNV-1a, for a stable file name.
        let hash = server.bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3));
        crate::store::config_dir().join(format!("sync-{hash:016x}.json"))
    }

    pub fn load(server: &str) -> Memory {
        let map = std::fs::read_to_string(Self::file(server)).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        Memory { map }
    }

    /// Change what's remembered about a server. Other transfers and windows may do that at
    /// the same time.
    pub fn update(server: &str, f: impl FnOnce(&mut Memory)) {
        static ONE: Mutex<()> = Mutex::new(());
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let file = Self::file(server);
        let lock = std::fs::File::create(file.with_extension("lock")).ok();
        if let Some(l) = &lock {
            let _ = l.lock();
        }
        let mut m = Self::load(server);
        f(&mut m);
        if m.map.is_empty() {
            let _ = std::fs::remove_file(file);
        } else if let Ok(s) = serde_json::to_string(&m.map) {
            let _ = crate::store::write_atomic(file, &s);
        }
    }

    /// Both sides have the same contents now, and look like this (size and date).
    pub fn synced(&mut self, local: &Path, l: (u64, i64), remote: &str, r: (u64, i64)) {
        self.map.insert(remote.to_string(), Synced { local: local.to_string_lossy().into_owned(), lsize: l.0, lmod: l.1, rsize: r.0, rmod: r.1 });
    }

    pub fn forget(&mut self, remote: &str) {
        self.map.remove(remote);
    }

    /// Size and date a file had on the server.
    pub fn on_server(&self, remote: &str) -> Option<(u64, i64)> {
        self.map.get(remote).map(|k| (k.rsize, k.rmod))
    }

    /// Which side changed since the last time: (local, server). None if unknown.
    fn changes(&self, local: &Path, l: &LocalItem, remote: &str, r: &RemoteItem) -> Option<(bool, bool)> {
        let k = self.map.get(remote)?;
        if Path::new(&k.local) != local {
            return None;
        }
        let lsame = k.lsize == l.size && l.modified == Some(k.lmod);
        // Both dates come from the same server, so they should match (almost) exactly.
        let rsame = k.rsize == r.size && r.modified.is_some_and(|t| (t - k.rmod).abs() <= (r.prec as i64 - 1).max(1));
        Some((!lsame, !rsame))
    }
}

// ---------------------------------------------------------------- comparing

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Act {
    Upload,
    Download,
    DeleteRemote,
    DeleteLocal,
    /// Create an empty folder.
    MkdirRemote,
    MkdirLocal,
}

impl Act {
    pub fn is_delete(self) -> bool {
        matches!(self, Act::DeleteRemote | Act::DeleteLocal)
    }
    pub fn changes_remote(self) -> bool {
        matches!(self, Act::Upload | Act::DeleteRemote | Act::MkdirRemote)
    }
}

/// One line in the list of changes.
#[derive(Debug, Clone)]
pub struct Item {
    /// Ticked by the user.
    pub on: bool,
    pub act: Act,
    /// Both sides have their own version: the user may choose either direction.
    pub either: bool,
    pub why: &'static str,
    /// Path to show, relative to the synchronized folder.
    pub rel: String,
    pub local: PathBuf,
    pub remote: String,
    pub is_dir: bool,
    /// Something is replaced by this.
    pub replaces: bool,
    pub lsize: u64,
    pub rsize: u64,
    pub lmod: Option<i64>,
    pub rmod: Option<i64>,
    pub prec: u32,
}

impl Item {
    #[cfg(test)]
    pub fn for_test(act: Act) -> Item {
        Item { on: true, act, either: false, why: "", rel: "a".into(), local: PathBuf::new(), remote: "/a".into(), is_dir: false, replaces: false, lsize: 1, rsize: 1, lmod: None, rmod: None, prec: 1 }
    }

    /// Bytes this will transfer.
    pub fn bytes(&self) -> u64 {
        match self.act {
            Act::Upload => self.lsize,
            Act::Download => self.rsize,
            _ => 0,
        }
    }
    /// Choose the other version.
    pub fn flip(&mut self) {
        if self.either {
            self.act = if self.act == Act::Upload { Act::Download } else { Act::Upload };
            self.on = true;
        }
    }
}

const NEW: &str = "New";
const NEWER_HERE: &str = "Newer on this computer";
const NEWER_THERE: &str = "Newer on the server";
const SIZE: &str = "Different size";
const UNCLEAR: &str = "Same date, different size";
const BOTH: &str = "Changed on both sides";
const CLOCK: &str = "Different size; the server's clock isn't known";
const GONE_HERE: &str = "Not on this computer";
const GONE_THERE: &str = "Not on the server";

/// Dates closer together than this count as equal.
fn tolerance(prec: u32) -> i64 {
    // 2 seconds: the precision of FAT and exFAT (USB sticks).
    (prec as i64).max(2)
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Age {
    Same,
    LocalNewer,
    RemoteNewer,
    Unknown,
}

fn age(l: Option<i64>, r: Option<i64>, prec: u32) -> Age {
    match (l, r) {
        (Some(l), Some(r)) => {
            let tol = tolerance(prec);
            if (l - r).abs() <= tol {
                Age::Same
            } else if l > r {
                Age::LocalNewer
            } else {
                Age::RemoteNewer
            }
        }
        _ => Age::Unknown,
    }
}

/// What's known about the dates of a server.
#[derive(Debug, Clone, Copy, Default)]
pub struct Dates {
    /// Uploaded files keep the date they had.
    pub kept: bool,
    /// The server doesn't tell its time zone: dates can be off by this many seconds.
    pub doubt: i64,
}

/// What to do with a file that exists on both sides: (action, ticked, either way, reason).
fn both_sides(l: &LocalItem, r: &RemoteItem, changes: Option<(bool, bool)>, dir: Direction, dates: Dates) -> Option<(Act, bool, bool, &'static str)> {
    let same_size = l.size == r.size;
    let mut unclear = UNCLEAR;
    let age = match changes {
        Some((false, false)) => return None, // exactly as after the last time
        // One side changed since then: that's the newer one, whatever the clocks say.
        Some((true, false)) => Age::LocalNewer,
        Some((false, true)) => Age::RemoteNewer,
        Some((true, true)) => match (dir, age(l.modified, r.modified, r.prec)) {
            (_, Age::Same) if same_size => return None,
            (Direction::Upload, _) => return Some((Act::Upload, false, false, BOTH)),
            (Direction::Download, _) => return Some((Act::Download, false, false, BOTH)),
            (Direction::Mirror, Age::RemoteNewer) => return Some((Act::Download, false, true, BOTH)),
            (Direction::Mirror, _) => return Some((Act::Upload, false, true, BOTH)),
        },
        None => match age(l.modified, r.modified, r.prec) {
            Age::LocalNewer | Age::RemoteNewer if (l.modified.unwrap_or(0) - r.modified.unwrap_or(0)).abs() <= dates.doubt => {
                unclear = CLOCK;
                Age::Unknown
            }
            a => a,
        },
    };
    match dir {
        Direction::Upload => match (age, same_size) {
            (Age::LocalNewer, _) => Some((Act::Upload, true, false, NEWER_HERE)),
            (Age::RemoteNewer, _) if !same_size || dates.kept || changes.is_some() => Some((Act::Upload, false, false, NEWER_THERE)),
            (_, true) => None,
            (_, false) => Some((Act::Upload, true, false, SIZE)),
        },
        Direction::Download => match (age, same_size) {
            (Age::RemoteNewer, _) => Some((Act::Download, true, false, NEWER_THERE)),
            (Age::LocalNewer, _) if !same_size || dates.kept || changes.is_some() => Some((Act::Download, false, false, NEWER_HERE)),
            (_, true) => None,
            (_, false) => Some((Act::Download, true, false, SIZE)),
        },
        Direction::Mirror => match (age, same_size) {
            (Age::LocalNewer, _) => Some((Act::Upload, true, true, NEWER_HERE)),
            (Age::RemoteNewer, _) => Some((Act::Download, true, true, NEWER_THERE)),
            (_, true) => None,
            (_, false) => Some((Act::Upload, false, true, unclear)),
        },
    }
}

/// Pair up items whose names only differ in case (or in how accents are stored), when it's
/// clear which belong together: on a server or disk that ignores the difference they're the
/// same file, and deleting one would delete the other. The result has the keys of the local
/// items.
fn pair_up(local: &LocalScan, remote: &RemoteScan) -> BTreeMap<String, RemoteItem> {
    let mut alone: HashMap<String, Vec<&String>> = HashMap::new();
    for k in local.items.keys().filter(|k| !remote.items.contains_key(*k)) {
        alone.entry(fold(k)).or_default().push(k);
    }
    let mut there: HashMap<String, usize> = HashMap::new();
    for k in remote.items.keys().filter(|k| !local.items.contains_key(*k)) {
        *there.entry(fold(k)).or_default() += 1;
    }
    // Folders that go by another name here; parents come first.
    let mut renamed: HashMap<&str, String> = HashMap::new();
    let mut out = BTreeMap::new();
    for (k, r) in &remote.items {
        let mut new = k.clone();
        if !local.items.contains_key(k) {
            let f = fold(k);
            match alone.get(&f).map(|v| &v[..]) {
                Some([one]) if there.get(&f) == Some(&1) && local.items[*one].is_dir == r.is_dir => new = one.to_string(),
                // Something new in a folder that's called differently here.
                _ => {
                    if let Some((dir, name)) = k.rsplit_once('/') {
                        if let Some(d) = renamed.get(dir) {
                            new = format!("{d}/{name}");
                        }
                    }
                }
            }
        }
        if r.is_dir && new != *k {
            renamed.insert(k, new.clone());
        }
        out.insert(new, r.clone());
    }
    out
}

/// Paths (folded) that must be left alone, on both sides, with everything inside them.
struct Untouchable(HashSet<String>);

impl Untouchable {
    fn has(&self, key: &str) -> bool {
        if self.0.is_empty() {
            return false;
        }
        let k = fold(key);
        self.0.contains(&k) || k.match_indices('/').any(|(i, _)| self.0.contains(&k[..i]))
    }
}

fn has_children<T>(items: &BTreeMap<String, T>, key: &str) -> bool {
    let prefix = format!("{key}/");
    items.range(prefix.clone()..).next().is_some_and(|(k, _)| k.starts_with(&prefix))
}

/// The result of comparing two folders.
#[derive(Debug, Clone, Default)]
pub struct Plan {
    pub items: Vec<Item>,
    /// Things that were left out, to tell the user.
    pub notes: Vec<String>,
    /// Folders that exist on the server.
    pub remote_dirs: HashSet<String>,
    /// Files that are the same on both sides.
    pub same: usize,
}

pub struct Roots {
    pub local: PathBuf,
    pub remote: String,
}

pub fn compare(roots: &Roots, local: &LocalScan, remote: &RemoteScan, memory: &Memory, dir: Direction, delete: bool, dates: Dates) -> Plan {
    let delete = delete && dir != Direction::Mirror;
    let mut plan = Plan::default();
    let mut blocked = HashSet::new();
    let mut note = |rel: &str, why: &str| plan.notes.push(format!("“{rel}”: {why}"));
    for b in &local.blocked {
        note(&b.rel, &b.why);
        blocked.insert(fold(&b.rel));
    }
    for b in &remote.blocked {
        note(&b.rel, &format!("{} (on the server)", b.why));
        blocked.insert(fold(&b.rel.split('/').map(local_name).collect::<Vec<_>>().join("/")));
    }
    let there = pair_up(local, remote);
    for (key, l) in &local.items {
        if there.get(key).is_some_and(|r| r.is_dir != l.is_dir) {
            note(&l.rel, "a file on one side and a folder on the other");
            blocked.insert(fold(key));
        }
    }
    let blocked = Untouchable(blocked);
    let local_path = |rel: &str| rel.split('/').fold(roots.local.clone(), |p, c| p.join(c));
    // Where a new file goes: into the matching folder on the other side, whose name can
    // differ slightly.
    let in_folder = |key: &str, rel: &str, folder: &dyn Fn(&str) -> Option<String>| {
        let mut cut = key.len();
        while let Some(i) = key[..cut].rfind('/') {
            cut = i;
            if let Some(d) = folder(&key[..i]) {
                let depth = key[..i].matches('/').count() + 1;
                let rest: Vec<&str> = rel.split('/').skip(depth).collect();
                return format!("{d}/{}", rest.join("/"));
            }
        }
        rel.to_string()
    };
    let remote_path = |key: &str, rel: &str| join_path(&roots.remote, &in_folder(key, rel, &|k| there.get(k).filter(|d| d.is_dir).map(|d| d.rel.clone())));
    let new_local_path = |key: &str, rel: &str| {
        let safe = rel.split('/').map(local_name).collect::<Vec<_>>().join("/");
        local_path(&in_folder(key, &safe, &|k| local.items.get(k).filter(|d| d.is_dir).map(|d| d.rel.clone())))
    };

    for (key, l) in &local.items {
        if blocked.has(key) {
            continue;
        }
        let path = local_path(&l.rel);
        match there.get(key) {
            Some(r) => {
                if l.is_dir {
                    continue;
                }
                let target = join_path(&roots.remote, &r.rel);
                match both_sides(l, r, memory.changes(&path, l, &target, r), dir, dates) {
                    None => plan.same += 1,
                    Some((act, on, either, why)) => plan.items.push(Item {
                        on,
                        act,
                        either,
                        why,
                        rel: l.rel.clone(),
                        local: path,
                        remote: target,
                        is_dir: false,
                        replaces: true,
                        lsize: l.size,
                        rsize: r.size,
                        lmod: l.modified,
                        rmod: r.modified,
                        prec: r.prec,
                    }),
                }
            }
            None => {
                let (act, why) = match dir {
                    Direction::Upload | Direction::Mirror => {
                        if l.is_dir {
                            // Folders with something in them are created along with their files.
                            if has_children(&local.items, key) {
                                continue;
                            }
                            (Act::MkdirRemote, NEW)
                        } else {
                            (Act::Upload, NEW)
                        }
                    }
                    Direction::Download if delete => (Act::DeleteLocal, GONE_THERE),
                    Direction::Download => continue,
                };
                plan.items.push(Item {
                    on: true,
                    act,
                    either: false,
                    why,
                    rel: l.rel.clone(),
                    local: path,
                    remote: remote_path(key, &l.rel),
                    is_dir: l.is_dir,
                    replaces: false,
                    lsize: l.size,
                    rsize: 0,
                    lmod: l.modified,
                    rmod: None,
                    prec: 1,
                });
            }
        }
    }
    for (key, r) in &there {
        if r.is_dir {
            plan.remote_dirs.insert(join_path(&roots.remote, &r.rel));
        }
        if blocked.has(key) || local.items.contains_key(key) {
            continue;
        }
        let (act, why) = match dir {
            Direction::Download | Direction::Mirror => {
                if r.is_dir {
                    if has_children(&there, key) {
                        continue;
                    }
                    (Act::MkdirLocal, NEW)
                } else {
                    (Act::Download, NEW)
                }
            }
            Direction::Upload if delete => (Act::DeleteRemote, GONE_HERE),
            Direction::Upload => continue,
        };
        plan.items.push(Item {
            on: true,
            act,
            either: false,
            why,
            rel: r.rel.clone(),
            local: new_local_path(key, &r.rel),
            remote: join_path(&roots.remote, &r.rel),
            is_dir: r.is_dir,
            replaces: false,
            lsize: 0,
            rsize: r.size,
            lmod: None,
            rmod: r.modified,
            prec: r.prec,
        });
    }
    plan.items.sort_by(|a, b| a.rel.cmp(&b.rel));
    plan
}

/// Compare a local folder with a folder on the server.
pub async fn plan(
    remote: SharedRemote,
    roots: Roots,
    dir: Direction,
    delete: bool,
    filter: Filter,
    cancel: Arc<AtomicBool>,
    count: Arc<AtomicUsize>,
) -> Result<(Plan, LocalScan)> {
    let remote = remote.fresh(true).await?;
    remote.learn_clock(&roots.remote).await;
    let (root, f, c, n) = (roots.local.clone(), filter.clone(), cancel.clone(), count.clone());
    let here = tokio::task::spawn_blocking(move || scan_local(&root, &f, &c, &n));
    let there = scan_remote(&remote, &roots.remote, &filter, &cancel, &count);
    let (here, there) = tokio::join!(here, there);
    let (here, mut there) = (here.context("Reading the local folder failed")??, there?);

    let memory = Memory::load(&remote.server_id());
    // Listings of some FTP servers are vague about dates. Where that leaves doubt about a
    // file, ask for its exact date.
    for (key, r) in there.items.iter_mut().filter(|(_, r)| r.prec > 1 && !r.is_dir) {
        let Some(l) = here.items.get(key) else { continue };
        let (Some(lm), Some(rm)) = (l.modified, r.modified) else { continue };
        let path = join_path(&roots.remote, &r.rel);
        let left = memory.on_server(&path).filter(|(size, _)| *size == r.size).map(|(_, date)| date - rm);
        if left.is_some_and(|d| (0..r.prec as i64).contains(&d)) {
            continue; // as we left it
        }
        // Changed right after we wrote it?
        let near = left.is_some_and(|d| d.abs() < r.prec as i64);
        // With another size it matters which one is newer.
        if near || (l.size == r.size && doubtful(lm - rm, r.prec)) || (l.size != r.size && (lm - rm).abs() < 26 * 3600 + r.prec as i64) {
            if cancel.load(Ordering::Relaxed) {
                bail!("Cancelled");
            }
            if let Some(t) = remote.exact_modified(&path).await {
                r.modified = Some(t);
                r.prec = 1;
            }
        }
    }
    let dates = Dates { kept: remote.keeps_dates(), doubt: remote.date_doubt() };
    let plan = compare(&roots, &here, &there, &memory, dir, delete, dates);
    Ok((plan, here))
}

/// Could this difference between two dates be just an imprecise listing?
fn doubtful(diff: i64, prec: u32) -> bool {
    let tol = tolerance(prec);
    if prec >= 86_400 {
        // Only the day is known: fine if it's that same day, otherwise check.
        !(-60..86_460).contains(&diff) && diff.abs() < 2 * 86_400
    } else {
        // An hour off: summer time.
        diff.abs() > tol && (diff.abs() - 3600).abs() <= tol
    }
}

// ---------------------------------------------------------------- keeping the server up to date

/// A local folder whose changes are uploaded as they happen.
pub struct Watch {
    pub id: u64,
    pub local: PathBuf,
    pub remote_dir: String,
    pub remote: SharedRemote,
    pub stop: Arc<AtomicBool>,
    pub status: Arc<Mutex<String>>,
    pub ask: Arc<Mutex<Ask>>,
    /// Deleted files go to a folder on the server.
    pub trash: bool,
}

pub struct WatchSetup {
    pub roots: Roots,
    pub filter: Filter,
    /// Also delete on the server what is deleted here.
    pub delete: bool,
    /// The local folder as it was when it was compared.
    pub scan: LocalScan,
    /// Changes to make first.
    pub first: Vec<Item>,
}

/// What changed in a local folder.
#[derive(Debug, Default)]
struct Changes {
    items: Vec<Item>,
    /// Folders whose disk isn't there anymore.
    unplugged: Vec<String>,
    /// How many files disappeared, if that's suspiciously many.
    vanished: Option<usize>,
}

/// What changed in a local folder since `base` (which was on the disk `base_disk`).
fn local_changes(roots: &Roots, base: &BTreeMap<String, LocalItem>, base_disk: u64, now: &LocalScan, delete: bool) -> Changes {
    let mut out = Changes::default();
    if now.disk != base_disk && now.items.is_empty() {
        out.unplugged.push(roots.local.to_string_lossy().into_owned());
        return out;
    }
    let mut blocked: HashSet<String> = now.blocked.iter().map(|b| fold(&b.rel)).collect();
    // A folder that was on another disk than its parent, and isn't now: that disk (or
    // network folder) isn't connected, so its files aren't really gone.
    let disk = |m: &BTreeMap<String, LocalItem>, k: &str| m.get(k).filter(|i| i.is_dir).map(|i| i.extra);
    for (k, i) in base.iter().filter(|(_, i)| i.is_dir) {
        let parent = k.rsplit_once('/').map(|(p, _)| p);
        let was = parent.map_or(Some(base_disk), |p| disk(base, p));
        let is = parent.map_or(Some(now.disk), |p| disk(&now.items, p));
        let here = disk(&now.items, k);
        if was != Some(i.extra) && (here.is_none() || here == is) && has_children(base, k) {
            out.unplugged.push(i.rel.clone());
            blocked.insert(fold(k));
        }
    }
    let blocked = Untouchable(blocked);
    let files = |m: &BTreeMap<String, LocalItem>| m.values().filter(|i| !i.is_dir).count();
    let mut add = |i: &LocalItem, act: Act, why: &'static str, replaces: bool| {
        out.items.push(Item {
            on: true,
            act,
            either: false,
            why,
            rel: i.rel.clone(),
            local: i.rel.split('/').fold(roots.local.clone(), |p, c| p.join(c)),
            remote: join_path(&roots.remote, &i.rel),
            is_dir: i.is_dir,
            replaces,
            lsize: i.size,
            rsize: 0,
            lmod: i.modified,
            rmod: None,
            prec: 1,
        });
    };
    for (key, i) in now.items.iter().filter(|(k, _)| !blocked.has(k)) {
        match base.get(key) {
            Some(b) if b.is_dir == i.is_dir && (i.is_dir || b == i) => {}
            b => {
                if delete && b.is_some_and(|b| b.is_dir != i.is_dir || b.rel != i.rel) {
                    // It was a file and is a folder now (or the other way round), or its
                    // name is written differently.
                    add(b.unwrap(), Act::DeleteRemote, GONE_HERE, false);
                }
                add(i, if i.is_dir { Act::MkdirRemote } else { Act::Upload }, if b.is_some() { NEWER_HERE } else { NEW }, b.is_some());
            }
        }
    }
    let mut gone = 0;
    if delete {
        // A file whose name only changed in upper and lower case isn't gone.
        let still: HashSet<String> = now.items.keys().filter(|k| !base.contains_key(*k)).map(|k| fold(k)).collect();
        for (key, i) in base {
            if !now.items.contains_key(key) && !blocked.has(key) {
                if still.contains(&fold(key)) {
                    add(i, Act::DeleteRemote, RENAMED, false);
                    continue;
                }
                gone += !i.is_dir as usize;
                add(i, Act::DeleteRemote, GONE_HERE, false);
            }
        }
    }
    let had = files(base);
    // A folder that's still there, but with nothing left in it: that's also what it looks
    // like when a disk isn't connected.
    let emptied = || {
        let empty = now.items.iter().filter(|(k, i)| i.is_dir && !blocked.has(k) && !has_children(&now.items, k));
        empty.map(|(k, _)| format!("{k}/")).any(|dir| base.range(dir.clone()..).take_while(|(k, _)| k.starts_with(&dir)).filter(|(_, i)| !i.is_dir).count() > 1)
    };
    if gone > 0 && (gone == had && had > 1 || gone >= 20 && gone * 2 >= had || emptied()) {
        out.vanished = Some(gone);
    }
    out
}

/// Of a file that only got another spelling: the old one has to go before the new one is
/// uploaded, because on some servers they're the same file.
const RENAMED: &str = "Renamed";

/// Answer to a list of changes that was handed to the transfer queue.
#[derive(Debug, Default)]
pub struct Outcome {
    pub done: HashSet<(Act, String)>,
    /// The user stopped it.
    pub stopped: bool,
}

/// A question for the user: should these files be deleted on the server too?
#[derive(Debug, Default)]
pub struct Ask {
    pub vanished: Option<usize>,
    pub answer: Option<bool>,
}

/// Be told about changes in a folder.
async fn notifications(root: &Path, tx: &tokio::sync::mpsc::UnboundedSender<()>) -> Option<notify::RecommendedWatcher> {
    let (root, tx) = (root.to_path_buf(), tx.clone());
    let on_event = move |ev: notify::Result<notify::Event>| {
        use notify::event::{AccessKind, AccessMode, EventKind};
        // Reading a file isn't a change. (Our own scans would keep waking us up.)
        let change = match &ev {
            Ok(e) => !matches!(e.kind, EventKind::Access(k) if k != AccessKind::Close(AccessMode::Write)),
            Err(_) => true,
        };
        if change {
            let _ = tx.send(());
        }
    };
    let start = move || {
        let mut w = notify::recommended_watcher(on_event).ok()?;
        notify::Watcher::watch(&mut w, &root, notify::RecursiveMode::Recursive).ok()?;
        Some(w)
    };
    tokio::task::spawn_blocking(start).await.ok().flatten()
}

/// Tells whether a path still leads to the same folder, or to another one with that name.
async fn identity(p: &Path) -> Option<(u64, u64)> {
    let m = tokio::fs::metadata(p).await.ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Some((m.dev(), m.ino()))
    }
    #[cfg(not(unix))]
    {
        let made = m.created().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?;
        Some((made.as_secs(), made.subsec_nanos() as u64))
    }
}

/// Upload changes in a local folder until stopped. `submit` hands a list of changes to the
/// transfer queue; the answer tells which ones were carried out.
pub async fn watch(
    setup: WatchSetup,
    stop: Arc<AtomicBool>,
    status: Arc<Mutex<String>>,
    ask: Arc<Mutex<Ask>>,
    submit: impl Fn(Vec<Item>) -> tokio::sync::oneshot::Receiver<Outcome>,
) {
    let WatchSetup { roots, filter, delete, scan, first } = setup;
    let say = |s: &str| *status.lock().unwrap() = s.to_string();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let mut watcher = notifications(&roots.local, &tx).await;
    // The folder that's being watched. (Building a site often starts with a new, empty one,
    // and then there would be no more notifications.)
    let mut watched = identity(&roots.local).await;

    // What the server has, as far as we know.
    let mut base = scan.items.clone();
    let mut base_disk = scan.disk;
    for i in first.iter().filter(|i| i.act != Act::DeleteRemote) {
        base.remove(&key(&i.rel)); // not yet
    }
    let mut todo = first;
    // The local folder when `todo` was made.
    let mut seen = scan;
    let mut previous: Option<LocalScan> = None;
    let mut failed = false;
    // Deletions from the first list that weren't carried out. (They're about files that
    // only exist on the server, so nothing here tells about them.)
    let mut undone: Vec<Item> = Vec::new();
    // Changes that the user stopped: leave them until something changes again.
    let mut stopped: HashMap<(Act, String), (u64, Option<i64>)> = HashMap::new();
    // How often in a row files were still being written.
    let mut busy = 0;
    // The user wants files that vanished to be deleted on the server.
    let mut may_vanish = false;
    let state = |i: &Item| (i.lsize, i.lmod);
    loop {
        if !todo.is_empty() {
            say("Uploading changes…");
            let sent = std::mem::take(&mut todo);
            let answer = submit(sent.clone()).await.unwrap_or_default();
            failed = false;
            for i in sent {
                let (k, id) = (key(&i.rel), (i.act, i.rel.clone()));
                if answer.done.contains(&id) {
                    stopped.remove(&id);
                    if i.act != Act::DeleteRemote {
                        base.extend(seen.items.get(&k).map(|now| (k, now.clone())));
                    } else if base.get(&k).is_some_and(|b| b.rel == i.rel && b.is_dir == i.is_dir) {
                        base.remove(&k);
                    }
                } else if answer.stopped {
                    stopped.insert(id, state(&i));
                } else {
                    failed = true;
                    if i.act == Act::DeleteRemote && !base.contains_key(&k) {
                        undone.push(i);
                    }
                }
            }
            may_vanish &= failed;
        }
        if previous.is_none() && ask.lock().unwrap().vanished.is_none() {
            say(&match (failed, stopped.len()) {
                (true, _) => "The last upload failed. Trying again shortly…".to_string(),
                (_, 0) => "Up to date".to_string(),
                (_, 1) => "Stopped: 1 change isn't on the server. It's uploaded when the file changes again.".to_string(),
                (_, n) => format!("Stopped: {n} changes aren't on the server. They're uploaded when the files change again."),
            });
        }

        // Wait for a change.
        let started = std::time::Instant::now();
        let mut checked = std::time::Instant::now();
        // Without notifications (some network folders, too many folders): look regularly.
        let every = Duration::from_secs(if watcher.is_some() { 60 } else { 5 });
        let wait = if failed { Duration::from_secs(20) } else { every };
        while started.elapsed() < wait && previous.is_none() {
            if stop.load(Ordering::Relaxed) {
                return;
            }
            if ask.lock().unwrap().answer.is_some() {
                break;
            }
            if checked.elapsed() > Duration::from_secs(1) {
                checked = std::time::Instant::now();
                if identity(&roots.local).await != watched {
                    break;
                }
            }
            if let Ok(Some(())) = tokio::time::timeout(Duration::from_millis(300), rx.recv()).await {
                if !failed {
                    break;
                }
            }
        }
        // Let a program finish writing. Look less often at something that's written all the time.
        tokio::time::sleep(Duration::from_millis(800) * (1 << busy.min(5))).await;
        while rx.try_recv().is_ok() {}
        if stop.load(Ordering::Relaxed) {
            return;
        }

        let now = identity(&roots.local).await;
        if now != watched {
            // Let go of the old one first: until then, Windows doesn't allow a new folder there.
            watcher = None;
            if now.is_some() {
                watcher = notifications(&roots.local, &tx).await;
            }
            watched = now;
        }
        let (root, f, s) = (roots.local.clone(), filter.clone(), stop.clone());
        let scan = tokio::task::spawn_blocking(move || scan_local(&root, &f, &s, &AtomicUsize::new(0))).await;
        let scan = match scan {
            Ok(Ok(s)) => s,
            _ => {
                previous = None;
                say("The folder can't be read right now");
                tokio::time::sleep(Duration::from_secs(3)).await;
                continue;
            }
        };
        let mut changes = local_changes(&roots, &base, base_disk, &scan, delete);
        if let Some(d) = changes.unplugged.first().filter(|_| changes.items.is_empty()) {
            previous = None;
            say(&format!("“{d}” isn't connected. Its files on the server are left alone."));
            tokio::time::sleep(Duration::from_secs(3)).await;
            continue;
        }
        base_disk = scan.disk;
        if changes.vanished.is_none() {
            may_vanish = false;
            *ask.lock().unwrap() = Ask::default();
        }
        if let Some(n) = changes.vanished.filter(|_| !may_vanish) {
            // Is something wrong here, or were they really deleted? Other changes go on.
            let answer = {
                let mut a = ask.lock().unwrap();
                a.vanished = Some(n);
                a.answer.take()
            };
            match answer {
                Some(true) => may_vanish = true,
                Some(false) => {
                    // They stay on the server, and don't belong to this folder anymore.
                    for i in changes.items.iter().filter(|i| i.act == Act::DeleteRemote) {
                        base.remove(&key(&i.rel));
                    }
                    changes.items.retain(|i| i.act != Act::DeleteRemote);
                }
                None => changes.items.retain(|i| i.act != Act::DeleteRemote),
            }
            if answer.is_some() {
                *ask.lock().unwrap() = Ask::default();
            } else if changes.items.is_empty() {
                previous = None;
                say(&format!("{n} files have disappeared from this computer. They weren't deleted on the server yet."));
                tokio::time::sleep(Duration::from_secs(1)).await;
                continue;
            }
        }
        // What was stopped has to wait for another change.
        changes.items.retain(|i| stopped.get(&(i.act, i.rel.clone())) != Some(&state(i)));
        if changes.items.is_empty() && undone.is_empty() {
            previous = None;
            failed = false;
            busy = 0;
            continue;
        }
        // Only take what looked the same twice in a row: other files are still being written.
        let Some(prev) = previous.replace(scan) else { continue };
        seen = previous.take().unwrap();
        todo = changes.items.into_iter().filter(|c| prev.items.get(&key(&c.rel)) == seen.items.get(&key(&c.rel))).collect();
        todo.append(&mut undone);
        if todo.is_empty() {
            busy += 1;
            previous = Some(seen.clone());
        } else {
            busy = 0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn l(rel: &str, size: u64, modified: i64) -> LocalItem {
        LocalItem { rel: rel.into(), is_dir: false, size, modified: Some(modified), extra: 0 }
    }
    fn ld(rel: &str) -> LocalItem {
        LocalItem { rel: rel.into(), is_dir: true, size: 0, modified: Some(1), extra: 1 }
    }
    fn e(rel: &str, size: u64, modified: i64) -> RemoteEntry {
        RemoteEntry {
            name: rel.rsplit('/').next().unwrap().into(),
            path: format!("/srv/{rel}"),
            is_dir: false,
            size: Some(size),
            modified: Some(modified),
            permissions: None,
            is_link: false,
            prec: 1,
        }
    }
    fn ed(rel: &str) -> RemoteEntry {
        RemoteEntry { is_dir: true, size: None, ..e(rel, 0, 1) }
    }
    fn local(v: Vec<LocalItem>) -> LocalScan {
        LocalScan { items: v.into_iter().map(|i| (key(&i.rel), i)).collect(), blocked: vec![], disk: 1 }
    }
    fn remote(v: Vec<RemoteEntry>) -> RemoteScan {
        let mut s = RemoteScan::default();
        for x in &v {
            s.add(rel_to("/srv", &x.path), x);
        }
        s
    }
    fn roots() -> Roots {
        Roots { local: PathBuf::from("/home/me/site"), remote: "/srv".into() }
    }
    fn run(l: &LocalScan, r: &RemoteScan, dir: Direction, delete: bool) -> Vec<String> {
        show(&compare(&roots(), l, r, &Memory::default(), dir, delete, OWN_DATES))
    }
    /// Uploaded files get the date of the upload.
    const OWN_DATES: Dates = Dates { kept: false, doubt: 0 };
    const KEPT: Dates = Dates { kept: true, doubt: 0 };
    fn show(p: &Plan) -> Vec<String> {
        p.items.iter().map(|i| format!("{}{:?} {}", if i.on { "" } else { "off " }, i.act, i.rel)).collect()
    }

    #[test]
    fn patterns() {
        assert!(glob("*.tmp", "a.TMP"));
        assert!(glob("a*c?e", "abbcde"));
        assert!(glob("*", ""));
        assert!(!glob("*.tmp", "a.tmp.txt"));
        assert!(!glob("?", ""));
        assert!(glob("a*b*c", "a-b-b-c"));
        let f = Filter::new(".git; *.tmp, build/out ;; ");
        assert!(f.skips("src/.git"));
        assert!(f.skips("x/y.tmp"));
        assert!(f.skips("build/out"));
        assert!(!f.skips("other/build/out"));
        assert!(!f.skips("git"));
        assert!(f.skips("a/movie.mkv.cybertux-part"));
        assert!(name_matches("inv", "My Invoice.pdf"));
        assert!(name_matches("*.pdf", "My Invoice.pdf"));
        assert!(!name_matches("inv*", "My Invoice.pdf"));
    }

    #[test]
    fn upload() {
        let l = local(vec![
            l("new.txt", 1, 100),
            l("same.txt", 5, 100),
            l("changed.txt", 5, 200),
            l("bigger.txt", 9, 100),
            l("server-newer.txt", 9, 100),
            l("server-date.txt", 7, 100),
            ld("dir"),
            l("dir/new.txt", 1, 100),
            ld("empty"),
        ]);
        let r = remote(vec![
            e("same.txt", 5, 101),
            e("changed.txt", 5, 100),
            e("bigger.txt", 5, 100),
            e("server-newer.txt", 5, 900),
            // Same size and a later date: uploaded to a server that sets its own date.
            e("server-date.txt", 7, 900),
            e("extra.txt", 3, 100),
            ed("olddir"),
            e("olddir/a.txt", 3, 100),
        ]);
        let up = ["Upload bigger.txt", "Upload changed.txt", "Upload dir/new.txt", "MkdirRemote empty", "Upload new.txt", "off Upload server-newer.txt"];
        assert_eq!(run(&l, &r, Direction::Upload, false), up);
        let with_delete = run(&l, &r, Direction::Upload, true);
        assert_eq!(with_delete.iter().filter(|s| s.contains("Delete")).collect::<Vec<_>>(), ["DeleteRemote extra.txt", "DeleteRemote olddir", "DeleteRemote olddir/a.txt"]);
        assert_eq!(with_delete.len(), up.len() + 3);
        // Uploading never touches this computer.
        assert!(with_delete.iter().all(|s| !s.contains("Local") && !s.contains("Download")));
    }

    #[test]
    fn download() {
        let l = local(vec![l("same.txt", 5, 100), l("old.txt", 5, 100), l("mine.txt", 8, 900), l("only-here.txt", 1, 1)]);
        let r = remote(vec![e("same.txt", 5, 99), e("old.txt", 5, 200), e("mine.txt", 5, 100), ed("d"), e("d/new.txt", 1, 1), ed("empty")]);
        let want = ["Download d/new.txt", "MkdirLocal empty", "off Download mine.txt", "Download old.txt"];
        assert_eq!(run(&l, &r, Direction::Download, false), want);
        let with_delete = run(&l, &r, Direction::Download, true);
        assert!(with_delete.contains(&"DeleteLocal only-here.txt".to_string()));
        assert!(with_delete.iter().all(|s| !s.contains("Remote") && !s.contains("Upload")));
    }

    #[test]
    fn mirror() {
        let l = local(vec![l("here.txt", 1, 1), l("newer-here.txt", 5, 900), l("newer-there.txt", 5, 100), l("unclear.txt", 5, 100), l("same.txt", 1, 1)]);
        let r = remote(vec![e("there.txt", 1, 1), e("newer-here.txt", 5, 100), e("newer-there.txt", 6, 900), e("unclear.txt", 6, 100), e("same.txt", 1, 1)]);
        let want = ["Upload here.txt", "Upload newer-here.txt", "Download newer-there.txt", "Download there.txt", "off Upload unclear.txt"];
        // Mirroring never deletes, even if asked to.
        assert_eq!(run(&l, &r, Direction::Mirror, false), want);
        assert_eq!(run(&l, &r, Direction::Mirror, true), want);
        let mut p = compare(&roots(), &l, &r, &Memory::default(), Direction::Mirror, false, OWN_DATES);
        let i = p.items.iter_mut().find(|i| i.rel == "unclear.txt").unwrap();
        i.flip();
        assert_eq!((i.act, i.on, i.bytes()), (Act::Download, true, 6));
        let i = p.items.iter_mut().find(|i| i.rel == "here.txt").unwrap();
        i.flip();
        assert_eq!(i.act, Act::Upload, "a file that only exists here can't be downloaded");
    }

    #[test]
    fn unreadable_and_linked_folders_are_never_deleted() {
        // `data` can't be read here, and `media` is a link on the server.
        let mut l = local(vec![l("a.txt", 1, 1), ld("media"), l("media/x.jpg", 1, 1)]);
        l.blocked.push(Blocked { rel: "data".into(), why: "can't be read".into(), link: false });
        let mut r = remote(vec![e("a.txt", 1, 1), ed("data"), e("data/precious.db", 1, 1), ed("datax"), e("data-old", 1, 1)]);
        r.add("media".into(), &RemoteEntry { is_link: true, ..ed("media") });
        let got = run(&l, &r, Direction::Upload, true);
        assert_eq!(got, ["DeleteRemote data-old", "DeleteRemote datax"]);
        let p = compare(&roots(), &l, &r, &Memory::default(), Direction::Download, true, OWN_DATES);
        assert!(p.items.iter().all(|i| !i.rel.starts_with("media") && !i.rel.starts_with("data/")), "{:?}", show(&p));
        assert_eq!(p.notes.len(), 2);
    }

    #[test]
    fn file_against_folder_is_left_alone() {
        let l = local(vec![l("x", 1, 1), ld("y"), super::tests::l("y/in.txt", 1, 1)]);
        let r = remote(vec![ed("x"), e("x/in.txt", 1, 1), e("y", 1, 1)]);
        for d in [Direction::Upload, Direction::Download, Direction::Mirror] {
            assert!(run(&l, &r, d, true).is_empty(), "{d:?}");
        }
    }

    #[test]
    fn folder_is_not_mistaken_for_empty() {
        // "a-b" sorts between "a" and "a/b".
        let l = local(vec![ld("a"), l("a-b", 1, 1), l("a/b", 1, 1)]);
        assert_eq!(run(&l, &remote(vec![]), Direction::Upload, false), ["Upload a-b", "Upload a/b"]);
    }

    #[test]
    fn both_sides_are_remembered() {
        let file = PathBuf::from("/home/me/site/a.txt");
        let mut m = Memory::default();
        // Uploaded at 1000 (server clock), the local file is from 500.
        m.synced(&file, (5, 500), "/srv/a.txt", (5, 1000));
        let go = |lsize, lmod, rsize, rmod, dir| {
            let (l, r) = (local(vec![l("a.txt", lsize, lmod)]), remote(vec![e("a.txt", rsize, rmod)]));
            show(&compare(&roots(), &l, &r, &m, dir, false, OWN_DATES))
        };
        // Unchanged: nothing to do in any direction.
        for d in [Direction::Upload, Direction::Download, Direction::Mirror] {
            assert!(go(5, 500, 5, 1000, d).is_empty(), "{d:?}");
        }
        // Edited here, while the server's clock runs ahead: still recognised.
        assert_eq!(go(5, 900, 5, 1000, Direction::Upload), ["Upload a.txt"]);
        assert_eq!(go(5, 900, 5, 1000, Direction::Mirror), ["Upload a.txt"]);
        // Also when an older version was put back.
        assert_eq!(go(5, 100, 5, 1000, Direction::Mirror), ["Upload a.txt"]);
        // Changed on the server.
        assert_eq!(go(5, 500, 5, 1400, Direction::Mirror), ["Download a.txt"]);
        assert_eq!(go(5, 500, 5, 1400, Direction::Upload), ["off Upload a.txt"]);
        // Changed on both sides: the user has to decide.
        assert_eq!(go(6, 900, 7, 1400, Direction::Mirror), ["off Download a.txt"]);
        assert_eq!(go(6, 1900, 7, 1400, Direction::Mirror), ["off Upload a.txt"]);
        assert_eq!(go(6, 900, 7, 1400, Direction::Upload), ["off Upload a.txt"]);
        // Another local folder was synchronized with it: that says nothing about this one.
        m.synced(Path::new("/elsewhere/a.txt"), (5, 500), "/srv/a.txt", (5, 1000));
        let (l, r) = (local(vec![l("a.txt", 5, 900)]), remote(vec![e("a.txt", 5, 1000)]));
        assert_eq!(show(&compare(&roots(), &l, &r, &m, Direction::Mirror, false, KEPT)), ["Download a.txt"]);
    }

    #[test]
    fn newer_on_a_server_that_keeps_dates() {
        let (l, r) = (local(vec![l("a.txt", 5, 100)]), remote(vec![e("a.txt", 5, 900)]));
        let go = |dir, dates| show(&compare(&roots(), &l, &r, &Memory::default(), dir, false, dates));
        // The same size, but somebody changed it there.
        assert_eq!(go(Direction::Upload, KEPT), ["off Upload a.txt"]);
        // Where dates aren't kept, that's just the date of the upload.
        assert!(go(Direction::Upload, OWN_DATES).is_empty());
        // The same with a newer file on this computer.
        let (l, r) = (local(vec![super::tests::l("a.txt", 5, 900)]), remote(vec![e("a.txt", 5, 100)]));
        assert_eq!(show(&compare(&roots(), &l, &r, &Memory::default(), Direction::Download, false, KEPT)), ["off Download a.txt"]);
    }

    #[test]
    fn unknown_time_zone() {
        // The server's file seems to be two hours newer, but its time zone isn't known.
        let (l, r) = (local(vec![l("a.txt", 5, 100_000), l("b.txt", 5, 100_000)]), remote(vec![e("a.txt", 6, 107_200), e("b.txt", 6, 300_000)]));
        let dates = Dates { kept: false, doubt: 14 * 3600 };
        let p = compare(&roots(), &l, &r, &Memory::default(), Direction::Mirror, false, dates);
        assert_eq!(show(&p), ["off Upload a.txt", "Download b.txt"]);
        assert_eq!(p.items[0].why, CLOCK);
    }

    #[test]
    fn names_that_are_only_written_differently() {
        // README.md was renamed to Readme.md here; é is stored in two ways.
        let l = local(vec![l("Readme.md", 5, 900), ld("Caf\u{e9}"), l("Caf\u{e9}/menu.txt", 1, 1), l("Caf\u{e9}/new.txt", 1, 1)]);
        let r = remote(vec![e("README.md", 5, 100), ed("Cafe\u{301}"), e("Cafe\u{301}/menu.txt", 1, 1), e("Cafe\u{301}/there.txt", 1, 1)]);
        if cfg!(any(windows, target_os = "macos")) {
            return; // there the names are the same to begin with
        }
        let p = compare(&roots(), &l, &r, &Memory::default(), Direction::Upload, true, KEPT);
        let what: Vec<(Act, &str)> = p.items.iter().map(|i| (i.act, i.remote.as_str())).collect();
        // Nothing gets deleted that's the same file on some servers, and new files go into
        // the folder that's there.
        assert_eq!(what, [(Act::DeleteRemote, "/srv/Cafe\u{301}/there.txt"), (Act::Upload, "/srv/Cafe\u{301}/new.txt"), (Act::Upload, "/srv/README.md")]);
        let p = compare(&roots(), &l, &r, &Memory::default(), Direction::Download, false, KEPT);
        let there = p.items.iter().find(|i| i.act == Act::Download && i.rel.ends_with("there.txt")).unwrap();
        assert_eq!(there.local, Path::new("/home/me/site/Caf\u{e9}/there.txt"));
        // Two that differ only in case belong to nobody: they're separate files.
        let l = local(vec![super::tests::l("a.txt", 1, 1), super::tests::l("A.txt", 2, 1)]);
        let r = remote(vec![e("a.TXT", 1, 1)]);
        let p = compare(&roots(), &l, &r, &Memory::default(), Direction::Upload, false, KEPT);
        assert_eq!(show(&p), ["Upload A.txt", "Upload a.txt"]);
    }

    #[test]
    fn vague_dates() {
        assert!(!doubtful(0, 60));
        assert!(!doubtful(59, 60));
        assert!(doubtful(3600, 60));
        assert!(doubtful(-3590, 60));
        assert!(!doubtful(600, 60)); // really edited ten minutes later
        assert!(!doubtful(50_000, 86_400));
        assert!(doubtful(-7200, 86_400));
        assert!(!doubtful(10 * 86_400, 86_400));
        assert_eq!(age(Some(1059), Some(1000), 60), Age::Same);
        assert_eq!(age(Some(1100), Some(1000), 60), Age::LocalNewer);
        assert_eq!(age(None, Some(1000), 60), Age::Unknown);
    }

    #[test]
    fn watching() {
        let r = roots();
        let base = local(vec![l("a.txt", 1, 1), l("b.txt", 1, 1), ld("d"), l("d/c.txt", 1, 1)]).items;
        let now = local(vec![l("a.txt", 2, 5), ld("d"), l("d/c.txt", 1, 1), ld("n"), l("n/new.txt", 1, 9)]);
        let acts = |now: &LocalScan, delete| {
            let c = local_changes(&r, &base, 1, now, delete);
            show(&Plan { items: c.items, ..Default::default() })
        };
        assert_eq!(acts(&now, false), ["Upload a.txt", "MkdirRemote n", "Upload n/new.txt"]);
        assert_eq!(acts(&now, true), ["Upload a.txt", "MkdirRemote n", "Upload n/new.txt", "DeleteRemote b.txt"]);
        // A folder that became unreadable isn't deleted either.
        let mut gone = local(vec![l("a.txt", 1, 1), l("b.txt", 1, 1)]);
        gone.blocked.push(Blocked { rel: "d".into(), why: "can't be read".into(), link: false });
        assert!(acts(&gone, true).is_empty());
        // Saved within the same second with the same size: the rest of the date tells.
        let mut saved = base.clone();
        saved.get_mut("a.txt").unwrap().extra = 5;
        assert_eq!(acts(&LocalScan { items: saved, blocked: vec![], disk: 1 }, false), ["Upload a.txt"]);
        // A file that became a folder, and one whose name is written differently now.
        let now = local(vec![ld("a.txt"), l("a.txt/in.txt", 1, 1), l("B.txt", 1, 1), ld("d"), l("d/c.txt", 1, 1)]);
        if cfg!(any(windows, target_os = "macos")) {
            // Here it's the same file, so the old name goes first.
            assert_eq!(acts(&now, true), ["DeleteRemote a.txt", "MkdirRemote a.txt", "Upload a.txt/in.txt", "DeleteRemote b.txt", "Upload B.txt"]);
        } else {
            assert_eq!(acts(&now, true), ["Upload B.txt", "DeleteRemote a.txt", "MkdirRemote a.txt", "Upload a.txt/in.txt", "DeleteRemote b.txt"]);
        }
    }

    #[test]
    fn files_that_disappear_all_at_once() {
        let r = roots();
        let base = local(vec![l("a.txt", 1, 1), l("b.txt", 1, 1), ld("d"), l("d/c.txt", 1, 1)]).items;
        let vanished = |now: &LocalScan| local_changes(&r, &base, 1, now, true).vanished;
        // An empty folder: ask first, even though it's on the same disk.
        assert_eq!(vanished(&local(vec![])), Some(3));
        assert_eq!(vanished(&local(vec![ld("d")])), Some(3));
        assert_eq!(vanished(&local(vec![l("a.txt", 1, 1)])), None);
        // A folder is still there, but suddenly empty.
        let had = local(vec![l("a.txt", 1, 1), l("b.txt", 1, 1), ld("d"), ld("d/e"), l("d/e/1", 1, 1), l("d/e/2", 1, 1), ld("one"), l("one/x", 1, 1)]).items;
        let gone = |has: Vec<LocalItem>| local_changes(&r, &had, 1, &local(has), true).vanished;
        let rest = || vec![l("a.txt", 1, 1), l("b.txt", 1, 1), ld("one"), l("one/x", 1, 1)];
        assert_eq!(gone([rest(), vec![ld("d")]].concat()), Some(2));
        assert_eq!(gone([rest(), vec![ld("d"), ld("d/e")]].concat()), Some(2));
        assert_eq!(gone(rest()), None, "deleted together with the folder");
        assert_eq!(gone(vec![l("a.txt", 1, 1), l("b.txt", 1, 1), ld("one"), ld("d"), ld("d/e"), l("d/e/1", 1, 1), l("d/e/2", 1, 1)]), None, "just one file");
        // Many of a larger number.
        let many = |n: usize| local((0..n).map(|i| l(&format!("{i:03}.txt"), 1, 1)).collect());
        let gone = |had, has| local_changes(&r, &many(had).items, 1, &many(has), true).vanished;
        assert_eq!(gone(100, 60), None);
        assert_eq!(gone(100, 50), Some(50));
        assert_eq!(gone(30, 12), None);
        assert_eq!(gone(1, 0), None, "a single file is just deleted");
        // Without deleting there's nothing to ask.
        assert_eq!(local_changes(&r, &base, 1, &local(vec![]), false).vanished, None);
    }

    #[test]
    fn unplugged_disks() {
        if cfg!(windows) {
            return;
        }
        let r = roots();
        // photos/ is another disk, mounted in the folder.
        let disk = |rel: &str, disk| LocalItem { extra: disk, ..ld(rel) };
        let base = local(vec![l("a.txt", 1, 1), disk("photos", 2), l("photos/1.jpg", 1, 1), l("photos/2.jpg", 1, 1)]).items;
        // Not mounted: the empty folder below it shows up, or nothing at all.
        for now in [local(vec![l("a.txt", 1, 1), disk("photos", 1)]), local(vec![l("a.txt", 1, 1)])] {
            let c = local_changes(&r, &base, 1, &now, true);
            assert_eq!((c.items.len(), c.unplugged, c.vanished), (0, vec!["photos".to_string()], None));
        }
        // Files deleted from it while it's connected are deleted on the server.
        let c = local_changes(&r, &base, 1, &local(vec![l("a.txt", 1, 1), disk("photos", 2), l("photos/1.jpg", 1, 1)]), true);
        assert_eq!(show(&Plan { items: c.items, ..Default::default() }), ["DeleteRemote photos/2.jpg"]);
        // The disk with the whole folder.
        let c = local_changes(&r, &base, 1, &LocalScan { disk: 7, ..Default::default() }, true);
        assert_eq!((c.items.len(), c.unplugged.len()), (0, 1));
    }

    #[test]
    fn scan_a_real_folder() {
        let root = std::env::temp_dir().join(format!("cybertux-scan-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("sub/deep")).unwrap();
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::write(root.join("a.txt"), "hello").unwrap();
        std::fs::write(root.join("sub/b.tmp"), "x").unwrap();
        std::fs::write(root.join(".git/config"), "x").unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("..", root.join("sub/up")).unwrap();
            std::os::unix::fs::symlink("nowhere", root.join("broken")).unwrap();
            std::os::unix::fs::symlink("a.txt", root.join("link.txt")).unwrap();
        }
        let s = scan_local(&root, &Filter::new(".git;*.tmp"), &AtomicBool::new(false), &AtomicUsize::new(0)).unwrap();
        let names: Vec<_> = s.items.values().map(|i| i.rel.as_str()).collect();
        if cfg!(unix) {
            assert_eq!(names, ["a.txt", "link.txt", "sub", "sub/deep"]);
            assert_eq!(s.items["link.txt"].size, 5);
            assert_eq!(s.blocked.len(), 2);
        } else {
            assert_eq!(names, ["a.txt", "sub", "sub/deep"]);
        }
        let _ = std::fs::remove_dir_all(&root);
        assert!(scan_local(&root, &Filter::default(), &AtomicBool::new(false), &AtomicUsize::new(0)).is_err());
    }
}
