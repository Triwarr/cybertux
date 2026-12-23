//! The Info, Preferences and About windows.

use super::*;

/// Identifies a window, to know which one is in front.
pub(super) fn window_id(d: Dlg) -> Id {
    Id::unique(("window", d))
}

impl CyberTuxApp {
    pub(super) fn info_window(&mut self, ctx: &egui::Context) {
        let press = self.press(Dlg::Info);
        let bm = self.session.as_ref().map(|s| s.bm.clone());
        let Some(info) = &mut self.info_dlg else { return };
        let perms_ok = info.remote.supports_permissions();
        let mut open = true;
        let mut apply = false;
        let mut calculate = false;
        let url = bm.map(|b| entry_url(&b, &info.entry.path)).unwrap_or_default();
        egui::Window::new(format!("{} – Info", info.entry.name))
            .id(window_id(Dlg::Info))
            .pivot(egui::Align2::CENTER_CENTER)
            .default_pos(ctx.content_rect().center())
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(380.0)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut info.tab, InfoTab::General, "General");
                    if perms_ok {
                        ui.selectable_value(&mut info.tab, InfoTab::Permissions, "Permissions");
                    }
                });
                ui.separator();
                match info.tab {
                    InfoTab::General => info_general(ui, info, &url, perms_ok, &mut calculate),
                    InfoTab::Permissions => info_permissions(ui, info, &mut apply),
                }
            });
        if apply {
            info.applying = true;
            let (id, remote, path, mode) = (info.id, info.remote.clone(), info.entry.path.clone(), info.mode);
            let send = self.send();
            self.run_op(remote, vec![], move |r| {
                Box::pin(async move {
                    let done = r.chmod(&path, mode).await;
                    send(Event::ModeSet { id, mode: done.is_ok().then_some(mode) });
                    done.map_err(|e| e.context("Cannot change the permissions"))?;
                    Ok(format!("Changed permissions to {mode:03o}"))
                })
            });
        }
        if calculate {
            self.calculate_size();
        }
        // Esc in the field only leaves the field.
        if !open || press.esc && !press.typing {
            self.close_info();
        }
    }

    pub(super) fn prefs_window(&mut self, ctx: &egui::Context) {
        if !self.prefs_open {
            return;
        }
        let press = self.press(Dlg::Prefs);
        let mut open = true;
        let mut changed = false;
        let mut pick_dir = false;
        egui::Window::new("Preferences")
            .id(window_id(Dlg::Prefs))
            // Anchored at the top, so the tabs stay put when the height changes.
            .pivot(egui::Align2::CENTER_TOP)
            .default_pos(ctx.content_rect().center() - Vec2::new(0.0, 170.0))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(420.0)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut self.prefs_tab, PrefsTab::General, "General");
                    ui.selectable_value(&mut self.prefs_tab, PrefsTab::Browser, "Browser");
                    ui.selectable_value(&mut self.prefs_tab, PrefsTab::Transfers, "Transfers");
                    ui.selectable_value(&mut self.prefs_tab, PrefsTab::Bandwidth, "Bandwidth");
                    ui.selectable_value(&mut self.prefs_tab, PrefsTab::Connection, "Connection");
                    ui.selectable_value(&mut self.prefs_tab, PrefsTab::Update, "Update");
                });
                ui.separator();
                let s = &mut self.settings;
                match self.prefs_tab {
                    PrefsTab::General => {
                        changed |= ui.checkbox(&mut s.confirm_delete, "Confirm before deleting files").changed();
                        ui.add_space(4.0);
                        ui.label(RichText::new(format!("Settings folder: {}", store::config_dir().display())).small().color(muted()));
                    }
                    PrefsTab::Browser => {
                        changed |= ui.checkbox(&mut s.show_hidden, "Show hidden files").changed();
                        let mut two = s.local_pane;
                        if ui.checkbox(&mut two, "Show local files next to the server (two panes)").changed() {
                            self.pending_actions.push(Action::ToggleLocal);
                        }
                        ui.horizontal(|ui| {
                            ui.label("Appearance");
                            for a in [store::Appearance::System, store::Appearance::Light, store::Appearance::Dark] {
                                if ui.radio(s.appearance == a, a.label()).clicked() && s.appearance != a {
                                    s.appearance = a;
                                    changed = true;
                                }
                            }
                        });
                    }
                    PrefsTab::Transfers => changed |= prefs_transfers(ui, s, &mut pick_dir),
                    PrefsTab::Bandwidth => {
                        egui::Grid::new("bgrid").num_columns(2).spacing([8.0, 8.0]).show(ui, |ui| {
                            ui.label("Maximum download speed");
                            changed |= bandwidth_combo(ui, "pdown", &mut s.limit_down);
                            ui.end_row();
                            ui.label("Maximum upload speed");
                            changed |= bandwidth_combo(ui, "pup", &mut s.limit_up);
                            ui.end_row();
                        });
                        ui.label(RichText::new("All transfers together stay below these limits. You can also change them while transferring, in the Transfers window.").small().color(muted()));
                    }
                    PrefsTab::Connection => {
                        ui.label("Repeat failed networking tasks");
                        ui.horizontal(|ui| {
                            ui.label("Number of retries");
                            changed |= ui.add(egui::DragValue::new(&mut s.retries).range(0..=20)).changed();
                        });
                        ui.label(RichText::new("When the connection is lost during a transfer, CyberTux connects again and continues. It doesn't give up as long as each attempt gets further.").small().color(muted()));
                    }
                    PrefsTab::Update => {
                        changed |= ui.checkbox(&mut s.check_updates, "Look for a newer version when CyberTux starts").changed();
                        ui.label(RichText::new("This asks GitHub which version is the latest. Nothing about you or your servers is sent, and nothing is downloaded until you choose to.").small().color(muted()));
                        ui.add_space(4.0);
                        if ui.button("  Check Now  ").clicked() {
                            self.pending_actions.push(Action::Update);
                        }
                    }
                }
            });
        if changed {
            self.save_settings();
            self.use_settings();
        }
        if pick_dir {
            let send = self.send();
            let start = self.settings.download_dir.clone();
            std::thread::spawn(move || {
                if let Some(d) = rfd::FileDialog::new().set_directory(start).pick_folder() {
                    send(Event::PickedSettingsDir(d));
                }
            });
        }
        if !open || press.esc && !press.typing {
            self.prefs_open = false;
        }
    }

    /// Make changed settings work.
    pub(super) fn use_settings(&mut self) {
        apply_style(&self.ctx, self.settings.appearance);
        limits::UPLOAD.set(self.settings.limit_up);
        limits::DOWNLOAD.set(self.settings.limit_down);
        self.queue.set_limit(&self.rt, self.settings.max_parallel_transfers);
    }

    pub(super) fn about_window(&mut self, ctx: &egui::Context) {
        if !self.about_open {
            return;
        }
        let press = self.press(Dlg::About);
        let mut open = true;
        egui::Window::new("About CyberTux")
            .id(window_id(Dlg::About))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.vertical_centered(|ui| {
                    ui.add(egui::Image::new(&self.logo).fit_to_exact_size(Vec2::splat(96.0)));
                    ui.heading("CyberTux");
                    ui.label(format!("Version {}", env!("CARGO_PKG_VERSION")));
                    ui.add_space(4.0);
                    ui.label("A clean-room implementation of Cyberduck for Linux, Windows and macOS.");
                    ui.label(RichText::new("SFTP · FTP · FTPS · WebDAV · S3 · Azure · Google Cloud Storage · Backblaze B2").small().color(muted()));
                    ui.add_space(4.0);
                    ui.label(RichText::new("© 2026 Triwarr · GNU GPL v3 or later").small().color(muted()));
                    ui.label(RichText::new("Written from scratch; not affiliated with iterate GmbH, the makers of Cyberduck.").small().color(muted()));
                });
            });
        if !open || press.esc {
            self.about_open = false;
        }
    }
}

fn info_general(ui: &mut egui::Ui, info: &InfoDialog, url: &str, perms_ok: bool, calculate: &mut bool) {
    let e = &info.entry;
    egui::Grid::new("infogrid").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
        let name = |ui: &mut egui::Ui, s: &str| ui.label(RichText::new(s).color(muted()));
        name(ui, "Name");
        ui.label(&e.name);
        ui.end_row();
        name(ui, "Kind");
        ui.label(match (e.is_dir, e.is_link) {
            (true, false) => "Folder".to_string(),
            (true, true) => "Link to a folder".into(),
            (false, true) => "Link to a file".into(),
            (false, false) => kind_of(&e.name),
        });
        ui.end_row();
        name(ui, "Size");
        if e.is_dir {
            ui.horizontal(|ui| match &info.calc {
                Calc::No => {
                    ui.label("--");
                    *calculate = ui.small_button("Calculate").on_hover_text("Add up everything in this folder").clicked();
                }
                Calc::Running { bytes, files, .. } => {
                    ui.spinner();
                    ui.label(format!("{} in {} so far", fmt_size(bytes.load(Ordering::Relaxed)), plural(files.load(Ordering::Relaxed), "file")));
                    ui.ctx().request_repaint_after(Duration::from_millis(200));
                }
                Calc::Done(s) => {
                    ui.vertical(|ui| {
                        ui.label(format!("{} ({} bytes)", fmt_size(s.bytes), s.bytes));
                        ui.label(RichText::new(format!("{}, {}", plural(s.files, "file"), plural(s.folders, "folder"))).small().color(muted()));
                        if s.unreadable > 0 {
                            ui.label(RichText::new(format!("{} couldn't be opened, so what's inside isn't included", plural(s.unreadable, "folder"))).small().color(error()));
                        }
                    });
                }
                Calc::Failed(e) => {
                    ui.label(RichText::new(first_line(e)).color(error())).on_hover_text(e);
                    *calculate = ui.small_button("Try again").clicked();
                }
            });
        } else {
            ui.label(e.size.map(|s| format!("{} ({s} bytes)", fmt_size(s))).unwrap_or_else(|| "--".into()));
        }
        ui.end_row();
        name(ui, "Where");
        ui.label(parent_path(&e.path));
        ui.end_row();
        name(ui, "Modified");
        ui.label(e.modified.map(fmt_time).unwrap_or_else(|| "Unknown".into()));
        ui.end_row();
        if perms_ok {
            name(ui, "Permissions");
            ui.label(e.permissions.map(|p| format!("{} ({p:03o})", fmt_perms(p, e.is_dir))).unwrap_or_else(|| "Unknown".into()));
            ui.end_row();
        }
        name(ui, "URL");
        ui.horizontal(|ui| {
            ui.label(RichText::new(url).small());
            if ui.small_button("Copy").clicked() {
                ui.ctx().copy_text(url.to_string());
            }
        });
        ui.end_row();
    });
}

fn info_permissions(ui: &mut egui::Ui, info: &mut InfoDialog, apply: &mut bool) {
    let mut m = info.mode;
    egui::Grid::new("permgrid").num_columns(4).spacing([16.0, 6.0]).show(ui, |ui| {
        ui.label("");
        for s in ["Read", "Write", "Execute"] {
            ui.label(RichText::new(s).strong());
        }
        ui.end_row();
        for (who, shift) in [("Owner", 6), ("Group", 3), ("Others", 0)] {
            ui.label(who);
            for bit in [4u32, 2, 1] {
                let mask = bit << shift;
                let mut on = m & mask != 0;
                if ui.checkbox(&mut on, "").changed() {
                    if on { m |= mask } else { m &= !mask }
                }
            }
            ui.end_row();
        }
    });
    if m != info.mode {
        info.mode = m;
        info.octal = format!("{m:03o}");
    }
    let typed = parse_mode(&info.octal);
    ui.horizontal(|ui| {
        ui.label("Octal");
        let field = TextEdit::singleline(&mut info.octal).char_limit(4).desired_width(60.0);
        let field = if typed.is_none() { field.text_color(error()) } else { field };
        if ui.add(field).changed() {
            if let Some(v) = parse_mode(&info.octal) {
                info.mode = v;
            }
        }
        match typed {
            Some(_) => ui.label(RichText::new(fmt_perms(info.mode, info.entry.is_dir)).monospace().color(muted())),
            None => ui.label(RichText::new("three or four digits from 0 to 7").small().color(error())),
        };
    });
    match info.entry.permissions {
        None => {
            ui.label(RichText::new("The server doesn't tell the current permissions.").small().color(muted()));
        }
        Some(_) if info.entry.is_link => {
            ui.label(RichText::new("This is a link: the permissions are those of what it points to.").small().color(muted()));
        }
        _ => {}
    }
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        *apply = ui.add_enabled(typed.is_some() && !info.applying, egui::Button::new("  Apply  ")).clicked();
        if info.applying {
            ui.spinner();
        }
    });
}

/// Permissions as typed: 644, 0755, 2775.
fn parse_mode(s: &str) -> Option<u32> {
    let s = s.trim();
    (s.len() == 3 || s.len() == 4).then(|| u32::from_str_radix(s, 8).ok()).flatten().filter(|_| s.bytes().all(|b| b.is_ascii_digit()))
}

fn prefs_transfers(ui: &mut egui::Ui, s: &mut Settings, pick_dir: &mut bool) -> bool {
    let mut changed = false;
    egui::Grid::new("tgrid").num_columns(2).spacing([8.0, 8.0]).show(ui, |ui| {
        ui.label("Download folder");
        ui.horizontal(|ui| {
            ui.label(s.download_dir.display().to_string());
            *pick_dir = ui.button("Choose…").clicked();
        });
        ui.end_row();
        ui.label("Simultaneous transfers");
        changed |= ui.add(egui::Slider::new(&mut s.max_parallel_transfers, 1..=10)).changed();
        ui.end_row();
        ui.label("If file exists");
        egui::ComboBox::from_id_salt("ow").selected_text(s.overwrite.label()).show_ui(ui, |ui| {
            for m in [OverwriteMode::Overwrite, OverwriteMode::Skip, OverwriteMode::Rename] {
                changed |= ui.selectable_value(&mut s.overwrite, m, m.label()).changed();
            }
        });
        ui.end_row();
        ui.label("Uploads");
        changed |= ui
            .checkbox(&mut s.temp_names, "Upload with temporary filename")
            .on_hover_text("A file gets its real name when it's complete. Until then an existing\nfile stays as it was, also when the connection is lost.")
            .changed();
        ui.end_row();
        ui.label("Timestamps");
        changed |= ui
            .checkbox(&mut s.keep_dates, "Preserve modification date")
            .on_hover_text("Copies keep the date of the original file, if the server supports it.\nSynchronize always does this.")
            .changed();
        ui.end_row();
        ui.label("Transfers window");
        changed |= ui.checkbox(&mut s.open_transfers, "Open when a transfer starts").changed();
        ui.end_row();
    });
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_permissions() {
        assert_eq!(parse_mode("644"), Some(0o644));
        assert_eq!(parse_mode(" 0755 "), Some(0o755));
        assert_eq!(parse_mode("2775"), Some(0o2775));
        assert_eq!(parse_mode("007"), Some(7));
        for bad in ["", "7", "79", "799", "+44", "64a", "07777"] {
            assert_eq!(parse_mode(bad), None, "{bad}");
        }
        assert_eq!(fmt_perms(0o2775, true), "drwxrwsr-x");
        assert_eq!(fmt_perms(0o1777, true), "drwxrwxrwt");
        assert_eq!(fmt_perms(0o4644, false), "-rwSr--r--");
    }
}
