//! What the new layout remembers: places and the folders used there, and what happened, so it
//! can be put back.

use super::*;
use crate::remote::Progress;
use serde::{Deserialize, Serialize};

/// Identifies an account on a server.
pub fn place_key(b: &Bookmark) -> String {
    format!("{:?}|{}|{}|{}", b.protocol, b.host.trim().to_lowercase(), b.port, b.username.trim())
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Note {
    key: String,
    tint: usize,
    /// When it was used last (0: never).
    pub last: i64,
    /// Folders used there, the last one first.
    pub dirs: Vec<String>,
    /// The folder on this computer that was open next to it.
    pub local: PathBuf,
}

#[derive(Default)]
pub struct Notes {
    all: Vec<Note>,
}

fn file() -> PathBuf {
    store::config_dir().join("places.json")
}

fn read() -> Vec<Note> {
    std::fs::read_to_string(file()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

impl Notes {
    pub fn load() -> Notes {
        Notes { all: read() }
    }

    pub fn get(&self, b: &Bookmark) -> Option<&Note> {
        let k = place_key(b);
        self.all.iter().find(|n| n.key == k)
    }

    fn entry(&mut self, b: &Bookmark) -> &mut Note {
        let key = place_key(b);
        let i = match self.all.iter().position(|n| n.key == key) {
            Some(i) => i,
            None => {
                // The colour that's used least.
                let tint = (0..6).min_by_key(|t| self.all.iter().filter(|n| n.tint == *t).count()).unwrap_or(0);
                self.all.push(Note { key, tint, ..Default::default() });
                self.all.len() - 1
            }
        };
        &mut self.all[i]
    }

    pub fn tint(&mut self, b: &Bookmark) -> usize {
        self.entry(b).tint
    }

    pub fn visited(&mut self, b: &Bookmark, dir: &str, local: &Path) {
        // Other windows write this file too.
        for n in read() {
            if !self.all.iter().any(|m| m.key == n.key) {
                self.all.push(n);
            }
        }
        let n = self.entry(b);
        n.last = chrono::Local::now().timestamp();
        n.local = local.to_path_buf();
        n.dirs.retain(|d| d != dir);
        n.dirs.insert(0, dir.to_string());
        n.dirs.truncate(5);
        if let Ok(s) = serde_json::to_string_pretty(&self.all) {
            let _ = store::write_atomic(file(), &s);
        }
    }
}

// ------------------------------------------------------------------ what happened

/// How something can be put back.
#[derive(Clone)]
pub enum Undo {
    /// Now, and before.
    Renamed { remote: SharedRemote, pairs: Vec<(String, String)> },
    MadeFolder { remote: SharedRemote, path: String },
    Deleted { remote: SharedRemote, kept: PathBuf, items: Vec<Kept> },
    Moved(Vec<(PathBuf, PathBuf)>),
}

/// A deleted item: where it was, its copy (None: a folder), permissions and date.
#[derive(Debug, Clone)]
pub struct Kept {
    path: String,
    copy: Option<PathBuf>,
    mode: Option<u32>,
}

/// A line in the log.
pub struct Told {
    pub id: u64,
    pub at: i64,
    pub text: String,
    pub detail: String,
    pub kind: Kind,
    /// It didn't work.
    pub bad: bool,
    pub undo: Option<Undo>,
    /// To show where it went.
    pub show: Option<Spot>,
}

/// Deleted things are kept on this computer up to this size, so they can be put back.
const KEEP_BYTES: u64 = 50_000_000;
const KEEP_FILES: usize = 200;

pub fn kept_dir() -> PathBuf {
    store::cache_dir().join("kept")
}

impl CyberTuxApp {
    pub(in crate::app) fn note_told(&mut self, text: String, detail: String, kind: Kind, bad: bool, undo: Option<Undo>, show: Option<Spot>) {
        let id = self.new_id();
        let at = chrono::Local::now().timestamp();
        self.future.told.push_front(Told { id, at, text, detail, kind, bad, undo, show });
        while self.future.told.len() > 200 {
            if let Some(Told { undo: Some(Undo::Deleted { kept, .. }), .. }) = self.future.told.pop_back() {
                let _ = std::fs::remove_dir_all(kept);
            }
        }
    }

    /// A transfer has ended.
    pub(in crate::app) fn told_transfer(&mut self, t: &Transfer) {
        let n = t.files_total.load(Ordering::Relaxed);
        let label = t.job.label();
        let bad = matches!(t.status(), Status::Failed(_));
        if t.status() == Status::Cancelled {
            return;
        }
        let what = if n > 1 { plural(n, "file") } else { label.clone() };
        let to = match &t.job {
            Job::Download { local_dir, exact, .. } => exact.as_ref().and_then(|e| e.parent()).map(spot_name).unwrap_or_else(|| spot_name(local_dir)),
            j => dir_name(&j.remote_dir()),
        };
        let here = |r: &SharedRemote| self.tab_with(r).map(|i| self.tabs[i].id);
        let show = match &t.job {
            Job::Download { local_dir, .. } => Some(Spot::Land(local_dir.clone())),
            j => here(&t.remote).map(|tab| Spot::Water { tab, dir: j.remote_dir() }),
        };
        let arrived = if n > 1 { "arrived" } else { "is" };
        // Only to look at it, or to edit it: where the copy is doesn't matter to anyone.
        let opened = t.for_opening();
        let show = show.filter(|_| !opened);
        let (text, detail) = match t.status() {
            Status::Failed(e) if opened => (format!("{what} can't be opened"), first_line(&e)),
            Status::Done if opened => (format!("{what} opened"), short_size(t.moved())),
            Status::Failed(e) if t.changed_there().is_some() => (format!("{what} changed on the server, so yours isn't there yet"), first_line(&e)),
            Status::Failed(e) => (format!("{what} didn't get to {to}"), first_line(&e)),
            _ if t.all_skipped() => (format!("{what} stayed as {} in {to}", if n > 1 { "they were" } else { "it was" }), "Nothing was replaced".into()),
            _ => (format!("{what} {arrived} in {to}"), short_size(t.moved())),
        };
        if !bad {
            self.future.ripple = Some(Instant::now());
        }
        let kind = Kind::of(t.job.items().first().map_or(label.as_str(), |e| e.name.as_str()));
        self.note_told(text, detail, kind, bad, None, show);
    }

    /// Delete things after making a copy here. When that isn't possible, ask first.
    pub(in crate::app) fn delete_gently(&mut self, a: About<Vec<RemoteEntry>>) {
        let About { remote, what: v } = a;
        self.status = format!("Deleting {} item(s)…", v.len());
        let send = self.send();
        self.busy_ops += 1;
        let was = self.session.as_ref().map(|s| s.selected.clone()).unwrap_or_default();
        self.rt.spawn(async move {
            let kept = kept_dir().join(Uuid::new_v4().to_string());
            let made = async { copy_here(&remote.fresh(true).await?, &v, &kept).await }.await;
            let items = match made {
                Ok(i) => i,
                Err(why) => {
                    let _ = std::fs::remove_dir_all(&kept);
                    let result = if is_connection_error(&why) { Err(why.into()) } else { Ok(String::new()) };
                    if result.is_ok() {
                        send(Event::AskDelete(remote.clone(), v));
                    }
                    return send(Event::OpDone { remote, result, select: vec![], was, told: None });
                }
            };
            let names: Vec<&str> = v.iter().map(|e| e.name.as_str()).collect();
            let text = format!("{} deleted", if names.len() == 1 { names[0].to_string() } else { plural(names.len(), "item") });
            let result = async { delete_all(&remote.fresh(false).await?, &v).await }.await;
            // Also when only some of it was deleted: those can be put back.
            let told = Some((text, Undo::Deleted { remote: remote.clone(), kept, items }));
            send(Event::OpDone { remote, result: result.map_err(Into::into), select: vec![], was, told });
        });
    }

    pub(super) fn put_back_last(&mut self) {
        match self.future.told.iter().find(|t| t.undo.is_some()).map(|t| t.id) {
            Some(id) => self.put_back(id),
            None => self.say("There's nothing to put back".into()),
        }
    }

    pub(in crate::app) fn put_back(&mut self, id: u64) {
        let Some(t) = self.future.told.iter_mut().find(|t| t.id == id) else { return };
        let Some(undo) = t.undo.take() else { return };
        let was = std::mem::take(&mut t.text);
        t.text = format!("{was}, and put back");
        match undo {
            Undo::Renamed { remote, pairs } => {
                let select = pairs.iter().map(|p| p.1.clone()).collect();
                self.run_op(remote, select, move |r| {
                    Box::pin(async move {
                        for (now, before) in &pairs {
                            if r.in_use(before).await? {
                                anyhow::bail!("“{}” can't go back: something else has that name now", file_name(before));
                            }
                            let dir = r.stat(now).await?.is_some_and(|e| e.is_dir && !e.is_link);
                            r.rename(now, before, dir).await?;
                        }
                        Ok("Put back".to_string())
                    })
                });
            }
            Undo::MadeFolder { remote, path } => self.run_op(remote, vec![], move |r| {
                Box::pin(async move {
                    if !r.remove_dir_if_empty(&path).await? {
                        anyhow::bail!("“{}” isn't empty anymore, so it stays", file_name(&path));
                    }
                    Ok("Put back".to_string())
                })
            }),
            Undo::Deleted { remote, kept, items } => {
                let select = items.first().map(|i| i.path.clone()).into_iter().collect();
                self.run_op(remote, select, move |r| {
                    Box::pin(async move {
                        for i in &items {
                            match &i.copy {
                                None if r.in_use(&i.path).await? => {}
                                None => r.mkdir(&i.path).await?,
                                Some(_) if r.in_use(&i.path).await? => continue, // it wasn't deleted, or it's something new
                                Some(c) => r.upload(c, &i.path, &Arc::new(Progress::default())).await?,
                            }
                            if let Some(m) = i.mode.filter(|_| r.supports_permissions()) {
                                let _ = r.chmod(&i.path, m & 0o7777).await;
                            }
                        }
                        let _ = std::fs::remove_dir_all(&kept);
                        Ok("Put back".to_string())
                    })
                });
            }
            Undo::Moved(pairs) => {
                let send = self.send();
                self.rt.spawn_blocking(move || {
                    let bad: Vec<String> = pairs.iter().filter_map(|(now, before)| move_file(now, before).err()).collect();
                    let result = if bad.is_empty() { Ok("Put back".to_string()) } else { Err(bad.join("\n")) };
                    send(Event::LocalDone { result, select: pairs.first().map(|p| p.1.clone()) });
                });
            }
        }
    }

    /// Move files on this computer.
    pub(in crate::app) fn local_move(&mut self, files: Vec<PathBuf>, to: PathBuf) {
        let send = self.send();
        self.rt.spawn_blocking(move || {
            let (mut done, mut bad) = (Vec::new(), Vec::new());
            for f in files {
                let Some(name) = f.file_name() else { continue };
                let new = to.join(name);
                match move_file(&f, &new) {
                    Ok(()) => done.push((new, f)),
                    Err(e) => bad.push(e),
                }
            }
            let n = done.len();
            let result = if bad.is_empty() { Ok(format!("{} moved to {}", plural(n, "item"), spot_name(&to))) } else { Err(bad.join("\n")) };
            if n > 0 {
                let what = if n == 1 { spot_name(&done[0].0) } else { plural(n, "item") };
                send(Event::MovedHere(format!("{what} moved to {}", spot_name(&to)), done));
            }
            send(Event::LocalDone { result, select: None });
        });
    }
}

/// Without replacing anything.
fn move_file(from: &Path, to: &Path) -> Result<(), String> {
    let name = spot_name(from);
    if crate::files::in_use(to) {
        return Err(format!("“{name}” can't be moved: there is one with that name already."));
    }
    std::fs::rename(from, to).map_err(|e| if e.kind() == std::io::ErrorKind::CrossesDevices { format!("“{name}” can't be moved to another disk from here. Use your file manager for that.") } else { format!("“{name}”: {e}") })
}

/// Copies of these items, for putting them back. An error means that they can't be kept.
async fn copy_here(r: &SharedRemote, v: &[RemoteEntry], kept: &Path) -> anyhow::Result<Vec<Kept>> {
    let mut all: Vec<RemoteEntry> = Vec::new();
    let mut dirs: Vec<Kept> = Vec::new();
    let never = AtomicBool::new(false);
    let mut size = 0;
    for e in v {
        // A link is more than what it points to.
        anyhow::ensure!(!e.is_link, "a link");
        if !e.is_dir {
            size += e.size.unwrap_or(0);
            all.push(e.clone());
            continue;
        }
        dirs.push(Kept { path: e.path.clone(), copy: None, mode: e.permissions });
        r.crawl(&e.path, &never, |_, l| {
            let l = l?;
            for x in &l {
                anyhow::ensure!(!x.is_link, "a link");
                if x.is_dir {
                    dirs.push(Kept { path: x.path.clone(), copy: None, mode: x.permissions });
                } else {
                    size += x.size.unwrap_or(0);
                    all.push(x.clone());
                }
            }
            anyhow::ensure!(size <= KEEP_BYTES && all.len() <= KEEP_FILES && dirs.len() <= KEEP_FILES, "too much");
            Ok(subfolders(&l))
        })
        .await?;
    }
    anyhow::ensure!(size <= KEEP_BYTES && all.len() <= KEEP_FILES, "too much");
    std::fs::create_dir_all(kept)?;
    #[cfg(unix)]
    std::fs::set_permissions(kept, std::os::unix::fs::PermissionsExt::from_mode(0o700))?;
    dirs.sort_by(|a, b| a.path.cmp(&b.path));
    let mut out = dirs;
    for (n, e) in all.iter().enumerate() {
        let to = kept.join(n.to_string());
        r.download(&e.path, &to, &Progress::default()).await?;
        let len = std::fs::metadata(&to)?.len();
        anyhow::ensure!(e.size.is_none_or(|s| s == len), "it changed");
        if let Some(m) = e.modified {
            let _ = std::fs::OpenOptions::new().write(true).open(&to).and_then(|f| f.set_modified(crate::resume::system_time(m)));
        }
        out.push(Kept { path: e.path.clone(), copy: Some(to), mode: e.permissions });
    }
    Ok(out)
}

/// Delete items one by one, and tell which didn't go.
pub(in crate::app) async fn delete_all(r: &SharedRemote, v: &[RemoteEntry]) -> anyhow::Result<String> {
    let n = v.len();
    let mut failed = Vec::new();
    for (i, e) in v.iter().enumerate() {
        match r.delete(&e.path, e.is_dir, e.is_link).await {
            Ok(()) => {}
            Err(err) if is_connection_error(&err) => return Err(err.context(format!("{i} of {n} item(s) were deleted"))),
            Err(err) => failed.push(format!("• {}: {}", e.name, crate::net::plain(&err))),
        }
    }
    match (failed.len(), n) {
        (0, _) => Ok(format!("Deleted {n} item(s)")),
        (_, 1) => anyhow::bail!("Cannot delete {}", failed[0].trim_start_matches("• ")),
        (f, _) => anyhow::bail!("Deleted {} of {n} item(s), but not:\n{}", n - f, failed.join("\n")),
    }
}
