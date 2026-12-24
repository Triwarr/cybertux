//! Taking over the sites of other programs, and the folders in the list of bookmarks.

use super::*;
use crate::import::{self, Found};

pub(super) struct ImportDialog {
    id: u64,
    /// What was found, and whether it's wanted. None: still looking.
    found: Option<Vec<(Found, bool)>>,
    /// Passwords too.
    secrets: bool,
    error: Option<String>,
}

impl CyberTuxApp {
    pub(super) fn open_import(&mut self) {
        let id = self.new_id();
        self.import_dlg = Some(ImportDialog { id, found: None, secrets: false, error: None });
        let send = self.send();
        std::thread::spawn(move || send(Event::ImportFound(id, Ok(import::look_around()))));
    }

    pub(super) fn import_found(&mut self, id: u64, r: Result<Vec<Found>, String>) {
        let Some(d) = self.import_dlg.as_mut().filter(|d| d.id == id) else { return };
        match r {
            Ok(new) => {
                let all = d.found.get_or_insert_default();
                all.retain(|(f, _)| new.iter().all(|n| n.place != f.place));
                all.extend(new.into_iter().map(|f| {
                    // Those from ssh are offered while typing anyway.
                    let on = !f.sites.is_empty() && f.program != "SSH configuration";
                    (f, on)
                }));
                d.error = None;
            }
            Err(e) => d.error = Some(e),
        }
    }

    pub(super) fn import_window(&mut self, ctx: &egui::Context) {
        let press = self.press(Dlg::Import);
        let Some(d) = &mut self.import_dlg else { return };
        let mut open = true;
        let mut clicked = None;
        let mut choose = false;
        egui::Window::new("Import Bookmarks")
            .id(window_id(Dlg::Import))
            .collapsible(false)
            .resizable(false)
            .open(&mut open)
            .default_width(460.0)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.set_width(460.0);
                match &mut d.found {
                    None => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label("Looking for FileZilla, WinSCP and Cyberduck…");
                        });
                    }
                    Some(all) if all.is_empty() => {
                        ui.label("No sites of FileZilla, WinSCP or Cyberduck were found on this computer.");
                        ui.label(RichText::new("If you have them in a file (sitemanager.xml, WinSCP.ini or a .duck bookmark), choose that.").small().color(muted()));
                    }
                    Some(all) => {
                        for (f, on) in all.iter_mut() {
                            ui.add_enabled_ui(!f.sites.is_empty(), |ui| ui.checkbox(on, RichText::new(format!("{}: {}", f.program, plural(f.sites.len(), "site"))).strong()));
                            ui.horizontal(|ui| {
                                ui.add_space(24.0);
                                ui.vertical(|ui| {
                                    ui.label(RichText::new(&f.place).small().color(muted()));
                                    let names: Vec<String> = f.sites.iter().take(5).map(|s| s.bm.display_name()).collect();
                                    let more = f.sites.len() - names.len();
                                    ui.label(RichText::new(format!("{}{}", names.join(", "), if more > 0 { format!(" and {more} more") } else { String::new() })).small());
                                    if !f.left_out.is_empty() {
                                        ui.label(RichText::new(format!("Not possible here: {}", f.left_out.join(", "))).small().color(muted()));
                                    }
                                    if f.locked > 0 {
                                        ui.label(RichText::new(format!("{} behind a master password will have to be typed again.", plural(f.locked, "password"))).small().color(muted()));
                                    }
                                });
                            });
                            ui.add_space(4.0);
                        }
                        let n: usize = all.iter().filter(|(_, on)| *on).map(|(f, _)| f.passwords()).sum();
                        if n > 0 {
                            ui.separator();
                            ui.checkbox(&mut d.secrets, format!("Also take over {} into {}", plural(n, "password"), store::KEYRING));
                            ui.label(RichText::new("Otherwise they're asked for when you connect.").small().color(muted()));
                        }
                    }
                }
                if let Some(e) = &d.error {
                    ui.label(RichText::new(e).color(error()));
                }
                ui.add_space(6.0);
                ui.separator();
                let n: usize = d.found.iter().flatten().filter(|(_, on)| *on).map(|(f, _)| f.sites.len()).sum();
                ui.horizontal(|ui| {
                    choose = ui.button("Choose a File…").clicked();
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let b = egui::Button::new(RichText::new(if n == 0 { "  Import  ".into() } else { format!("  Import {n}  ") }).color(Color32::WHITE)).fill(accent_fill());
                        if ui.add_enabled(n > 0, b).clicked() || n > 0 && press.enter {
                            clicked = Some(());
                        }
                    });
                });
            });
        if choose {
            let (id, send) = (d.id, self.send());
            std::thread::spawn(move || {
                let f = rfd::FileDialog::new().set_title("Choose a List of Sites").add_filter("Lists of sites", &["xml", "ini", "duck", "reg"]).add_filter("All files", &["*"]);
                if let Some(p) = f.pick_file() {
                    send(Event::ImportFound(id, import::read(&p).map(|f| vec![f]).map_err(|e| crate::net::plain(&e))));
                }
            });
        }
        if clicked.is_some() {
            let Some(d) = self.import_dlg.take() else { return };
            let sites = d.found.into_iter().flatten().filter(|(_, on)| *on).flat_map(|(f, _)| f.sites).collect();
            self.take_over(sites, d.secrets);
        } else if !open || press.esc {
            self.import_dlg = None;
        }
    }

    fn take_over(&mut self, sites: Vec<import::Site>, secrets: bool) {
        self.reload_shared();
        let (mut new, mut known) = (0, 0);
        let mut kept = Vec::new();
        for s in sites {
            let same = |b: &Bookmark| {
                b.protocol == s.bm.protocol && b.host.eq_ignore_ascii_case(&s.bm.host) && b.port == s.bm.port && b.username == s.bm.username && norm_path(&b.path) == norm_path(&s.bm.path)
            };
            if self.bookmarks.iter().any(same) {
                known += 1;
                continue;
            }
            let mut bm = s.bm;
            if let Some(p) = s.password.filter(|p| secrets && !p.is_empty()) {
                bm.save_secret = true;
                kept.push((bm.id, p));
            }
            self.bookmarks.push(bm);
            new += 1;
        }
        self.save_bookmarks();
        self.view = View::Bookmarks;
        self.say(match (new, known) {
            (0, _) => "All of them were there already".into(),
            (n, 0) => format!("{} imported", plural(n, "bookmark")),
            (n, k) => format!("{} imported, {k} were there already", plural(n, "bookmark")),
        });
        if !kept.is_empty() {
            let send = self.send();
            std::thread::spawn(move || {
                // One message is enough when there's no keyring.
                if let Some(e) = kept.into_iter().find_map(|(id, p)| store::set_secret(id, &p).err()) {
                    send(Event::Tell(e, true));
                }
            });
        }
    }

    // ------------------------------------------------------------------ folders

    /// The folders in the list of bookmarks.
    pub(super) fn bookmark_folders(&self) -> Vec<String> {
        let mut all: Vec<String> = self.bookmarks.iter().map(|b| b.folder.clone()).filter(|f| !f.is_empty()).collect();
        all.sort_by(|a, b| natural_cmp(a, b));
        all.dedup();
        all
    }

    pub(super) fn is_folded(&self, folder: &str) -> bool {
        !folder.is_empty() && self.bookmark_filter.trim().is_empty() && self.settings.folded.iter().any(|f| f == folder)
    }

    /// The line above the bookmarks of a folder.
    pub(super) fn folder_header(&mut self, ui: &mut egui::Ui, folder: &str, n: usize) {
        let folded = self.is_folded(folder);
        let (rect, r) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 26.0), Sense::click());
        ui.painter().rect_filled(rect, CornerRadius::ZERO, if r.hovered() { hover_bg() } else { toolbar_bg() });
        let at = |x: f32, s: f32| egui::Rect::from_center_size(egui::pos2(rect.left() + x, rect.center().y), Vec2::splat(s));
        icons::paint(ui.painter(), at(14.0, 12.0), if folded { Icon::Forward } else { Icon::Caret }, muted());
        icons::paint(ui.painter(), at(34.0, 15.0), Icon::Folder, muted());
        ui.painter().text(egui::pos2(rect.left() + 48.0, rect.center().y), egui::Align2::LEFT_CENTER, folder.replace('/', " › "), egui::FontId::proportional(13.0), text());
        ui.painter().text(egui::pos2(rect.right() - 12.0, rect.center().y), egui::Align2::RIGHT_CENTER, n.to_string(), egui::FontId::proportional(11.0), muted());
        if r.clicked() {
            if folded {
                self.settings.folded.retain(|f| f != folder);
            } else {
                self.settings.folded.push(folder.to_string());
            }
            self.save_settings();
        }
        r.context_menu(|ui| {
            ui.set_min_width(200.0);
            ui.label(RichText::new("Name of the folder").small().color(muted()));
            if let Some(name) = typed_in_menu(ui, "rename folder", folder) {
                self.bookmarks.iter_mut().filter(|b| b.folder == folder).for_each(|b| b.folder = name.clone());
                self.save_bookmarks();
                ui.close();
            }
            if ui.button("Remove the Folder, Keep the Bookmarks").clicked() {
                self.bookmarks.iter_mut().filter(|b| b.folder == folder).for_each(|b| b.folder.clear());
                self.save_bookmarks();
            }
        });
    }

    /// "Move to Folder" in the menu of a bookmark.
    pub(super) fn folder_menu(&mut self, ui: &mut egui::Ui, id: Uuid) {
        let now = self.bookmarks.iter().find(|b| b.id == id).map(|b| b.folder.clone()).unwrap_or_default();
        let mut to = None;
        ui.menu_button("Move to Folder", |ui| {
            ui.set_min_width(180.0);
            if ui.radio(now.is_empty(), "No folder").clicked() {
                to = Some(String::new());
            }
            for f in self.bookmark_folders() {
                if ui.radio(f == now, f.replace('/', " › ")).clicked() {
                    to = Some(f);
                }
            }
            ui.separator();
            ui.label(RichText::new("New folder").small().color(muted()));
            to = to.take().or(typed_in_menu(ui, "new folder", ""));
        });
        if let Some(f) = to {
            self.bookmarks.iter_mut().filter(|b| b.id == id).for_each(|b| b.folder = f.clone());
            self.save_bookmarks();
            ui.close();
        }
    }
}

/// A small field in a menu. Gives what was typed, on Enter.
fn typed_in_menu(ui: &mut egui::Ui, salt: &str, before: &str) -> Option<String> {
    let id = ui.scope_id().with(salt);
    let mut s: String = ui.data(|d| d.get_temp(id)).unwrap_or_else(|| before.to_string());
    let r = ui.add(TextEdit::singleline(&mut s).desired_width(180.0).hint_text("Name, then Enter"));
    let done = r.lost_focus() && ui.input(|i| key(i, Key::Enter)) && !s.trim().is_empty();
    ui.data_mut(|d| {
        if done {
            d.remove::<String>(id);
        } else {
            d.insert_temp(id, s.clone());
        }
    });
    done.then(|| clean_folder(&s))
}

/// "Clients / Shops" as "Clients/Shops".
pub(super) fn clean_folder(s: &str) -> String {
    s.split('/').map(str::trim).filter(|p| !p.is_empty()).collect::<Vec<_>>().join("/")
}
