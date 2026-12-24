//! The lists on the glass: the same files, menus and shortcuts as in the classic layout, in
//! narrow rows with the progress of what's being transferred.

use super::feed::{kind, to_server};
use super::scene::State;
use super::view::{kind_col, state_col};
use super::*;
use std::hash::Hash;

/// How high a row is.
const HIGH: f32 = 29.0;

/// What's going on with files (name, how, how far) and in folders.
#[derive(Default)]
struct Going {
    files: HashMap<String, (State, f32)>,
    folders: HashMap<String, State>,
}

struct Line<'a> {
    name: &'a str,
    dir: bool,
    note: String,
    job: Option<(State, f32)>,
    selected: bool,
    /// This list has the keyboard.
    strong: bool,
    /// What's being dragged would go in here.
    target: bool,
    cut: bool,
    /// It belongs to the part of a graph that was clicked.
    lit: bool,
}

fn line(ui: &mut egui::Ui, l: &Line) -> egui::Response {
    let (b, resp) = ui.allocate_exact_size(vec2(ui.available_width(), HIGH), Sense::click_and_drag());
    if !ui.is_rect_visible(b) {
        return resp;
    }
    let p = ui.painter();
    if l.target {
        p.rect(b, 7.0, accent().gamma_multiply(0.25), Stroke::new(1.5, accent()), egui::StrokeKind::Inside);
    } else if l.selected {
        p.rect_filled(b, 7.0, if l.strong { select_bg() } else { accent().gamma_multiply(0.13) });
    } else if resp.hovered() {
        p.rect_filled(b, 7.0, accent().gamma_multiply(0.09));
    }
    if l.lit {
        p.rect(b, 7.0, accent().gamma_multiply(0.16), Stroke::new(1.0, accent().gamma_multiply(0.7)), egui::StrokeKind::Inside);
    }
    let bad = l.job.filter(|j| j.0 != State::Moving);
    if let Some((s, _)) = bad {
        p.rect_filled(b, 7.0, state_col(s).gamma_multiply(0.14));
    }
    let faint = |c: Color32| if l.cut { c.gamma_multiply(0.45) } else { c };
    let (x0, x1, y) = (b.left() + 9.0, b.right() - 9.0, b.center().y);
    if l.dir {
        let c = faint(accent().gamma_multiply(0.85));
        p.rect_filled(Rect::from_min_size(pos2(x0, y - 6.0), vec2(7.0, 4.0)), 1.5, c);
        p.rect_filled(Rect::from_min_size(pos2(x0, y - 4.0), vec2(15.0, 10.5)), 2.0, c);
    } else {
        // The box in which it stands in the hall.
        let r = Rect::from_min_size(pos2(x0 + 1.0, y - 6.0), vec2(13.0, 12.0));
        p.rect(r, 2.5, faint(kind_col(kind(l.name))), Stroke::new(1.0, Color32::from_white_alpha(46)), egui::StrokeKind::Inside);
        p.hline(r.x_range(), y - 2.0, Stroke::new(1.2, Color32::from_black_alpha(120)));
    }
    let (note, c) = match l.job {
        Some((State::Moving, n)) if !l.dir => (percent(n), accent()),
        Some((State::Stopped, n)) if !l.dir => (stopped_at(n), state_col(State::Stopped)),
        Some((State::Asking, _)) if !l.dir => ("waits for you".into(), state_col(State::Asking)),
        _ => (l.note.clone(), muted()),
    };
    let g = p.layout_no_wrap(note, plain(12.5), faint(c));
    let left = x1 - g.size().x;
    p.galley(pos2(left, y - g.size().y / 2.0), g, c);
    let up = if l.job.is_some() && !l.dir { 2.0 } else { 0.0 };
    let w = cut_text(p, x0 + 24.0, y - up, left - x0 - 36.0, l.name, plain(14.0), faint(text()));
    match l.job {
        Some((s, _)) if l.dir => {
            p.circle_filled(pos2(x0 + 24.0 + w + 9.0, y), 3.2, state_col(s));
        }
        Some((s, n)) => {
            let t = Rect::from_min_max(pos2(x0 + 24.0, b.bottom() - 5.0), pos2(x1, b.bottom() - 3.0));
            p.rect_filled(t, 1.0, Color32::from_white_alpha(24));
            p.rect_filled(t.with_max_x(t.left() + t.width() * n), 1.0, state_col(s));
        }
        None => {}
    }
    resp
}

/// Where a transfer stopped. Everything can have been sent and still be refused.
pub(super) fn stopped_at(n: f32) -> String {
    if n >= 0.99 { "stopped at the end".into() } else { format!("stopped at {}", percent(n)) }
}

/// Never 100 % before everything is there.
pub(super) fn percent(n: f32) -> String {
    format!("{} %", if n >= 1.0 { 100 } else { ((n * 100.0).round() as u32).min(99) })
}

/// Text in the middle of a line, cut off with "…". Gives its width.
pub(super) fn cut_text(p: &egui::Painter, x: f32, y: f32, room: f32, s: &str, font: FontId, c: Color32) -> f32 {
    let mut job = egui::text::LayoutJob::simple_singleline(s.to_string(), font, c);
    job.wrap = egui::text::TextWrapping::truncate_at_width(room.max(10.0));
    let g = p.layout_job(job);
    let size = g.size();
    p.galley(pos2(x, y - size.y / 2.0), g, c);
    size.x
}

/// What's selected after a click on row `i`, and where selecting several started.
fn choose<K: Clone + Eq + Hash>(old: &HashSet<K>, anchor: Option<usize>, i: usize, keys: &[K], mods: egui::Modifiers) -> (HashSet<K>, usize) {
    if mods.command {
        let mut s = old.clone();
        if !s.remove(&keys[i]) {
            s.insert(keys[i].clone());
        }
        (s, i)
    } else {
        let from = anchor.filter(|a| mods.shift && *a < keys.len()).unwrap_or(i);
        (keys[from.min(i)..=from.max(i)].iter().cloned().collect(), from)
    }
}

/// Rows with a scroll bar. Gives how far it's scrolled.
fn scroll(ui: &mut egui::Ui, id: &str, n: usize, reveal: Option<usize>, was: f32, mut row: impl FnMut(&mut egui::Ui, usize)) -> f32 {
    ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
    let h = ui.available_height();
    let mut area = egui::ScrollArea::vertical().id_salt(id).auto_shrink([false, false]);
    if let Some(k) = reveal {
        let top = k as f32 * HIGH;
        if top < was || top + HIGH > was + h {
            area = area.vertical_scroll_offset((top - h / 2.0).max(0.0));
        }
    }
    area.show_rows(ui, HIGH, n, |ui, range| range.for_each(|i| row(ui, i))).state.clamped_offset().y
}

fn files(n: usize) -> String {
    plural(n, "file")
}

impl CyberTuxApp {
    fn hall_going(&self, side: Side) -> Going {
        let mut g = Going::default();
        for t in self.queue.items.iter() {
            let Some(state) = self.hall_state(t).filter(|s| *s != State::Arrived) else { continue };
            let part = Self::hall_part(t);
            // On the side it comes from, and on the side it goes to.
            let names: Vec<(PathBuf, bool)> = match (&t.job, side) {
                (Job::Upload { local, .. }, Side::Here) => vec![(local.clone(), local.is_dir())],
                (Job::Upload { local, remote_dir, exact, .. }, Side::Server) => vec![(exact.clone().unwrap_or_else(|| join_path(remote_dir, &crate::files::name_of(local))).into(), local.is_dir())],
                (Job::Download { remote, is_dir, .. }, Side::Server) => vec![(remote.into(), *is_dir)],
                (Job::Download { remote, is_dir, local_dir, exact, .. }, Side::Here) => vec![(exact.clone().unwrap_or_else(|| local_dir.join(local_name(&file_name(remote)))), *is_dir)],
                (Job::Sync(s), Side::Here) => vec![(s.local.clone(), true)],
                (Job::Sync(s), Side::Server) => vec![(s.remote.clone().into(), true)],
                (j, Side::Server) if to_server(j) => j.items().iter().map(|e| (join_path(&j.remote_dir(), &e.name).into(), e.is_dir)).collect(),
                _ => vec![],
            };
            let base = match (side, &self.session) {
                (Side::Here, _) => self.local.dir.clone(),
                (_, Some(s)) if Arc::ptr_eq(&s.remote, &t.remote) => PathBuf::from(&s.cwd),
                _ => continue,
            };
            for (path, dir) in names {
                let Ok(rest) = path.strip_prefix(&base) else { continue };
                let mut parts = rest.components();
                let Some(first) = parts.next().map(|c| c.as_os_str().to_string_lossy().into_owned()) else { continue };
                if dir || parts.next().is_some() {
                    g.folders.insert(first, state);
                } else {
                    g.files.insert(first, (state, part));
                }
            }
        }
        g
    }

    pub(super) fn hall_local_list(&mut self, ui: &mut egui::Ui, acts: &mut Vec<Action>) {
        let entries = self.local.entries(self.settings.show_hidden);
        let keys: Vec<PathBuf> = entries.iter().map(|e| e.path.clone()).collect();
        let going = self.hall_going(Side::Here);
        let selected = self.local.selected.clone();
        let anchor = self.local.anchor.as_ref().and_then(|a| keys.iter().position(|k| k == a));
        let hover = self.local.hover.clone();
        let (mods, area) = (ui.input(|i| i.modifiers), ui.max_rect());
        let to = self.upload_dir();
        // The items the menu of a row is about.
        let mut picked = self.picked.local.clone();
        let with_row = |i: usize| -> Vec<PathBuf> { if selected.contains(&keys[i]) { keys.iter().filter(|k| selected.contains(*k)).cloned().collect() } else { vec![keys[i].clone()] } };
        let (mut now, mut clicked, mut drag, mut touched, mut targets) = (None, None, None, false, Vec::new());
        let reveal = self.local.reveal.take().filter(|r| *r < keys.len());
        let off = scroll(ui, "hall here", entries.len(), reveal, self.hall.scrolled[0], |ui, i| {
            let e = &entries[i];
            let job = if e.is_dir { going.folders.get(&e.name).map(|s| (*s, 0.0)) } else { going.files.get(&e.name).copied() };
            let note = if e.is_dir { self.hall.known_here(&e.path).map(|n| files(n.files)).unwrap_or_default() } else { fmt_size(e.size) };
            let is = selected.contains(&e.path);
            let resp = line(ui, &Line { name: &e.name, dir: e.is_dir, note, job, selected: is, strong: self.local_active, target: e.is_dir && hover.as_ref() == Some(&e.path), cut: false, lit: self.hall.lit.contains(&e.name) });
            if e.is_dir {
                targets.push((resp.rect.intersect(area), e.path.clone()));
            }
            touched |= resp.clicked() || resp.secondary_clicked() || resp.drag_started();
            if resp.drag_started_by(egui::PointerButton::Primary) {
                if !is {
                    now = Some((HashSet::from([e.path.clone()]), i));
                }
                drag = Some(with_row(i));
            }
            if resp.secondary_clicked() {
                picked = Arc::new(with_row(i));
                clicked = Some(i);
                if !is {
                    now = Some((HashSet::from([e.path.clone()]), i));
                }
            } else if resp.clicked() {
                clicked = Some(i);
                now = Some(choose(&selected, anchor, i, &keys, mods));
            }
            if resp.double_clicked() {
                acts.push(match (&to, e.is_dir) {
                    (_, true) => Action::LocalGo(e.path.clone()),
                    (Some(d), false) => Action::UploadFiles(vec![e.path.clone()], d.clone()),
                    (None, false) => Action::LocalOpen(e.path.clone()),
                });
            }
            resp.context_menu(|ui| self.local_menu(ui, acts, &picked));
        });
        self.hall.scrolled[0] = off;
        let used = entries.len() as f32 * HIGH - off;
        let rest = Rect::from_min_max(pos2(area.left(), (area.top() + used).min(area.bottom())), area.max);
        let mut clear = false;
        if rest.height() > 4.0 {
            let r = ui.interact(rest, ui.scope_id().with("rest here"), Sense::click());
            clear = r.clicked();
            touched |= r.clicked() || r.secondary_clicked();
            r.context_menu(|ui| self.local_menu(ui, acts, &[]));
        }
        if entries.is_empty() {
            let say = if self.local.going.is_some() { "Opening…" } else { "Empty folder" };
            ui.painter().text(area.center(), egui::Align2::CENTER_CENTER, say, plain(13.5), muted());
        }
        self.picked.local = picked;
        self.local_active |= touched;
        let l = &mut self.local;
        l.targets = targets;
        if clear {
            (l.selected, l.anchor) = (Arc::default(), None);
        }
        if let Some((s, a)) = now {
            (l.selected, l.anchor) = (Arc::new(s), keys.get(a).cloned());
            l.cursor = clicked.and_then(|k| keys.get(k).cloned()).or_else(|| l.anchor.clone());
        }
        if drag.is_some() {
            l.drag = drag;
        }
    }

    pub(super) fn hall_server_list(&mut self, ui: &mut egui::Ui, acts: &mut Vec<Action>) {
        let reveal = self.reveal.take();
        self.page = ((ui.available_height() / HIGH) as usize).saturating_sub(2);
        let entries = self.visible_entries();
        let area = ui.max_rect();
        self.remote_rect = area;
        let Some(sess) = &self.session else { return };
        let keys: Vec<String> = entries.iter().map(|e| e.path.clone()).collect();
        let going = self.hall_going(Side::Server);
        let selected = sess.selected.clone();
        let anchor = sess.anchor.as_ref().and_then(|a| keys.iter().position(|k| k == a));
        let results = sess.search.is_some();
        let hover = match &self.drop_at {
            Some(DropAt::Remote(p)) => Some(p.clone()),
            _ => self.move_hover.clone(),
        };
        let cut: HashSet<String> = match self.clip_items() {
            Some((v, true)) => v.iter().map(|e| e.path.clone()).collect(),
            _ => HashSet::new(),
        };
        let mods = ui.input(|i| i.modifiers);
        let mut picked = self.picked.remote.clone();
        let with_row = |e: &RemoteEntry| -> Arc<Vec<RemoteEntry>> { if selected.contains(&e.path) { self.selected_entries() } else { Arc::new(vec![e.clone()]) } };
        let (mut now, mut clicked, mut drag, mut touched, mut targets) = (None, None, None, false, Vec::new());
        let at = reveal.filter(|_| !keys.is_empty()).and_then(|r| Some(r).filter(|r| *r < keys.len()).or_else(|| keys.iter().position(|k| selected.contains(k))));
        let off = scroll(ui, "hall there", entries.len(), at, self.hall.scrolled[1], |ui, i| {
            let e = &entries[i];
            let job = if results { None } else if e.is_dir { going.folders.get(&e.name).map(|s| (*s, 0.0)) } else { going.files.get(&e.name).copied() };
            let note = match (e.is_dir, e.size) {
                (true, _) => self.hall.known_there(&sess.remote, &e.path).map(|n| files(n.files)).unwrap_or_default(),
                (_, Some(n)) => fmt_size(n),
                _ => String::new(),
            };
            let is = selected.contains(&e.path);
            let resp = line(ui, &Line { name: &e.name, dir: e.is_dir, note, job, selected: is, strong: !self.local_active, target: e.is_dir && hover.as_deref() == Some(e.path.as_str()), cut: cut.contains(&e.path), lit: self.hall.lit.contains(&e.name) });
            if e.is_dir {
                targets.push((resp.rect.intersect(area), e.path.clone()));
            }
            touched |= resp.clicked() || resp.secondary_clicked() || resp.drag_started();
            if resp.drag_started_by(egui::PointerButton::Primary) {
                if !is {
                    now = Some((HashSet::from([e.path.clone()]), i));
                }
                drag = Some(with_row(e));
            }
            if resp.secondary_clicked() {
                picked = with_row(e);
                clicked = Some(i);
                if !is {
                    now = Some((HashSet::from([e.path.clone()]), i));
                }
            } else if resp.clicked() {
                clicked = Some(i);
                now = Some(choose(&selected, anchor, i, &keys, mods));
            }
            if resp.double_clicked() {
                acts.push(Action::Open(e.clone()));
            }
            let resp = if results { resp.on_hover_text(parent_path(&e.path)) } else { resp };
            resp.context_menu(|ui| {
                if let [one] = &picked[..] {
                    if one.is_dir && ui.button("Open").clicked() {
                        acts.push(Action::Open(one.clone()));
                    }
                    if results && ui.button("Show in Folder").clicked() {
                        acts.push(Action::ShowInFolder(one.clone()));
                    }
                    if one.is_dir || results {
                        ui.separator();
                    }
                }
                self.entry_menu(ui, acts, &picked);
            });
        });
        self.hall.scrolled[1] = off;
        let used = entries.len() as f32 * HIGH - off;
        let rest = Rect::from_min_max(pos2(area.left(), (area.top() + used).min(area.bottom())), area.max);
        let mut clear = false;
        if rest.height() > 4.0 {
            let r = ui.interact(rest, ui.scope_id().with("rest there"), Sense::click());
            clear = r.clicked();
            touched |= r.clicked() || r.secondary_clicked();
            let (paste, cwd) = (self.paste_label("Paste".into()), sess.cwd.clone());
            r.context_menu(|ui| {
                if ui.add(egui::Button::new(paste).shortcut_text(keys_text("Ctrl+V"))).clicked() {
                    acts.push(Action::Paste(cwd.clone()));
                }
                ui.separator();
                let all = [("New Folder…", Action::NewFolder), ("New File…", Action::NewFile), ("Upload…", Action::Upload { folder: false }), ("Upload Folder…", Action::Upload { folder: true }), ("Synchronize…", Action::Synchronize(None)), ("Refresh", Action::Refresh)];
                for (label, a) in all {
                    if ui.button(label).clicked() {
                        acts.push(a);
                    }
                }
            });
        }
        if entries.is_empty() {
            self.empty_message(ui);
        }
        self.picked.remote = picked;
        self.drop_targets = targets;
        if touched {
            self.local_active = false;
        }
        let Some(s) = &mut self.session else { return };
        if clear {
            (s.selected, s.anchor) = (Arc::default(), None);
        }
        if let Some((sel, a)) = now {
            (s.selected, s.anchor) = (Arc::new(sel), keys.get(a).cloned());
            s.cursor = clicked.and_then(|k| keys.get(k).cloned()).or_else(|| s.anchor.clone());
        }
        if let Some(items) = drag {
            self.drag_items = Some(Dragged { items, remote: s.remote.clone(), from: s.bm.display_name() });
        }
    }
}

use super::keys as keys_text;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selecting() {
        let keys = ["a", "b", "c", "d"];
        let (none, shift, ctrl) = (egui::Modifiers::NONE, egui::Modifiers::SHIFT, egui::Modifiers::COMMAND);
        let old = HashSet::from(["a"]);
        assert_eq!(choose(&old, Some(0), 2, &keys, none), (HashSet::from(["c"]), 2));
        assert_eq!(choose(&old, Some(0), 2, &keys, shift), (HashSet::from(["a", "b", "c"]), 0));
        assert_eq!(choose(&old, Some(3), 1, &keys, shift), (HashSet::from(["b", "c", "d"]), 3));
        assert_eq!(choose(&old, Some(0), 1, &keys, ctrl), (HashSet::from(["a", "b"]), 1));
        assert_eq!(choose(&old, Some(0), 0, &keys, ctrl), (HashSet::new(), 0));
        // The list got shorter since.
        assert_eq!(choose(&old, Some(9), 1, &keys, shift), (HashSet::from(["b"]), 1));
    }

    #[test]
    fn hundred_percent_is_everything() {
        assert_eq!((percent(0.999), percent(1.0), percent(0.0)), ("99 %".to_string(), "100 %".to_string(), "0 %".to_string()));
    }
}
