//! The menu bar, the toolbar and the menu of an item.

use super::*;

/// The themes, one of them ticked.
pub(super) fn theme_menu(ui: &mut egui::Ui, now: store::Theme, acts: &mut Vec<Action>) {
    ui.set_min_width(120.0);
    for t in store::Theme::ALL {
        if ui.radio(now == t, t.label()).on_hover_text(t.note()).clicked() {
            if now != t {
                acts.push(Action::SetTheme(t));
            }
            ui.close();
        }
    }
}

impl CyberTuxApp {
    /// Note what the menus are about. While one is open that stays the same.
    pub(super) fn note_picked(&mut self, ctx: &egui::Context) {
        if egui::Popup::is_any_open(ctx) {
            return;
        }
        let local = self.on_local();
        self.picked = Picked {
            remote: if self.browsing() && !local { self.selected_entries() } else { Arc::default() },
            local: if local { Arc::new(self.local.selection()) } else { Arc::default() },
        };
    }

    /// The menus, in the same order and with the same names as in Cyberduck.
    ///
    /// Commands for files are about the pane that's being used, and only work when it's on
    /// screen: nothing should happen to files the user doesn't see.
    pub(super) fn menu_bar(&mut self, ui: &mut egui::Ui, acts: &mut Vec<Action>) {
        let connected = self.session.is_some();
        let browsing = self.browsing();
        let local = self.on_local();
        let server = browsing && !local;
        let Picked { remote: sel, local: files } = self.picked.clone();
        let one = if sel.len() == 1 { Some(sel[0].clone()) } else { None };
        let file = one.clone().filter(|e| !e.is_dir);
        let one_file = if files.len() == 1 { Some(files[0].clone()) } else { None };
        // A menu item; true when it's clicked.
        let item = |ui: &mut egui::Ui, on: bool, label: &str, keys: &'static str| {
            let b = egui::Button::new(label);
            ui.add_enabled(on, if keys.is_empty() { b } else { b.shortcut_text(self::keys(keys)) }).clicked()
        };
        egui::MenuBar::new().ui(ui, |ui| {
            ui.menu_button("File", |ui| {
                ui.set_min_width(230.0);
                if item(ui, true, "New Browser", "Ctrl+N") {
                    acts.push(Action::NewBrowser);
                }
                if item(ui, true, "Open Connection…", "Ctrl+O") {
                    acts.push(Action::OpenConnection);
                }
                ui.separator();
                if item(ui, server || local, "New Folder…", "Ctrl+Shift+N") {
                    acts.push(if local { Action::LocalNewFolder } else { Action::NewFolder });
                }
                if item(ui, server, "New File…", "Ctrl+Shift+F") {
                    acts.push(Action::NewFile);
                }
                if item(ui, one.is_some() || one_file.is_some(), "Rename…", "F2") {
                    acts.extend(one.clone().map(Action::Rename));
                    acts.extend(one_file.clone().map(Action::LocalRename));
                }
                if item(ui, !sel.is_empty(), "Duplicate…", "Ctrl+D") {
                    acts.push(Action::Duplicate(sel.to_vec()));
                }
                ui.separator();
                let look = one_file.clone().filter(|p| local && !self.local.is_dir(p));
                if item(ui, file.is_some() || look.is_some(), "Quick View", "Space") {
                    acts.extend(file.clone().map(Action::QuickView));
                    acts.extend(look.map(Action::LocalQuickView));
                }
                if item(ui, file.is_some(), &self.edit_label(), "") {
                    acts.extend(file.clone().map(Action::Edit));
                }
                if item(ui, !sel.is_empty(), "Info", "Alt+Enter") {
                    acts.push(Action::Info(sel.to_vec()));
                }
                let ssh = self.session.as_ref().filter(|s| server && s.bm.protocol == Protocol::Sftp);
                if item(ui, ssh.is_some() || local, "Open Terminal Here", "") {
                    acts.extend(ssh.map(|s| Action::Terminal(one.as_ref().filter(|e| e.is_dir).map_or(&s.cwd, |e| &e.path).clone())));
                    if local {
                        acts.push(Action::LocalTerminal(self.local.dir.clone()));
                    }
                }
                ui.separator();
                if item(ui, !sel.is_empty(), "Download", "Alt+Down") {
                    acts.push(Action::Download(sel.to_vec()));
                }
                if item(ui, file.is_some(), "Download As…", "") {
                    acts.extend(file.clone().map(Action::DownloadAs));
                }
                if item(ui, !sel.is_empty(), "Download To…", "") {
                    acts.push(Action::DownloadTo(sel.to_vec()));
                }
                let label = if files.is_empty() { "Upload…".to_string() } else { format!("Upload {}", plural(files.len(), "item")) };
                if item(ui, browsing, &label, "Alt+Up") {
                    acts.extend(self.upload_action());
                }
                if item(ui, browsing, "Upload Folder…", "") {
                    acts.push(Action::Upload { folder: true });
                }
                if item(ui, browsing, "Synchronize…", "") {
                    acts.push(Action::Synchronize(one.clone().filter(|e| e.is_dir)));
                }
                ui.separator();
                if item(ui, !sel.is_empty() || !files.is_empty(), if files.is_empty() { "Delete" } else { "Move to Trash" }, "Del") {
                    acts.push(if local { Action::LocalDelete(files.to_vec()) } else { Action::Delete(sel.to_vec()) });
                }
                ui.separator();
                if item(ui, true, if cfg!(target_os = "macos") { "Quit CyberTux" } else { "Exit" }, if cfg!(target_os = "macos") { "Ctrl+Q" } else { "" }) {
                    acts.push(Action::Quit);
                }
            });
            ui.menu_button("Edit", |ui| {
                ui.set_min_width(200.0);
                if item(ui, !sel.is_empty(), "Cut", "Ctrl+X") {
                    acts.push(Action::Cut(sel.to_vec()));
                }
                if item(ui, !sel.is_empty() || !files.is_empty(), "Copy", "Ctrl+C") {
                    acts.push(if local { Action::LocalCopy(files.to_vec()) } else { Action::Copy(sel.to_vec()) });
                }
                self.copy_url_menu(ui, acts, one.as_ref());
                if item(ui, server || local, &self.paste_label("Paste".into()), "Ctrl+V") {
                    acts.push(match &self.session {
                        Some(s) if !local => Action::Paste(s.cwd.clone()),
                        _ => Action::LocalPaste,
                    });
                }
                if item(ui, server || local, "Select All", "Ctrl+A") {
                    acts.push(if local { Action::LocalSelectAll } else { Action::SelectAll });
                }
                ui.separator();
                let b = ui.add_enabled(browsing || self.view != View::Browser, egui::Button::new("Search…").shortcut_text(keys("Ctrl+F")));
                let tip = if browsing { "Type to filter this folder, press Enter to search its subfolders too" } else { "Type to find a bookmark" };
                if b.on_hover_text(tip).clicked() {
                    acts.push(Action::FocusSearch);
                }
                ui.separator();
                if item(ui, true, "Preferences…", "Ctrl+,") {
                    acts.push(Action::Preferences);
                }
            });
            ui.menu_button("View", |ui| {
                ui.set_min_width(230.0);
                let mut hidden = self.settings.show_hidden;
                if ui.add(egui::Checkbox::new(&mut hidden, "Show Hidden Files")).on_hover_text(keys("Ctrl+H")).changed() {
                    acts.push(Action::ToggleHidden);
                    ui.close();
                }
                let mut two = self.settings.local_pane;
                if !self.settings.hall && ui.checkbox(&mut two, "Show Local Files (Two Panes)").on_hover_text("Shows the files on this computer next to those on the server").changed() {
                    acts.push(Action::ToggleLocal);
                    ui.close();
                }
                if self.settings.hall {
                    if ui.button("Leave the Datacenter").clicked() {
                        acts.push(Action::SetHall(false));
                    }
                } else if cfg!(feature = "datacenter") && ui.button("Welcome to the Future").on_hover_text("Your files in a live 3D datacenter. You can always come back.").clicked() {
                    acts.push(Action::SetHall(true));
                }
                ui.menu_button("Text Size", |ui| {
                    if item(ui, true, "Larger", "Ctrl+Plus") {
                        self.set_text_size(self.settings.text_size + 0.1);
                    }
                    if item(ui, true, "Smaller", "Ctrl+-") {
                        self.set_text_size(self.settings.text_size - 0.1);
                    }
                    if item(ui, true, "Normal", "Ctrl+0") {
                        self.set_text_size(1.0);
                    }
                });
                ui.menu_button("Appearance", |ui| {
                    ui.menu_button("Themes", |ui| theme_menu(ui, self.settings.theme, acts));
                    ui.separator();
                    for a in [store::Appearance::System, store::Appearance::Light, store::Appearance::Dark] {
                        if ui.radio(self.settings.appearance == a, a.label()).clicked() {
                            self.settings.appearance = a;
                            self.save_settings();
                            self.use_settings();
                            ui.close();
                        }
                    }
                });
            });
            ui.menu_button("Go", |ui| {
                ui.set_min_width(200.0);
                if item(ui, server || local, "Refresh", "Ctrl+R") {
                    acts.push(if local { Action::LocalRefresh } else { Action::Refresh });
                }
                if item(ui, server || local, "Enclosing Folder", "Ctrl+Up") {
                    acts.push(if local { Action::LocalUp } else { Action::Up });
                }
                if item(ui, server, "Go to Folder…", "Ctrl+G") {
                    acts.push(Action::GotoFolder);
                }
                ui.separator();
                if item(ui, server, "Back", "Alt+Left") {
                    acts.push(Action::Back);
                }
                if item(ui, server, "Forward", "Alt+Right") {
                    acts.push(Action::Forward);
                }
                ui.separator();
                if item(ui, connected || self.connecting.is_some(), "Disconnect", "Ctrl+Y") {
                    acts.push(Action::Disconnect);
                }
            });
            ui.menu_button("Bookmark", |ui| {
                ui.set_min_width(230.0);
                if item(ui, true, "Toggle Bookmarks", "Ctrl+B") {
                    acts.push(Action::SetView(View::Bookmarks));
                }
                ui.separator();
                if item(ui, true, "New Bookmark", "Ctrl+Shift+B") {
                    acts.push(Action::NewBookmark);
                }
                let bm = self.current_bookmark();
                if item(ui, bm.is_some(), "Edit Bookmark", "Ctrl+E") {
                    acts.extend(bm.map(Action::EditBookmark));
                }
                if item(ui, bm.is_some(), "Duplicate Bookmark", "") {
                    acts.extend(bm.map(Action::DuplicateBookmark));
                }
                if item(ui, bm.is_some(), "Delete Bookmark", "") {
                    acts.extend(bm.map(Action::DeleteBookmark));
                }
                if item(ui, true, "Import From Other Programs…", "") {
                    acts.push(Action::Import);
                }
                ui.separator();
                ui.menu_button("History", |ui| {
                    ui.set_min_width(220.0);
                    for h in self.history.iter().take(15) {
                        if ui.button(h.display_name()).on_hover_text(h.url()).clicked() {
                            acts.push(Action::Connect(h.clone()));
                        }
                    }
                    if !self.history.is_empty() {
                        ui.separator();
                    }
                    if item(ui, true, "Show History", "") {
                        acts.push(Action::SetView(View::History));
                    }
                    if item(ui, !self.history.is_empty() || !self.hall.moved.is_empty(), "Clear History", "") {
                        acts.push(Action::ClearHistory);
                    }
                });
                if !self.bookmarks.is_empty() {
                    ui.separator();
                    egui::ScrollArea::vertical().max_height(400.0).show(ui, |ui| {
                        for f in self.bookmark_folders() {
                            ui.menu_button(f.replace('/', " › "), |ui| {
                                for b in self.bookmarks.iter().filter(|b| b.folder == f) {
                                    if ui.button(b.display_name()).clicked() {
                                        acts.push(Action::Connect(b.clone()));
                                    }
                                }
                            });
                        }
                        for b in self.bookmarks.iter().filter(|b| b.folder.is_empty()) {
                            if ui.button(b.display_name()).clicked() {
                                acts.push(Action::Connect(b.clone()));
                            }
                        }
                    });
                }
            });
            ui.menu_button("Window", |ui| {
                if item(ui, true, "Transfers", "Ctrl+T") {
                    acts.push(Action::ShowTransfers);
                }
                if item(ui, true, "Scheduled Synchronizations", "") {
                    acts.push(Action::Schedules);
                }
            });
            ui.menu_button("Help", |ui| {
                if item(ui, true, "CyberTux Help", "") {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(concat!(env!("CARGO_PKG_REPOSITORY"), "#readme")));
                }
                if item(ui, true, "Report a Bug", "") {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(concat!(env!("CARGO_PKG_REPOSITORY"), "/issues")));
                }
                ui.separator();
                if item(ui, true, "What's New", "") {
                    acts.push(Action::Changelog);
                }
                if item(ui, true, &self.update_menu_text(), "") {
                    acts.push(Action::Update);
                }
                ui.separator();
                if item(ui, true, "About CyberTux", "") {
                    acts.push(Action::About);
                }
            });
        });
    }

    /// The bookmark that's selected in the list of bookmarks, or the one of the connection
    /// whose files are shown.
    pub(super) fn current_bookmark(&self) -> Option<Uuid> {
        match (&self.session, self.view) {
            (Some(s), View::Browser) => Some(s.bm.id).filter(|id| self.bookmarks.iter().any(|b| b.id == *id)),
            (_, View::Bookmarks) => self.selected_bookmark.filter(|id| self.shown_bookmarks(false).iter().any(|b| b.id == *id)),
            _ => None,
        }
    }

    /// Upload: the files selected in the local pane if that's in use, else ask which.
    pub(super) fn upload_action(&self) -> Option<Action> {
        let s = self.session.as_ref().filter(|_| self.browsing())?;
        Some(if self.picked.local.is_empty() { Action::Upload { folder: false } } else { Action::UploadFiles(self.picked.local.to_vec(), s.cwd.clone()) })
    }

    pub(super) fn toolbar(&mut self, ui: &mut egui::Ui, acts: &mut Vec<Action>) {
        let connected = self.session.is_some();
        let browsing = self.browsing();
        let local = self.on_local();
        let Picked { remote: sel, local: files } = self.picked.clone();
        let one = if sel.len() == 1 { Some(sel[0].clone()) } else { None };
        // Small windows: leave out buttons that are also in the menus.
        let room = ui.available_width();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            if tool_button(ui, Icon::Globe, "Open Connection", true).clicked() {
                acts.push(Action::OpenConnection);
            }
            ui.add_space(6.0);
            // Quick Connect: editable field + dropdown of bookmarks and history.
            ui.vertical(|ui| {
                ui.add_space(14.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    let narrow = ui.ctx().content_rect().width() < 960.0;
                    let r = ui.add(TextEdit::singleline(&mut self.quick).hint_text("sftp://user@host").desired_width(if narrow { 120.0 } else { 200.0 })).on_hover_text("Quick Connect: type a server and press Enter");
                    if r.lost_focus() && ui.input(|i| key(i, Key::Enter)) {
                        acts.push(Action::QuickConnect(self.quick.clone()));
                    }
                    let b = icons::icon_button(ui, Icon::Caret, false, true, "Bookmarks and history");
                    egui::Popup::menu(&b).show(|ui| self.quick_menu(ui, acts));
                });
            });
            ui.add_space(6.0);
            let action = tool_button(ui, Icon::Gear, "Action ▾", browsing || local);
            egui::Popup::menu(&action).show(|ui| {
                if local {
                    self.local_menu(ui, acts, &files);
                } else {
                    self.entry_menu(ui, acts, &sel);
                }
            });
            if tool_button(ui, Icon::Refresh, "Refresh", browsing || local).clicked() {
                acts.push(if local { Action::LocalRefresh } else { Action::Refresh });
            }
            let file = one.clone().filter(|e| !e.is_dir);
            let (edit, sync) = (room > 860.0, room > 780.0);
            if edit && tool_button(ui, Icon::Pencil, "Edit", file.is_some()).clicked() {
                acts.extend(file.clone().map(Action::Edit));
            }
            if tool_button(ui, Icon::Upload, "Upload", browsing).clicked() {
                acts.extend(self.upload_action());
            }
            if tool_button(ui, Icon::Download, "Download", browsing && !sel.is_empty()).clicked() {
                acts.push(Action::Download(sel.to_vec()));
            }
            let folder = one.filter(|e| e.is_dir);
            if sync && tool_button(ui, Icon::Sync, "Synchronize", browsing).clicked() {
                acts.push(Action::Synchronize(folder.clone()));
            }
            let active = self.queue.active_count();
            let tlabel = if active > 0 { format!("Transfers ({active})") } else { "Transfers".into() };
            if tool_button(ui, Icon::Transfers, &tlabel, true).clicked() {
                acts.push(Action::ShowTransfers);
            }
            if !edit {
                let more = tool_button(ui, Icon::Caret, "More", true);
                egui::Popup::menu(&more).show(|ui| {
                    if ui.add_enabled(file.is_some(), egui::Button::new("Edit")).clicked() {
                        acts.extend(file.map(Action::Edit));
                    }
                    if !sync && ui.add_enabled(browsing, egui::Button::new("Synchronize…")).clicked() {
                        acts.push(Action::Synchronize(folder));
                    }
                });
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if tool_button(ui, Icon::Eject, "Disconnect", connected || self.connecting.is_some()).clicked() {
                    acts.push(Action::Disconnect);
                }
            });
        });
    }

    /// Bookmarks and recent connections, below the Quick Connect field.
    fn quick_menu(&self, ui: &mut egui::Ui, acts: &mut Vec<Action>) {
        ui.set_min_width(220.0);
        if self.bookmarks.is_empty() && self.history.is_empty() {
            ui.label(RichText::new("No bookmarks or history").color(muted()));
        }
        let room = (ui.ctx().content_rect().height() - 130.0).max(120.0);
        egui::ScrollArea::vertical().max_height(room).show(ui, |ui| {
            let recent = self.history.iter().take(10);
            for (k, bm) in self.bookmarks.iter().chain(recent).enumerate() {
                if k == self.bookmarks.len() && k > 0 {
                    ui.separator();
                }
                if ui.button(bm.display_name()).clicked() {
                    acts.push(Action::Connect(bm.clone()));
                    ui.close();
                }
            }
            // Servers with a name in the configuration of ssh.
            let id = Id::unique("ssh names");
            let now = ui.ctx().cumulative_pass_nr();
            let kept: Option<(u64, Arc<Vec<String>>)> = ui.data(|d| d.get_temp(id));
            let names = match kept {
                Some((n, v)) if n + 2 >= now => v,
                _ => Arc::new(crate::ssh_config::names()),
            };
            ui.data_mut(|d| d.insert_temp(id, (now, names.clone())));
            if !names.is_empty() {
                ui.separator();
                ui.label(RichText::new("From ~/.ssh/config").small().color(muted()));
                for n in names.iter().take(100) {
                    if ui.button(n).clicked() {
                        acts.push(Action::QuickConnect(format!("sftp://{n}")));
                        ui.close();
                    }
                }
            }
        });
    }

    /// The shared item menu used by the Action button and the right-click menu.
    pub(super) fn entry_menu(&self, ui: &mut egui::Ui, acts: &mut Vec<Action>, sel: &[RemoteEntry]) {
        let one = if let [one] = sel { Some(one.clone()) } else { None };
        let file = one.clone().filter(|e| !e.is_dir);
        let folder = one.clone().filter(|e| e.is_dir);
        let Some(s) = &self.session else { return };
        let perms = s.remote.supports_permissions();
        if ui.add_enabled(file.is_some(), egui::Button::new("Quick View").shortcut_text("Space")).on_hover_text("Look at text and pictures, and change text").clicked() {
            acts.extend(file.clone().map(Action::QuickView));
        }
        if ui.add_enabled(file.is_some(), egui::Button::new(self.edit_label())).clicked() {
            acts.extend(file.clone().map(Action::Edit));
        }
        if ui.add_enabled(!sel.is_empty(), egui::Button::new(if perms { "Info / Permissions" } else { "Info" })).clicked() {
            acts.push(Action::Info(sel.to_vec()));
        }
        ui.separator();
        if ui.add_enabled(!sel.is_empty(), egui::Button::new("Download")).clicked() {
            acts.push(Action::Download(sel.to_vec()));
        }
        if ui.add_enabled(file.is_some(), egui::Button::new("Download As…")).clicked() {
            acts.extend(file.clone().map(Action::DownloadAs));
        }
        if ui.add_enabled(!sel.is_empty(), egui::Button::new("Download To…")).clicked() {
            acts.push(Action::DownloadTo(sel.to_vec()));
        }
        if ui.button("Upload…").clicked() {
            acts.push(Action::Upload { folder: false });
        }
        if ui.button("Upload Folder…").clicked() {
            acts.push(Action::Upload { folder: true });
        }
        let label = match &folder {
            Some(e) => format!("Synchronize “{}”…", e.name),
            None => "Synchronize…".to_string(),
        };
        if ui.button(label).clicked() {
            acts.push(Action::Synchronize(folder.clone()));
        }
        ui.separator();
        if ui.button("New Folder…").clicked() {
            acts.push(Action::NewFolder);
        }
        if ui.button("New File…").clicked() {
            acts.push(Action::NewFile);
        }
        if ui.add_enabled(one.is_some(), egui::Button::new("Rename…")).clicked() {
            acts.extend(one.clone().map(Action::Rename));
        }
        if ui.add_enabled(!sel.is_empty(), egui::Button::new("Duplicate…")).clicked() {
            acts.push(Action::Duplicate(sel.to_vec()));
        }
        if ui.add_enabled(!sel.is_empty(), egui::Button::new("Delete")).clicked() {
            acts.push(Action::Delete(sel.to_vec()));
        }
        ui.separator();
        if ui.add_enabled(!sel.is_empty(), egui::Button::new("Cut").shortcut_text(keys("Ctrl+X"))).clicked() {
            acts.push(Action::Cut(sel.to_vec()));
        }
        if ui.add_enabled(!sel.is_empty(), egui::Button::new("Copy").shortcut_text(keys("Ctrl+C"))).clicked() {
            acts.push(Action::Copy(sel.to_vec()));
        }
        // Paste goes into the right-clicked folder, or the current folder. (Ctrl+V always
        // means the current folder.)
        let paste = match &folder {
            Some(e) => ui.button(self.paste_label(format!("Paste into “{}”", e.name))),
            None => ui.add(egui::Button::new(self.paste_label("Paste".into())).shortcut_text(keys("Ctrl+V"))),
        };
        if paste.clicked() {
            acts.push(Action::Paste(folder.clone().map(|e| e.path).unwrap_or_else(|| s.cwd.clone())));
        }
        ui.separator();
        self.copy_url_menu(ui, acts, one.as_ref());
        if s.bm.protocol == Protocol::Sftp && ui.button("Open Terminal Here").clicked() {
            acts.push(Action::Terminal(folder.map(|e| e.path).unwrap_or_else(|| s.cwd.clone())));
        }
        if ui.button("Refresh").clicked() {
            acts.push(Action::Refresh);
        }
    }

    /// Copy URL; for cloud storage also links that work without logging in.
    fn copy_url_menu(&self, ui: &mut egui::Ui, acts: &mut Vec<Action>, one: Option<&RemoteEntry>) {
        let signs = self.session.as_ref().is_some_and(|s| s.remote.signs_urls());
        let Some(file) = one.filter(|e| signs && !e.is_dir) else {
            if ui.add_enabled(one.is_some(), egui::Button::new("Copy URL")).clicked() {
                acts.extend(one.cloned().map(Action::CopyUrl));
            }
            return;
        };
        ui.menu_button("Copy URL", |ui| {
            if ui.button("URL").clicked() {
                acts.push(Action::CopyUrl(file.clone()));
            }
            for (label, secs) in [("1 Hour", 3600), ("24 Hours", 86_400), ("1 Week", 604_800)] {
                let b = ui.button(format!("Pre-Signed URL (Expires in {label})"));
                if b.on_hover_text("Anyone with this link can download the file until then, without logging in").clicked() {
                    acts.push(Action::CopySignedUrl(file.clone(), secs));
                }
            }
        });
    }
}
