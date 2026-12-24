//! Transfers from last time, that can be continued.

use super::*;
use crate::unfinished::{self, Saved, What};

/// A transfer from last time.
pub(super) struct Leftover {
    saved: Saved,
    /// It goes on as soon as the server is connected.
    wanted: bool,
}

impl Leftover {
    /// It goes on by itself, as soon as its server is connected.
    pub fn waits(&self) -> bool {
        self.wanted
    }

    pub fn id(&self) -> Uuid {
        self.saved.id
    }
}

/// The same account on the same server.
pub(super) fn same_place(a: &Bookmark, b: &Bookmark) -> bool {
    a.protocol == b.protocol && a.host.trim().eq_ignore_ascii_case(b.host.trim()) && a.port == b.port && a.username.trim() == b.username.trim() && a.root == b.root
}

impl CyberTuxApp {
    pub(super) fn find_leftovers(&mut self) {
        self.leftovers = unfinished::take().into_iter().map(|saved| Leftover { saved, wanted: false }).collect();
        if !self.leftovers.is_empty() {
            let n = self.leftovers.len();
            self.status = format!("{} not finished last time. Open Transfers to go on with {}.", if n == 1 { "1 transfer was".into() } else { format!("{n} transfers were") }, if n == 1 { "it" } else { "them" });
            self.note_unfinished(true);
        }
    }

    /// Write down what isn't finished, for the next time.
    pub(super) fn note_unfinished(&mut self, now: bool) {
        let state = |t: &Transfer| (t.id, t.done().len(), t.is_active(), matches!(t.status(), Status::Failed(_)));
        let what: Vec<_> = self.queue.items.iter().filter(|t| t.status() != Status::Done).map(|t| state(t)).collect();
        let what = (what, self.leftovers.len());
        // New transfers at once; how far a folder with many files is doesn't matter that much.
        let same_ones = what.1 == self.noted.1.1 && what.0.iter().map(|t| (t.0, t.2, t.3)).eq(self.noted.1.0.iter().map(|t| (t.0, t.2, t.3)));
        if what == self.noted.1 || !now && same_ones && self.noted.0.elapsed() < Duration::from_secs(5) {
            return;
        }
        self.noted.0 = Instant::now();
        self.servers.retain(|(r, _)| r.strong_count() > 0);
        let server = |r: &SharedRemote| self.servers.iter().find(|(w, _)| w.upgrade().is_some_and(|x| Arc::ptr_eq(&x, r))).map(|(_, b)| b);
        // Files that are being edited are kept by themselves (see `edit`), and a download that's only for looking at the file isn't of use later.
        let passing = |t: &Transfer| matches!(&t.job, Job::Download { local_dir, .. } if self.edit_copies.contains(local_dir));
        let mut all: Vec<Saved> = self.leftovers.iter().map(|l| l.saved.clone()).collect();
        all.extend(self.queue.items.iter().filter(|t| !passing(t) && t.base.is_none()).filter_map(|t| Saved::of(t, server(&t.remote)?)));
        unfinished::save(&all);
        self.noted.1 = what;
    }

    /// Go on with these: at once if the server is connected, else after connecting.
    pub(super) fn resume_leftovers(&mut self, ids: &[Uuid]) {
        for l in self.leftovers.iter_mut().filter(|l| ids.contains(&l.saved.id)) {
            l.wanted = true;
        }
        let here: Vec<(SharedRemote, Bookmark)> = self.sessions().map(|s| (s.remote.clone(), s.bm.clone())).collect();
        for (r, bm) in here {
            self.go_on_with(&r, &bm);
        }
        let mut asked: Vec<Bookmark> = Vec::new();
        for l in self.leftovers.iter().filter(|l| l.wanted) {
            if !asked.iter().any(|b| same_place(b, &l.saved.server)) {
                asked.push(l.saved.server.clone());
            }
        }
        for bm in asked {
            self.connect_to(bm, None);
        }
    }

    /// A server is connected: continue what was waiting for it.
    pub(super) fn go_on_with(&mut self, remote: &SharedRemote, bm: &Bookmark) {
        let (go, stay) = std::mem::take(&mut self.leftovers).into_iter().partition(|l| l.wanted && same_place(&l.saved.server, bm));
        self.leftovers = stay;
        for l in go {
            let Leftover { saved: s, .. }: Leftover = l;
            let req = self.request(remote.clone(), s.job());
            self.queue.push(&self.rt, Request { overwrite: s.overwrite, keep_dates: s.keep_dates, done: s.done, partials: s.partials, ..req });
        }
        self.note_unfinished(true);
    }

    /// Upload files as soon as this server is connected, which starts now.
    pub(super) fn send_later(&mut self, bm: Bookmark, dir: String, files: Vec<PathBuf>) {
        for local in files {
            let what = What::Upload { local, remote_dir: dir.clone(), exact: None };
            let saved = Saved { id: Uuid::new_v4(), server: bm.clone(), what, overwrite: self.settings.overwrite, keep_dates: self.settings.keep_dates, done: Default::default(), partials: Default::default() };
            self.leftovers.push(Leftover { saved, wanted: true });
        }
        self.connect_to(bm, None);
    }

    fn forget_leftover(&mut self, id: Uuid) {
        if let Some(i) = self.leftovers.iter().position(|l| l.saved.id == id) {
            let l = self.leftovers.remove(i);
            // Those on the server are cleaned up when it's connected again.
            l.saved.partials.iter().filter(|k| !crate::resume::is_upload(k)).for_each(|k| crate::download::discard(k));
        }
        self.note_unfinished(true);
    }

    pub(super) fn leftover_list(&mut self, ui: &mut egui::Ui) {
        if self.leftovers.is_empty() {
            return;
        }
        let (mut go, mut drop) = (Vec::new(), Vec::new());
        let n = self.leftovers.len();
        ui.horizontal(|ui| {
            ui.add_space(8.0);
            ui.label(RichText::new("Not finished last time").strong());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(8.0);
                if n > 1 && ui.button("Remove All").clicked() {
                    drop.extend(self.leftovers.iter().map(|l| l.saved.id));
                }
                if n > 1 && ui.button("Resume All").clicked() {
                    go.extend(self.leftovers.iter().map(|l| l.saved.id));
                }
            });
        });
        for l in &self.leftovers {
            let s = &l.saved;
            ui.horizontal(|ui| {
                ui.add_space(8.0);
                let (r, _) = ui.allocate_exact_size(Vec2::splat(20.0), Sense::hover());
                icons::paint(ui.painter(), r.shrink(1.0), if s.is_upload() { Icon::Upload } else { Icon::Download }, muted());
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.add_space(8.0);
                    if ui.button("Remove").clicked() {
                        drop.push(s.id);
                    }
                    if l.wanted {
                        ui.label(RichText::new("Connecting…").small().color(muted()));
                    } else if ui.button("Resume").clicked() {
                        go.push(s.id);
                    }
                    ui.with_layout(Layout::top_down(Align::Min), |ui| {
                        let (name, detail) = match &s.what {
                            What::Download { remote, local_dir, exact, .. } => (file_name(remote), format!("from {} to {}", s.server.display_name(), exact.as_ref().unwrap_or(local_dir).display())),
                            What::Upload { local, remote_dir, exact } => (crate::files::name_of(local), format!("to {}: {}", s.server.display_name(), exact.as_ref().unwrap_or(remote_dir))),
                        };
                        ui.add(egui::Label::new(name).truncate());
                        ui.add(egui::Label::new(RichText::new(detail).small().color(muted())).truncate());
                    });
                });
            });
        }
        ui.separator();
        for id in drop {
            self.forget_leftover(id);
        }
        if !go.is_empty() {
            self.pending_actions.push(Action::ResumeLeftovers(go));
        }
    }

    /// The server couldn't be connected: they wait for another time.
    pub(super) fn leftovers_wait(&mut self, bm: &Bookmark) {
        self.leftovers.iter_mut().filter(|l| same_place(&l.saved.server, bm)).for_each(|l| l.wanted = false);
    }
}
