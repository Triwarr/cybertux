//! The optional second pane with the files on this computer (View → Show Local Files).

use super::dialogs::{answer, buttons};
use super::*;
use std::path::Path;

#[derive(Debug, Clone, PartialEq)]
pub(super) struct LocalEntry {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub size: u64,
    pub modified: Option<i64>,
    pub hidden: bool,
}

pub(super) struct LocalPane {
    pub dir: PathBuf,
    /// The path as typed in the path field.
    text: String,
    all: Vec<LocalEntry>,
    /// Only names with this are shown (the new layout).
    pub filter: String,
    /// Sorted and filtered; None when it has to be rebuilt.
    shown: Option<Arc<Vec<LocalEntry>>>,
    shown_hidden: bool,
    pub(super) selected: Arc<HashSet<PathBuf>>,
    /// The item where selecting several started, and the last one used.
    pub(super) anchor: Option<PathBuf>,
    pub(super) cursor: Option<PathBuf>,
    /// Row to scroll to.
    pub(super) reveal: Option<usize>,
    pub sort: SortCol,
    pub asc: bool,
    gen: u64,
    /// Folder being opened.
    pub(super) going: Option<PathBuf>,
    /// It has to be read once more after that.
    again: bool,
    /// When the folder last changed, to notice changes made by other programs.
    stamp: Stamp,
    checked: Instant,
    /// Looking for changes at this moment. That can take long on a network drive.
    polling: bool,
    pub select_after: Option<PathBuf>,
    /// The item, whether it's a folder, and its new name.
    pub rename: Option<(PathBuf, bool, String)>,
    pub newfolder: Option<String>,
    pub delete: Option<Vec<PathBuf>>,
    /// Folders and drives to jump to; None while they're being looked up.
    pub places: Option<Vec<(String, PathBuf)>>,
    /// Area of the pane, and its folder rows: places to drop downloads.
    pub rect: egui::Rect,
    pub(super) targets: Vec<(egui::Rect, PathBuf)>,
    /// Folder that would receive a drop.
    pub hover: Option<PathBuf>,
    /// Items being dragged from here.
    pub drag: Option<Vec<PathBuf>>,
}

impl LocalPane {
    pub fn new(dir: &Path) -> LocalPane {
        // Whether it still exists turns out when it's read.
        let dir = if dir.is_absolute() { dir.to_path_buf() } else { store::dirs_home() };
        LocalPane {
            text: dir.display().to_string(),
            dir,
            all: vec![],
            filter: String::new(),
            shown: None,
            shown_hidden: false,
            selected: Arc::default(),
            anchor: None,
            cursor: None,
            reveal: None,
            sort: SortCol::Name,
            asc: true,
            gen: 0,
            going: None,
            again: false,
            stamp: Stamp::default(),
            checked: Instant::now(),
            polling: false,
            select_after: None,
            rename: None,
            newfolder: None,
            delete: None,
            places: None,
            rect: egui::Rect::NOTHING,
            targets: vec![],
            hover: None,
            drag: None,
        }
    }

    /// Asking for a name.
    pub fn naming(&self) -> bool {
        self.rename.is_some() || self.newfolder.is_some()
    }

    pub fn ask_rename(&mut self, p: PathBuf) {
        let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let is_dir = self.is_dir(&p);
        self.rename = Some((p, is_dir, name));
    }

    pub(super) fn is_dir(&self, p: &Path) -> bool {
        self.all.iter().any(|e| e.is_dir && e.path == p)
    }

    pub fn select_all(&mut self, hidden: bool) {
        self.selected = Arc::new(self.entries(hidden).iter().map(|e| e.path.clone()).collect());
    }

    /// The folder under the pointer: a folder in the list, or the one being shown.
    pub fn folder_at(&self, p: egui::Pos2) -> PathBuf {
        self.targets.iter().find(|(r, _)| r.contains(p)).map(|(_, d)| d.clone()).unwrap_or_else(|| self.dir.clone())
    }

    /// The list has to be made again.
    pub fn changed(&mut self) {
        self.shown = None;
    }

    pub fn sort_by(&mut self, c: SortCol) {
        self.asc = if self.sort == c { !self.asc } else { true };
        self.sort = c;
        self.shown = None;
    }

    /// What's selected, which is then no longer selected.
    /// Select one item, and scroll to it.
    pub fn pick(&mut self, p: PathBuf) {
        self.reveal = self.shown.as_ref().and_then(|v| v.iter().position(|e| e.path == p));
        self.selected = Arc::new(HashSet::from([p.clone()]));
        (self.anchor, self.cursor) = (Some(p.clone()), Some(p));
    }

    pub fn take_selection(&mut self) -> Option<Vec<LocalEntry>> {
        if self.selected.is_empty() {
            return None;
        }
        let v: Vec<LocalEntry> = self.shown.as_ref()?.iter().filter(|e| self.selected.contains(&e.path)).cloned().collect();
        self.selected = Arc::default();
        (!v.is_empty()).then_some(v)
    }

    pub fn entries(&mut self, hidden: bool) -> Arc<Vec<LocalEntry>> {
        if let (Some(v), true) = (&self.shown, self.shown_hidden == hidden) {
            return v.clone();
        }
        let mut v: Vec<LocalEntry> = self.all.iter().filter(|e| hidden || !e.hidden).filter(|e| self.filter.trim().is_empty() || sync::name_matches(self.filter.trim(), &e.name)).cloned().collect();
        let (sort, asc) = (self.sort, self.asc);
        v.sort_by(|a, b| {
            b.is_dir.cmp(&a.is_dir).then_with(|| {
                let o = match sort {
                    SortCol::Size => a.size.cmp(&b.size),
                    SortCol::Modified => a.modified.cmp(&b.modified),
                    _ => natural_cmp(&a.name, &b.name),
                };
                if asc { o } else { o.reverse() }
            })
        });
        let v = Arc::new(v);
        self.shown = Some(v.clone());
        self.shown_hidden = hidden;
        v
    }

    /// Selected items that are visible, in the order shown.
    pub fn selection(&self) -> Vec<PathBuf> {
        match &self.shown {
            Some(v) => v.iter().filter(|e| self.selected.contains(&e.path)).map(|e| e.path.clone()).collect(),
            None => vec![],
        }
    }

    pub fn summary(&self) -> Option<String> {
        let v = self.shown.as_ref()?;
        let sel: Vec<&LocalEntry> = v.iter().filter(|e| self.selected.contains(&e.path)).collect();
        if sel.is_empty() {
            return None;
        }
        let bytes: u64 = sel.iter().map(|e| e.size).sum();
        let size = if sel.iter().all(|e| e.is_dir) { String::new() } else { format!(" · {}", fmt_size(bytes)) };
        Some(format!("{} selected on this computer{size}", sel.len()))
    }
}

/// Changes whenever a folder does, or a file in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct Stamp(u64);

fn look(dir: &Path) -> Stamp {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let hash = |x: &dyn Fn(&mut DefaultHasher)| {
        let mut h = DefaultHasher::new();
        x(&mut h);
        h.finish()
    };
    let mut all = hash(&|h| std::fs::metadata(dir).and_then(|m| m.modified()).ok().hash(h));
    // The date of the folder says nothing about changes in its files.
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let md = std::fs::metadata(e.path()).or_else(|_| e.metadata()).ok();
        let one = hash(&|h| (e.file_name(), md.as_ref().map(|m| (m.is_dir(), if m.is_dir() { 0 } else { m.len() }, m.modified().ok()))).hash(h));
        all = all.wrapping_add(one);
    }
    Stamp(all)
}

pub(super) fn read_folder(dir: &Path) -> Result<(Vec<LocalEntry>, Stamp), String> {
    let stamp = look(dir);
    let list = std::fs::read_dir(dir).map_err(|e| format!("Cannot open {}: {e}", dir.display()))?;
    let mut out = Vec::new();
    for e in list.flatten() {
        let name = crate::files::name_of(&e.path());
        // Follows links, so linked folders can be opened.
        let Ok(md) = std::fs::metadata(e.path()).or_else(|_| e.metadata()) else { continue };
        #[cfg(windows)]
        let hidden = std::os::windows::fs::MetadataExt::file_attributes(&md) & 2 != 0;
        #[cfg(not(windows))]
        let hidden = name.starts_with('.');
        out.push(LocalEntry {
            hidden: hidden || crate::files::is_temp_name(&name),
            path: e.path(),
            is_dir: md.is_dir(),
            size: if md.is_dir() { 0 } else { md.len() },
            modified: crate::resume::mtime(&md),
            name,
        });
    }
    Ok((out, stamp))
}

/// Folders and drives to jump to.
fn places() -> Vec<(String, PathBuf)> {
    let mut v = vec![("Home".to_string(), store::dirs_home())];
    if let Some(u) = directories::UserDirs::new() {
        for (name, p) in [("Desktop", u.desktop_dir()), ("Documents", u.document_dir()), ("Downloads", u.download_dir()), ("Pictures", u.picture_dir())] {
            if let Some(p) = p.filter(|p| p.is_dir()) {
                v.push((name.to_string(), p.to_path_buf()));
            }
        }
    }
    #[cfg(windows)]
    {
        let drives = unsafe { windows_sys::Win32::Storage::FileSystem::GetLogicalDrives() };
        for i in (0..26u8).filter(|i| drives & (1 << i) != 0) {
            let d = format!("{}:\\", (b'A' + i) as char);
            v.push((d.clone(), PathBuf::from(d)));
        }
    }
    #[cfg(not(windows))]
    {
        v.push(("File System".to_string(), PathBuf::from("/")));
        // USB sticks and other mounted disks.
        let user = std::env::var("USER").unwrap_or_default();
        let linux = [format!("/run/media/{user}"), format!("/media/{user}"), "/mnt".to_string()];
        let mac = ["/Volumes".to_string()];
        for base in if cfg!(target_os = "macos") { &mac[..] } else { &linux } {
            for e in std::fs::read_dir(base).into_iter().flatten().flatten() {
                // Not asking the disk itself: one that doesn't answer would block the rest.
                if e.file_type().is_ok_and(|t| t.is_dir()) {
                    v.push((e.file_name().to_string_lossy().into_owned(), e.path()));
                }
            }
        }
    }
    v
}

/// A path as it was typed: `~`, `..` and names in the current folder work too.
fn typed_path(base: &Path, typed: &str) -> PathBuf {
    use std::path::Component;
    let mut t = crate::sftp::expand_tilde(typed.trim());
    // "D:" alone would mean the folder that was used last on that drive.
    if cfg!(windows) && t.len() == 2 && t.ends_with(':') {
        t.push('\\');
    }
    let mut out = PathBuf::new();
    for c in base.join(t).components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            c => out.push(c),
        }
    }
    out
}

impl CyberTuxApp {
    pub(super) fn local_go(&mut self, dir: PathBuf) {
        // Remember where we came from, to select that folder when going up.
        if let (None, Some(child)) = (&self.local.select_after, self.local.dir.strip_prefix(&dir).ok().and_then(|r| r.components().next())) {
            self.local.select_after = Some(dir.join(child));
        }
        self.local.gen += 1;
        self.local.going = Some(dir.clone());
        self.local.again = false;
        let (gen, shown) = (self.local.gen, self.local.dir.clone());
        let send = self.send();
        self.rt.spawn_blocking(move || {
            let result = read_folder(&dir);
            // The folder that was shown is gone (deleted, or a disk was removed): go to the
            // nearest one that's still there.
            if result.is_err() && dir == shown {
                for up in dir.ancestors().skip(1).map(Path::to_path_buf).chain([store::dirs_home()]) {
                    if let Ok(r) = read_folder(&up) {
                        return send(Event::LocalListed { gen, dir: up, result: Ok(r) });
                    }
                }
            }
            send(Event::LocalListed { gen, dir, result });
        });
    }

    pub(super) fn local_refresh(&mut self) {
        match &self.local.going {
            // It's being read already. On a network drive that doesn't answer more attempts
            // would only pile up.
            Some(g) if *g == self.local.dir => self.local.again = true,
            // Don't get in the way of another folder that's just being opened.
            Some(_) => {}
            None => self.local_go(self.local.dir.clone()),
        }
    }

    pub(super) fn local_up(&mut self) {
        if let Some(p) = self.local.dir.parent().map(|p| p.to_path_buf()) {
            self.local_go(p);
        }
    }

    pub(super) fn local_listed(&mut self, gen: u64, dir: PathBuf, result: Result<(Vec<LocalEntry>, Stamp), String>) {
        let l = &mut self.local;
        if gen != l.gen {
            return;
        }
        l.checked = Instant::now();
        l.going = None;
        let again = std::mem::take(&mut l.again);
        match result {
            Ok((all, stamp)) => {
                let moved = l.dir != dir;
                if moved {
                    l.selected = Arc::default();
                    (l.anchor, l.cursor) = (None, None);
                    l.filter.clear();
                }
                if moved || l.all != all {
                    let paths: HashSet<&PathBuf> = all.iter().map(|e| &e.path).collect();
                    let kept: HashSet<PathBuf> = l.selected.iter().filter(|p| paths.contains(p)).cloned().collect();
                    l.selected = Arc::new(kept);
                    l.all = all;
                    l.shown = None;
                }
                l.stamp = stamp;
                l.dir = dir;
                l.text = l.dir.display().to_string();
                if let Some(p) = l.select_after.take() {
                    if l.all.iter().any(|e| e.path == p) {
                        l.selected = Arc::new(HashSet::from([p.clone()]));
                        (l.anchor, l.cursor) = (Some(p.clone()), Some(p));
                        l.reveal = Some(usize::MAX); // the first selected one
                    }
                }
                if moved {
                    self.settings.local_dir = self.local.dir.clone();
                    self.save_settings();
                }
                self.future_listed_here();
            }
            Err(e) => {
                l.select_after = None;
                l.text = l.dir.display().to_string();
                self.error = Some((e, false));
            }
        }
        if again {
            self.local_refresh();
        }
    }

    /// Notice files added or removed by other programs.
    pub(super) fn local_poll(&mut self) {
        if !self.two_sides() {
            return;
        }
        let l = &mut self.local;
        if l.checked.elapsed() >= Duration::from_secs(2) && !l.polling && l.going.is_none() {
            l.checked = Instant::now();
            l.polling = true;
            let (dir, stamp, gen) = (l.dir.clone(), l.stamp, l.gen);
            let send = self.send_quietly();
            self.rt.spawn_blocking(move || {
                send(Event::LocalPolled { gen, changed: look(&dir) != stamp });
            });
        }
        self.ctx.request_repaint_after(Duration::from_secs(2));
    }

    pub(super) fn local_polled(&mut self, gen: u64, changed: bool) {
        self.local.polling = false;
        self.local.checked = Instant::now();
        if changed && gen == self.local.gen {
            self.local_refresh();
        }
    }

    /// Look up what the menu with folders and drives has to show.
    pub(super) fn find_places(&mut self) {
        self.local.places = None;
        let send = self.send();
        std::thread::spawn(move || send(Event::LocalPlaces(places())));
    }

    pub(super) fn local_trash(&mut self, v: Vec<PathBuf>) {
        let send = self.send();
        self.status = format!("Moving {} item(s) to the trash…", v.len());
        self.rt.spawn_blocking(move || {
            let mut failed = Vec::new();
            for p in &v {
                if let Err(e) = crate::transfers::trash_local(p, false) {
                    failed.push(format!("• {e:#}"));
                }
            }
            let result = if failed.is_empty() { Ok(format!("Moved {} item(s) to the trash", v.len())) } else { Err(failed.join("\n")) };
            send(Event::LocalDone { result, select: None });
        });
    }

    pub(super) fn local_pane(&mut self, ui: &mut egui::Ui, acts: &mut Vec<Action>) {
        let hidden = self.settings.show_hidden;
        pane_title(ui, Icon::Home, "Local", "This computer", self.local_active);
        let sel = self.local.selected.clone();
        let says = counted(self.local.entries(hidden).iter().map(|e| (e.is_dir, if e.is_dir { 0 } else { e.size }, sel.contains(&e.path))));
        pane_count(ui, &says);
        egui::Panel::top("local_bar").frame(egui::Frame::new().fill(bg()).inner_margin(egui::Margin::symmetric(6, 4))).show(ui, |ui| {
            ui.horizontal(|ui| self.local_bar(ui, acts));
        });
        egui::CentralPanel::default().frame(egui::Frame::new().fill(bg())).show(ui, |ui| self.local_list(ui, acts, hidden));
    }

    /// The path, and ways to go elsewhere.
    pub(super) fn local_bar(&mut self, ui: &mut egui::Ui, acts: &mut Vec<Action>) {
        let p = icons::icon_button(ui, Icon::Home, false, true, "Folders and drives on this computer");
        if p.clicked() {
            self.find_places();
        }
        egui::Popup::menu(&p).show(|ui| {
            ui.set_min_width(160.0);
            let Some(places) = &self.local.places else {
                ui.spinner();
                return;
            };
            for (name, path) in places {
                if ui.button(name).on_hover_text(path.display().to_string()).clicked() {
                    acts.push(Action::LocalGo(path.clone()));
                }
            }
        });
        if icons::icon_button(ui, Icon::Up, false, self.local.dir.parent().is_some(), "Enclosing Folder").clicked() {
            acts.push(Action::LocalUp);
            self.local_active = true;
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if icons::icon_button(ui, Icon::Refresh, false, true, "Refresh").clicked() {
                acts.push(Action::LocalRefresh);
            }
            let r = ui.add(TextEdit::singleline(&mut self.local.text).id(Id::unique("local_path")).desired_width(ui.available_width() - 6.0));
            if r.lost_focus() {
                if ui.input(|i| key(i, Key::Enter)) {
                    acts.push(Action::LocalGo(typed_path(&self.local.dir, &self.local.text)));
                } else {
                    self.local.text = self.local.dir.display().to_string();
                }
            }
            if r.gained_focus() {
                self.local_active = true;
            }
        });
    }

    /// Where uploads from this side go: the folder shown on the server's side.
    pub(super) fn upload_dir(&self) -> Option<String> {
        self.session.as_ref().filter(|s| self.browsing() && !(s.bm.protocol.is_cloud() && s.cwd == "/")).map(|s| s.cwd.clone())
    }

    fn local_list(&mut self, ui: &mut egui::Ui, acts: &mut Vec<Action>, hidden: bool) {
        let entries = self.local.entries(hidden);
        let selected = self.local.selected.clone();
        let anchor = self.local.anchor.clone();
        // The items the menu of a row is about. The rows can change while it's open.
        let mut picked = self.picked.local.clone();
        // A row together with the other selected ones, or just that row.
        let with_row = |e: &LocalEntry| -> Vec<PathBuf> {
            if selected.contains(&e.path) { entries.iter().filter(|x| selected.contains(&x.path)).map(|x| x.path.clone()).collect() } else { vec![e.path.clone()] }
        };
        let dim = !self.local_active;
        let hover = self.local.hover.clone();
        let (sort, asc) = (self.local.sort, self.local.asc);
        let mods = ui.input(|i| i.modifiers);
        let area = ui.max_rect();
        let mut targets = Vec::new();
        let mut new_sel: Option<(HashSet<PathBuf>, Option<usize>)> = None;
        let mut clicked = None;
        let mut sort_click = None;
        let mut drag_start = None;
        let mut touched = false;
        // Uploads go to the folder shown on the other side.
        let remote_dir = self.upload_dir();
        let avail = ui.available_size();
        let mut saved = self.settings.local_columns;
        let mut resized = false;
        let widths = fit_columns(ui, avail.x, &saved);
        let mut table = TableBuilder::new(ui).id_salt("local_table").striped(false).sense(Sense::click_and_drag()).cell_layout(Layout::left_to_right(Align::Center));
        for w in &widths {
            table = table.column(Column::exact(*w).clip(true));
        }
        if let Some(row) = self.local.reveal.take().filter(|_| !entries.is_empty()) {
            // The row that was asked for, or else the first selected one.
            if let Some(k) = Some(row).filter(|r| *r < entries.len()).or_else(|| entries.iter().position(|e| selected.contains(&e.path))) {
                table = table.scroll_to_row(k, None);
            }
        }
        table
            .auto_shrink([false, true])
            .min_scrolled_height(avail.y - 30.0)
            .max_scroll_height(f32::INFINITY)
            .header(24.0, |mut h| {
                for (n, (label, c)) in [("Filename", SortCol::Name), ("Size", SortCol::Size), ("Modified", SortCol::Modified)].into_iter().enumerate() {
                    h.col(|ui| {
                        if n > 0 {
                            resized |= column_edge(ui, ("local", n), &mut saved[n - 1], widths[n]);
                        }
                        if column_title(ui, label, c, sort, asc) {
                            sort_click = Some(c);
                        }
                    });
                }
            })
            .body(|body| {
                body.rows(22.0, entries.len(), |mut row| {
                    let i = row.index();
                    let e = &entries[i];
                    let is_sel = selected.contains(&e.path);
                    row.set_selected((is_sel && !dim) || (e.is_dir && hover.as_ref() == Some(&e.path)));
                    let faint = is_sel && dim;
                    row.col(|ui| {
                        shade(ui, faint);
                        let (r, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                        icons::paint(ui.painter(), r, if e.is_dir { Icon::Folder } else { Icon::File }, muted());
                        ui.add_space(4.0);
                        ui.label(&e.name);
                    });
                    row.col(|ui| {
                        shade(ui, faint);
                        right(ui, |ui| ui.label(RichText::new(if e.is_dir { "--".into() } else { fmt_size(e.size) }).color(muted())));
                    });
                    row.col(|ui| {
                        shade(ui, faint);
                        ui.label(RichText::new(e.modified.map(fmt_time).unwrap_or_default()).color(muted()));
                    });
                    let resp = row.response();
                    if e.is_dir {
                        targets.push((resp.interact_rect.intersect(area), e.path.clone()));
                    }
                    touched |= resp.clicked() || resp.secondary_clicked() || resp.drag_started();
                    if resp.drag_started_by(egui::PointerButton::Primary) {
                        if !is_sel {
                            new_sel = Some((HashSet::from([e.path.clone()]), Some(i)));
                        }
                        drag_start = Some(with_row(e));
                    }
                    if resp.secondary_clicked() {
                        picked = Arc::new(with_row(e));
                        clicked = Some(i);
                        if !is_sel {
                            new_sel = Some((HashSet::from([e.path.clone()]), Some(i)));
                        }
                    } else if resp.clicked() {
                        clicked = Some(i);
                        new_sel = Some(if mods.command {
                            let mut s = (*selected).clone();
                            if !s.remove(&e.path) {
                                s.insert(e.path.clone());
                            }
                            (s, Some(i))
                        } else {
                            let from = anchor.as_ref().filter(|_| mods.shift).and_then(|a| entries.iter().position(|e| e.path == *a)).unwrap_or(i);
                            (entries[from.min(i)..=from.max(i)].iter().map(|e| e.path.clone()).collect(), Some(from))
                        });
                    }
                    if resp.double_clicked() {
                        acts.push(match (&remote_dir, e.is_dir) {
                            (_, true) => Action::LocalGo(e.path.clone()),
                            (Some(d), false) => Action::UploadFiles(vec![e.path.clone()], d.clone()),
                            (None, false) => Action::LocalOpen(e.path.clone()),
                        });
                    }
                    resp.context_menu(|ui| self.local_menu(ui, acts, &picked));
                });
            });
        let rest = ui.allocate_response(ui.available_size().max(Vec2::splat(1.0)), Sense::click());
        if rest.clicked() {
            new_sel = Some((HashSet::new(), None));
        }
        rest.context_menu(|ui| self.local_menu(ui, acts, &[]));
        self.picked.local = picked;
        if touched || rest.clicked() || rest.secondary_clicked() {
            self.local_active = true;
        }
        if entries.is_empty() {
            let msg = if self.local.going.is_some() { "Opening…" } else { "Empty folder" };
            ui.painter().text(area.center(), egui::Align2::CENTER_CENTER, msg, egui::FontId::proportional(13.0), muted());
        }
        // Dropping onto the pane itself puts files in the folder being shown.
        if self.local.hover.as_ref() == Some(&self.local.dir) {
            ui.painter().rect_stroke(area.shrink(2.0), CornerRadius::same(4), Stroke::new(2.0, accent()), egui::StrokeKind::Inside);
        }

        self.settings.local_columns = saved;
        if resized {
            self.save_settings();
        }
        let l = &mut self.local;
        l.targets = targets;
        if let Some(c) = sort_click {
            l.asc = if l.sort == c { !l.asc } else { true };
            l.sort = c;
            l.shown = None;
        }
        if let Some((s, a)) = new_sel {
            let path = |k: usize| entries.get(k).map(|e| e.path.clone());
            l.selected = Arc::new(s);
            l.anchor = a.and_then(path);
            l.cursor = clicked.and_then(path).or_else(|| l.anchor.clone());
        }
        if drag_start.is_some() {
            l.drag = drag_start;
        }
    }

    /// Dragging local files: drop them on the server's list to upload.
    pub(super) fn local_drag(&mut self, ctx: &egui::Context, acts: &mut Vec<Action>) {
        let Some(items) = self.local.drag.clone() else { return };
        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.local.drag = None;
            self.move_hover = None;
            return;
        }
        let pos = ctx.pointer_latest_pos();
        let names: Vec<String> = items.iter().map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()).collect();
        let what = count_label(&names.iter().map(|s| s.as_str()).collect::<Vec<_>>());
        let target = match (&self.session, pos) {
            (Some(s), Some(p)) if self.view == View::Browser && (self.remote_rect.contains(p) || self.hall.over_server().is_some()) => {
                let folder = self.hall.over_server().or_else(|| self.drop_targets.iter().find(|(r, _)| r.contains(p)).map(|(_, d)| d.clone()));
                // Files can't be put next to the buckets of cloud storage.
                folder.or_else(|| (!(s.bm.protocol.is_cloud() && s.cwd == "/")).then(|| s.cwd.clone()))
            }
            _ => None,
        };
        self.move_hover = target.clone();
        let text = match &target {
            Some(t) => format!("Upload {what} into “{}”", if t == "/" { "/".to_string() } else { file_name(t) }),
            None if self.session.is_none() => "Connect to a server first".to_string(),
            None => format!("Drag {what} to the server's side to upload"),
        };
        drag_label(ctx, pos, text, target.is_some());
        if ctx.input(|i| i.pointer.primary_released() || !i.pointer.primary_down()) {
            self.local.drag = None;
            self.move_hover = None;
            if let Some(t) = target {
                acts.push(Action::UploadFiles(items, t));
            }
        }
        ctx.request_repaint();
    }

    pub(super) fn local_keyboard(&mut self, ctx: &egui::Context, acts: &mut Vec<Action>, paste: bool) {
        let entries = self.local.entries(self.settings.show_hidden);
        let len = entries.len();
        let row = |p: &Option<PathBuf>| p.as_ref().and_then(|p| entries.iter().position(|e| e.path == *p));
        let at = nav::row_at(row(&self.local.cursor), len, |k| self.local.selected.contains(&entries[k].path));
        let step = ctx.input(|i| {
            let typed = self.keys.typed(i, len, at, |k| entries[k].name.clone());
            nav::row_step(i, len, at, self.page).or(typed.map(|t| (t, false)))
        });
        if let Some((to, extend)) = step {
            let l = &mut self.local;
            let from = if extend { row(&l.anchor).or(at).unwrap_or(to) } else { to };
            l.selected = Arc::new(entries[from.min(to)..=from.max(to)].iter().map(|e| e.path.clone()).collect());
            l.anchor = Some(entries[from].path.clone());
            l.cursor = Some(entries[to].path.clone());
            l.reveal = Some(to);
        }
        let sel = self.local.selection();
        // Uploads go to the folder shown on the other side.
        let remote_dir = self.upload_dir();
        if paste {
            acts.push(Action::LocalPaste);
        }
        ctx.input(|i| {
            if !sel.is_empty() && i.events.iter().any(|e| matches!(e, egui::Event::Copy)) {
                acts.push(Action::LocalCopy(sel.clone()));
            }
            if let (Some(d), true) = (&remote_dir, !sel.is_empty() && pressed(i, egui::Modifiers::ALT, Key::ArrowUp)) {
                acts.push(Action::UploadFiles(sel.clone(), d.clone()));
            }
            if key(i, Key::F5) || pressed(i, CTRL, Key::R) {
                acts.push(Action::LocalRefresh);
            }
            if delete_key(i) && !sel.is_empty() {
                acts.push(Action::LocalDelete(sel.clone()));
            }
            if up_key(i) || pressed(i, CTRL, Key::ArrowUp) {
                acts.push(Action::LocalUp);
            }
            if let ([one], true) = (&sel[..], key(i, Key::F2)) {
                acts.push(Action::LocalRename(one.clone()));
            }
            if let ([one], true) = (&sel[..], self.keys.space(i)) {
                acts.push(Action::LocalQuickView(one.clone()));
            }
            if let ([one], true) = (&sel[..], key(i, Key::Enter)) {
                let is_dir = entries.iter().any(|e| e.path == *one && e.is_dir);
                acts.push(if is_dir { Action::LocalGo(one.clone()) } else { Action::LocalOpen(one.clone()) });
            }
            if pressed(i, CTRL_SHIFT, Key::N) {
                acts.push(Action::LocalNewFolder);
            }
            if pressed(i, CTRL, Key::A) {
                acts.push(Action::LocalSelectAll);
            }
        });
    }

    pub(super) fn local_dialogs(&mut self, ctx: &egui::Context) {
        let press = self.press(Dlg::LocalName);
        // New folder / rename: one line of text. Of a file, only the part before the
        // extension is selected.
        let (title, button, whole) = match &self.local.rename {
            Some((_, is_dir, _)) => ("Rename", "Rename", *is_dir),
            None => ("Create new folder", "Create", true),
        };
        let text = match (&mut self.local.rename, &mut self.local.newfolder) {
            (Some((_, _, t)), _) | (None, Some(t)) => Some(t),
            _ => None,
        };
        if let Some(text) = text {
            let mut clicked = None;
            modal(Id::unique("local_name")).show(ctx, |ui| {
                ui.set_width(340.0);
                ui.heading(title);
                ui.label(RichText::new("On this computer").small().color(muted()));
                name_field(ui, Id::unique("local_name_field"), text, whole);
                ui.add_space(6.0);
                clicked = buttons(ui, button, None, &["Cancel"]);
            });
            if let Some(yes) = answer(clicked, press.enter, press.esc) {
                let name = text.trim().to_string();
                let from = self.local.rename.take().map(|r| r.0);
                self.local.newfolder = None;
                if yes {
                    self.local_name_given(from, name);
                }
            }
        }

        let press = self.press(Dlg::LocalDelete);
        if let Some(v) = &self.local.delete {
            let mut clicked = None;
            modal(Id::unique("local_delete")).show(ctx, |ui| {
                ui.set_width(380.0);
                ui.heading("Move to the trash");
                let names: Vec<String> = v.iter().map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()).collect();
                let what = count_label(&names.iter().map(|s| s.as_str()).collect::<Vec<_>>());
                ui.label(format!("Move {what} on this computer to the trash?"));
                ui.add_space(6.0);
                clicked = buttons(ui, "Move to Trash", Some(danger_fill()), &["Cancel"]);
            });
            if let Some(yes) = answer(clicked, false, press.esc) {
                if let Some(v) = self.local.delete.take().filter(|_| yes) {
                    self.local_trash(v);
                }
            }
        }
    }

    /// Carry out a rename (of `from`) or create a folder.
    fn local_name_given(&mut self, from: Option<PathBuf>, name: String) {
        let bad = check_name(&name).err().or_else(|| (local_name(&name) != name).then(|| format!("“{name}” can't be used as a name on this computer.")));
        if let Some(e) = bad {
            self.error = Some((e, false));
            return;
        }
        let to = from.as_ref().and_then(|f| f.parent()).unwrap_or(&self.local.dir).join(&name);
        if from.as_ref() == Some(&to) {
            return;
        }
        let send = self.send();
        self.rt.spawn_blocking(move || {
            let result = give_name(from.as_deref(), &to, &name);
            let select = result.is_ok().then(|| to.clone());
            if let (Ok(_), Some(from)) = (&result, from) {
                let before = from.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                send(Event::MovedHere(format!("{before} is now called {name}"), vec![(to, from)]));
            }
            send(Event::LocalDone { result, select });
        });
    }

    /// The menu of files on this computer (or of the folder itself, when there are none).
    pub(super) fn local_menu(&self, ui: &mut egui::Ui, acts: &mut Vec<Action>, sel: &[PathBuf]) {
        let remote_dir = self.upload_dir();
        if let [one] = sel {
            if ui.button("Open").clicked() {
                acts.push(if self.local.is_dir(one) { Action::LocalGo(one.clone()) } else { Action::LocalOpen(one.clone()) });
            }
        }
        if let [one] = sel {
            if !self.local.is_dir(one) && ui.add(egui::Button::new("Quick View").shortcut_text("Space")).clicked() {
                acts.push(Action::LocalQuickView(one.clone()));
            }
        }
        if !sel.is_empty() {
            let up = ui.add_enabled(remote_dir.is_some(), egui::Button::new("Upload"));
            if let Some(d) = &remote_dir {
                if up.on_hover_text(format!("Upload to {d}")).clicked() {
                    acts.push(Action::UploadFiles(sel.to_vec(), d.clone()));
                }
            }
        }
        if ui.add_enabled(remote_dir.is_some(), egui::Button::new("Synchronize…")).on_hover_text("Compare this folder with the one on the server").clicked() {
            acts.push(Action::Synchronize(None));
        }
        ui.separator();
        if ui.button("New Folder…").clicked() {
            acts.push(Action::LocalNewFolder);
        }
        if let [one] = sel {
            if ui.button("Rename…").clicked() {
                acts.push(Action::LocalRename(one.clone()));
            }
        }
        if !sel.is_empty() && ui.button("Move to Trash").clicked() {
            acts.push(Action::LocalDelete(sel.to_vec()));
        }
        ui.separator();
        if !sel.is_empty() && ui.add(egui::Button::new("Copy").shortcut_text(keys("Ctrl+C"))).clicked() {
            acts.push(Action::LocalCopy(sel.to_vec()));
        }
        if ui.add(egui::Button::new("Paste").shortcut_text(keys("Ctrl+V"))).on_hover_text("Downloads what was copied on the server into this folder").clicked() {
            acts.push(Action::LocalPaste);
        }
        if ui.button("Open Terminal Here").clicked() {
            acts.push(Action::LocalTerminal(match sel {
                [one] if self.local.is_dir(one) => one.clone(),
                _ => self.local.dir.clone(),
            }));
        }
        if let [one] = sel {
            if ui.button("Copy Path").clicked() {
                ui.ctx().copy_text(one.display().to_string());
            }
        }
        if ui.button("Refresh").clicked() {
            acts.push(Action::LocalRefresh);
        }
    }
}

/// Rename a file or create a folder, without replacing anything.
fn give_name(from: Option<&Path>, to: &Path, name: &str) -> Result<String, String> {
    let fail = |e: std::io::Error| format!("“{name}”: {e}");
    let Some(from) = from else {
        return match std::fs::create_dir(to) {
            Ok(()) => Ok(format!("Created folder {name}")),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Err(format!("An item named “{name}” already exists.")),
            Err(e) => Err(fail(e)),
        };
    };
    // Where upper and lower case don't matter, the new name seems to be in use already when
    // only that changes.
    let only_case = from.to_string_lossy().to_lowercase() == to.to_string_lossy().to_lowercase() && !listed(to);
    if crate::files::in_use(to) && !only_case {
        return Err(format!("An item named “{name}” already exists."));
    }
    std::fs::rename(from, to).map(|_| format!("Renamed to {name}")).map_err(fail)
}

/// Is there something with exactly this name?
fn listed(p: &Path) -> bool {
    let (Some(dir), Some(name)) = (p.parent(), p.file_name()) else { return false };
    std::fs::read_dir(dir).is_ok_and(|mut d| d.any(|e| e.is_ok_and(|e| e.file_name() == name)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_paths() {
        if cfg!(windows) {
            let base = Path::new("C:\\Users\\me");
            assert_eq!(typed_path(base, "D:"), Path::new("D:\\"));
            assert_eq!(typed_path(base, ".."), Path::new("C:\\Users"));
            assert_eq!(typed_path(base, "a\\b"), Path::new("C:\\Users\\me\\a\\b"));
            return;
        }
        let base = Path::new("/home/me/site");
        assert_eq!(typed_path(base, ".."), Path::new("/home/me"));
        assert_eq!(typed_path(base, "../other/./x"), Path::new("/home/me/other/x"));
        assert_eq!(typed_path(base, "/etc/../var/"), Path::new("/var"));
        assert_eq!(typed_path(base, "/../.."), Path::new("/"));
        assert_eq!(typed_path(base, " css "), Path::new("/home/me/site/css"));
        assert_eq!(typed_path(base, ""), base);
    }

    #[test]
    fn names_never_replace_anything() {
        let dir = std::env::temp_dir().join(format!("cybertux-names-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let p = |n: &str| dir.join(n);
        std::fs::write(p("a"), "1").unwrap();
        std::fs::write(p("b"), "2").unwrap();
        assert!(give_name(Some(&p("a")), &p("b"), "b").is_err());
        assert_eq!(std::fs::read_to_string(p("b")).unwrap(), "2");
        assert!(give_name(Some(&p("a")), &p("A"), "A").is_ok());
        assert!(listed(&p("A")) && !listed(&p("a")));
        assert!(give_name(None, &p("b"), "b").is_err());
        assert!(give_name(None, &p("new"), "new").is_ok());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
