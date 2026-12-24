//! Dragging items out of the window, to the desktop or another program.

use super::*;
use crate::dragout::{Drag, Offer, Outcome};
use std::sync::Mutex;

/// What's being dragged out: items on a server, or nothing special for files that are here.
#[derive(Clone)]
struct Load {
    remote: Option<(SharedRemote, Vec<RemoteEntry>)>,
}

pub(super) struct Out {
    drag: Drag,
}

/// Files for a program that wants them finished.
struct Wanted {
    to: std::sync::mpsc::Sender<bool>,
    left: usize,
    files: Vec<PathBuf>,
}

pub(super) fn dragged_dir() -> PathBuf {
    store::cache_dir().join("dragged")
}

impl CyberTuxApp {
    /// What's in the hand now, whichever layout it is.
    fn dragged_load(&self) -> Option<(Load, Offer)> {
        let offer = |v: &[RemoteEntry]| Offer { names: v.iter().map(|e| (e.name.clone(), e.is_dir)).collect(), local: vec![], staging: dragged_dir().join(Uuid::new_v4().to_string()) };
        let here = |v: Vec<PathBuf>| {
            let names = v.iter().map(|p| (crate::files::name_of(p), p.is_dir())).collect();
            (Load { remote: None }, Offer { names, local: v, staging: PathBuf::new() })
        };
        if let Some(d) = &self.drag_items {
            return Some((Load { remote: Some((d.remote.clone(), d.items.to_vec())) }, offer(&d.items)));
        }
        if let Some(v) = &self.local.drag {
            return Some(here(v.clone()));
        }
        if self.settings.ocean() {
            let (remote, items, local) = self.future_carried()?;
            return Some(match remote {
                Some(r) => {
                    let o = offer(&items);
                    (Load { remote: Some((r, items)) }, o)
                }
                None => here(local),
            });
        }
        None
    }

    /// While something is dragged: when the pointer leaves the window, other programs can
    /// take it.
    pub(super) fn drag_outside(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        if self.out.as_ref().is_some_and(|o| o.drag.over()) {
            self.out = None;
            return;
        }
        let down = ctx.input(|i| i.pointer.primary_down());
        let load = self.dragged_load();
        if let Some(o) = &self.out {
            if load.is_none() && down {
                // Given up with Esc.
                o.drag.cancel();
            }
            ctx.request_repaint_after(Duration::from_millis(30));
            match o.drag.outside() {
                Some(true) => ctx.set_cursor_icon(egui::CursorIcon::Copy),
                Some(false) => ctx.set_cursor_icon(egui::CursorIcon::NoDrop),
                None => {}
            }
            return;
        }
        let Some((load, offer)) = load.filter(|_| down) else { return };
        // Not every system tells where the pointer is once it has left.
        let at = ctx.pointer_latest_pos().or_else(|| crate::dnd::pointer_pos(frame).map(|(x, y)| egui::pos2(x, y) / ctx.pixels_per_point()));
        if !at.is_some_and(|p| !ctx.content_rect().expand(1.0).contains(p)) || offer.names.is_empty() {
            return;
        }
        let send = self.send();
        let staging = offer.staging.clone();
        let tell = Arc::new(move |o: Outcome| {
            // Files that are here are handed over directly.
            if let Some((remote, items)) = load.remote.clone() {
                send(Event::TakenOut(remote, items, staging.clone(), o));
            }
        });
        self.out = start(frame, offer, tell).map(|drag| Out { drag });
    }

    pub(super) fn taken_out(&mut self, remote: SharedRemote, items: Vec<RemoteEntry>, dir: PathBuf, o: Outcome) {
        match o {
            Outcome::Folder(dir) => {
                self.say(format!("Downloading to {}", dir.display()));
                self.download_from(remote, items, dir);
            }
            Outcome::Fetch(to) => {
                if std::fs::create_dir_all(&dir).is_err() {
                    return;
                }
                self.say(format!("Getting {} for the other program…", plural(items.len(), "item")));
                let wanted = Arc::new(Mutex::new(Wanted { to, left: items.len(), files: items.iter().map(|e| dir.join(local_name(&e.name))).collect() }));
                for e in items {
                    let file = dir.join(local_name(&e.name));
                    let w = wanted.clone();
                    let done: Box<dyn FnOnce() + Send> = Box::new(move || {
                        let mut w = w.lock().unwrap();
                        w.left -= 1;
                        if w.left == 0 {
                            // Nothing half: the other program would copy what isn't there.
                            let _ = w.to.send(w.files.iter().all(|f| f.exists()));
                        }
                    });
                    let job = Job::Download { remote: e.path.clone(), is_dir: e.is_dir, local_dir: dir.clone(), exact: (!e.is_dir).then_some(file), known: Some(e), numbered: false };
                    let req = self.request(remote.clone(), job);
                    self.queue.push(&self.rt, Request { on_done: Some(done), overwrite: OverwriteMode::Overwrite, ..req });
                }
            }
        }
    }
}

#[cfg(target_os = "linux")]
fn start(frame: &eframe::Frame, offer: Offer, tell: crate::dragout::Tell) -> Option<Drag> {
    Some(Drag::start(crate::dnd::window(frame)?, offer, tell))
}

#[cfg(not(target_os = "linux"))]
fn start(frame: &eframe::Frame, offer: Offer, tell: crate::dragout::Tell) -> Option<Drag> {
    Drag::start(frame, offer, tell)
}
