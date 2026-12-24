//! Quick View (Space): look at a text file or picture, on the server or on this computer, and
//! change and save text without another program.

use super::edit::For;
use super::*;
use std::path::Path;

/// Bigger ones aren't fetched just for a look.
const FETCH_MAX: u64 = 30_000_000;
/// Text up to this size can be changed here. What's bigger is only shown.
const EDIT_MAX: usize = 1_000_000;
const PICTURES: [&str; 8] = ["png", "jpg", "jpeg", "gif", "webp", "bmp", "ico", "jfif"];

/// How the text was written, to save it the same way.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(super) struct Style {
    /// Lines end like in Windows.
    crlf: bool,
    /// It starts with the invisible mark of UTF-8.
    bom: bool,
}

/// What's in a file.
pub(super) enum Seen {
    Text(String, Style),
    /// Too big to change here, or not in UTF-8: why, and its lines.
    Lines(&'static str, Vec<String>),
    Picture(egui::ColorImage, [usize; 2]),
    /// Nothing to see.
    Nothing(String),
}

impl std::fmt::Debug for Seen {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Seen::Text(t, s) => write!(f, "Text({t:?}, {s:?})"),
            Seen::Lines(w, l) => write!(f, "Lines({w}, {})", l.len()),
            Seen::Picture(_, s) => write!(f, "Picture({s:?})"),
            Seen::Nothing(w) => write!(f, "Nothing({w})"),
        }
    }
}

enum Body {
    Loading,
    Text { text: String, saved: String, style: Style },
    Lines(&'static str, Vec<String>),
    Picture(egui::TextureHandle, [usize; 2]),
    Nothing(String),
}

pub(super) struct Viewer {
    id: u64,
    name: String,
    /// Where it is, for people.
    place: String,
    /// The file, or the copy of it. None: it isn't fetched.
    local: Option<PathBuf>,
    /// On the server: which one it is.
    remote: Option<(SharedRemote, RemoteEntry)>,
    body: Body,
    changed: bool,
    /// The date it had when it was read: another program may change it too.
    date: Option<SystemTime>,
    /// Something to tell above the text.
    warn: Option<Warn>,
    find: Option<String>,
    find_focus: bool,
    /// The line that was found last.
    found: Option<usize>,
    wrap: bool,
    /// "Save the changes?"
    asking: bool,
}

#[derive(Debug, Clone, PartialEq)]
enum Warn {
    /// Changed by another program.
    Other,
    Failed(String),
}

fn ext_of(name: &str) -> String {
    Path::new(name).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

fn split_text(b: &[u8]) -> Seen {
    let (bom, b) = match b.strip_prefix(b"\xef\xbb\xbf") {
        Some(rest) => (true, rest),
        None => (false, b),
    };
    let lines = |s: &str| s.lines().map(|l| l.replace('\t', "    ")).collect::<Vec<_>>();
    let wide = |swap: bool| -> String {
        let v: Vec<u16> = b[2..].chunks_exact(2).map(|c| if swap { u16::from_be_bytes([c[0], c[1]]) } else { u16::from_le_bytes([c[0], c[1]]) }).collect();
        String::from_utf16_lossy(&v)
    };
    if b.starts_with(&[0xff, 0xfe]) || b.starts_with(&[0xfe, 0xff]) {
        return Seen::Lines("This is UTF-16 text, which can only be read here.", lines(&wide(b[0] == 0xfe)));
    }
    if b.iter().take(65_536).any(|c| *c == 0) {
        return Seen::Nothing("This isn't text or a picture.".into());
    }
    match std::str::from_utf8(b) {
        Ok(s) if s.len() <= EDIT_MAX => {
            let ends = s.matches('\n').count();
            // Only when all of them are: a mixture is kept as it is.
            let crlf = ends > 0 && s.matches("\r\n").count() == ends && s.matches('\r').count() == ends;
            Seen::Text(if crlf { s.replace("\r\n", "\n") } else { s.to_string() }, Style { crlf, bom })
        }
        Ok(s) => Seen::Lines("It's too big to change here.", lines(s)),
        // An old way of writing letters: every byte is one.
        Err(_) => Seen::Lines("This isn't UTF-8 text. It can only be read here, so nothing gets lost.", lines(&b.iter().map(|c| *c as char).collect::<String>())),
    }
}

/// The bytes for on the disk.
fn join_text(text: &str, s: Style) -> Vec<u8> {
    let mut out = if s.bom { b"\xef\xbb\xbf".to_vec() } else { Vec::new() };
    if s.crlf {
        out.extend(text.replace("\r\n", "\n").replace('\n', "\r\n").as_bytes());
    } else {
        out.extend(text.as_bytes());
    }
    out
}

fn look(p: &Path) -> Seen {
    let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let b = match std::fs::metadata(p).and_then(|m| if m.len() > FETCH_MAX { Ok(None) } else { std::fs::read(p).map(Some) }) {
        Ok(Some(b)) => b,
        Ok(None) => return Seen::Nothing(format!("Quick View shows files up to {}.", fmt_size(FETCH_MAX))),
        Err(e) => return Seen::Nothing(format!("It can't be read: {e}")),
    };
    if !PICTURES.contains(&ext_of(&name).as_str()) {
        return split_text(&b);
    }
    let read = || -> image::ImageResult<image::DynamicImage> {
        use image::ImageDecoder;
        let mut r = image::ImageReader::new(std::io::Cursor::new(&b)).with_guessed_format()?;
        let mut l = image::Limits::default();
        (l.max_image_width, l.max_image_height, l.max_alloc) = (Some(30_000), Some(30_000), Some(600_000_000));
        r.limits(l);
        let mut d = r.into_decoder()?;
        // Phones save pictures on their side, and note which way is up.
        let turn = d.orientation().unwrap_or(image::metadata::Orientation::NoTransforms);
        let mut i = image::DynamicImage::from_decoder(d)?;
        i.apply_orientation(turn);
        Ok(i)
    };
    match read() {
        Ok(i) => {
            let size = [i.width() as usize, i.height() as usize];
            let i = if size[0].max(size[1]) > 2048 { i.thumbnail(2048, 2048) } else { i };
            let i = i.to_rgba8();
            let px = egui::ColorImage::from_rgba_unmultiplied([i.width() as usize, i.height() as usize], i.as_raw());
            Seen::Picture(px, size)
        }
        Err(e) => Seen::Nothing(format!("This picture can't be shown: {e}")),
    }
}

/// Write it back without ever leaving half a file. The permissions stay.
fn save(p: &Path, b: &[u8]) -> Result<(), String> {
    use std::io::Write;
    let to = crate::files::real_place(p);
    let (tmp, mut f) = crate::files::create_part(&to).map_err(|e| format!("{e:#}"))?;
    crate::files::like(&to, &f);
    let done = f.write_all(b).and_then(|_| f.sync_all()).map_err(|e| e.to_string());
    drop(f);
    let done = done.and_then(|_| crate::files::replace(&tmp, &to).map_err(|e| format!("{e:#}")));
    if done.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    done
}

fn date_of(p: &Path) -> Option<SystemTime> {
    std::fs::metadata(p).and_then(|m| m.modified()).ok()
}

impl Viewer {
    fn window(&self) -> Id {
        Id::unique(("quick view", self.id))
    }

    fn unsaved(&self) -> bool {
        self.changed
    }
}

impl CyberTuxApp {
    pub(super) fn viewer_window(&self) -> Option<Id> {
        self.viewers.last().map(|v| v.window())
    }

    /// Names of files with changes that weren't saved.
    pub(super) fn unsaved_views(&self) -> impl Iterator<Item = &str> {
        self.viewers.iter().filter(|v| v.unsaved()).map(|v| v.name.as_str())
    }

    /// Is this copy open in a viewer?
    pub(super) fn is_shown(&self, local: &Path) -> bool {
        self.viewers.iter().any(|v| v.local.as_deref() == Some(local))
    }

    fn new_viewer(&mut self, name: String, place: String) -> Viewer {
        // The one that's there makes room, unless something would get lost.
        self.viewers.retain(|v| v.unsaved());
        Viewer { id: self.new_id(), name, place, local: None, remote: None, body: Body::Loading, changed: false, date: None, warn: None, find: None, find_focus: false, found: None, wrap: true, asking: false }
    }

    /// Space, or Quick View in a menu.
    pub(super) fn quick_view(&mut self, e: RemoteEntry) {
        let Some(s) = &self.session else { return };
        let (remote, place) = (s.remote.clone(), format!("{} on {}", parent_path(&e.path), s.bm.display_name()));
        if e.is_dir {
            return;
        }
        // Once more closes it.
        let same = |v: &Viewer| v.remote.as_ref().is_some_and(|(r, x)| Arc::ptr_eq(r, &remote) && x.path == e.path);
        if let Some(i) = self.viewers.iter().position(same) {
            self.close_viewer(i);
            return;
        }
        let mut v = self.new_viewer(e.name.clone(), place);
        v.remote = Some((remote.clone(), e.clone()));
        if e.size.is_some_and(|n| n > FETCH_MAX) {
            v.body = Body::Nothing(format!("It's {}. Quick View shows files up to {}.", fmt_size(e.size.unwrap_or(0)), fmt_size(FETCH_MAX)));
        } else if let Some(w) = self.edits.iter().find(|w| w.remote_path == e.path && Arc::ptr_eq(&w.remote, &remote)) {
            // It's being edited: show that copy.
            v.local = Some(w.local.clone());
        } else {
            v.local = self.fetch_copy(remote, e, For::Look);
            self.viewers.push(v);
            return;
        }
        self.show_viewer(v);
    }

    pub(super) fn quick_view_here(&mut self, p: PathBuf) {
        if p.is_dir() {
            return;
        }
        if let Some(i) = self.viewers.iter().position(|v| v.remote.is_none() && v.local.as_ref() == Some(&p)) {
            self.close_viewer(i);
            return;
        }
        let name = crate::files::name_of(&p);
        let place = p.parent().map(|d| format!("{} on this computer", d.display())).unwrap_or_default();
        let mut v = self.new_viewer(name, place);
        v.local = Some(p);
        self.show_viewer(v);
    }

    fn show_viewer(&mut self, v: Viewer) {
        if let Some(p) = &v.local {
            self.read_view(v.id, p.clone());
        }
        self.viewers.push(v);
    }

    fn read_view(&self, id: u64, p: PathBuf) {
        let send = self.send();
        std::thread::spawn(move || {
            let date = date_of(&p);
            send(Event::Looked { id, date, seen: look(&p) })
        });
    }

    /// The copy of a file on the server is here, or it was fetched again.
    pub(super) fn look_loaded(&mut self, local: &Path) {
        for v in self.viewers.iter().filter(|v| v.local.as_deref() == Some(local)) {
            self.read_view(v.id, local.to_path_buf());
        }
    }

    pub(super) fn look_renamed(&mut self, local: &Path, name: &str) {
        for v in self.viewers.iter_mut().filter(|v| v.local.as_deref() == Some(local)) {
            v.name = name.to_string();
            if let Some((_, e)) = &mut v.remote {
                e.path = join_path(&parent_path(&e.path), name);
                e.name = name.to_string();
            }
        }
    }

    pub(super) fn looked(&mut self, id: u64, date: Option<SystemTime>, seen: Seen) {
        let Some(v) = self.viewers.iter_mut().find(|v| v.id == id) else { return };
        (v.changed, v.warn, v.date, v.found) = (false, None, date, None);
        v.body = match seen {
            Seen::Text(text, style) => Body::Text { saved: text.clone(), text, style },
            Seen::Lines(why, l) => Body::Lines(why, l),
            Seen::Picture(px, size) => Body::Picture(self.ctx.load_texture(format!("quick view {id}"), px, egui::TextureOptions::LINEAR), size),
            Seen::Nothing(why) => Body::Nothing(why),
        };
    }

    /// Fetching it didn't work.
    pub(super) fn look_failed(&mut self, t: &Transfer) {
        let Job::Download { exact: Some(p), .. } = &t.job else { return };
        let Status::Failed(why) = t.status() else { return };
        for v in self.viewers.iter_mut().filter(|v| v.local.as_ref() == Some(p) && matches!(v.body, Body::Loading)) {
            v.body = Body::Nothing(first_line(&why));
        }
    }

    fn close_viewer(&mut self, i: usize) {
        if self.viewers[i].unsaved() {
            self.viewers[i].asking = true;
        } else {
            self.viewers.remove(i);
            self.poll_edits(true);
        }
    }

    /// `anyway`: also when another program changed it.
    fn save_viewer(&mut self, i: usize, anyway: bool) -> bool {
        let v = &mut self.viewers[i];
        let (Some(p), Body::Text { text, saved, style }) = (&v.local, &mut v.body) else { return false };
        if !anyway && date_of(p) != v.date {
            v.warn = Some(Warn::Other);
            return false;
        }
        if let Err(e) = save(p, &join_text(text, *style)) {
            v.warn = Some(Warn::Failed(format!("It couldn't be saved: {e}")));
            return false;
        }
        *saved = text.clone();
        (v.changed, v.warn, v.date) = (false, None, date_of(p));
        let (file, name) = (v.local.clone(), v.remote.is_none().then(|| v.name.clone()));
        if let Some(n) = name {
            self.status = format!("Saved {n}");
            self.local_refresh();
        }
        // On the server too. If it changed there, the user still has to choose.
        if let Some(c) = self.edits.iter_mut().find(|w| Some(&w.local) == file.as_ref()).and_then(|w| w.conflict.as_mut()) {
            c.later = false;
        }
        self.poll_edits(true);
        true
    }

    pub(super) fn viewers_ui(&mut self, ctx: &egui::Context) {
        let press = self.press(Dlg::Viewer);
        let last = self.viewers.len().wrapping_sub(1);
        let mut todo: Option<(usize, Do)> = None;
        for i in 0..self.viewers.len() {
            let file = self.viewers[i].local.clone();
            let on_server = self.edits.iter().find(|w| Some(&w.local) == file.as_ref()).map(|w| match &w.upload {
                _ if w.conflict.is_some() => ("Not uploaded: it changed on the server".to_string(), true),
                None => (String::new(), false),
                Some(t) => match t.status() {
                    Status::Done => ("Saved on the server".into(), false),
                    Status::Failed(e) => (format!("Not on the server: {}", first_line(&e)), true),
                    Status::Cancelled => ("Not on the server: the upload was stopped".into(), true),
                    _ => ("Uploading…".into(), false),
                },
            });
            let editor = self.edit_label();
            let v = &mut self.viewers[i];
            let mut open = true;
            let area = ctx.content_rect();
            let size = Vec2::new((area.width() - 60.0).min(860.0), (area.height() - 90.0).min(600.0));
            let title = format!("{}{}", v.name, if v.changed { " •" } else { "" });
            let r = egui::Window::new(title).id(v.window()).open(&mut open).collapsible(false).resizable(true).default_size(size).min_size([260.0, 160.0]).pivot(egui::Align2::CENTER_CENTER).default_pos(area.center()).constrain_to(area).show(ctx, |ui| view(ui, v, &editor, on_server));
            if let Some(d) = r.and_then(|r| r.inner).flatten() {
                todo = Some((i, d));
            }
            if !open || i == last && press.esc && !press.typing {
                todo = Some((i, Do::Close));
            }
        }
        if let Some((i, d)) = todo {
            match d {
                Do::Close => self.close_viewer(i),
                Do::Save => {
                    self.save_viewer(i, false);
                }
                Do::SaveAnyway => {
                    self.save_viewer(i, true);
                }
                Do::Reload => {
                    if let (id, Some(p)) = (self.viewers[i].id, self.viewers[i].local.clone()) {
                        self.read_view(id, p);
                    }
                }
                Do::Editor => {
                    // The other program goes on with the same copy.
                    if self.viewers[i].unsaved() && !self.save_viewer(i, false) {
                        return;
                    }
                    let v = self.viewers.remove(i);
                    match (v.remote, v.local) {
                        (Some((r, e)), local) => {
                            let at = self.edits.iter_mut().find(|w| Some(&w.local) == local.as_ref());
                            match (at, local) {
                                (Some(w), Some(p)) => {
                                    w.quick = false;
                                    let (editor, send) = (self.settings.editor.trim().to_string(), self.send());
                                    std::thread::spawn(move || edit::edit_file(&p, &editor).map_err(|e| send(Event::Tell(e, true))));
                                }
                                _ => {
                                    self.fetch_copy(r, e, For::Edit);
                                }
                            }
                        }
                        (None, Some(p)) => self.open(&p),
                        _ => {}
                    }
                }
            }
        }
        self.viewer_question(ctx);
    }

    fn viewer_question(&mut self, ctx: &egui::Context) {
        let press = self.press(Dlg::ViewerSave);
        let Some(i) = self.viewers.iter().position(|v| v.asking) else { return };
        let mut clicked = None;
        modal(Id::unique("viewer_save")).show(ctx, |ui| {
            ui.set_width(380.0);
            ui.heading("Save your changes?");
            ui.label(format!("You changed “{}”, but didn't save it.", self.viewers[i].name));
            ui.add_space(6.0);
            clicked = super::dialogs::buttons(ui, "Save", Some(accent_fill()), &["Don't Save", "Cancel"]);
        });
        if clicked.is_none() && !press.esc {
            return;
        }
        self.viewers[i].asking = false;
        match clicked {
            Some(0) => {
                if self.save_viewer(i, false) {
                    self.close_viewer(i);
                }
            }
            Some(1) => {
                self.viewers.remove(i);
                self.poll_edits(true);
            }
            _ => {}
        }
    }

    pub(super) fn viewer_asks(&self) -> bool {
        self.viewers.iter().any(|v| v.asking)
    }
}

/// What the user wants with the viewer.
enum Do {
    Close,
    Save,
    SaveAnyway,
    Reload,
    Editor,
}

fn view(ui: &mut egui::Ui, v: &mut Viewer, editor: &str, on_server: Option<(String, bool)>) -> Option<Do> {
    let mut out = None;
    let front = ui.ctx().top_layer_id() == Some(ui.layer_id());
    let text = matches!(v.body, Body::Text { .. });
    if front && text && ui.input(|i| pressed(i, CTRL, Key::S)) {
        out = Some(Do::Save);
    }
    let lines = text || matches!(v.body, Body::Lines(..));
    if front && lines && ui.input(|i| pressed(i, CTRL, Key::F)) {
        v.find.get_or_insert_default();
        v.find_focus = true;
    }
    let mut next = false;
    ui.horizontal(|ui| {
        if text && ui.add_enabled(v.changed, egui::Button::new("Save").shortcut_text(keys("Ctrl+S"))).clicked() {
            out = Some(Do::Save);
        }
        if ui.button(if v.remote.is_some() { editor } else { "Open" }).on_hover_text("Go on in another program").clicked() {
            out = Some(Do::Editor);
        }
        if text {
            ui.checkbox(&mut v.wrap, "Wrap lines");
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| match &mut v.find {
            Some(f) => {
                if icons::icon_button(ui, Icon::Remove, false, true, "Close").clicked() || ui.input(|i| i.key_pressed(Key::Escape)) && ui.memory(|m| m.has_focus(Id::unique("quick find"))) {
                    v.find = None;
                    return;
                }
                next |= ui.button("Next").clicked();
                let r = ui.add(TextEdit::singleline(f).id(Id::unique("quick find")).hint_text("Find").desired_width(150.0));
                if std::mem::take(&mut v.find_focus) {
                    r.request_focus();
                }
                if r.changed() {
                    v.found = None;
                }
                if r.lost_focus() && ui.input(|i| key(i, Key::Enter)) {
                    next = true;
                    r.request_focus();
                }
            }
            None => {
                if lines && icons::icon_button(ui, Icon::Search, false, true, "Find (Ctrl+F)").clicked() {
                    v.find = Some(String::new());
                    v.find_focus = true;
                }
            }
        });
    });
    match &v.warn {
        Some(Warn::Other) => {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Another program changed this file in the meantime.").color(error()));
                if ui.button("Save Anyway").clicked() {
                    out = Some(Do::SaveAnyway);
                }
                if ui.button("Reload").on_hover_text("Your changes here are lost").clicked() {
                    out = Some(Do::Reload);
                }
            });
        }
        Some(Warn::Failed(e)) => {
            ui.label(RichText::new(e).color(error()));
        }
        None => {}
    }
    ui.separator();
    // The rest is divided beforehand, so the window keeps the size the user gave it.
    let foot = 22.0;
    let all = ui.available_rect_before_wrap();
    let room = (all.height() - foot - 4.0).max(60.0);
    let (body, line) = (egui::Rect::from_min_size(all.min, Vec2::new(all.width(), room)), egui::Rect::from_min_max(egui::pos2(all.left(), all.top() + room + 4.0), all.max));
    ui.advance_cursor_after_rect(all);
    let outer = ui;
    let ui = &mut outer.new_child(egui::UiBuilder::new().max_rect(body));
    ui.set_clip_rect(body.intersect(ui.clip_rect()));
    let mut about = String::new();
    match &mut v.body {
        Body::Loading => {
            ui.allocate_ui(Vec2::new(ui.available_width(), room), |ui| ui.centered_and_justified(|ui| ui.spinner()));
        }
        Body::Text { text, saved, style } => {
            let id = Id::unique(("quick text", v.id));
            // Where the next one is: from the cursor on, and then from the start.
            if let Some(f) = v.find.as_ref().filter(|f| next && !f.is_empty()) {
                let mut state = egui::text_edit::TextEditState::load(ui.ctx(), id).unwrap_or_default();
                let at = state.cursor.char_range().map_or(0, |r| r.primary.index.max(r.secondary.index).0);
                if let Some((a, b)) = find_from(text, f, at) {
                    state.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(a), egui::text::CCursor::new(b))));
                    state.store(ui.ctx(), id);
                    v.found = Some(a);
                } else {
                    v.found = None;
                    about = "Not found".into();
                }
            }
            let jump = next.then_some(v.found).flatten();
            let wrap = v.wrap;
            egui::ScrollArea::both().id_salt(("quick", v.id)).auto_shrink([false, false]).max_height(room).show(ui, |ui| {
                let wide = if wrap { ui.available_width() } else { f32::INFINITY };
                let o = TextEdit::multiline(text).id(id).code_editor().frame(egui::Frame::NONE).desired_width(wide).desired_rows(((room / 16.0) as usize).saturating_sub(1).max(3)).lock_focus(true).show(ui);
                if o.response.response.changed() {
                    v.changed = text != saved;
                }
                if let Some(a) = jump {
                    let r = o.galley.pos_from_cursor(egui::text::CCursor::new(a)).translate(o.galley_pos.to_vec2());
                    ui.scroll_to_rect(r.expand(30.0), None);
                }
            });
            let n = text.lines().count();
            if about.is_empty() {
                about = format!("{} · UTF-8{}", if n == 1 { "1 line".into() } else { format!("{n} lines") }, if style.crlf { " · Windows line ends" } else { "" });
            }
        }
        Body::Lines(why, l) => {
            if let Some(f) = v.find.as_ref().filter(|f| next && !f.is_empty()) {
                let f = f.to_lowercase();
                let from = v.found.map_or(0, |n| n + 1);
                v.found = (0..l.len()).map(|k| (from + k) % l.len()).find(|k| l[*k].to_lowercase().contains(&f));
                if v.found.is_none() {
                    about = "Not found".into();
                }
            }
            let high = 16.0;
            let mut a = egui::ScrollArea::both().id_salt(("quick", v.id)).auto_shrink([false, false]).max_height(room);
            if let Some(k) = v.found.filter(|_| next) {
                a = a.vertical_scroll_offset((k as f32 * high - room / 2.0).max(0.0));
            }
            ui.spacing_mut().item_spacing.y = 0.0;
            a.show_rows(ui, high, l.len(), |ui, range| {
                for k in range {
                    // One line can be the whole file.
                    let t: String = l[k].chars().take(5000).collect();
                    let t = RichText::new(t).monospace().size(12.5);
                    ui.add_sized([ui.available_width(), high], egui::Label::new(if v.found == Some(k) { t.background_color(select_bg()) } else { t }).extend().halign(Align::Min));
                }
            });
            if about.is_empty() {
                about = format!("{} lines · {why}", l.len());
            }
        }
        Body::Picture(t, size) => {
            let full = Vec2::new(size[0] as f32, size[1] as f32) / ui.ctx().pixels_per_point();
            let k = (ui.available_width() / full.x).min(room / full.y).min(1.0);
            ui.allocate_ui(Vec2::new(ui.available_width(), room), |ui| {
                ui.centered_and_justified(|ui| ui.add(egui::Image::new((t.id(), full * k))));
            });
            about = format!("{} × {} pixels", size[0], size[1]);
        }
        Body::Nothing(why) => {
            ui.allocate_ui(Vec2::new(ui.available_width(), room), |ui| ui.centered_and_justified(|ui| ui.label(RichText::new(why.as_str()).color(muted()))));
        }
    }
    outer.new_child(egui::UiBuilder::new().max_rect(line)).horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add_space(12.0);
            ui.label(RichText::new(about).size(12.0).color(muted()));
            let (t, bad) = on_server.filter(|(t, _)| !t.is_empty() && !v.changed).unwrap_or_else(|| (v.place.clone(), false));
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.add(egui::Label::new(RichText::new(t).size(12.0).color(if bad { error() } else { muted() })).truncate());
            });
        });
    });
    out
}

/// The first place from `at` on (in letters) with this text, whatever the case. After the last
/// one it starts again.
fn find_from(text: &str, what: &str, at: usize) -> Option<(usize, usize)> {
    let low = |c: char| c.to_lowercase().next().unwrap_or(c);
    let t: Vec<char> = text.chars().map(low).collect();
    let w: Vec<char> = what.chars().map(low).collect();
    if w.is_empty() || w.len() > t.len() {
        return None;
    }
    let last = t.len() - w.len();
    (at.min(last + 1)..=last).chain(0..at.min(last + 1)).find(|i| t[*i..].starts_with(&w)).map(|i| (i, i + w.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_stays_as_it_was_written() {
        let same = |b: &[u8]| match split_text(b) {
            Seen::Text(t, s) => assert_eq!(join_text(&t, s), b, "{t:?}"),
            o => panic!("{o:?}"),
        };
        for b in ["a\nb\n", "a\r\nb\r\n", "a\r\nb\n", "no end", "", "\u{feff}é\r\n", "a\rb\n", "x\r\r\ny"] {
            same(b.as_bytes());
        }
        // A new line in a Windows file ends like the others.
        let Seen::Text(t, s) = split_text(b"a\r\nb\r\n") else { panic!() };
        assert_eq!(join_text(&(t + "c\n"), s), b"a\r\nb\r\nc\r\n");
        assert!(matches!(split_text(b"caf\xe9"), Seen::Lines(_, l) if l == ["café"]));
        assert!(matches!(split_text(b"\xff\xfea\0b\0"), Seen::Lines(_, l) if l == ["ab"]));
        assert!(matches!(split_text(b"\x7fELF\0\0"), Seen::Nothing(_)));
        assert!(matches!(split_text(&vec![b'a'; EDIT_MAX + 1]), Seen::Lines(..)));
    }

    #[test]
    fn finding() {
        assert_eq!(find_from("Één twee één", "één", 0), Some((0, 3)));
        assert_eq!(find_from("Één twee één", "één", 3), Some((9, 12)));
        assert_eq!(find_from("Één twee één", "één", 12), Some((0, 3)));
        assert_eq!(find_from("abc", "x", 0), None);
        assert_eq!(find_from("ab", "abc", 0), None);
    }

    #[test]
    fn saving_keeps_the_permissions() {
        let p = std::env::temp_dir().join(format!("cybertux-quick-{}.txt", std::process::id()));
        std::fs::write(&p, "old").unwrap();
        #[cfg(unix)]
        std::fs::set_permissions(&p, std::os::unix::fs::PermissionsExt::from_mode(0o640)).unwrap();
        save(&p, b"new").unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), b"new");
        #[cfg(unix)]
        assert_eq!(std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(&p).unwrap().permissions()) & 0o777, 0o640);
        std::fs::remove_file(&p).unwrap();
    }
}
