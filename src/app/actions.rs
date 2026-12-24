//! Everything the user can choose from a menu, button or shortcut.

use super::*;

impl CyberTuxApp {
    pub(super) fn apply(&mut self, action: Action) {
        match action {
            Action::OpenConnection => {
                let bm = Bookmark { save_secret: false, ..Default::default() };
                self.connect_dlg = Some(ConnectDialog { port: port_text(bm.port), bm, password: String::new(), anonymous: false, more: false, error: None });
            }
            Action::QuickConnect(s) => {
                let s = s.trim().to_string();
                if s.is_empty() {
                    return;
                }
                if let Some(b) = self.bookmarks.iter().find(|b| b.display_name() == s).cloned() {
                    self.connect_to(b, None);
                } else if let Some((b, pw)) = parse_url_secret(&s, None) {
                    let b = Bookmark { save_secret: false, ..b };
                    self.connect_to(b, pw);
                } else {
                    self.error = Some((format!("Cannot understand “{s}”. Use e.g. sftp://user@host or ftp://host"), false));
                }
            }
            Action::Connect(b) => self.connect_to(b, None),
            Action::NewTab => self.new_tab(),
            Action::ShowTab(i) => self.show_tab(i),
            Action::CloseTab(i) => self.close_tab(i),
            Action::TurnTab(on) => {
                let n = self.tabs.len();
                self.show_tab((self.tab + if on { 1 } else { n - 1 }) % n);
            }
            Action::SameInNewTab => {
                if let Some(s) = &self.session {
                    let bm = Bookmark { path: s.cwd.clone(), ..s.bm.clone() };
                    self.connect_to(bm, None);
                }
            }
            Action::CopyFrom(d, dest, cut) => self.copy_from(&d.remote, d.from, d.items.to_vec(), dest, cut),
            Action::Disconnect if self.connecting.is_some() => self.cancel_connecting(),
            Action::Disconnect => self.disconnect(),
            Action::Reconnect => {
                // The same connection gets a new line to the server, so everything that uses
                // it (transfers, folders that are kept up to date) goes on.
                self.error = None;
                if let Some(s) = &self.session {
                    let (remote, dir) = (s.remote.clone(), s.target());
                    self.status = "Reconnecting…".into();
                    self.said = Some(Instant::now());
                    let handle = self.rt.clone();
                    handle.spawn(async move { remote.hang_up().await });
                    self.list(dir, vec![]);
                }
            }
            Action::Refresh => self.refresh(),
            Action::GoTo(d) => self.go(d),
            Action::Back | Action::Forward | Action::Up if self.session.as_ref().is_some_and(|s| s.search.is_some()) => self.close_search(),
            Action::Back | Action::Forward => {
                let back = matches!(action, Action::Back);
                self.filter.clear();
                if let Some(s) = &mut self.session {
                    let from = s.target();
                    if s.nav_undo.is_none() {
                        s.nav_undo = Some((s.back.clone(), s.fwd.clone()));
                    }
                    let (take, put) = if back { (&mut s.back, &mut s.fwd) } else { (&mut s.fwd, &mut s.back) };
                    match take.pop() {
                        Some(d) => {
                            put.push(from);
                            self.list(d, vec![]);
                        }
                        None if s.opening.is_none() => s.nav_undo = None,
                        None => {}
                    }
                }
            }
            Action::Up => {
                self.filter.clear();
                if let Some(s) = &mut self.session {
                    let from = s.target();
                    if from != "/" {
                        s.start_nav();
                        s.back.push(s.cwd.clone());
                        s.fwd.clear();
                        self.list(parent_path(&from), vec![from]);
                    }
                }
            }
            Action::Open(e) => {
                if e.is_dir {
                    self.go(e.path);
                } else {
                    let dir = self.download_dir();
                    self.download(vec![e], dir);
                }
            }
            Action::Download(v) => {
                let dir = self.download_dir();
                self.download(v, dir);
            }
            Action::DownloadInto(v, dir) => self.download(v, dir),
            Action::DownloadTo(v) => {
                let send = self.send();
                let Some(remote) = self.session.as_ref().map(|s| s.remote.clone()) else { return };
                let start = self.download_dir();
                std::thread::spawn(move || {
                    if let Some(d) = rfd::FileDialog::new().set_title("Download To").set_directory(start).pick_folder() {
                        send(Event::PickedDownloadDir(remote, d, v));
                    }
                });
            }
            Action::Upload { folder } => {
                if let Some(s) = &self.session {
                    self.pick_files(folder, s.cwd.clone());
                }
            }
            Action::UploadFiles(files, dir) => self.upload(files, dir),
            Action::NewFolder => {
                // (A bucket can't be called that.)
                let bucket = self.session.as_ref().is_some_and(|s| s.cwd == "/" && matches!(&*s.remote, Remote::Cloud(_)));
                self.ask_name(NameFor::Folder, None, if bucket { String::new() } else { "Untitled Folder".into() })
            }
            Action::NewFile => {
                if let Some((Remote::Cloud(c), "/")) = self.session.as_ref().map(|s| (&*s.remote, s.cwd.as_str())) {
                    self.error = Some((format!("Open a {} first: files can't be created at the top level.", c.bucket_word()), false));
                } else {
                    self.ask_name(NameFor::File, None, "untitled.txt".into());
                }
            }
            Action::DownloadAs(e) => {
                let send = self.send();
                let Some(remote) = self.session.as_ref().map(|s| s.remote.clone()) else { return };
                let start = self.download_dir();
                std::thread::spawn(move || {
                    if let Some(p) = rfd::FileDialog::new().set_title("Download As").set_directory(start).set_file_name(local_name(&e.name)).save_file() {
                        send(Event::PickedDownloadFile(remote, p, e));
                    }
                });
            }
            Action::CopySignedUrl(e, secs) => {
                let Some(s) = &self.session else { return };
                let (remote, send) = (s.remote.clone(), self.send());
                self.rt.spawn(async move {
                    let r = remote.signed_url(&e.path, Duration::from_secs(secs)).await;
                    send(Event::SignedUrl(r.map_err(Into::into)));
                });
            }
            Action::FocusSearch => {
                self.focus_search = true;
                self.local_active = false;
                self.ctx.request_repaint();
            }
            Action::Search => {
                let q = self.filter.trim().to_string();
                if !q.is_empty() {
                    self.start_search(q);
                }
            }
            Action::CloseSearch => self.close_search(),
            Action::ShowInFolder(e) => {
                let dir = parent_path(&e.path);
                self.go(dir.clone());
                self.list(dir, vec![e.path]);
            }
            Action::Synchronize(e) => self.open_sync(e),
            Action::StopWatch(id) => {
                if let Some(i) = self.watches.iter().position(|w| w.id == id) {
                    let w = self.watches.remove(i);
                    w.stop.store(true, Ordering::Relaxed);
                    self.status = format!("No longer keeping {} up to date", w.remote_dir);
                    self.hang_up(&w.remote);
                }
            }
            Action::ToggleLocal => {
                self.settings.local_pane = !self.settings.local_pane;
                self.local_active = false;
                self.save_settings();
                if self.settings.local_pane {
                    self.local_refresh();
                }
            }
            Action::LocalGo(d) => self.local_go(d),
            Action::LocalUp => self.local_up(),
            Action::LocalRefresh => self.local_refresh(),
            Action::LocalOpen(p) => self.open(&p),
            Action::LocalSelectAll => self.local.select_all(self.settings.show_hidden),
            Action::LocalNewFolder => self.local.newfolder = Some("Untitled Folder".into()),
            Action::LocalRename(p) => self.local.ask_rename(p),
            Action::LocalDelete(v) => {
                if self.settings.confirm_delete {
                    self.local.delete = Some(v);
                } else {
                    self.local_trash(v);
                }
            }
            Action::ResumeLeftovers(ids) => self.resume_leftovers(&ids),
            Action::Retry(ids, start_over) => {
                for id in ids {
                    self.retry(id, start_over);
                }
            }
            Action::RemoveTransfers(ids) => {
                for t in self.queue.items.iter().filter(|t| ids.contains(&t.id) && !t.is_active() && t.status() != Status::Done) {
                    let t = t.clone();
                    self.rt.spawn(async move { t.discard().await });
                }
                self.queue.items.retain(|t| t.is_active() || !ids.contains(&t.id));
                self.selected_transfers.retain(|id| !ids.contains(id));
            }
            Action::GotoFolder => {
                self.goto_dlg = self.session.as_ref().map(|s| s.cwd.clone());
            }
            Action::Rename(e) => {
                let n = e.name.clone();
                self.rename_dlg = self.about((e, n));
            }
            Action::Delete(v) => {
                if v.is_empty() {
                    return;
                }
                let Some(a) = self.about(v) else { return };
                if self.settings.ocean() {
                    self.delete_gently(a);
                } else if self.settings.confirm_delete {
                    self.delete_dlg = Some(a);
                } else {
                    self.do_delete(a);
                }
            }
            Action::Terminal(dir) => self.terminal(&dir),
            Action::LocalTerminal(dir) => self.local_terminal(&dir),
            Action::PickEditor => {
                let send = self.send();
                std::thread::spawn(move || {
                    let d = rfd::FileDialog::new().set_title("Choose an Editor");
                    let d = if cfg!(windows) {
                        d.add_filter("Programs", &["exe", "cmd", "bat"])
                    } else if cfg!(target_os = "macos") {
                        d.set_directory("/Applications").add_filter("Applications", &["app"])
                    } else {
                        d.set_directory("/usr/bin")
                    };
                    if let Some(p) = d.pick_file() {
                        send(Event::PickedEditor(p));
                    }
                });
            }
            Action::StopEdit(copy) => {
                if let Some(i) = self.edits.iter().position(|w| w.local == copy) {
                    self.stop_edit(i);
                }
            }
            Action::Info(all) => {
                let Some(e) = all.first().cloned() else { return };
                self.close_info();
                let id = self.new_id();
                let Some(remote) = self.session.as_ref().map(|s| s.remote.clone()) else { return };
                // Of some items the server doesn't tell: suggest something usual.
                // Of files and folders together: what the files have. Folders can be opened anyway.
                let like = all.iter().find(|e| !e.is_dir).unwrap_or(&e);
                let mode = like.permissions.unwrap_or(if like.is_dir { 0o755 } else { 0o644 });
                self.info_dlg = Some(InfoDialog { id, remote, entry: e, all, inside: Inside::No, mode, octal: format!("{mode:03o}"), applying: false, tab: InfoTab::General, calc: Calc::No });
            }
            Action::Edit(e) => self.edit(e),
            Action::QuickView(e) => self.quick_view(e),
            Action::Schedules => {
                self.load_schedules();
                self.schedules.open = true;
            }
            Action::LocalQuickView(p) => self.quick_view_here(p),
            Action::CopyUrl(e) => {
                if let Some(s) = &self.session {
                    self.ctx.copy_text(entry_url(&s.bm, &e.path));
                    self.status = "URL copied to clipboard".into();
                }
            }
            Action::NewBookmark => {
                if self.session.is_none() {
                    self.bm_editor = Some(BookmarkEditor::new(Bookmark::default(), String::new(), true));
                }
                // While connected: a bookmark of this server and folder.
                if let Some(s) = &self.session {
                    let mut bm = s.bm.clone();
                    bm.id = Uuid::new_v4();
                    bm.path = s.cwd.clone();
                    let pw = self.session_secrets.get(&s.bm.id).cloned().unwrap_or_default();
                    self.bm_editor = Some(BookmarkEditor::new(bm, pw, true));
                }
            }
            Action::EditBookmark(id) => {
                if let Some(bm) = self.bookmarks.iter().find(|b| b.id == id).cloned() {
                    let looking = bm.save_secret;
                    let known = self.session_secrets.get(&id).filter(|_| !looking).cloned().unwrap_or_default();
                    self.bm_editor = Some(BookmarkEditor { looking, ..BookmarkEditor::new(bm, known, false) });
                    if looking {
                        let send = self.send();
                        std::thread::spawn(move || send(Event::EditorSecret { id, secret: store::get_secret(id).unwrap_or_default() }));
                    }
                }
            }
            Action::DuplicateBookmark(id) => {
                if let Some(mut bm) = self.bookmarks.iter().find(|b| b.id == id).cloned() {
                    let old = bm.id;
                    bm.id = Uuid::new_v4();
                    bm.name = format!("{} (copy)", bm.display_name());
                    let new = bm.id;
                    std::thread::spawn(move || {
                        if let Some(s) = store::get_secret(old) {
                            let _ = store::set_secret(new, &s);
                        }
                    });
                    let i = self.bookmarks.iter().position(|b| b.id == old).map(|i| i + 1).unwrap_or(self.bookmarks.len());
                    self.selected_bookmark = Some(bm.id);
                    self.bookmarks.insert(i, bm);
                    self.save_bookmarks();
                }
            }
            Action::DeleteBookmark(id) => self.bookmark_delete = self.bookmarks.iter().find(|b| b.id == id).cloned(),
            Action::Import => self.open_import(),
            Action::ClearHistory => {
                let ids: Vec<Uuid> = self.history.drain(..).map(|h| h.id).collect();
                self.forget_secrets(ids.into_iter());
                let _ = store::save_history(&self.history);
                crate::moved::clear();
                self.hall.moved.clear();
            }
            Action::SetView(v) => {
                self.view = if self.view == v && v != View::Browser && self.session.is_some() { View::Browser } else { v };
                self.local_active = false;
            }
            Action::ShowTransfers => self.transfers_open = !self.transfers_open,
            Action::Preferences => self.prefs_open = true,
            Action::About => self.about_open = true,
            Action::Update => self.update_asked(),
            Action::Changelog => self.show_changelog(self.newer_version()),
            Action::Cut(items) => self.clip(items, true),
            Action::Copy(items) => self.clip(items, false),
            Action::Paste(dest) => self.paste(dest),
            Action::CopyInto(items, dest) => self.copy_items(items, dest),
            Action::Duplicate(items) => match &items[..] {
                [] => {}
                [one] => {
                    // Search results can be from any folder.
                    let known = |s: &Session| s.entries.iter().chain(s.search.iter().flat_map(|f| &f.found)).map(|e| e.path.clone()).collect();
                    let known: HashSet<String> = self.session.as_ref().map(known).unwrap_or_default();
                    let parent = parent_path(&one.path);
                    let there = |n: &str| known.contains(&join_path(&parent, n));
                    let name = if one.is_dir { unique_dir_name(&one.name, there) } else { unique_name(&one.name, there) };
                    self.ask_name(NameFor::Duplicate(one.clone()), Some(parent), name);
                }
                _ => {
                    let mut by_folder: std::collections::BTreeMap<String, Vec<RemoteEntry>> = Default::default();
                    for e in items {
                        by_folder.entry(parent_path(&e.path)).or_default().push(e);
                    }
                    for (dest, items) in by_folder {
                        self.copy_items(items, dest);
                    }
                }
            },
            Action::LocalCopy(files) => self.clip_local(files),
            Action::LocalPaste => self.paste_local(),
            Action::LocalMove(files, to) => self.local_move(files, to),
            Action::SetTheme(t) => self.set_theme(t),
            Action::SetHall(on) => self.set_hall(on),
            Action::HallDetail(d) => self.set_hall_detail(d),
            Action::HallMeasure => {
                (self.settings.hall_detail, self.settings.hall_chosen) = (None, false);
                self.save_settings();
            }
            Action::LessMotion(on) => self.set_less_motion(on),
            Action::LocalPick => {
                let (send, start) = (self.send(), self.local.dir.clone());
                std::thread::spawn(move || {
                    if let Some(d) = rfd::FileDialog::new().set_directory(start).pick_folder() {
                        send(Event::PickedLocal(d));
                    }
                });
            }
            Action::ToggleHidden => {
                self.settings.show_hidden = !self.settings.show_hidden;
                self.save_settings();
            }
            Action::NewBrowser => self.new_window(None),
            Action::Move(items, dest, from_clip) => {
                let Some(s) = &self.session else { return };
                let remote = s.remote.clone();
                // One move at a time: two moves into the same folder could otherwise both
                // pass the name check and overwrite each other on FTP / cloud storage.
                if self.moving.as_ref().is_some_and(|m| Arc::ptr_eq(m, &remote)) {
                    self.status = "Another move is still running; try again when it's done.".into();
                    return;
                }
                let send = self.send();
                self.moving = Some(remote.clone());
                self.status = format!("Moving {} item(s) to {dest}…", items.len());
                self.rt.spawn(async move {
                    let res = async { remote.fresh(true).await?.move_items(&items, &dest).await }.await;
                    let (result, moved) = match res {
                        Err(e) => (Err(e.into()), HashSet::new()),
                        Ok((moved, skipped)) if skipped.is_empty() => (Ok(format!("Moved {moved} item(s) to {dest}")), items.iter().map(|e| e.path.clone()).collect()),
                        Ok((moved, skipped)) => {
                            let list: Vec<String> = skipped.iter().map(|(e, why)| format!("• {}: {why}", e.name)).collect();
                            let head = if moved == 0 { "Nothing was moved:".to_string() } else { format!("Moved {moved} item(s) to {dest}, but not:") };
                            let not: HashSet<&String> = skipped.iter().map(|(e, _)| &e.path).collect();
                            let done = items.iter().map(|e| &e.path).filter(|p| !not.contains(p)).cloned().collect();
                            (Err(Problem { text: format!("{head}\n{}", list.join("\n")), lost: false }), done)
                        }
                    };
                    send(Event::MoveDone { remote, result, moved, dest, from_clip });
                });
            }
            Action::SelectAll => {
                let all: HashSet<String> = self.visible_entries().iter().map(|e| e.path.clone()).collect();
                if let Some(s) = &mut self.session {
                    s.selected = Arc::new(all);
                }
            }
            Action::Quit => self.ctx.send_viewport_cmd(egui::ViewportCommand::Close), // asks first if transfers run
        }
    }

    /// A question about something on the server that's shown now.
    pub(super) fn about<T>(&self, what: T) -> Option<About<T>> {
        self.session.as_ref().map(|s| About { remote: s.remote.clone(), what })
    }

    /// Ask for the name of something new, in the current folder or another one.
    pub(super) fn ask_name(&mut self, what: NameFor, folder: Option<String>, name: String) {
        let Some(dir) = folder.or_else(|| self.session.as_ref().map(|s| s.cwd.clone())) else { return };
        self.create_dlg = self.about((what, dir, name));
    }
}
