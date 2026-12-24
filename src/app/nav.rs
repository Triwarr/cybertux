//! Keyboard: moving through the file lists, and Cut, Copy and Paste.

use super::*;
use egui::Event as Ev;

/// What was cut or copied, until it's pasted.
pub(super) enum Clip {
    /// Items on the server they came from. `text` is what was put on the system clipboard.
    Remote { remote: SharedRemote, from: String, items: Vec<RemoteEntry>, cut: bool, text: Option<String> },
    /// Files on this computer.
    Local(Vec<PathBuf>),
}

/// What has to be remembered between key presses.
#[derive(Default)]
pub(super) struct Keys {
    ctrl: Option<Instant>,
    plain_v: bool,
    pasted: Option<Instant>,
    typed: String,
    typed_at: Option<Instant>,
}

fn within(t: Option<Instant>, ms: u64) -> bool {
    t.is_some_and(|t| t.elapsed() < Duration::from_millis(ms))
}

impl Keys {
    /// Was Ctrl+V pressed? Has to be called for every frame, whatever has the focus.
    ///
    /// The window layer turns Ctrl+V into a Paste event, but only if there's text on the
    /// system clipboard. Otherwise the release of V is all there is to see, often after Ctrl
    /// was already let go.
    pub fn paste(&mut self, i: &egui::InputState) -> bool {
        if i.modifiers.command || i.modifiers.ctrl {
            self.ctrl = Some(Instant::now());
        }
        let mut paste = false;
        for e in &i.events {
            match e {
                Ev::Paste(_) | Ev::PasteImage(_) => {
                    // More of them follow while the keys are held down.
                    paste |= !within(self.pasted, 1000);
                    self.pasted = Some(Instant::now());
                }
                Ev::Key { key: Key::V, pressed: true, .. } => self.plain_v = true,
                Ev::Key { key: Key::V, pressed: false, .. } => {
                    paste |= !self.plain_v && within(self.ctrl, 1000) && !within(self.pasted, 3000);
                    self.plain_v = false;
                    self.pasted = None;
                }
                _ => {}
            }
        }
        paste
    }

    /// Space by itself, not in the middle of a name that's being typed.
    pub fn space(&self, i: &egui::InputState) -> bool {
        self.typed.is_empty() && key(i, Key::Space)
    }

    /// Typing the first letters of a name goes to it; the same letter again goes to the next
    /// name that starts with it.
    pub fn typed(&mut self, i: &egui::InputState, len: usize, at: Option<usize>, name: impl Fn(usize) -> String) -> Option<usize> {
        let mut hit = None;
        for e in &i.events {
            let Ev::Text(t) = e else {
                if ends_typing(e) {
                    self.typed.clear();
                }
                continue;
            };
            if !within(self.typed_at, 1000) {
                self.typed.clear();
            }
            if len == 0 || (self.typed.is_empty() && t.trim().is_empty()) {
                continue;
            }
            self.typed.push_str(&t.to_lowercase());
            self.typed_at = Some(Instant::now());
            hit = find_typed(&self.typed, len, hit.or(at), &name).or(hit);
        }
        hit
    }
}

/// Anything else the user does ends the name being typed.
fn ends_typing(e: &Ev) -> bool {
    match e {
        Ev::Copy | Ev::Cut | Ev::Paste(_) | Ev::PointerButton { pressed: true, .. } => true,
        Ev::Key { key, pressed: true, modifiers: m, .. } => {
            use Key::*;
            m.ctrl || m.alt || m.command || matches!(key, Enter | Escape | Tab | Backspace | Delete | ArrowUp | ArrowDown | ArrowLeft | ArrowRight | Home | End | PageUp | PageDown)
        }
        _ => false,
    }
}

fn find_typed(typed: &str, len: usize, at: Option<usize>, name: &impl Fn(usize) -> String) -> Option<usize> {
    let find = |start: &str, from: usize| (0..len).map(|k| (from + k) % len).find(|k| name(*k).to_lowercase().starts_with(start));
    let first = typed.chars().next()?;
    let one = typed.chars().count() == 1;
    // A name may really start with "aa", so look for that first.
    let hit = if one { None } else { find(typed, at.unwrap_or(0)) };
    hit.or_else(|| typed.chars().all(|c| c == first).then(|| find(&first.to_string(), at.map_or(0, |a| a + 1))).flatten())
}

/// Arrow keys, Home, End and Page Up/Down: the row to go to, and whether Shift is held to
/// select everything in between.
pub(super) fn row_step(i: &egui::InputState, len: usize, at: Option<usize>, page: usize) -> Option<(usize, bool)> {
    let last = len.checked_sub(1)?;
    let mut to: Option<(usize, bool)> = None;
    for e in &i.events {
        let Ev::Key { key, pressed: true, modifiers: m, .. } = e else { continue };
        if m.ctrl || m.command || m.alt {
            continue;
        }
        let at = to.map(|t| t.0).or(at);
        let n = match key {
            Key::ArrowDown => at.map_or(0, |a| a + 1),
            Key::ArrowUp => at.map_or(last, |a| a.saturating_sub(1)),
            Key::PageDown => at.unwrap_or(0) + page.max(1),
            Key::PageUp => at.unwrap_or(0).saturating_sub(page.max(1)),
            Key::Home => 0,
            Key::End => last,
            _ => continue,
        };
        to = Some((n.min(last), m.shift));
    }
    to
}

/// Where the keyboard is in a list: the last row used, as long as it's still selected.
pub(super) fn row_at(cursor: Option<usize>, len: usize, selected: impl Fn(usize) -> bool) -> Option<usize> {
    cursor.filter(|c| *c < len && selected(*c)).or_else(|| (0..len).find(|k| selected(*k)))
}

/// Files copied in the file manager (Nemo, Dolphin, Explorer…).
pub(super) fn copied_files() -> Vec<PathBuf> {
    let files = arboard::Clipboard::new().and_then(|mut c| c.get().file_list());
    files.unwrap_or_default().into_iter().map(ended).filter(|p| p.is_absolute() && p.exists()).collect()
}

/// PCManFM ends its list of files with a NUL, which then sticks to the last name.
fn ended(p: PathBuf) -> PathBuf {
    match p.to_str() {
        Some(s) if s.ends_with('\0') => PathBuf::from(s.trim_end_matches('\0')),
        _ => p,
    }
}

#[test]
fn list_ending_with_nul() {
    assert_eq!(ended("/tmp/a b.txt\0".into()), PathBuf::from("/tmp/a b.txt"));
    assert_eq!(ended("/tmp/a".into()), PathBuf::from("/tmp/a"));
}

/// Put files on the clipboard, so they can also be pasted in the file manager.
pub(super) fn copy_files(files: &[PathBuf]) -> bool {
    arboard::Clipboard::new().and_then(|mut c| c.set().file_list(files)).is_ok()
}

impl CyberTuxApp {
    /// The cut or copied items, if they belong to the current connection, and whether
    /// they were cut.
    pub(super) fn clip_items(&self) -> Option<(&Vec<RemoteEntry>, bool)> {
        let Some(Clip::Remote { remote, items, cut, .. }) = &self.clipboard else { return None };
        let s = self.session.as_ref()?;
        Arc::ptr_eq(remote, &s.remote).then_some((items, *cut))
    }

    /// "Paste (3 items)"
    pub(super) fn paste_label(&self, label: String) -> String {
        let n = match &self.clipboard {
            Some(Clip::Local(v)) => v.len(),
            Some(Clip::Remote { items, .. }) => items.len(),
            None => 0,
        };
        if n > 0 { format!("{label} ({})", plural(n, "item")) } else { label }
    }

    /// Cut or copy items on the server.
    pub(super) fn clip(&mut self, items: Vec<RemoteEntry>, cut: bool) {
        let Some(s) = &self.session else { return };
        if items.is_empty() {
            self.clipboard = None;
            self.status = "Cut cancelled".into();
            return;
        }
        // Also replaces files copied in a file manager before: Paste uses what was copied last.
        let text = items.iter().map(|e| entry_url(&s.bm, &e.path)).collect::<Vec<_>>().join("\n");
        let text = arboard::Clipboard::new().and_then(|mut c| c.set_text(&text)).is_ok().then_some(text);
        let what = plural(items.len(), "item");
        self.status = match cut {
            true => format!("Cut {what}. Open the destination folder and choose Paste ({}).", keys("Ctrl+V")),
            false => format!("Copied {what}. Paste ({}) makes a copy in the folder that's open, also in another tab.", keys("Ctrl+V")),
        };
        self.clipboard = Some(Clip::Remote { remote: s.remote.clone(), from: s.bm.display_name(), items, cut, text });
    }

    pub(super) fn clip_local(&mut self, files: Vec<PathBuf>) {
        copy_files(&files);
        self.status = format!("Copied {}. Paste on the server's side to upload.", plural(files.len(), "item"));
        self.clipboard = Some(Clip::Local(files));
    }

    /// Paste into a folder on the server.
    pub(super) fn paste(&mut self, dest: String) {
        let files = copied_files();
        if !files.is_empty() {
            return self.upload(files, dest);
        }
        self.drop_old_clip();
        match (self.clip_items(), &self.clipboard) {
            (Some((items, true)), _) => {
                let items = items.clone();
                self.apply(Action::Move(items, dest, true));
            }
            (Some((items, false)), _) => {
                let items = items.clone();
                self.copy_items(items, dest);
            }
            (_, Some(Clip::Local(v))) => {
                let v = v.clone();
                self.upload(v, dest);
            }
            (None, Some(Clip::Remote { remote, from, items, cut, .. })) => {
                let (remote, from, items, cut) = (remote.clone(), from.clone(), items.clone(), *cut);
                if cut {
                    self.clipboard = None;
                }
                self.copy_from(&remote, from, items, dest, cut);
            }
            _ => {
                self.clipboard = None;
                self.say("There's nothing to paste".into());
            }
        }
    }

    /// Forget what was cut or copied here if something else was copied since, in another
    /// program or window.
    fn drop_old_clip(&mut self) {
        let Some(Clip::Remote { text: Some(ours), .. }) = &self.clipboard else { return };
        let now = arboard::Clipboard::new().and_then(|mut c| c.get_text());
        // Some programs change the line ends.
        let same = |a: &str, b: &str| a.split_whitespace().eq(b.split_whitespace());
        if now.is_ok_and(|t| !same(&t, ours)) {
            self.clipboard = None;
        }
    }

    /// Paste into the folder shown in the local pane.
    pub(super) fn paste_local(&mut self) {
        self.drop_old_clip();
        let Some(Clip::Remote { remote, items, cut, .. }) = &self.clipboard else {
            return self.say("Copy something on the server first to paste it here".into());
        };
        let (remote, items, cut) = (remote.clone(), items.clone(), *cut);
        let dir = self.local.dir.clone();
        self.download_from(remote, items, dir);
        if cut {
            self.say("Downloading. The originals stay on the server.".into());
        }
    }

    /// Copy items to a folder on the same server.
    pub(super) fn copy_items(&mut self, items: Vec<RemoteEntry>, dest: String) {
        if let Some(r) = self.session.as_ref().map(|s| s.remote.clone()) {
            self.copy_items_on(r, items, dest, None);
        }
    }

    pub(super) fn copy_items_on(&mut self, remote: SharedRemote, items: Vec<RemoteEntry>, dest: String, name: Option<String>) {
        if let Some(why) = items.iter().find_map(|e| remote.cannot_copy(&e.path, &dest)) {
            self.error = Some((why, false));
            return;
        }
        self.status = format!("Copying {}…", plural(items.len(), "item"));
        let open = self.transfers_open;
        self.queue_job(remote, Job::Copy(Arc::new(CopyJob { items, dest, name, ..Default::default() })), None);
        // Mostly done in a moment, on the server itself.
        self.transfers_open = open;
    }

    /// Arrow keys and typing, in the file list on the server's side.
    pub(super) fn move_in_list(&mut self, ctx: &egui::Context) {
        let entries = self.visible_entries();
        let Some(s) = &mut self.session else { return };
        let len = entries.len();
        let row = |p: &Option<String>| p.as_ref().and_then(|p| entries.iter().position(|e| e.path == *p));
        let at = ctx.input(|i| i.events.iter().any(|e| matches!(e, Ev::Key { .. } | Ev::Text(_)))).then(|| row_at(row(&s.cursor), len, |k| s.selected.contains(&entries[k].path))).flatten();
        let step = ctx.input(|i| {
            let typed = self.keys.typed(i, len, at, |k| entries[k].name.clone());
            row_step(i, len, at, self.page).or(typed.map(|t| (t, false)))
        });
        let Some((to, extend)) = step else { return };
        let from = if extend { row(&s.anchor).or(at).unwrap_or(to) } else { to };
        s.selected = Arc::new(entries[from.min(to)..=from.max(to)].iter().map(|e| e.path.clone()).collect());
        s.anchor = Some(entries[from].path.clone());
        s.cursor = Some(entries[to].path.clone());
        self.reveal = Some(to);
    }

    /// Arrow keys in the list of bookmarks.
    pub(super) fn move_in_bookmarks(&mut self, ctx: &egui::Context, acts: &mut Vec<Action>) {
        // Not those in closed folders.
        let (places, list): (Vec<usize>, Vec<Bookmark>) = self.shown_bookmarks(false).into_iter().enumerate().filter(|(_, b)| !self.is_folded(&b.folder)).unzip();
        let at = list.iter().position(|b| Some(b.id) == self.selected_bookmark);
        let step = ctx.input(|i| {
            let typed = self.keys.typed(i, list.len(), at, |k| list[k].display_name());
            row_step(i, list.len(), at, 5).map(|s| s.0).or(typed)
        });
        if let Some(to) = step {
            self.selected_bookmark = Some(list[to].id);
            self.reveal = Some(places[to]);
        }
        let Some(k) = at else { return };
        ctx.input(|i| {
            if key(i, Key::Enter) {
                acts.push(Action::Connect(list[k].clone()));
            }
            if key(i, Key::Delete) {
                acts.push(Action::DeleteBookmark(list[k].id));
            }
        });
    }

    /// Another CyberTux window may have changed the bookmarks, history or settings.
    pub(super) fn reload_shared(&mut self) {
        let stamps = store::stamps();
        if stamps == self.stamps {
            return;
        }
        self.stamps = stamps;
        if let Some(b) = store::read_bookmarks() {
            self.bookmarks = b;
        }
        if let Some(h) = store::read_history() {
            self.history = h;
        }
        if let Some(mut theirs) = store::read_settings() {
            keep_look(&mut theirs, &self.settings);
            // Something changed here that isn't saved yet wins.
            self.settings = store::merge_settings(&self.settings, &self.settings_seen, theirs.clone());
            self.settings_seen = theirs;
            self.version += 1;
            self.use_settings();
        }
    }

    /// File → New Browser: another window, for another server.
    pub(super) fn new_window(&mut self, address: Option<String>) {
        // The program inside an AppImage can't be started by itself.
        let start = |mut c: std::process::Command| c.args(address).env("CYBERTUX_NEW_WINDOW", "1").spawn();
        let started = crate::update::start_command().ok_or_else(|| std::io::Error::other("the program isn't there")).and_then(start);
        match started {
            // Wait for it in the background, so it doesn't stay behind as a zombie process.
            Ok(mut child) => drop(std::thread::spawn(move || child.wait())),
            Err(e) => self.error = Some((format!("Could not open another window: {e}"), false)),
        }
    }
}

/// What each window looks like is its own business.
pub(super) fn keep_look(s: &mut Settings, ours: &Settings) {
    s.local_pane = ours.local_pane;
    s.local_dir = ours.local_dir.clone();
    s.columns = ours.columns;
    s.local_columns = ours.local_columns;
}

/// A one-line text field for a name. When its dialog opens, the name is selected up to the
/// extension, so typing replaces it.
pub(super) fn name_field(ui: &mut egui::Ui, id: Id, name: &mut String, select_all: bool) {
    let now = ui.ctx().cumulative_pass_nr();
    let before = ui.data_mut(|d| {
        let v = d.get_temp::<u64>(id);
        d.insert_temp(id, now);
        v
    });
    let r = ui.add(TextEdit::singleline(name).id(id).desired_width(f32::INFINITY));
    if before.is_none_or(|b| b + 2 < now) {
        r.request_focus();
        let end = match name.rfind('.') {
            Some(i) if i > 0 && !select_all => name[..i].chars().count(),
            _ => name.chars().count(),
        };
        let mut state = egui::text_edit::TextEditState::load(ui.ctx(), id).unwrap_or_default();
        let range = egui::text::CCursorRange::two(egui::text::CCursor::new(0), egui::text::CCursor::new(end));
        state.cursor.set_char_range(Some(range));
        state.store(ui.ctx(), id);
    } else if ui.memory(|m| m.focused().is_none() && m.top_modal_layer() == Some(ui.layer_id())) {
        // A message on top of this dialog took the focus away.
        r.request_focus();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typing_finds_names() {
        let names = ["about.html", "Backups", "blog", "blue.png", "css", "index.html"];
        let name = |k: usize| names[k].to_string();
        let find = |t: &str, at| find_typed(t, names.len(), at, &name);
        assert_eq!(find("b", None), Some(1));
        assert_eq!(find("b", Some(1)), Some(2), "the same letter again: the next one");
        assert_eq!(find("bb", Some(2)), Some(3));
        assert_eq!(find("bbb", Some(3)), Some(1), "and around");
        assert_eq!(find("blu", Some(2)), Some(3));
        assert_eq!(find("bl", Some(3)), Some(3), "stay when it still fits");
        assert_eq!(find("x", Some(0)), None);
        assert_eq!(find("xy", None), None);
    }

    #[test]
    fn typing_starts_over_after_something_else() {
        let names = ["about.html", "contact.html", "robots.txt"];
        let mut keys = Keys::default();
        let mut go = |events: Vec<Ev>| keys.typed(&input(events, Default::default()), names.len(), None, |k| names[k].to_string());
        let text = |s: &str| s.chars().map(|c| Ev::Text(c.to_string())).collect::<Vec<_>>();
        assert_eq!(go(text("rob")), Some(2));
        assert_eq!(go(text("c")), None, "still the same name");
        go(vec![Ev::Copy]);
        assert_eq!(go(text("cont")), Some(1));
        go(vec![key(Key::Enter, false)]);
        assert_eq!(go(text("ab")), Some(0));
        assert_eq!(go(vec![key(Key::O, false), Ev::Text("o".into())]), Some(0), "a letter comes with a key press");
    }

    fn input(events: Vec<Ev>, modifiers: egui::Modifiers) -> egui::InputState {
        let mut i = egui::InputState::default();
        i.events = events;
        i.modifiers = modifiers;
        i
    }

    fn key(key: Key, shift: bool) -> Ev {
        let modifiers = egui::Modifiers { shift, ..Default::default() };
        Ev::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }
    }

    #[test]
    fn keys_move_the_selection() {
        let step = |k: Key, shift, len, at| {
            row_step(&input(vec![key(k, shift)], Default::default()), len, at, 10)
        };
        assert_eq!(step(Key::ArrowDown, false, 5, None), Some((0, false)));
        assert_eq!(step(Key::ArrowDown, false, 5, Some(4)), Some((4, false)));
        assert_eq!(step(Key::ArrowDown, true, 5, Some(1)), Some((2, true)));
        assert_eq!(step(Key::ArrowUp, false, 5, Some(0)), Some((0, false)));
        assert_eq!(step(Key::PageDown, false, 50, Some(3)), Some((13, false)));
        assert_eq!(step(Key::PageUp, false, 50, Some(3)), Some((0, false)));
        assert_eq!(step(Key::End, true, 50, Some(3)), Some((49, true)));
        assert_eq!(step(Key::Home, false, 0, None), None);
        assert_eq!(step(Key::A, false, 5, None), None);
    }

    #[test]
    fn where_the_keyboard_is() {
        assert_eq!(row_at(Some(3), 5, |k| k == 3), Some(3));
        assert_eq!(row_at(Some(3), 5, |k| k == 1), Some(1), "something else was clicked");
        assert_eq!(row_at(Some(9), 5, |k| k == 4), Some(4), "the list got shorter");
        assert_eq!(row_at(None, 5, |_| false), None);
    }

    #[test]
    fn paste_counts_once() {
        let mut keys = Keys::default();
        let ctrl = egui::Modifiers { ctrl: true, command: true, ..Default::default() };
        let up = Ev::Key { key: Key::V, physical_key: None, pressed: false, repeat: false, modifiers: ctrl };
        let mut frame = |events: Vec<Ev>| keys.paste(&input(events, ctrl));
        // With text on the clipboard: a Paste event, repeats, and the release.
        assert!(frame(vec![Ev::Paste("x".into())]));
        assert!(!frame(vec![Ev::Paste("x".into())]));
        assert!(!frame(vec![up.clone()]));
        assert!(frame(vec![Ev::Paste("x".into()), up.clone()]), "pressing it again pastes again");
        // Without: only the release.
        assert!(frame(vec![up.clone()]));
        assert!(frame(vec![up.clone()]));
        // A plain V isn't Ctrl+V.
        let down = Ev::Key { key: Key::V, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() };
        assert!(!frame(vec![down, up]));
    }
}
