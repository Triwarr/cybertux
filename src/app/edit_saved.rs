//! Files that were being edited when CyberTux crashed or was closed: a note beside each copy says
//! where it belongs, so the user can go on, upload it, or throw it away.

use super::edit::{copies_dir, edit_file, EditWatch};
use super::*;
use crate::remote::Version;
use crate::upload::Base;
use serde::{Deserialize, Serialize};
use std::path::Path;

/// Kept beside the folder of a copy. There's no password in it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct Note {
    /// The window it's open in.
    owner: String,
    server: Bookmark,
    path: String,
    local: PathBuf,
    /// The version on the server it was made from.
    base: Option<Version>,
    /// The date of the copy when it was the same as on the server.
    sent: Option<(u64, u32)>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Wish {
    Edit,
    Upload,
}

pub(super) struct Kept {
    note: Note,
    /// It goes on as soon as the server is connected.
    wish: Option<Wish>,
}

/// The files that were kept, and whether the user has to look at them.
#[derive(Default)]
pub(super) struct KeptFiles {
    all: Vec<Kept>,
    pub open: bool,
}

fn stamp(t: SystemTime) -> (u64, u32) {
    let d = t.duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default();
    (d.as_secs(), d.subsec_nanos())
}

fn note_of(local: &Path) -> Option<PathBuf> {
    let dir = local.parent()?;
    dir.starts_with(copies_dir()).then(|| dir.with_extension("json"))
}

/// The user is done with it.
pub(super) fn forget(local: &Path) {
    if let Some(n) = note_of(local) {
        let _ = std::fs::remove_file(n);
    }
}

fn write(n: &Note) {
    if let (Some(p), Ok(s)) = (note_of(&n.local), serde_json::to_string_pretty(n)) {
        if let Err(e) = store::write_atomic(p, &s) {
            dbg_log(&format!("the note about an edited file: {e:#}"));
        }
    }
}

/// What other windows left behind.
fn take(dir: &Path, alive: &dyn Fn(&str) -> bool) -> Vec<Note> {
    let mut out = Vec::new();
    for f in std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "json")) {
        let Some(mut n) = std::fs::read(&f).ok().and_then(|b| serde_json::from_slice::<Note>(&b).ok()) else { continue };
        if alive(&n.owner) {
            continue;
        }
        // Another window may be doing the same: only one of them can rename it.
        let mine = f.with_extension("taken");
        if std::fs::rename(&f, &mine).is_err() {
            continue;
        }
        if n.local.is_file() && n.local.parent().map(|d| d.with_extension("json")).as_ref() == Some(&f) {
            n.owner = crate::resume::me().to_string();
            write(&n);
            out.push(n);
        }
        let _ = std::fs::remove_file(&mine);
    }
    out
}

impl Note {
    /// The copy has changes that aren't on the server.
    fn changed(&self) -> bool {
        std::fs::metadata(&self.local).and_then(|m| m.modified()).ok().map(stamp) != self.sent
    }
}

impl CyberTuxApp {
    /// Write down that this file is being edited.
    pub(super) fn note_edit(&mut self, w: &EditWatch) {
        let Some(server) = self.servers.iter().find(|(r, _)| r.upgrade().is_some_and(|r| Arc::ptr_eq(&r, &w.remote))).map(|(_, b)| b.clone()) else { return };
        write(&Note { owner: crate::resume::me().to_string(), server, path: w.remote_path.clone(), local: w.local.clone(), base: w.base.get(), sent: w.mtime.map(stamp) });
    }

    /// It's another version now.
    pub(super) fn renote_edit(&mut self, local: &Path) {
        if let Some(i) = self.edits.iter().position(|w| w.local == local) {
            let w = self.edits.remove(i);
            self.note_edit(&w);
            self.edits.insert(i, w);
        }
    }

    pub(super) fn find_kept(&mut self) {
        self.kept.all = take(&copies_dir(), &|o| crate::resume::alive(o)).into_iter().map(|note| Kept { note, wish: None }).collect();
        self.kept.open = !self.kept.all.is_empty();
    }

    pub(super) fn kept_dialog(&mut self, ctx: &egui::Context) {
        let press = self.press(Dlg::Kept);
        if !self.kept.open {
            return;
        }
        let mut wish: Vec<(usize, Option<Wish>)> = Vec::new();
        let mut close = press.esc;
        let waiting: Vec<usize> = (0..self.kept.all.len()).filter(|i| self.kept.all[*i].wish.is_none()).collect();
        modal(Id::unique("kept")).show(ctx, |ui| {
            ui.set_width(520.0);
            ui.heading("You were editing these files");
            ui.label("CyberTux was closed before it was done with them. The copies are still on this computer.");
            ui.add_space(6.0);
            egui::ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
                for i in &waiting {
                    let n = &self.kept.all[*i].note;
                    egui::Frame::new().fill(toolbar_bg()).corner_radius(6).inner_margin(10.0).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.add(egui::Label::new(RichText::new(file_name(&n.path)).strong()).truncate());
                        ui.add(egui::Label::new(RichText::new(format!("{}: {}", n.server.display_name(), parent_path(&n.path))).small().color(muted())).truncate());
                        if n.changed() {
                            ui.label(RichText::new("It has changes that aren't on the server.").small().color(error()));
                        } else {
                            ui.label(RichText::new("Everything in it is on the server.").small().color(muted()));
                        }
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            if ui.button("Resume Editing").on_hover_text("Connects to the server and opens it again").clicked() {
                                wish.push((*i, Some(Wish::Edit)));
                            }
                            if n.changed() && ui.button("Upload").on_hover_text("Connects to the server and uploads your changes. If someone else changed the file, CyberTux asks first.").clicked() {
                                wish.push((*i, Some(Wish::Upload)));
                            }
                            if ui.button("Discard").on_hover_text("Deletes the copy on this computer").clicked() {
                                wish.push((*i, None));
                            }
                        });
                    });
                    ui.add_space(4.0);
                }
            });
            ui.separator();
            close |= super::dialogs::buttons(ui, "Later", None, &[]).is_some();
        });
        if close {
            // They're offered again the next time.
            self.kept.open = false;
        }
        let Some((i, w)) = wish.pop() else { return };
        match w {
            None => {
                let k = self.kept.all.remove(i);
                forget(&k.note.local);
                if let Some(d) = k.note.local.parent() {
                    let _ = std::fs::remove_dir_all(d);
                }
            }
            Some(w) => {
                self.kept.all[i].wish = Some(w);
                let server = self.kept.all[i].note.server.clone();
                let here: Vec<(SharedRemote, Bookmark)> = self.sessions().map(|s| (s.remote.clone(), s.bm.clone())).collect();
                match here.into_iter().find(|(_, b)| unfinished_ui::same_place(b, &server)) {
                    Some((r, b)) => self.go_on_editing(&r, &b),
                    None => self.connect_to(server, None),
                }
            }
        }
        self.kept.open &= self.kept.all.iter().any(|k| k.wish.is_none());
    }

    /// A server is connected: go on with the files that were waiting for it.
    pub(super) fn go_on_editing(&mut self, remote: &SharedRemote, bm: &Bookmark) {
        let (go, stay): (Vec<Kept>, Vec<Kept>) = std::mem::take(&mut self.kept.all).into_iter().partition(|k| k.wish.is_some() && unfinished_ui::same_place(&k.note.server, bm));
        self.kept.all = stay;
        for Kept { note: n, wish } in go {
            let sent = n.sent.map(|(s, ns)| SystemTime::UNIX_EPOCH + Duration::new(s, ns));
            if let Some(d) = n.local.parent() {
                self.edit_copies.push(d.to_path_buf());
            }
            if wish == Some(Wish::Edit) {
                let (p, editor, send) = (n.local.clone(), self.settings.editor.trim().to_string(), self.send());
                std::thread::spawn(move || edit_file(&p, &editor).map_err(|e| send(Event::Tell(e, true))));
            }
            // What was changed since is noticed at the next look, and uploaded.
            let w = EditWatch { local: n.local, remote_path: n.path, remote: remote.clone(), mtime: sent, upload: None, base: Base::new(n.base), conflict: None, quick: wish == Some(Wish::Upload) };
            self.note_edit(&w);
            self.edits.push(w);
        }
    }

    /// The server couldn't be connected.
    pub(super) fn kept_wait(&mut self, bm: &Bookmark) {
        for k in self.kept.all.iter_mut().filter(|k| k.wish.is_some() && unfinished_ui::same_place(&k.note.server, bm)) {
            k.wish = None;
            self.kept.open = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_of_other_windows() {
        let dir = copies_dir();
        let copy = dir.join(format!("test-{}", std::process::id()));
        std::fs::create_dir_all(&copy).unwrap();
        let local = copy.join("a.txt");
        std::fs::write(&local, "mine").unwrap();
        let m = std::fs::metadata(&local).unwrap().modified().unwrap();
        let owner = format!("gone-{}", std::process::id());
        let n = Note { owner: owner.clone(), server: Bookmark { host: "h".into(), ..Default::default() }, path: "/www/a.txt".into(), local: local.clone(), base: Some(Version { size: Some(4), ..Default::default() }), sent: Some(stamp(m)) };
        write(&n);
        // That window is still there.
        assert!(!take(&dir, &|_| true).iter().any(|n| n.local == local));
        let got = take(&dir, &|o| o != owner);
        assert_eq!((got.len(), got[0].path.as_str(), got[0].base.as_ref().and_then(|b| b.size), got[0].changed()), (1, "/www/a.txt", Some(4), false));
        // It's ours now, and it was changed.
        std::fs::File::options().write(true).open(&local).unwrap().set_modified(m + Duration::from_secs(5)).unwrap();
        assert!(got[0].changed());
        assert!(!take(&dir, &|o| o == crate::resume::me()).iter().any(|n| n.local == local));
        forget(&local);
        assert!(!copy.with_extension("json").exists() && local.exists());
        std::fs::remove_dir_all(&copy).unwrap();
    }
}
