//! The server's side of the window: path bar, file list, bookmarks and history, and the
//! status bar.

use super::*;

/// A click changed the selection: what's selected now, and the row to start from when
/// selecting more with Shift.
type Selected = (HashSet<String>, Option<usize>);

impl CyberTuxApp {
    pub(super) fn path_bar(&mut self, ui: &mut egui::Ui, acts: &mut Vec<Action>) {
        ui.horizontal(|ui| {
            let bm_on = self.view == View::Bookmarks;
            let hi_on = self.view == View::History;
            if icons::icon_button(ui, Icon::Book, bm_on, true, "Bookmarks").clicked() {
                acts.push(Action::SetView(View::Bookmarks));
            }
            // The narrow half of a small window: only what's needed most.
            let tight = ui.available_width() < 400.0;
            if !tight && icons::icon_button(ui, Icon::Clock, hi_on, true, "History").clicked() {
                acts.push(Action::SetView(View::History));
            }
            ui.separator();
            let browsing = self.browsing();
            let (can_back, can_fwd, cwd) = match &self.session {
                Some(s) => (!s.back.is_empty(), !s.fwd.is_empty(), s.cwd.clone()),
                None => (false, false, String::new()),
            };
            if icons::icon_button(ui, Icon::Back, false, browsing && can_back, "Back").clicked() {
                acts.push(Action::Back);
            }
            if !tight && icons::icon_button(ui, Icon::Forward, false, browsing && can_fwd, "Forward").clicked() {
                acts.push(Action::Forward);
            }
            let up_hot = self.move_hover.is_some() && self.move_hover.as_deref() == Some(parent_path(&cwd).as_str()) && self.drag_items.is_some();
            let up = icons::icon_button(ui, Icon::Up, up_hot, browsing && cwd != "/", "Enclosing Folder (drop items here to move them up)");
            self.up_rect = (browsing && cwd != "/").then_some(up.rect);
            if up.clicked() {
                acts.push(Action::Up);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let width = match ui.available_width() {
                    w if w < 260.0 => 80.0,
                    w if w < 420.0 => 110.0,
                    _ => 180.0,
                };
                if self.view != View::Browser {
                    self.bookmark_search(ui, acts, width);
                    ui.add_enabled_ui(false, |ui| {
                        let w = ui.available_width() - 4.0;
                        egui::ComboBox::from_id_salt("pathcombo_off").width(w.max(60.0)).truncate().selected_text("—").show_ui(ui, |_| {});
                    });
                    return;
                }
                self.file_search(ui, acts, width);
                ui.add_enabled_ui(browsing, |ui| self.path_field(ui, acts, &cwd));
            });
        });
    }

    /// The folder that's open: type another one, or choose one it's in.
    pub(super) fn path_field(&mut self, ui: &mut egui::Ui, acts: &mut Vec<Action>, cwd: &str) {
        ui.spacing_mut().item_spacing.x = 0.0;
        let list = icons::icon_button(ui, Icon::Caret, false, true, "Folders above this one");
        egui::Popup::menu(&list).show(|ui| {
            let mut p = cwd.to_string();
            loop {
                if ui.selectable_label(p == cwd, p.clone()).clicked() && p != cwd {
                    acts.push(Action::GoTo(p.clone()));
                    ui.close();
                }
                if p == "/" || p.is_empty() {
                    break;
                }
                p = parent_path(&p);
            }
        });
        let mut shown = self.typed_path.clone().unwrap_or_else(|| cwd.to_string());
        let w = (ui.available_width() - 4.0).max(60.0);
        let r = ui.add(TextEdit::singleline(&mut shown).id(Id::unique("path_field")).hint_text("—").desired_width(w)).on_hover_text("Type a folder and press Enter to go there");
        if r.has_focus() {
            self.typed_path = Some(shown);
        } else if r.lost_focus() {
            let enter = ui.input(|i| key(i, Key::Enter));
            self.typed_path = None;
            let to = shown.trim();
            if enter && !to.is_empty() && to != cwd {
                acts.push(Action::GoTo(if to.starts_with('/') { to.to_string() } else { format!("{}/{to}", cwd.trim_end_matches('/')) }));
            }
        } else {
            self.typed_path = None;
        }
    }

    pub(super) fn bookmark_search(&mut self, ui: &mut egui::Ui, acts: &mut Vec<Action>, width: f32) {
        let field = TextEdit::singleline(&mut self.bookmark_filter).id(Id::unique("bookmark_search")).hint_text("Search").desired_width(width);
        let r = ui.add(field).on_hover_text("Type to find a bookmark by its name, server or username");
        if std::mem::take(&mut self.focus_search) {
            r.request_focus();
        }
        // The field gives up the focus on Esc.
        if (r.has_focus() || r.lost_focus()) && ui.input(|i| i.key_pressed(Key::Escape)) {
            self.bookmark_filter.clear();
        }
        if r.changed() {
            // The first one that fits, so Enter connects to it.
            self.selected_bookmark = self.shown_bookmarks(false).first().map(|b| b.id);
        }
        if r.lost_focus() && ui.input(|i| key(i, Key::Enter)) && self.view == View::Bookmarks {
            let list = self.shown_bookmarks(false);
            if let Some(b) = list.iter().find(|b| Some(b.id) == self.selected_bookmark) {
                acts.push(Action::Connect(b.clone()));
            }
        }
    }

    pub(super) fn file_search(&mut self, ui: &mut egui::Ui, acts: &mut Vec<Action>, width: f32) {
        let browsing = self.browsing();
        let id = Id::unique("search_field");
        let r = ui
            .add_enabled(browsing, TextEdit::singleline(&mut self.filter).id(id).hint_text("Search").desired_width(width))
            .on_hover_text("Type to filter this folder. Press Enter to search all subfolders too. * and ? stand for any characters.");
        if std::mem::take(&mut self.focus_search) && browsing {
            r.request_focus();
        }
        if r.changed() && self.session.as_ref().is_some_and(|s| s.search.is_some()) {
            // Typing something else goes back to filtering the folder.
            let typed = std::mem::take(&mut self.filter);
            self.close_search();
            self.filter = typed;
        }
        if r.lost_focus() && ui.input(|i| key(i, Key::Enter)) {
            acts.push(Action::Search);
        }
        if (r.has_focus() || r.lost_focus()) && ui.input(|i| i.key_pressed(Key::Escape)) {
            self.filter.clear();
            self.close_search();
        }
    }

    pub(super) fn status_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if self.connecting.is_some() || self.session.as_ref().is_some_and(|s| s.loading) {
                ui.spinner();
            }
            ui.label(RichText::new(&self.status).size(12.0));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if let Some(s) = &self.session {
                    let secure = !matches!(s.bm.protocol, Protocol::Ftp | Protocol::WebDav)
                        && !(s.bm.protocol.is_cloud() && crate::cloud::base_url(&s.bm).starts_with("http://"));
                    ui.label(RichText::new(s.bm.subtitle()).size(12.0).color(muted()));
                    let (r, resp) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
                    icons::paint(ui.painter(), r, if secure { Icon::Lock } else { Icon::Unlock }, if secure { success() } else { error() });
                    resp.on_hover_text(if secure { "Encrypted connection" } else { "Unencrypted connection: passwords are sent in plain text" });
                }
                if !self.edits.is_empty() {
                    let names: Vec<String> = self.edits.iter().map(|w| file_name(&w.remote_path)).collect();
                    let b = ui.add(egui::Label::new(RichText::new(format!("Editing {}    ", plural(names.len(), "file"))).size(12.0).color(muted())).sense(Sense::click()));
                    caret(ui, b.rect.right() - 5.0, b.rect.center().y, muted());
                    egui::Popup::menu(&b).show(|ui| self.edits_menu(ui));
                    b.on_hover_cursor(egui::CursorIcon::PointingHand);
                }
                for w in &self.watches {
                    let state = w.status.lock().unwrap().clone();
                    let (r, resp) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::click());
                    icons::paint(ui.painter(), r, Icon::Sync, if state == "Up to date" { success() } else { accent() });
                    if resp.on_hover_text(format!("Keeping {} up to date with {}\n{state}\n\nClick to show the Transfers window, where you can stop it.", w.remote_dir, w.local.display())).clicked() {
                        self.transfers_open = true;
                    }
                }
                let active: Vec<_> = self.queue.items.iter().filter(|t| t.is_active()).collect();
                if !active.is_empty() && !self.transfers_open {
                    let speed: f64 = active.iter().map(|t| t.speed()).sum();
                    ui.label(RichText::new(format!("{} · {}/s", plural(active.len(), "transfer"), fmt_size(speed as u64))).size(12.0).color(accent()));
                }
                let picked = if self.on_local() {
                    self.local.summary()
                } else if self.browsing() {
                    selection_summary(&self.selected_entries())
                } else {
                    None
                };
                if let Some(t) = picked {
                    ui.label(RichText::new(t).size(12.0).color(muted()));
                }
                let filtering = self.browsing() && !self.filter.trim().is_empty();
                if let Some(s) = self.session.as_ref().filter(|s| filtering && s.search.is_none()) {
                    let total = s.entries.iter().filter(|e| self.settings.show_hidden || !hidden_name(&e.name)).count();
                    ui.label(RichText::new(format!("{} of {total} shown · Enter searches subfolders", self.visible_entries().len())).size(12.0).color(accent()));
                }
            });
        });
    }

    // ------------------------------------------------------------------ the file list

    pub(super) fn browser(&mut self, ui: &mut egui::Ui, acts: &mut Vec<Action>) {
        let reveal = self.reveal.take();
        self.page = ((ui.available_height() / 26.0) as usize).saturating_sub(2);
        let Some(sess) = &self.session else {
            self.welcome(ui, acts);
            return;
        };
        let entries = self.visible_entries();
        let selected = sess.selected.clone();
        let search_root = sess.search.as_ref().map(|f| f.root.clone());
        if let Some(f) = &sess.search {
            search_banner(ui, f, entries.len(), acts);
        }
        self.remote_rect = ui.max_rect();
        let dim = self.on_local();
        let show_perms = sess.remote.supports_permissions();
        let mut new_sel: Option<Selected> = None;
        let mut clicked = None;
        let mut touched = false;
        let drop_hover = match &self.drop_at {
            Some(DropAt::Remote(p)) => Some(p.clone()),
            _ => None,
        };
        let move_hover = self.move_hover.clone();
        let cut_paths: HashSet<String> = match self.clip_items() {
            Some((v, true)) => v.iter().map(|e| e.path.clone()).collect(),
            _ => HashSet::new(),
        };
        // The items the menu of a row is about. The rows can change while it's open.
        let mut picked = self.picked.remote.clone();
        let mut drag_start: Option<Arc<Vec<RemoteEntry>>> = None;
        let mut drop_targets: Vec<(egui::Rect, String)> = Vec::new();
        let mods = ui.input(|i| i.modifiers);
        // A row together with the other selected ones, or just that row.
        let with_row = |e: &RemoteEntry| -> Arc<Vec<RemoteEntry>> {
            if selected.contains(&e.path) { self.selected_entries() } else { Arc::new(vec![e.clone()]) }
        };

        let mut sort_click: Option<SortCol> = None;
        let avail = ui.available_size();
        // With little room, leave out what matters least.
        let show_perms = show_perms && avail.x > 480.0;
        let results = search_root.is_some();
        let mut saved = self.settings.columns;
        let mut resized = false;
        // Columns after the filename: (index of the saved width, title, sort order).
        let mut cols: Vec<(usize, &str, SortCol)> = vec![(0, "Size", SortCol::Size), (1, "Modified", SortCol::Modified)];
        if results {
            cols.insert(0, (3, "Folder", SortCol::Folder));
        }
        if show_perms {
            cols.push((2, "Permissions", SortCol::Permissions));
        }
        let widths = fit_columns(ui, avail.x, &cols.iter().map(|c| saved[c.0]).collect::<Vec<_>>());
        let mut table = TableBuilder::new(ui)
            .id_salt("files")
            .striped(false)
            .sense(Sense::click_and_drag())
            .cell_layout(Layout::left_to_right(Align::Center));
        for w in &widths {
            table = table.column(Column::exact(*w).clip(true));
        }
        table = table.auto_shrink([false, true]).min_scrolled_height(avail.y - 30.0).max_scroll_height(f32::INFINITY);
        if let Some(row) = reveal.filter(|_| !entries.is_empty()) {
            // The row that was asked for, or else the first selected one.
            if let Some(k) = Some(row).filter(|r| *r < entries.len()).or_else(|| entries.iter().position(|e| selected.contains(&e.path))) {
                table = table.scroll_to_row(k, None);
            }
        }
        let sort = self.sort;
        let asc = self.sort_asc;

        table
            .header(24.0, |mut h| {
                let mut head = |h: &mut egui_extras::TableRow, label: &str, c: SortCol, edge: Option<(usize, f32)>| {
                    h.col(|ui| {
                        if let Some((k, shown)) = edge {
                            resized |= column_edge(ui, ("files", k), &mut saved[k], shown);
                        }
                        let r = ui.add(egui::Label::new(RichText::new(label).strong()).sense(Sense::click()));
                        if r.clicked() {
                            sort_click = Some(c);
                        }
                        if sort == c {
                            let (ar, _) = ui.allocate_exact_size(Vec2::splat(12.0), Sense::hover());
                            icons::paint(ui.painter(), ar, if asc { Icon::SortUp } else { Icon::SortDown }, muted());
                        }
                    });
                };
                head(&mut h, "Filename", SortCol::Name, None);
                for (n, (k, label, c)) in cols.iter().enumerate() {
                    head(&mut h, label, *c, Some((*k, widths[n + 1])));
                }
            })
            .body(|body| {
                body.rows(22.0, entries.len(), |mut row| {
                    let i = row.index();
                    let e = &entries[i];
                    let target = e.is_dir && (drop_hover.as_deref() == Some(e.path.as_str()) || move_hover.as_deref() == Some(e.path.as_str()));
                    let is_sel = selected.contains(&e.path);
                    row.set_selected((is_sel && !dim) || target);
                    let faint = dim && is_sel;
                    let cut = cut_paths.contains(&e.path);
                    row.col(|ui| {
                        shade(ui, faint);
                        let (r, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                        icons::paint(ui.painter(), r, if e.is_dir { Icon::Folder } else { Icon::File }, muted());
                        if cut {
                            // Cut items look faded until they're pasted, like in a file manager.
                            ui.painter().rect_filled(r, CornerRadius::ZERO, bg().gamma_multiply(0.6));
                        }
                        ui.add_space(4.0);
                        if cut {
                            ui.label(RichText::new(&e.name).color(Color32::from_gray(150)).italics());
                        } else {
                            ui.label(&e.name);
                        }
                    });
                    if let Some(root) = &search_root {
                        row.col(|ui| {
                            shade(ui, faint);
                            let rel = sync::rel_to(root, &parent_path(&e.path));
                            ui.label(RichText::new(if rel.is_empty() { "." } else { &rel }).color(muted())).on_hover_text(parent_path(&e.path));
                        });
                    }
                    row.col(|ui| {
                        shade(ui, faint);
                        ui.label(RichText::new(e.size.map(fmt_size).unwrap_or_else(|| "--".into())).color(muted()));
                    });
                    row.col(|ui| {
                        shade(ui, faint);
                        ui.label(RichText::new(e.modified.map(fmt_time).unwrap_or_default()).color(muted()));
                    });
                    if show_perms {
                        row.col(|ui| {
                            shade(ui, faint);
                            ui.label(RichText::new(e.permissions.map(|p| fmt_perms(p, e.is_dir)).unwrap_or_default()).monospace().color(muted()));
                        });
                    }
                    let resp = row.response();
                    if e.is_dir {
                        drop_targets.push((resp.interact_rect, e.path.clone()));
                    }
                    touched |= resp.clicked() || resp.secondary_clicked() || resp.drag_started();
                    if resp.drag_started_by(egui::PointerButton::Primary) {
                        // Drag the whole selection if this row is part of it, else just this row.
                        if !is_sel {
                            new_sel = Some((HashSet::from([e.path.clone()]), Some(i)));
                        }
                        drag_start = Some(with_row(e));
                    }
                    if resp.secondary_clicked() {
                        picked = with_row(e);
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
                            // With Shift: everything from where the last selection started. The
                            // list can have changed since, so look that up now.
                            let from = sess.anchor.as_ref().filter(|_| mods.shift).and_then(|a| entries.iter().position(|e| e.path == *a)).unwrap_or(i);
                            (entries[from.min(i)..=from.max(i)].iter().map(|e| e.path.clone()).collect(), Some(from))
                        });
                    }
                    if resp.double_clicked() {
                        acts.push(Action::Open(e.clone()));
                    }
                    resp.context_menu(|ui| {
                        if let [one] = &picked[..] {
                            if one.is_dir {
                                if ui.button("Open").clicked() {
                                    acts.push(Action::Open(one.clone()));
                                }
                                ui.separator();
                            }
                            if results {
                                if ui.button("Show in Folder").clicked() {
                                    acts.push(Action::ShowInFolder(one.clone()));
                                }
                                ui.separator();
                            }
                        }
                        self.entry_menu(ui, acts, &picked);
                    });
                });
            });

        // Click on empty space clears selection; right-click offers folder actions.
        let rest = ui.allocate_response(ui.available_size().max(Vec2::new(1.0, 1.0)), Sense::click());
        if rest.clicked() {
            new_sel = Some((HashSet::new(), None));
        }
        if entries.is_empty() {
            self.empty_message(ui);
        }
        let paste = self.paste_label("Paste".into());
        let cwd_now = sess.cwd.clone();
        rest.context_menu(|ui| {
            if ui.add(egui::Button::new(paste).shortcut_text(keys("Ctrl+V"))).clicked() {
                acts.push(Action::Paste(cwd_now.clone()));
            }
            ui.separator();
            if ui.button("New Folder…").clicked() {
                acts.push(Action::NewFolder);
            }
            if ui.button("New File…").clicked() {
                acts.push(Action::NewFile);
            }
            if ui.button("Upload…").clicked() {
                acts.push(Action::Upload { folder: false });
            }
            if ui.button("Upload Folder…").clicked() {
                acts.push(Action::Upload { folder: true });
            }
            if ui.button("Synchronize…").clicked() {
                acts.push(Action::Synchronize(None));
            }
            if ui.button("Refresh").clicked() {
                acts.push(Action::Refresh);
            }
        });

        if touched || rest.clicked() || rest.secondary_clicked() {
            self.local_active = false;
        }
        self.picked.remote = picked;
        if let Some(c) = sort_click {
            self.sort_asc = if self.sort == c { !self.sort_asc } else { true };
            self.sort = c;
        }
        self.drop_targets = drop_targets;
        self.settings.columns = saved;
        if resized {
            self.save_settings();
        }
        if let (Some((s, a)), Some(sess)) = (new_sel, &mut self.session) {
            let path = |k: usize| entries.get(k).map(|e| e.path.clone());
            sess.selected = Arc::new(s);
            sess.anchor = a.and_then(path);
            sess.cursor = clicked.and_then(path).or_else(|| sess.anchor.clone());
        }
        if let (Some(items), Some(s)) = (drag_start, &self.session) {
            self.drag_items = Some(Dragged { items, remote: s.remote.clone(), from: s.bm.display_name() });
        }
    }

    /// Why there's nothing to see.
    pub(super) fn empty_message(&self, ui: &egui::Ui) {
        let Some(s) = &self.session else { return };
        let (msg, color) = match &s.search {
            Some(f) if f.running => return,
            Some(_) => ("Nothing found".to_string(), muted()),
            None if s.loading => return,
            None => match &s.failed {
                Some(why) => (format!("This folder can't be shown.\n{why}"), error()),
                None if !self.filter.trim().is_empty() => {
                    (format!("Nothing in this folder matches “{}”.\nPress Enter in the search field to look in subfolders too.", self.filter.trim()), muted())
                }
                None if s.entries.is_empty() => ("Empty folder".to_string(), muted()),
                None => ("Only hidden files. Choose View → Show Hidden Files to see them.".to_string(), muted()),
            },
        };
        let galley = ui.painter().layout(msg, egui::FontId::proportional(13.0), color, self.remote_rect.width() - 40.0);
        ui.painter().galley(self.remote_rect.center() - galley.size() / 2.0, galley, color);
    }

    /// Dragging items inside the file list: highlight the folder under the pointer, show
    /// what will happen next to the pointer, and move the items when the button is released.
    pub(super) fn internal_drag(&mut self, ctx: &egui::Context, acts: &mut Vec<Action>) {
        let Some(drag) = self.drag_items.clone() else {
            if self.local.drag.is_none() {
                self.move_hover = None;
            }
            return;
        };
        let items = &drag.items;
        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.drag_items = None;
            self.move_hover = None;
            self.local.hover = None;
            return;
        }
        let let_go = ctx.input(|i| i.pointer.primary_released() || !i.pointer.primary_down());
        let Some(sess) = self.session.as_ref().filter(|_| self.view == View::Browser) else {
            // On the way to another tab.
            if let_go {
                self.drag_items = None;
            }
            ctx.request_repaint();
            return;
        };
        let cwd = sess.cwd.clone();
        let cloud = sess.bm.protocol.is_cloud();
        let pos = ctx.pointer_latest_pos();
        let what = count_label(&items.iter().map(|e| e.name.as_str()).collect::<Vec<_>>());
        let folder_name = |t: &str| if t == "/" { "/".to_string() } else { file_name(t) };
        if !Arc::ptr_eq(&drag.remote, &sess.remote) {
            // Another server, in another tab.
            let folder = self.hall.over_server().or_else(|| pos.filter(|p| self.remote_rect.contains(*p)).map(|p| self.drop_targets.iter().find(|(r, _)| r.contains(p)).map_or(cwd, |(_, d)| d.clone())));
            let target = folder.filter(|d| !(cloud && d == "/"));
            self.move_hover = target.clone();
            let cut = ctx.input(|i| i.modifiers.shift);
            let text = match &target {
                Some(t) => format!("{} {what} from {} into “{}”", if cut { "Move" } else { "Copy" }, drag.from, folder_name(t)),
                None => format!("Drag {what} onto a folder"),
            };
            drag_label(ctx, pos, text, target.is_some());
            if let_go {
                self.drag_items = None;
                self.move_hover = None;
                if let Some(t) = target {
                    acts.push(Action::CopyFrom(drag, t, cut));
                }
            }
            ctx.request_repaint();
            return;
        }
        // A folder can't be dropped into itself or into one of the dragged folders.
        let invalid = |p: &str| items.iter().any(|e| p == e.path || p.starts_with(&format!("{}/", e.path)));
        let mut target = pos
            .and_then(|p| self.drop_targets.iter().find(|(r, _)| r.contains(p)).map(|(_, d)| d.clone()))
            .or_else(|| self.hall.over_server())
            .filter(|d| !invalid(d) && *d != cwd);
        // Dragged onto the local pane: download into that folder.
        let here = pos.filter(|p| self.local.rect.contains(*p)).map(|p| self.local.folder_at(p)).or_else(|| self.hall.over_here());
        if let Some(dir) = here.filter(|_| self.settings.local_pane || self.settings.hall) {
            self.move_hover = None;
            self.local.hover = Some(dir.clone());
            let name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| dir.display().to_string());
            drag_label(ctx, pos, format!("Download {} into “{name}”", count_label(&items.iter().map(|e| e.name.as_str()).collect::<Vec<_>>())), true);
            if ctx.input(|i| i.pointer.primary_released() || !i.pointer.primary_down()) {
                self.drag_items = None;
                self.local.hover = None;
                acts.push(Action::DownloadInto(items.to_vec(), dir));
            }
            ctx.request_repaint();
            return;
        }
        self.local.hover = None;
        let mut via_up = false;
        if target.is_none() {
            if let (Some(p), Some(r)) = (pos, self.up_rect) {
                let parent = parent_path(&cwd);
                // Items can't be moved up to the bucket list of cloud storage.
                if r.contains(p) && !(cloud && parent == "/") {
                    target = Some(parent);
                    via_up = true;
                }
            }
        }
        self.move_hover = target.clone();

        let copy = ctx.input(|i| i.modifiers.command);
        let verb = if copy { "Copy" } else { "Move" };
        let text = match &target {
            Some(t) if via_up => format!("{verb} {what} up to “{}”", folder_name(t)),
            Some(t) => format!("{verb} {what} into “{}”", folder_name(t)),
            None => format!("Drag {what} onto a folder ({} to copy, Esc to cancel)", if cfg!(target_os = "macos") { "Cmd" } else { "Ctrl" }),
        };
        drag_label(ctx, pos, text, target.is_some());

        if ctx.input(|i| i.pointer.primary_released() || !i.pointer.primary_down()) {
            self.drag_items = None;
            self.move_hover = None;
            if let Some(t) = target {
                acts.push(if copy { Action::CopyInto(items.to_vec(), t) } else { Action::Move(items.to_vec(), t, false) });
            }
        }
        ctx.request_repaint();
    }

    fn welcome(&mut self, ui: &mut egui::Ui, acts: &mut Vec<Action>) {
        ui.vertical_centered(|ui| {
            ui.add_space(ui.available_height() * 0.2);
            ui.add(egui::Image::new(&self.logo).fit_to_exact_size(Vec2::splat(96.0)));
            ui.add_space(8.0);
            if let Some(c) = &self.connecting {
                ui.horizontal(|ui| {
                    ui.add_space((ui.available_width() - 200.0) / 2.0);
                    ui.spinner();
                    ui.label(format!("Connecting to {c}…"));
                });
            } else {
                ui.label(RichText::new("Not connected").size(16.0).color(muted()));
                ui.add_space(8.0);
                if ui.button("Open Connection…").clicked() {
                    acts.push(Action::OpenConnection);
                }
            }
        });
    }

    // ------------------------------------------------------------------ bookmarks & history

    /// The bookmarks (or history) that fit what's in the search field.
    pub(super) fn shown_bookmarks(&self, history: bool) -> Vec<Bookmark> {
        let q = self.bookmark_filter.trim();
        let fits = |b: &&Bookmark| q.is_empty() || [b.display_name(), b.url(), b.username.clone(), b.folder.clone()].iter().any(|s| sync::name_matches(q, s));
        let mut all: Vec<Bookmark> = (if history { &self.history } else { &self.bookmarks }).iter().filter(fits).cloned().collect();
        if !history {
            // Those without a folder first; otherwise in the order they were made.
            all.sort_by(|a, b| (!a.folder.is_empty()).cmp(&!b.folder.is_empty()).then_with(|| natural_cmp(&a.folder, &b.folder)));
        }
        all
    }

    pub(super) fn bookmark_list(&mut self, ui: &mut egui::Ui, acts: &mut Vec<Action>, history: bool) {
        let list = self.shown_bookmarks(history);
        let filtered = !self.bookmark_filter.trim().is_empty();
        egui::Panel::bottom(if history { "hist_bar" } else { "bm_bar" })
            .frame(egui::Frame::new().fill(list_bg(toolbar_bg())).inner_margin(4.0).stroke(Stroke::new(1.0, border())))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    if history {
                        if ui.button("Clear History").clicked() {
                            acts.push(Action::ClearHistory);
                        }
                    } else {
                        if icons::icon_button(ui, Icon::Plus, false, true, "New Bookmark").clicked() {
                            acts.push(Action::NewBookmark);
                        }
                        let sel = self.current_bookmark();
                        if icons::icon_button(ui, Icon::Pencil, false, sel.is_some(), "Edit Bookmark").clicked() {
                            acts.extend(sel.map(Action::EditBookmark));
                        }
                        if icons::icon_button(ui, Icon::Minus, false, sel.is_some(), "Delete Bookmark").clicked() {
                            acts.extend(sel.map(Action::DeleteBookmark));
                        }
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(RichText::new(format!("{} {}", list.len(), match (history, list.len()) { (true, _) => "Recent", (false, 1) => "Bookmark", _ => "Bookmarks" })).color(muted()));
                    });
                });
            });
        egui::CentralPanel::default().frame(egui::Frame::new().fill(list_bg(bg()))).show(ui, |ui| {
            if list.is_empty() {
                ui.vertical_centered(|ui| {
                    ui.add_space(60.0);
                    ui.label(RichText::new(if filtered { "Nothing found" } else if history { "No recent connections" } else { "No bookmarks yet" }).size(15.0).color(muted()));
                    if !history && !filtered {
                        ui.add_space(6.0);
                        if ui.button("New Bookmark").clicked() {
                            acts.push(Action::NewBookmark);
                        }
                        ui.add_space(2.0);
                        if ui.button("Import From FileZilla, WinSCP or Cyberduck…").clicked() {
                            acts.push(Action::Import);
                        }
                    }
                });
                return;
            }
            let mut touched = false;
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                let reveal = self.reveal.take();
                let mut folder = "";
                for (k, bm) in list.iter().enumerate() {
                    if !history && bm.folder != folder {
                        folder = &bm.folder;
                        self.folder_header(ui, folder, list.iter().filter(|b| b.folder == *folder).count());
                    }
                    if !history && self.is_folded(&bm.folder) {
                        continue;
                    }
                    let selected = !history && self.selected_bookmark == Some(bm.id);
                    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 58.0), Sense::hover());
                    // Its menu belongs to the bookmark, not to the place in the list.
                    let resp = ui.interact(rect, Id::unique(("bookmark", history, bm.id)), Sense::click());
                    if reveal == Some(k) {
                        ui.scroll_to_rect(rect, None);
                    }
                    bookmark_row(ui, rect, bm, selected, resp.hovered());
                    if resp.clicked() || resp.secondary_clicked() {
                        touched = true;
                        if !history {
                            self.selected_bookmark = Some(bm.id);
                        }
                    }
                    if resp.double_clicked() {
                        acts.push(Action::Connect(bm.clone()));
                    }
                    resp.context_menu(|ui| {
                        if ui.button("Connect").clicked() {
                            acts.push(Action::Connect(bm.clone()));
                        }
                        ui.separator();
                        if !history {
                            if ui.button("Edit Bookmark").clicked() {
                                acts.push(Action::EditBookmark(bm.id));
                            }
                            if ui.button("Duplicate Bookmark").clicked() {
                                acts.push(Action::DuplicateBookmark(bm.id));
                            }
                            self.folder_menu(ui, bm.id);
                            if ui.button("Delete Bookmark").clicked() {
                                acts.push(Action::DeleteBookmark(bm.id));
                            }
                        } else if ui.button("Add to Bookmarks").clicked() {
                            let b = Bookmark { id: Uuid::new_v4(), ..bm.clone() };
                            let password = self.session_secrets.get(&bm.id).cloned().unwrap_or_default();
                            self.bm_editor = Some(BookmarkEditor::new(b, password, true));
                        }
                    });
                }
                let rest = ui.allocate_response(ui.available_size().max(Vec2::splat(1.0)), Sense::click());
                touched |= rest.clicked();
            });
            if touched {
                self.local_active = false;
            }
        });
    }
}

fn bookmark_row(ui: &egui::Ui, rect: egui::Rect, bm: &Bookmark, selected: bool, hovered: bool) {
    let p = ui.painter();
    if selected {
        p.rect_filled(rect, CornerRadius::ZERO, select_bg());
    } else if hovered {
        p.rect_filled(rect, CornerRadius::ZERO, hover_bg());
    }
    p.line_segment([rect.left_bottom(), rect.right_bottom()], Stroke::new(1.0, line()));
    let icon_rect = egui::Rect::from_min_size(rect.min + Vec2::new(10.0, 9.0), Vec2::splat(40.0));
    p.rect_filled(icon_rect, CornerRadius::same(6), protocol_color(bm.protocol));
    let size = match bm.protocol.short().len() {
        0..=4 => 11.0,
        5..=6 => 9.0,
        _ => 7.5,
    };
    p.text(icon_rect.center(), egui::Align2::CENTER_CENTER, bm.protocol.short(), egui::FontId::proportional(size), Color32::WHITE);
    let x = rect.min.x + 62.0;
    let room = rect.max.x - x - 8.0;
    let line = |y: f32, s: String, size: f32, color: Color32| {
        let mut job = egui::text::LayoutJob::simple_singleline(s, egui::FontId::proportional(size), color);
        job.wrap = egui::text::TextWrapping::truncate_at_width(room);
        p.galley(egui::pos2(x, rect.min.y + y), p.layout_job(job), color);
    };
    line(8.0, bm.display_name(), 14.0, text());
    line(26.0, bm.url(), 12.0, muted());
    if !bm.username.is_empty() {
        line(41.0, bm.username.clone(), 11.0, muted());
    }
}

/// The strip above the search results.
fn search_banner(ui: &mut egui::Ui, f: &Search, shown: usize, acts: &mut Vec<Action>) {
    egui::Panel::top("search_banner").frame(egui::Frame::new().fill(toolbar_bg()).inner_margin(egui::Margin::symmetric(8, 5))).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("Close").on_hover_text("Back to the folder (Esc)").clicked() {
                    acts.push(Action::CloseSearch);
                }
                if f.running {
                    if ui.button("Stop").clicked() {
                        f.cancel.store(true, Ordering::Relaxed);
                    }
                    ui.spinner();
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    let state = if f.running { format!("searching… {}", plural(f.folders, "folder")) } else { f.note.clone().unwrap_or_else(|| format!("{} searched", plural(f.folders, "folder"))) };
                    let place = if f.root == "/" { "the whole server".to_string() } else { format!("“{}”", file_name(&f.root)) };
                    ui.add(egui::Label::new(format!("{} for “{}” in {place} and its subfolders ({state})", plural(shown, "result"), f.query)).truncate());
                });
            });
        });
    });
}
