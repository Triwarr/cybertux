//! What's in the hall: real folders, files and transfers, and the numbers that are measured.

use super::scene::{File, HallInput, Job as Load, Kind as Box_, Place, Rack, State, RACKS_MAX, RACK_FITS};
use super::*;
use std::collections::VecDeque;

/// Files in a folder: how many there are, and the first names.
#[derive(Debug, Clone, Default)]
pub(in crate::app) struct Inside {
    pub files: usize,
    pub folders: usize,
    pub names: Vec<String>,
}

impl Inside {
    /// `items`: name, and whether it's a folder.
    pub fn of(items: impl Iterator<Item = (String, bool)>, hidden: bool) -> Inside {
        let mut out = Inside::default();
        let mut names = Vec::new();
        for (name, dir) in items.filter(|(n, _)| hidden || !hidden_name(n)) {
            if dir {
                out.folders += 1;
            } else {
                out.files += 1;
                names.push(name);
            }
        }
        names.sort_by_key(|n| n.to_lowercase());
        names.truncate(RACK_FITS + 1);
        out.names = names;
        out
    }
}

/// Speed per second, counted from the bytes that really went over the line.
#[derive(Default)]
pub(super) struct Meter {
    last: Option<Instant>,
    moved: HashMap<u64, u64>,
    /// Up and down in bytes per second, oldest first.
    pub seconds: VecDeque<(f64, f64)>,
}

/// A minute.
pub(super) const SECONDS: usize = 60;

pub(super) fn kind(name: &str) -> Box_ {
    use ocean::Kind as K;
    match K::of(name) {
        K::Picture => Box_::Picture,
        K::Document => Box_::Document,
        K::Code => Box_::Code,
        K::Sound => Box_::Sound,
        K::Video => Box_::Video,
        K::Archive => Box_::Archive,
        K::Other => Box_::Other,
    }
}

fn file(name: &str) -> File {
    File { name: name.to_string(), kind: kind(name) }
}

fn rack(name: &str, inside: Option<&Arc<Inside>>) -> Rack {
    Rack { name: name.to_string(), files: inside.map(|i| i.names.iter().map(|n| file(n)).collect()).unwrap_or_default() }
}

/// Which side of the hall a transfer goes to: true for the server.
pub(super) fn to_server(j: &Job) -> bool {
    !matches!(j, Job::Download { .. }) && (j.changes_remote() || !matches!(j, Job::Sync(_)))
}

impl Warehouse {
    pub fn inside_here(&mut self, v: Vec<(PathBuf, Inside)>) {
        self.here = v.into_iter().map(|(p, i)| (p, Arc::new(i))).collect();
    }

    pub fn inside_there(&mut self, r: &SharedRemote, dir: String, i: Inside) {
        if self.there.len() > 3000 {
            self.there.clear();
            self.old.clear();
        }
        let key = (Arc::as_ptr(r) as usize, dir);
        self.old.remove(&key);
        self.there.insert(key, Arc::new(i));
    }

    /// Something changed on this server: what's in its folders has to be looked up again.
    /// Until then the racks show what was there.
    pub fn changed_there(&mut self, r: &SharedRemote) {
        let id = Arc::as_ptr(r) as usize;
        self.old.extend(self.there.keys().filter(|k| k.0 == id).cloned());
        self.looked.1 = true;
    }

    pub fn free_space(&mut self, dir: PathBuf, n: Option<u64>) {
        self.free = Some((dir, n));
    }

    pub(super) fn known_here(&self, p: &Path) -> Option<&Arc<Inside>> {
        self.here.get(p)
    }

    pub(super) fn known_there(&self, r: &SharedRemote, dir: &str) -> Option<&Arc<Inside>> {
        self.there.get(&(Arc::as_ptr(r) as usize, dir.to_string()))
    }
}

impl CyberTuxApp {
    /// A transfer has ended: remember the files that went over the line.
    pub(in crate::app) fn note_moved(&mut self, t: &Transfer) {
        let files = t.take_moved_files();
        if files.is_empty() {
            return;
        }
        let (at, sent) = (chrono::Local::now().timestamp(), to_server(&t.job));
        let to = match &t.job {
            Job::Download { local_dir, .. } => local_dir.clone(),
            j => PathBuf::from(j.remote_dir()),
        };
        let server = self.tab_with(&t.remote).and_then(|i| if i == self.tab { self.session.as_ref() } else { self.tabs[i].session.as_ref() }).map(|s| s.bm.display_name()).unwrap_or_default();
        let v: Vec<crate::moved::Moved> = files
            .into_iter()
            .map(|f| {
                let p = to.join(&f.name);
                let folder = p.parent().and_then(|d| d.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "/".into());
                let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or(f.name);
                crate::moved::Moved { name, folder, bytes: f.bytes, secs: f.secs, at, sent, server: server.clone() }
            })
            .collect();
        crate::moved::add(&v);
        self.hall.moved.extend(v);
        let n = self.hall.moved.len();
        self.hall.moved.drain(..n.saturating_sub(5000));
    }

    /// A folder on the server was listed: that's what is in its rack.
    pub(in crate::app) fn hall_listed(&mut self) {
        let Some(s) = self.session.as_ref().filter(|_| self.settings.hall) else { return };
        let i = Inside::of(s.entries.iter().map(|e| (e.name.clone(), e.is_dir)), self.settings.show_hidden);
        let (r, dir) = (s.remote.clone(), s.cwd.clone());
        self.hall.inside_there(&r, dir, i);
    }

    /// Find out what's in the folders that have a rack.
    pub(super) fn hall_look_inside(&mut self) {
        let hidden = self.settings.show_hidden;
        let list = self.local.entries(hidden);
        let id = Arc::as_ptr(&list) as *const () as usize;
        if self.hall.asked_here != id {
            self.hall.asked_here = id;
            let dirs: Vec<PathBuf> = list.iter().filter(|e| e.is_dir).take(500).map(|e| e.path.clone()).collect();
            let send = self.send();
            self.rt.spawn_blocking(move || {
                let look = |d: PathBuf| {
                    let all = std::fs::read_dir(&d).ok()?.flatten().take(20_000).map(|e| (e.file_name().to_string_lossy().into_owned(), e.file_type().is_ok_and(|t| t.is_dir())));
                    let i = Inside::of(all, hidden);
                    Some((d, i))
                };
                send(Event::InsideHere(dirs.into_iter().filter_map(look).collect()));
            });
        }
        if self.hall.free_at.is_none_or(|t| t.elapsed() > Duration::from_secs(10)) || self.hall.free.as_ref().is_some_and(|f| f.0 != self.local.dir) {
            self.hall.free_at = Some(Instant::now());
            let (dir, send) = (self.local.dir.clone(), self.send());
            // The old number belongs to another folder.
            self.hall.free = self.hall.free.take().filter(|f| f.0 == dir).or(Some((dir.clone(), None)));
            self.rt.spawn_blocking(move || {
                let n = free_space(&dir);
                send(Event::FreeSpace(dir, n));
            });
        }
        let Some(s) = self.session.as_ref().filter(|s| !s.loading && s.search.is_none()) else { return };
        let key = (Arc::as_ptr(&s.remote) as usize, Arc::as_ptr(&self.visible_entries()) as *const () as usize);
        if self.hall.asked_there != key && !self.hall.old.is_empty() {
            self.hall.looked.1 = true;
        }
        // During many small transfers something changes all the time. Looking again can wait a bit.
        let due = self.hall.looked.1 && self.hall.looked.0.is_none_or(|t| t.elapsed() > Duration::from_secs(4));
        if self.hall.asked_there == key && !due {
            return;
        }
        if due {
            self.hall.looked = (Some(Instant::now()), false);
        }
        self.hall.asked_there = key;
        self.hall.stop.store(true, Ordering::Relaxed);
        let stop = Arc::new(AtomicBool::new(false));
        self.hall.stop = stop.clone();
        let (r, send) = (s.remote.clone(), self.send());
        let dirs: Vec<String> = self.visible_entries().iter().filter(|e| e.is_dir && !e.is_link).take(RACKS_MAX).map(|e| e.path.clone()).filter(|d| self.hall.known_there(&r, d).is_none() || due && self.hall.old.contains(&(key.0, d.clone()))).collect();
        self.rt.spawn(async move {
            for d in dirs {
                // The user comes first: what he opens shouldn't have to wait for this.
                tokio::time::sleep(Duration::from_millis(120)).await;
                if stop.load(Ordering::Relaxed) {
                    return;
                }
                let t = Instant::now();
                let Ok(v) = r.list(&d).await else { return };
                send(Event::InsideThere(r.clone(), d, Inside::of(v.into_iter().map(|e| (e.name, e.is_dir)), hidden)));
                if t.elapsed() > Duration::from_secs(2) {
                    return;
                }
            }
        });
    }

    pub(super) fn hall_meter(&mut self) {
        let m = &mut self.hall.meter;
        let now = Instant::now();
        let secs = m.last.map_or(f64::MAX, |t| now.duration_since(t).as_secs_f64());
        if secs < 1.0 {
            return;
        }
        let (mut up, mut down) = (0, 0);
        let mut seen = HashMap::new();
        for t in &self.queue.items {
            let n = t.moved();
            // A transfer that wasn't there a second ago started at zero.
            let more = n.saturating_sub(m.moved.get(&t.id).copied().unwrap_or(if m.last.is_some() { 0 } else { n }));
            if to_server(&t.job) {
                up += more;
            } else {
                down += more;
            }
            seen.insert(t.id, n);
        }
        m.moved = seen;
        if m.last.is_some() {
            // Not drawn for a while (minimized): the average for that time.
            for _ in 0..(secs.round() as usize).clamp(1, SECONDS) {
                m.seconds.push_back((up as f64 / secs, down as f64 / secs));
            }
            while m.seconds.len() > SECONDS + 1 {
                m.seconds.pop_front();
            }
        }
        m.last = Some(now);
    }

    /// How far a transfer is, from 0 to 1.
    pub(super) fn hall_part(t: &Transfer) -> f32 {
        let (done, total) = t.bytes();
        let (fd, ft) = (t.files_done.load(Ordering::Relaxed), t.files_total.load(Ordering::Relaxed));
        let part = if total > 0 { done as f32 / total as f32 } else if ft > 0 { fd as f32 / ft as f32 } else { 0.0 };
        part.clamp(0.0, 1.0)
    }

    pub(super) fn hall_state(&self, t: &Arc<Transfer>) -> Option<State> {
        let asks = self.questions.iter().any(|q| Arc::ptr_eq(&q.transfer, t));
        match t.status() {
            _ if asks => Some(State::Asking),
            Status::Running => Some(State::Moving),
            Status::Failed(_) => Some(State::Stopped),
            Status::Done => Some(State::Arrived),
            Status::Queued | Status::Cancelled => None,
        }
    }

    pub(super) fn hall_input(&mut self) -> HallInput {
        let list = self.local.entries(self.settings.show_hidden);
        let table = |names: Vec<&str>| names.into_iter().take(RACK_FITS + 1).map(file).collect::<Vec<_>>();
        let here = Place {
            name: self.local.dir.file_name().map_or_else(|| self.local.dir.display().to_string(), |n| n.to_string_lossy().into_owned()),
            folders: list.iter().filter(|e| e.is_dir).take(RACKS_MAX).map(|e| rack(&e.name, self.hall.known_here(&e.path))).collect(),
            files: table(list.iter().filter(|e| !e.is_dir).map(|e| e.name.as_str()).take(RACK_FITS + 1).collect()),
        };
        let server = match &self.session {
            Some(s) => {
                let all = self.visible_entries();
                let name = if s.cwd == "/" { s.bm.display_name() } else { file_name(&s.cwd) };
                Place {
                    name,
                    folders: all.iter().filter(|e| e.is_dir).take(RACKS_MAX).map(|e| rack(&e.name, self.hall.known_there(&s.remote, &e.path))).collect(),
                    files: table(all.iter().filter(|e| !e.is_dir).map(|e| e.name.as_str()).take(RACK_FITS + 1).collect()),
                }
            }
            // Not connected: empty racks with the names of the places to go to.
            None => Place { name: "Not connected".into(), folders: self.bookmarks.iter().take(RACKS_MAX).map(|b| rack(&b.display_name(), None)).collect(), files: vec![] },
        };
        let mut jobs = Vec::new();
        let mut failed = 0;
        for t in self.queue.items.iter().rev() {
            let Some(mut state) = self.hall_state(t) else { continue };
            if self.hall.seen.insert(t.id) && state == State::Arrived {
                state = State::Moving;
            }
            if state == State::Stopped {
                failed += 1;
                // Old trouble doesn't have to block the hall.
                if failed > 2 {
                    continue;
                }
            }
            let name = t.job.label();
            let (from, to) = self.hall_racks(&t.job);
            let note = match (state, t.status()) {
                (State::Asking, _) => "Exists already. Which one should stay?".into(),
                (_, Status::Failed(e)) => short(&first_line(&e), 60),
                _ => String::new(),
            };
            jobs.push(Load { id: t.id, kind: kind(t.job.items().first().map_or(name.as_str(), |e| e.name.as_str())), name, done: Self::hall_part(t), to_server: to_server(&t.job), state, from, to, note });
        }
        jobs.reverse();
        HallInput { here, server, jobs }
    }

    /// The racks a transfer goes from and to, if they're in the hall.
    fn hall_racks(&self, j: &Job) -> (Option<String>, Option<String>) {
        let local = |p: &Path| -> Option<String> { p.strip_prefix(&self.local.dir).ok()?.components().next().map(|c| c.as_os_str().to_string_lossy().into_owned()) };
        let cwd = self.session.as_ref().map(|s| s.cwd.clone()).unwrap_or_default();
        let remote = |p: &str| -> Option<String> { p.strip_prefix(&cwd)?.trim_start_matches('/').split('/').next().filter(|x| !x.is_empty()).map(str::to_string) };
        match j {
            Job::Download { remote: r, is_dir, local_dir, .. } => (if *is_dir { remote(r) } else { remote(&parent_path(r)) }, local(local_dir)),
            Job::Upload { local: l, remote_dir, .. } => (if l.is_dir() { local(l) } else { l.parent().and_then(local) }, remote(remote_dir)),
            Job::Copy(c) => (None, remote(&c.dest)),
            Job::Relay(c) => (None, remote(&c.dest)),
            Job::Sync(s) => (local(&s.local), remote(&s.remote)),
        }
    }
}

pub(super) fn short(s: &str, n: usize) -> String {
    if s.chars().count() > n { format!("{}…", s.chars().take(n).collect::<String>().trim_end()) } else { s.to_string() }
}

/// Room left on the disk of this folder.
#[cfg(unix)]
fn free_space(dir: &Path) -> Option<u64> {
    let v = rustix::fs::statvfs(dir).ok()?;
    Some(v.f_bavail * v.f_frsize)
}

#[cfg(windows)]
fn free_space(dir: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    let w: Vec<u16> = dir.as_os_str().encode_wide().chain([0]).collect();
    let mut n = 0u64;
    // SAFETY: a path that ends in zero, and room for one number.
    let ok = unsafe { windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(w.as_ptr(), &mut n, std::ptr::null_mut(), std::ptr::null_mut()) };
    (ok != 0).then_some(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_inside() {
        let v = ["b.txt", ".hid", "A.jpg", "dir"].map(|n| (n.to_string(), n == "dir"));
        let i = Inside::of(v.clone().into_iter(), false);
        assert_eq!((i.files, i.folders, i.names), (2, 1, vec!["A.jpg".to_string(), "b.txt".into()]));
        assert_eq!(Inside::of(v.into_iter(), true).files, 3);
        let many = Inside::of((0..500).map(|k| (format!("{k}"), false)), false);
        assert_eq!((many.files, many.names.len()), (500, RACK_FITS + 1));
    }

    #[test]
    fn room_on_the_disk() {
        assert!(free_space(&std::env::temp_dir()).is_some_and(|n| n > 0));
        assert_eq!(free_space(Path::new("/there/is/no/such/folder")), None);
    }
}
