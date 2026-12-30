//! The dialogs: logging in, names, questions, bookmarks and messages.
//!
//! Each one keeps what it's about (also the connection), because that can change behind it.
//! Enter and Esc only go to the dialog in front (see `take_keys`).

use super::*;

/// Buttons at the bottom right of a dialog, the main one first. Returns the one clicked.
pub(super) fn buttons(ui: &mut egui::Ui, main: &str, fill: Option<Color32>, others: &[&str]) -> Option<usize> {
    let mut clicked = None;
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        let label = format!("  {main}  ");
        let b = match fill {
            Some(c) => egui::Button::new(RichText::new(label).color(Color32::WHITE)).fill(c),
            None => egui::Button::new(label),
        };
        if ui.add(b).clicked() {
            clicked = Some(0);
        }
        for (i, o) in others.iter().enumerate() {
            if ui.button(format!("  {o}  ")).clicked() {
                clicked = Some(i + 1);
            }
        }
    });
    clicked
}

/// Where the tick of `careful_buttons` is.
pub(super) fn sure_id() -> Id {
    Id::unique("sure")
}

/// The tick is only about the question it was put under: `about` tells which one that is.
pub(super) fn new_question(ctx: &egui::Context, about: &str) {
    let last = Id::unique("sure_about");
    ctx.data_mut(|d| {
        if d.get_temp::<String>(last).as_deref() != Some(about) {
            d.insert_temp(last, about.to_string());
            d.remove::<bool>(sure_id());
        }
    });
}

/// The bottom of a question where "yes" can be a mistake that costs a lot: Cancel is the button
/// that stands out and that Enter presses, and the other one only works after ticking `sure`.
pub(super) fn careful_buttons(ui: &mut egui::Ui, id: Id, sure: &str, main: &str) -> Option<usize> {
    let mut ticked = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
    if ui.checkbox(&mut ticked, sure).changed() {
        ui.data_mut(|d| d.insert_temp(id, ticked));
    }
    ui.add_space(6.0);
    ui.separator();
    let mut clicked = None;
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        if ui.add(egui::Button::new(RichText::new("  Cancel  ").color(Color32::WHITE)).fill(accent_fill())).clicked() {
            clicked = Some(1);
        }
        if ui.add_enabled(ticked, egui::Button::new(format!("  {main}  "))).on_disabled_hover_text("Tick the box first").clicked() {
            clicked = Some(0);
        }
    });
    if clicked.is_some() {
        ui.data_mut(|d| d.remove::<bool>(id));
    }
    clicked
}

/// What the user answered: Some(true) for the main button.
pub(super) fn answer(clicked: Option<usize>, yes: bool, no: bool) -> Option<bool> {
    match clicked {
        Some(i) => Some(i == 0),
        None if yes => Some(true),
        None if no => Some(false),
        None => None,
    }
}

/// The fields of a connection form, as they're being edited.
struct Form<'a> {
    bm: &'a mut Bookmark,
    port: &'a mut String,
    password: &'a mut String,
    anonymous: &'a mut bool,
    more: &'a mut bool,
    /// The password is still being looked up.
    looking: bool,
}

impl Form<'_> {
    /// The connection as filled in, or what's wrong with it.
    fn result(&self) -> Result<Bookmark, String> {
        let mut bm = self.bm.clone();
        bm.port = match self.port.trim() {
            "" => bm.protocol.default_port(),
            p => p.parse().ok().filter(|p| *p > 0).ok_or(format!("“{p}” isn't a port: that's a number from 1 to 65535"))?,
        };
        if *self.anonymous && is_ftp(bm.protocol) {
            bm.username = "anonymous".into();
        }
        bm.validate()?;
        Ok(bm)
    }
}

/// What would be lost by quitting now.
struct Unfinished {
    transfers: usize,
    /// Something is being deleted, moved or changed on a server.
    changing: bool,
    /// Edited files whose changes aren't on the server.
    unsaved: Vec<String>,
    /// Files that can still be open in an editor.
    editing: Vec<String>,
    /// Changed in Quick View, and not saved.
    views: Vec<String>,
}

impl CyberTuxApp {
    pub(super) fn dialogs(&mut self, ctx: &egui::Context, acts: &mut Vec<Action>) {
        // Windows first, then what has to be answered before going on.
        self.about_window(ctx);
        self.update_window(ctx);
        self.changelog_window(ctx);
        self.prefs_window(ctx);
        self.info_window(ctx);
        self.bookmark_window(ctx, acts);
        self.import_window(ctx);
        self.sync_window(ctx);
        self.schedules_window(ctx);

        self.viewers_ui(ctx);

        self.connect_dialog(ctx);
        self.login_dialog(ctx);
        self.host_key_dialog(ctx);
        self.cert_dialog(ctx);
        self.create_dialog(ctx);
        self.goto_dialog(ctx, acts);
        self.rename_dialog(ctx);
        self.bookmark_delete_dialog(ctx);
        self.delete_dialog(ctx);
        self.local_dialogs(ctx);
        self.vanished_dialog(ctx);
        self.exists_dialog(ctx);
        self.kept_dialog(ctx);
        self.conflict_dialog(ctx);
        self.quit_dialog(ctx);
        self.error_dialog(ctx, acts);
    }

    // ------------------------------------------------------------------ connecting

    fn connect_dialog(&mut self, ctx: &egui::Context) {
        let press = self.press(Dlg::Connect);
        let pick = self.pick_key();
        let Some(d) = &mut self.connect_dlg else { return };
        let mut form = Form { bm: &mut d.bm, port: &mut d.port, password: &mut d.password, anonymous: &mut d.anonymous, more: &mut d.more, looking: false };
        let mut clicked = None;
        modal(Id::unique("connect_dlg")).show(ctx, |ui| {
            ui.set_width(440.0);
            ui.heading("Open Connection");
            ui.add_space(6.0);
            if connection_form(ui, &mut form, "c") {
                pick();
            }
            ui.add_space(4.0);
            ui.checkbox(&mut form.bm.save_secret, if cfg!(target_os = "macos") { "Save password in Keychain" } else { "Save password in system keyring" });
            // The message disappears as soon as the form is valid again.
            if d.error.is_some() && form.result().is_ok() {
                d.error = None;
            }
            if let Some(e) = &d.error {
                ui.label(RichText::new(e).color(error()));
            }
            ui.add_space(8.0);
            ui.separator();
            clicked = buttons(ui, "Connect", Some(accent_fill()), &["Cancel"]);
        });
        match answer(clicked, press.enter, press.esc) {
            Some(true) => match form.result() {
                Err(e) => d.error = Some(e),
                Ok(bm) => {
                    let secret = if *form.anonymous { None } else { Some(std::mem::take(form.password)) };
                    self.connect_dlg = None;
                    self.connect_to(bm, secret);
                }
            },
            Some(false) => self.connect_dlg = None,
            None => {}
        }
    }

    fn login_dialog(&mut self, ctx: &egui::Context) {
        let press = self.press(Dlg::Login);
        let Some(p) = &mut self.pw_prompt else { return };
        let mut clicked = None;
        modal(Id::unique("pw_prompt")).show(ctx, |ui| {
            ui.set_width(380.0);
            ui.horizontal(|ui| {
                ui.add(egui::Image::new(&self.logo).fit_to_exact_size(Vec2::splat(42.0)));
                ui.vertical(|ui| {
                    ui.heading(match &p.extra {
                        Some(crate::ssh::Extra::Jump(_)) => "Login on the Way",
                        Some(crate::ssh::Extra::Sudo(_)) => "Work as Root",
                        None if p.passphrase => "Private Key Passphrase",
                        None => "Login",
                    });
                    let col = if p.message.starts_with("Login failed") { error() } else { muted() };
                    ui.label(RichText::new(&p.message).color(col));
                });
            });
            ui.add_space(8.0);
            egui::Grid::new("pwgrid").num_columns(2).spacing([8.0, 6.0]).show(ui, |ui| {
                if !p.passphrase && p.extra.is_none() && p.bm.protocol != Protocol::Gcs {
                    ui.label(p.bm.protocol.user_label());
                    ui.add(TextEdit::singleline(&mut p.bm.username).desired_width(240.0));
                    ui.end_row();
                }
                ui.label(if p.passphrase { "Passphrase" } else { p.bm.protocol.secret_label() });
                let r = ui.add(TextEdit::singleline(&mut p.secret).password(true).desired_width(240.0));
                if !p.focused {
                    r.request_focus();
                    p.focused = true;
                }
                ui.end_row();
            });
            let save = if p.extra.is_some() { &mut p.save_extra } else { &mut p.bm.save_secret };
            ui.checkbox(save, if cfg!(target_os = "macos") { "Save in Keychain" } else { "Save in system keyring" });
            ui.add_space(6.0);
            ui.separator();
            clicked = buttons(ui, "Login", Some(accent_fill()), &["Cancel"]);
        });
        match answer(clicked, press.enter, press.esc) {
            Some(true) => {
                if let Some(p) = self.pw_prompt.take() {
                    if let Some((what, login)) = p.extra.zip(p.login) {
                        if p.save_extra {
                            self.keep_secret(what.id(), p.secret.clone());
                        }
                        crate::ssh::give(&what, p.secret);
                        return self.connect(p.bm, login, None);
                    }
                    self.connect(p.bm, Login { secret: Some(p.secret), kept: false, asked: true }, None);
                }
            }
            Some(false) => {
                self.pw_prompt = None;
                self.status = "Login cancelled".into();
            }
            None => {}
        }
    }

    fn host_key_dialog(&mut self, ctx: &egui::Context) {
        let press = self.press(Dlg::HostKey);
        let Some((issue, _, _)) = &self.host_prompt else { return };
        let before = match issue {
            HostKeyIssue::Changed { before, .. } => Some(before.clone()),
            HostKeyIssue::Unknown { .. } => None,
        };
        let sure = sure_id();
        let (host, port, key, fp) = match issue {
            HostKeyIssue::Unknown { host, port, key, fingerprint } | HostKeyIssue::Changed { host, port, key, fingerprint, .. } => (host.clone(), *port, key.clone(), fingerprint.clone()),
        };
        // What was ticked for another server or fingerprint doesn't count.
        new_question(ctx, &format!("{host}:{port} {fp}"));
        let mut clicked = None;
        modal(Id::unique("host_prompt")).show(ctx, |ui| {
            ui.set_width(460.0);
            if let Some(before) = &before {
                ui.heading(RichText::new("The host key has changed").color(error()));
                ui.label(format!("{host} shows another key than before. Someone could be intercepting your connection to get your password and files. It can also be that the server was reinstalled. Ask its administrator if you aren't sure."));
                ui.add_space(6.0);
                if !before.is_empty() {
                    ui.label(RichText::new("Until now").small().color(muted()));
                    for b in before {
                        ui.label(RichText::new(b).monospace());
                    }
                    ui.add_space(4.0);
                }
                ui.label(RichText::new("The server shows now").small().color(muted()));
                ui.label(RichText::new(&fp).monospace());
                ui.add_space(4.0);
                ui.label(RichText::new("After replacing it, CyberTux only accepts the new key, also when ~/.ssh/known_hosts still has the old one.").small().color(muted()));
                ui.add_space(8.0);
                clicked = careful_buttons(ui, sure, "I've checked that this is the server's new key", "Replace key and connect");
            } else {
                ui.heading("Unknown fingerprint");
                ui.label(format!("The authenticity of host {host} can't be established. Verify the fingerprint with the server administrator before continuing."));
                ui.add_space(6.0);
                ui.label(RichText::new(&fp).monospace());
                ui.add_space(8.0);
                ui.separator();
                clicked = buttons(ui, "Allow", None, &["Cancel"]);
            }
        });
        let no = press.esc || press.enter && before.is_some();
        if no {
            ctx.data_mut(|d| d.remove::<bool>(sure));
        }
        // Enter never says yes to this one: it has to be read first.
        match answer(clicked, false, no) {
            Some(true) => {
                if let Some((_, bm, login)) = self.host_prompt.take() {
                    // Without it in the file, the next time would be the same question, or worse:
                    // the old key would still be trusted.
                    if let Err(e) = crate::known_hosts::trust(&host, port, &key) {
                        self.error = Some((format!("The key of {host} can't be saved, so CyberTux didn't connect: {e:#}"), false));
                        self.status = "Not connected".into();
                        return;
                    }
                    self.connect(bm, login, Some(key));
                }
            }
            Some(false) => {
                self.host_prompt = None;
                self.status = "Cancelled".into();
            }
            None => {}
        }
    }

    // ------------------------------------------------------------------ names

    /// New folder or file, or a copy.
    fn create_dialog(&mut self, ctx: &egui::Context) {
        let press = self.press(Dlg::Create);
        let Some(About { remote, what: (kind, dir, name) }) = &mut self.create_dlg else { return };
        let bucket = match (&**remote, &kind) {
            (Remote::Cloud(c), NameFor::Folder) if dir == "/" => Some(c.bucket_word()),
            _ => None,
        };
        let mut clicked = None;
        modal(Id::unique("create")).show(ctx, |ui| {
            ui.set_width(340.0);
            ui.heading(match kind {
                NameFor::File => "Create new file".to_string(),
                NameFor::Folder => format!("Create new {}", bucket.unwrap_or("folder")),
                NameFor::Duplicate(e) => format!("Duplicate “{}”", e.name),
            });
            if bucket.is_some() {
                ui.label(RichText::new("Its name can only have lowercase letters, digits, dots and dashes.").small().color(muted()));
            } else if matches!(kind, NameFor::Duplicate(_)) {
                ui.label(RichText::new("Name of the copy").small().color(muted()));
            }
            let whole = matches!(kind, NameFor::Folder) || matches!(kind, NameFor::Duplicate(e) if e.is_dir);
            name_field(ui, Id::unique("create_name"), name, whole);
            ui.add_space(6.0);
            clicked = buttons(ui, if matches!(kind, NameFor::Duplicate(_)) { "Duplicate" } else { "Create" }, None, &["Cancel"]);
        });
        let Some(yes) = answer(clicked, press.enter, press.esc) else { return };
        let Some(About { remote, what: (kind, dir, name) }) = self.create_dlg.take().filter(|_| yes) else { return };
        let name = name.trim().to_string();
        if let Err(e) = check_name(&name) {
            self.error = Some((e, false));
            return;
        }
        let path = join_path(&dir, &name);
        match kind {
            NameFor::Duplicate(e) => self.copy_items_on(remote, vec![e], dir, Some(name)),
            NameFor::File => self.run_op(remote, vec![path.clone()], move |r| {
                Box::pin(async move {
                    r.new_file(&path).await.map_err(|e| e.context(format!("Can't create the file “{name}”")))?;
                    Ok(format!("Created file {name}"))
                })
            }),
            NameFor::Folder => {
                self.undo_next = Some((format!("New folder {name}"), super::future::Undo::MadeFolder { remote: remote.clone(), path: path.clone() }));
                self.run_op(remote, vec![path.clone()], move |r| {
                Box::pin(async move {
                    if r.in_use(&path).await? {
                        anyhow::bail!("An item named “{name}” already exists.");
                    }
                    r.mkdir(&path).await.map_err(|e| e.context(format!("Can't create the folder “{name}”")))?;
                    Ok(format!("Created folder {name}"))
                })
            })
            }
        }
    }

    fn goto_dialog(&mut self, ctx: &egui::Context, acts: &mut Vec<Action>) {
        let press = self.press(Dlg::Goto);
        let Some(p) = &mut self.goto_dlg else { return };
        let mut clicked = None;
        modal(Id::unique("goto")).show(ctx, |ui| {
            ui.set_width(380.0);
            ui.heading("Go to folder");
            name_field(ui, Id::unique("goto_name"), p, true);
            ui.add_space(6.0);
            clicked = buttons(ui, "Go", None, &["Cancel"]);
        });
        let Some(yes) = answer(clicked, press.enter, press.esc) else { return };
        if let Some(p) = self.goto_dlg.take().filter(|p| yes && !p.trim().is_empty()) {
            let base = self.session.as_ref().map(|s| s.cwd.clone()).unwrap_or("/".into());
            acts.push(Action::GoTo(if p.starts_with('/') { p } else { format!("{base}/{p}") }));
        }
    }

    fn rename_dialog(&mut self, ctx: &egui::Context) {
        let press = self.press(Dlg::Rename);
        let Some(About { what: (e, name), .. }) = &mut self.rename_dlg else { return };
        let mut clicked = None;
        modal(Id::unique("rename")).show(ctx, |ui| {
            ui.set_width(360.0);
            ui.heading(format!("Rename “{}”", e.name));
            name_field(ui, Id::unique("rename_name"), name, e.is_dir);
            ui.add_space(6.0);
            clicked = buttons(ui, "Rename", None, &["Cancel"]);
        });
        let Some(yes) = answer(clicked, press.enter, press.esc) else { return };
        let Some(About { remote, what: (e, name) }) = self.rename_dlg.take().filter(|_| yes) else { return };
        let name = name.trim().to_string();
        if name.is_empty() || name == e.name {
            return;
        }
        if let Err(e) = check_name(&name) {
            self.error = Some((e, false));
            return;
        }
        let to = join_path(&parent_path(&e.path), &name);
        self.undo_next = Some((format!("{} is now called {name}", e.name), super::future::Undo::Renamed { remote: remote.clone(), pairs: vec![(to.clone(), e.path.clone())] }));
        self.run_op(remote, vec![to.clone()], move |r| {
            Box::pin(async move {
                // This never replaces something else.
                r.rename(&e.path, &to, e.is_dir && !e.is_link).await.map_err(|err| err.context(format!("Can't rename “{}” to “{name}”", e.name)))?;
                Ok(format!("Renamed to {name}"))
            })
        });
    }

    // ------------------------------------------------------------------ questions

    fn delete_dialog(&mut self, ctx: &egui::Context) {
        let press = self.press(Dlg::Delete);
        let Some(About { what: v, .. }) = &self.delete_dlg else { return };
        let mut clicked = None;
        modal(Id::unique("delete")).show(ctx, |ui| {
            ui.set_width(380.0);
            ui.heading("Delete");
            let what = count_label(&v.iter().map(|e| e.name.as_str()).collect::<Vec<_>>());
            ui.label(format!("Do you want to delete {what} from the server? This cannot be undone."));
            if v.iter().any(|e| e.is_dir && !e.is_link) {
                ui.label(RichText::new("Folders are deleted with everything inside them.").color(error()));
            }
            ui.add_space(6.0);
            clicked = buttons(ui, "Delete", Some(danger_fill()), &["Cancel"]);
        });
        if let Some(yes) = answer(clicked, false, press.esc) {
            if let Some(a) = self.delete_dlg.take().filter(|_| yes) {
                self.do_delete(a);
            }
        }
    }

    fn bookmark_delete_dialog(&mut self, ctx: &egui::Context) {
        let press = self.press(Dlg::DeleteBookmark);
        let Some(b) = &self.bookmark_delete else { return };
        let mut clicked = None;
        modal(Id::unique("bookmark_delete")).show(ctx, |ui| {
            ui.set_width(380.0);
            ui.heading("Delete Bookmark");
            ui.label(format!("Do you want to delete the bookmark “{}” and its saved password? Nothing changes on the server.", b.display_name()));
            ui.add_space(6.0);
            clicked = buttons(ui, "Delete", Some(danger_fill()), &["Cancel"]);
        });
        if let Some(yes) = answer(clicked, false, press.esc) {
            if let Some(b) = self.bookmark_delete.take().filter(|_| yes) {
                self.bookmarks.retain(|x| x.id != b.id);
                self.save_bookmarks();
                self.forget_secrets(std::iter::once(b.id));
            }
        }
    }

    /// Many files disappeared from a folder that's kept up to date on a server: which of
    /// those folders, and how many files.
    pub(super) fn vanished(&self) -> Option<(usize, usize)> {
        self.watches.iter().enumerate().find_map(|(k, w)| {
            let a = w.ask.lock().unwrap();
            a.vanished.filter(|_| a.answer.is_none()).map(|n| (k, n))
        })
    }

    fn vanished_dialog(&mut self, ctx: &egui::Context) {
        let Some((k, n)) = self.vanished() else { return };
        let w = &self.watches[k];
        let mut clicked = None;
        modal(Id::unique("vanished")).show(ctx, |ui| {
            ui.set_width(430.0);
            ui.heading("Files have disappeared");
            ui.label(format!("{} no longer in {} on this computer. Delete {} on the server as well ({})?", if n == 1 { "1 file is".into() } else { format!("{n} files are") }, w.local.display(), if n == 1 { "it" } else { "them" }, w.remote_dir));
            ui.label(RichText::new("Until you decide, they stay on the server. Other changes are uploaded as usual.").small().color(muted()));
            ui.add_space(6.0);
            clicked = buttons(ui, "Delete on the Server", Some(danger_fill()), &["Keep on the Server"]);
        });
        if let Some(yes) = answer(clicked, false, false) {
            w.ask.lock().unwrap().answer = Some(yes);
        }
    }

    // ------------------------------------------------------------------ quitting

    fn unfinished(&self) -> Unfinished {
        let names = |pending: bool| self.edits.iter().filter(|w| w.pending() == pending && (pending || !w.quick)).map(|w| file_name(&w.remote_path)).collect();
        Unfinished { transfers: self.queue.active_count(), changing: self.busy_ops > 0 || self.moving.is_some(), unsaved: names(true), editing: names(false), views: self.unsaved_views().map(String::from).collect() }
    }

    pub(super) fn can_quit(&self) -> bool {
        self.queue.active_count() == 0 && self.busy_ops == 0 && self.moving.is_none() && self.edits.iter().all(|w| w.quick && !w.pending()) && self.unsaved_views().next().is_none()
    }

    fn quit_dialog(&mut self, ctx: &egui::Context) {
        if !self.quit_confirm {
            return;
        }
        let press = self.press(Dlg::Quit);
        let u = self.unfinished();
        let names = |v: &[String]| match v {
            [one] => format!("“{one}”"),
            [a, b] => format!("“{a}” and “{b}”"),
            [a, rest @ ..] => format!("“{a}” and {} other files", rest.len()),
            [] => String::new(),
        };
        let mut clicked = None;
        modal(Id::unique("quit_confirm")).show(ctx, |ui| {
            ui.set_width(420.0);
            ui.heading("Quit CyberTux?");
            if u.transfers > 0 {
                ui.label(format!("{} still running. Quitting stops {}.", if u.transfers == 1 { "1 transfer is".into() } else { format!("{} transfers are", u.transfers) }, if u.transfers == 1 { "it" } else { "them" }));
                ui.label(RichText::new("What's unfinished is continued when you transfer it again later. (Uploads to WebDAV and cloud storage start over.)").small().color(muted()));
            }
            if u.changing {
                ui.label("Files are still being deleted, moved or changed on the server. Quitting stops that halfway.");
            }
            if !u.unsaved.is_empty() {
                ui.label(RichText::new(format!("Your changes in {} aren't on the server yet.", names(&u.unsaved))).color(error()));
            }
            if !u.unsaved.is_empty() {
                ui.label(RichText::new("They're kept on this computer. CyberTux offers them the next time.").small().color(muted()));
            }
            if !u.views.is_empty() {
                ui.label(RichText::new(format!("You changed {} without saving. Those changes are lost.", names(&u.views))).color(error()));
            }
            if !u.editing.is_empty() {
                ui.label(format!("You opened {} for editing. Changes that you save after quitting won't be uploaded.", names(&u.editing)));
            }
            ui.add_space(6.0);
            clicked = buttons(ui, "Quit", Some(danger_fill()), &["Keep Running"]);
        });
        match answer(clicked, false, press.esc) {
            Some(false) => {
                self.quit_confirm = false;
                crate::update::not_at_exit();
            }
            // Or everything has finished while the question was open.
            a => {
                if a == Some(true) || self.can_quit() {
                    dbg_log("quit confirmed");
                    self.quit_confirm = false;
                    self.quitting = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }
    }

    fn error_dialog(&mut self, ctx: &egui::Context, acts: &mut Vec<Action>) {
        let Some((msg, reconnect)) = self.error.clone() else { return };
        let mut press = self.press(Dlg::Error);
        if self.error_seen.as_deref() != Some(msg.as_str()) {
            // Another message than the one that was there when the key was pressed.
            press = Press::default();
        }
        let mut close = press.enter || press.esc;
        modal(Id::unique("error")).show(ctx, |ui| {
            ui.set_width(440.0);
            ui.heading(RichText::new("Error").color(error()));
            ui.add_space(4.0);
            egui::ScrollArea::vertical().max_height(220.0).show(ui, |ui| ui.label(&msg));
            ui.add_space(8.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("  OK  ").clicked() {
                    close = true;
                }
                if reconnect && ui.button("  Reconnect  ").clicked() {
                    acts.push(Action::Reconnect);
                    close = true;
                }
                if ui.button("Copy").clicked() {
                    ui.ctx().copy_text(msg.clone());
                }
            });
        });
        self.error_seen = Some(msg);
        if close {
            self.error = None;
            self.error_seen = None;
        }
    }

    // ------------------------------------------------------------------ bookmarks

    /// The bookmark editor (a separate window, like Cyberduck's).
    fn bookmark_window(&mut self, ctx: &egui::Context, acts: &mut Vec<Action>) {
        let press = self.press(Dlg::Editor);
        let pick = self.pick_key();
        let folders = if self.bm_editor.is_some() { self.bookmark_folders() } else { vec![] };
        let Some(ed) = &mut self.bm_editor else { return };
        let mut open = true;
        let mut clicked = None;
        let mut more = true;
        let mut form = Form { bm: &mut ed.bm, port: &mut ed.port, password: &mut ed.password, anonymous: &mut ed.anonymous, more: &mut more, looking: ed.looking };
        egui::Window::new(if ed.is_new { "New Bookmark" } else { "Edit Bookmark" })
            .id(window_id(Dlg::Editor))
            .collapsible(false)
            .resizable(false)
            .open(&mut open)
            .default_width(460.0)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                egui::Grid::new("bmname").num_columns(2).spacing([8.0, 6.0]).min_col_width(110.0).show(ui, |ui| {
                    ui.label("Nickname");
                    let hint = form.bm.display_name();
                    ui.add(TextEdit::singleline(&mut form.bm.name).hint_text(hint).desired_width(300.0));
                    ui.end_row();
                    ui.label("Folder");
                    ui.horizontal(|ui| {
                        ui.add(TextEdit::singleline(&mut form.bm.folder).hint_text("None").desired_width(if folders.is_empty() { 300.0 } else { 266.0 }));
                        if !folders.is_empty() {
                            let b = icons::icon_button(ui, Icon::Caret, false, true, "Folders");
                            egui::Popup::menu(&b).show(|ui| {
                                for f in &folders {
                                    if ui.button(f).clicked() {
                                        form.bm.folder = f.clone();
                                    }
                                }
                            });
                        }
                    });
                    ui.end_row();
                });
                if connection_form(ui, &mut form, "e") {
                    pick();
                }
                ui.checkbox(&mut form.bm.save_secret, if cfg!(target_os = "macos") { "Save password in Keychain" } else { "Save password in system keyring" });
                if let Some(e) = &ed.error {
                    ui.label(RichText::new(e).color(error()));
                }
                ui.add_space(6.0);
                ui.separator();
                clicked = buttons(ui, "Save", Some(accent_fill()), &["Save & Connect"]);
            });
        if clicked.is_none() {
            // Esc in a field only leaves the field.
            if !open || press.esc && !press.typing {
                self.bm_editor = None;
            }
            return;
        }
        let bm = match form.result() {
            Ok(b) => b,
            Err(e) => {
                ed.error = Some(e);
                return;
            }
        };
        let bm = Bookmark { folder: super::import_ui::clean_folder(&bm.folder), ..bm };
        let Some(ed) = self.bm_editor.take() else { return };
        // An empty field while the keyring is still being asked says nothing.
        if bm.save_secret && !ed.password.is_empty() {
            self.keep_secret(bm.id, ed.password.clone());
        } else if !bm.save_secret || ed.had && ed.password.is_empty() {
            let id = bm.id;
            std::thread::spawn(move || store::delete_secret(id));
        }
        if !ed.password.is_empty() {
            self.session_secrets.insert(bm.id, ed.password);
        } else if !ed.looking {
            self.session_secrets.remove(&bm.id);
        }
        match self.bookmarks.iter_mut().find(|b| b.id == bm.id) {
            Some(b) => *b = bm.clone(),
            None => self.bookmarks.push(bm.clone()),
        }
        self.selected_bookmark = Some(bm.id);
        self.save_bookmarks();
        if clicked == Some(1) {
            acts.push(Action::Connect(bm));
        }
    }

    /// Asks for a key file, when it's called.
    fn pick_key(&self) -> impl Fn() + 'static {
        let send = self.send();
        move || {
            let send = send.clone();
            std::thread::spawn(move || {
                let mut d = rfd::FileDialog::new().set_title("Choose Key File");
                let ssh = store::dirs_home().join(".ssh");
                if ssh.is_dir() {
                    d = d.set_directory(ssh);
                }
                if let Some(p) = d.pick_file() {
                    send(Event::PickedKey(p));
                }
            });
        }
    }
}

/// Offered time zones, in minutes ahead of UTC.
const ZONES: [i32; 38] = [
    -720, -660, -600, -570, -540, -480, -420, -360, -300, -240, -210, -180, -120, -60, 0, 60, 120, 180, 210, 240, 270, 300, 330, 345, 360, 390, 420, 480, 525, 540, 570, 600, 630,
    660, 720, 765, 780, 840,
];

fn zone_label(z: &str) -> String {
    match z {
        "" => "Auto".into(),
        "here" => "The same as this computer".into(),
        _ => match z.parse::<i32>() {
            Ok(0) => "UTC".into(),
            Ok(m) => format!("UTC{}{:02}:{:02}", if m < 0 { '−' } else { '+' }, m.abs() / 60, m.abs() % 60),
            Err(_) => z.to_string(),
        },
    }
}

/// The shared connection form (Open Connection dialog and Bookmark editor), laid out like
/// Cyberduck's: Protocol, URL, Server/Port, credentials, then More Options with Path.
/// Returns true when the user clicked "Choose…" for a key file.
fn connection_form(ui: &mut egui::Ui, f: &mut Form, sfx: &str) -> bool {
    let mut pick = false;
    let url_id = ui.make_persistent_id(("conn_url", sfx));
    egui::Grid::new(("form", sfx)).num_columns(2).spacing([8.0, 6.0]).min_col_width(110.0).show(ui, |ui| {
        ui.label("Protocol");
        let before = f.bm.protocol;
        egui::ComboBox::from_id_salt(("proto", sfx)).width(300.0).selected_text(before.label()).show_ui(ui, |ui| {
            for p in Protocol::ALL {
                ui.selectable_value(&mut f.bm.protocol, p, p.label());
            }
        });
        if f.bm.protocol != before {
            if f.port.trim().is_empty() || *f.port == port_text(before.default_port()) {
                *f.port = port_text(f.bm.protocol.default_port());
            }
            // Swap the default server when switching between cloud services.
            let old_default = crate::cloud::default_host(before);
            if f.bm.host.trim().is_empty() || (!old_default.is_empty() && f.bm.host == old_default) {
                f.bm.host = crate::cloud::default_host(f.bm.protocol).to_string();
            }
            if !is_ftp(f.bm.protocol) {
                *f.anonymous = false;
            }
        }
        ui.end_row();

        // Editable URL: shows the connection as a link, and pasting a URL fills in the form.
        ui.label("URL");
        let shown = Bookmark { port: f.port.trim().parse().unwrap_or(0), ..f.bm.clone() }.url();
        let mut text: String = ui.data(|d| d.get_temp(url_id)).unwrap_or_default();
        let r = ui.add(TextEdit::singleline(&mut text).id(url_id.with("edit")).hint_text("Paste a URL to fill in the fields").desired_width(300.0).text_color(accent()));
        if r.has_focus() {
            ui.data_mut(|d| d.insert_temp(url_id, text.clone()));
        } else {
            if r.lost_focus() && text.trim() != shown {
                if let Some((parsed, pw)) = parse_url_secret(&text, Some(f.bm.protocol)) {
                    if let Some(pw) = pw {
                        *f.password = pw;
                    }
                    f.bm.protocol = parsed.protocol;
                    f.bm.host = parsed.host;
                    *f.port = port_text(parsed.port);
                    if !parsed.username.is_empty() {
                        f.bm.username = parsed.username;
                        *f.anonymous = false;
                    }
                    if !is_ftp(f.bm.protocol) {
                        *f.anonymous = false;
                    }
                    f.bm.path = parsed.path;
                    if !parsed.region.is_empty() {
                        f.bm.region = parsed.region;
                    }
                    *f.more = *f.more || !f.bm.path.is_empty();
                    text = f.bm.url();
                } else {
                    text = shown;
                }
            } else {
                text = shown;
            }
            ui.data_mut(|d| d.insert_temp(url_id, text));
        }
        ui.end_row();

        let cloud = f.bm.protocol.is_cloud();
        ui.label("Server");
        ui.horizontal(|ui| {
            let hint = match f.bm.protocol {
                Protocol::AzureBlob => "<account>.blob.core.windows.net",
                Protocol::S3 => "s3.amazonaws.com",
                _ => "example.com",
            };
            ui.add(TextEdit::singleline(&mut f.bm.host).hint_text(hint).desired_width(184.0));
            ui.label("Port");
            let default = port_text(f.bm.protocol.default_port());
            let r = ui.add(TextEdit::singleline(f.port).hint_text(default).char_limit(5).desired_width(60.0));
            // Typing replaces the port that's there.
            if r.gained_focus() {
                let mut state = egui::text_edit::TextEditState::load(ui.ctx(), r.id).unwrap_or_default();
                let all = egui::text::CCursorRange::two(egui::text::CCursor::new(0), egui::text::CCursor::new(f.port.len()));
                state.cursor.set_char_range(Some(all));
                state.store(ui.ctx(), r.id);
            }
        });
        ui.end_row();

        let ftp = is_ftp(f.bm.protocol);
        ui.label(f.bm.protocol.user_label());
        if f.bm.protocol == Protocol::Gcs {
            ui.horizontal(|ui| {
                ui.add(TextEdit::singleline(&mut f.bm.username).hint_text("~/key.json (optional)").desired_width(226.0));
                if ui.button("Choose…").clicked() {
                    pick = true;
                }
            });
        } else {
            ui.add_enabled(!*f.anonymous, TextEdit::singleline(&mut f.bm.username).desired_width(300.0));
        }
        ui.end_row();

        let sftp = f.bm.protocol == Protocol::Sftp;
        if sftp {
            ui.label("Login with");
            egui::ComboBox::from_id_salt(("auth", sfx)).width(300.0).selected_text(f.bm.ssh_auth.label()).show_ui(ui, |ui| {
                for a in [SshAuth::Auto, SshAuth::Password, SshAuth::PrivateKey, SshAuth::Agent] {
                    ui.selectable_value(&mut f.bm.ssh_auth, a, a.label());
                }
            });
            ui.end_row();
        }
        if sftp && f.bm.ssh_auth == SshAuth::PrivateKey {
            ui.label("SSH Private Key");
            ui.horizontal(|ui| {
                ui.add(TextEdit::singleline(&mut f.bm.key_path).hint_text("~/.ssh/id_ed25519").desired_width(226.0));
                if ui.button("Choose…").clicked() {
                    pick = true;
                }
            });
            ui.end_row();
        }
        let show_secret = !(sftp && f.bm.ssh_auth == SshAuth::Agent) && !*f.anonymous;
        if show_secret {
            let label = if sftp && f.bm.ssh_auth == SshAuth::PrivateKey { "Key passphrase" } else { f.bm.protocol.secret_label() };
            ui.label(label);
            let hint = match () {
                _ if f.looking => if cfg!(target_os = "macos") { "asking the Keychain…" } else { "asking the system keyring…" },
                _ if f.bm.protocol == Protocol::Gcs => "optional",
                _ => "",
            };
            ui.add(TextEdit::singleline(f.password).password(true).hint_text(hint).desired_width(300.0));
            ui.end_row();
        }
        if ftp {
            ui.label("");
            ui.checkbox(f.anonymous, "Anonymous Login");
            ui.end_row();
        }
        if cloud && f.bm.path.trim_matches('/').is_empty() {
            ui.label("");
            ui.label(RichText::new(format!("After connecting you'll see all your {}s as folders.", if f.bm.protocol == Protocol::AzureBlob { "container" } else { "bucket" })).small().color(muted()));
            ui.end_row();
        }
    });
    let r = egui::CollapsingHeader::new("More Options").id_salt(("more", sfx)).open(Some(*f.more)).show(ui, |ui| {
        egui::Grid::new(("more_g", sfx)).num_columns(2).spacing([8.0, 6.0]).min_col_width(110.0).show(ui, |ui| {
            let cloud = f.bm.protocol.is_cloud();
            ui.label("Path");
            ui.add(TextEdit::singleline(&mut f.bm.path).hint_text(if cloud { "/bucket/folder (optional)" } else { "/" }).desired_width(300.0));
            ui.end_row();
            if cloud {
                ui.label("");
                ui.label(RichText::new(format!("The first folder is the {}.", if f.bm.protocol == Protocol::AzureBlob { "container" } else { "bucket" })).small().color(muted()));
                ui.end_row();
            }
            if f.bm.protocol == Protocol::S3 {
                ui.label("Region");
                ui.add(TextEdit::singleline(&mut f.bm.region).hint_text("automatic").desired_width(300.0));
                ui.end_row();
            }
            if f.bm.protocol == Protocol::Gcs {
                ui.label("Project ID");
                ui.add(TextEdit::singleline(&mut f.bm.project).hint_text("from the JSON key file").desired_width(300.0));
                ui.end_row();
            }
            if f.bm.protocol == Protocol::Sftp {
                ui.label("Connect through");
                ui.add(TextEdit::singleline(&mut f.bm.jump).hint_text("user@jump.example.com (optional)").desired_width(300.0))
                    .on_hover_text("A server to go through first (a jump host). Several: separate them with a comma.\nLeave this empty to do what ~/.ssh/config says, or write “none” to connect directly.");
                ui.end_row();
                ui.label("");
                ui.checkbox(&mut f.bm.root, "Work as root (sudo)")
                    .on_hover_text("Gives access to all files on the server. You can also break everything there, so only use this when you need it.\nYou need to be allowed to use sudo on the server.");
                ui.end_row();
            }
            if is_ftp(f.bm.protocol) {
                ui.label("Timezone");
                egui::ComboBox::from_id_salt(("zone", sfx))
                    .width(300.0)
                    .selected_text(zone_label(&f.bm.timezone))
                    .show_ui(ui, |ui| {
                        let all = ["".to_string(), "here".to_string()].into_iter().chain(ZONES.iter().map(|m| m.to_string()));
                        for z in all {
                            let label = zone_label(&z);
                            ui.selectable_value(&mut f.bm.timezone, z, label);
                        }
                    })
                    .response
                    .on_hover_text("The time zone in which the server shows the dates of files.\nChange this if the times in the list are off by whole hours.");
                ui.end_row();
            }
            if matches!(f.bm.protocol, Protocol::Ftps | Protocol::WebDavs) {
                CyberTuxApp::cert_row(ui, &mut f.bm);
            }
        });
    });
    if r.header_response.clicked() {
        *f.more = !*f.more;
    }
    pick
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_zones() {
        assert_eq!(zone_label(""), "Auto");
        assert_eq!(zone_label("0"), "UTC");
        assert_eq!(zone_label("-570"), "UTC−09:30");
        assert_eq!(zone_label("345"), "UTC+05:45");
        // Every offered one is understood by the FTP code.
        for z in ZONES {
            assert_eq!(crate::clock::Zone::setting(&z.to_string()), Some(crate::clock::Zone::Fixed(z as i64 * 60)));
        }
    }

    #[test]
    fn ports_in_the_form() {
        let port = |protocol, text: &str| {
            let mut bm = Bookmark { protocol, host: "example.com".into(), ..Default::default() };
            let mut port = text.to_string();
            let f = Form { bm: &mut bm, port: &mut port, password: &mut String::new(), anonymous: &mut false, more: &mut false, looking: false };
            f.result().map(|b| b.port)
        };
        assert_eq!(port(Protocol::Sftp, "2222"), Ok(2222));
        assert_eq!(port(Protocol::Sftp, " "), Ok(22));
        assert_eq!(port(Protocol::Ftp, ""), Ok(21));
        assert!(port(Protocol::Ftp, "0").is_err());
        assert!(port(Protocol::Ftp, "99999").is_err());
        assert!(port(Protocol::Ftp, "ssh").is_err());
    }
}

#[cfg(test)]
mod sure_tests {
    use super::*;

    #[test]
    fn a_tick_is_for_one_question() {
        let ctx = egui::Context::default();
        let ticked = || ctx.data(|d| d.get_temp::<bool>(sure_id())).unwrap_or(false);
        let tick = || ctx.data_mut(|d| d.insert_temp(sure_id(), true));
        new_question(&ctx, "nas:22 A");
        tick();
        // The next frame of the same question.
        new_question(&ctx, "nas:22 A");
        assert!(ticked());
        // The same server with yet another key, or another server.
        new_question(&ctx, "nas:22 B");
        assert!(!ticked());
        tick();
        new_question(&ctx, "web:22 B");
        assert!(!ticked());
    }
}
