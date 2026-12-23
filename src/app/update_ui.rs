//! Asking whether to update, and showing how far it is.

use super::dialogs::buttons;
use super::*;
use crate::update::{self, Done, Release};

/// What's known about newer versions.
#[derive(Default)]
pub(super) struct Updates {
    state: State,
    /// The window with it is on screen.
    pub(super) open: bool,
    /// The answer that's still wanted.
    id: u64,
}

#[derive(Default)]
enum State {
    #[default]
    Unknown,
    /// `asked`: by the user, so also tell it when there's nothing new.
    Checking { asked: bool },
    Latest,
    Found(Release),
    Loading(Release, Arc<update::Progress>),
    Ready(Release, Done),
    Failed(Option<Release>, String),
}

pub(super) enum News {
    Checked(Result<Option<Release>, String>),
    Loaded(Result<Done, String>),
}

impl Updates {
    /// The version that can be downloaded, for the menu.
    fn waiting(&self) -> Option<&Release> {
        match &self.state {
            State::Found(r) | State::Loading(r, _) | State::Ready(r, _) | State::Failed(Some(r), _) => Some(r),
            _ => None,
        }
    }
}

impl CyberTuxApp {
    /// At the start of the program, unless this is just another window of it.
    pub(super) fn check_at_start(&mut self) {
        self.rt.spawn_blocking(update::clean);
        if self.settings.check_updates && std::env::var_os("CYBERTUX_NEW_WINDOW").is_none() {
            self.check_updates(false);
        }
    }

    fn check_updates(&mut self, asked: bool) {
        self.updates.id = self.new_id();
        self.updates.state = State::Checking { asked };
        self.updates.open = asked;
        let (id, send) = (self.updates.id, self.send());
        self.rt.spawn(async move {
            let r = update::check().await.map_err(|e| crate::net::plain(&e));
            send(Event::Update(id, News::Checked(r)));
        });
    }

    /// From the menu.
    pub(super) fn update_asked(&mut self) {
        match &mut self.updates.state {
            State::Checking { asked } => (*asked, self.updates.open) = (true, true),
            // Another one may have come out since.
            State::Unknown | State::Latest | State::Found(_) | State::Failed(..) => self.check_updates(true),
            State::Loading(..) | State::Ready(..) => self.updates.open = true,
        }
    }

    /// The version that can be downloaded.
    pub(super) fn newer_version(&self) -> Option<String> {
        self.updates.waiting().map(|r| r.version.clone())
    }

    pub(super) fn update_menu_text(&self) -> String {
        match self.updates.waiting() {
            Some(r) => format!("Download CyberTux {}…", r.version),
            None => "Download Latest Version…".into(),
        }
    }

    pub(super) fn update_news(&mut self, id: u64, news: News) {
        if id != self.updates.id {
            return;
        }
        let u = &mut self.updates;
        match (std::mem::take(&mut u.state), news) {
            (State::Checking { asked }, News::Checked(Ok(Some(r)))) => {
                u.open = u.open || !asked && self.settings.skip_update != r.version;
                u.state = State::Found(r);
            }
            (State::Checking { .. }, News::Checked(Ok(None))) => u.state = State::Latest,
            // Not having asked, nobody wants to know that there's no internet.
            (State::Checking { asked: false }, News::Checked(Err(e))) => dbg_log(&format!("checking for updates: {e}")),
            (State::Checking { asked: true }, News::Checked(Err(e))) => u.state = State::Failed(None, e),
            (State::Loading(r, _), News::Loaded(Ok(d))) => (u.state, u.open) = (State::Ready(r, d), true),
            (State::Loading(r, _), News::Loaded(Err(e))) => (u.state, u.open) = (State::Failed(Some(r), e), true),
            (s, _) => u.state = s,
        }
    }

    fn download_update(&mut self, r: Release) {
        self.updates.id = self.new_id();
        let prog = Arc::new(update::Progress::default());
        self.updates.state = State::Loading(r.clone(), prog.clone());
        let (id, send, dir) = (self.updates.id, self.send(), self.settings.download_dir.clone());
        self.rt.spawn(async move {
            let d = update::get(r, &prog, dir).await.map_err(|e| crate::net::plain(&e));
            send(Event::Update(id, News::Loaded(d)));
        });
    }

    pub(super) fn update_window(&mut self, ctx: &egui::Context) {
        if !self.updates.open {
            return;
        }
        let press = self.press(Dlg::Update);
        let mut open = true;
        let mut clicked = None;
        let mut log = false;
        let current = env!("CARGO_PKG_VERSION");
        let small = |ui: &mut egui::Ui, t: String| ui.label(RichText::new(t).small().color(muted()));
        egui::Window::new("Software Update")
            .id(window_id(Dlg::Update))
            .pivot(egui::Align2::CENTER_CENTER)
            .default_pos(ctx.content_rect().center())
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(420.0)
            .show(ctx, |ui| {
                ui.set_width(420.0);
                let mut whats_new = |ui: &mut egui::Ui| {
                    ui.add_space(4.0);
                    log |= ui.button("  What's New  ").on_hover_text("Shows what changed in each version").clicked();
                };
                match &self.updates.state {
                    State::Unknown | State::Checking { .. } => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label("Looking for a newer version…");
                        });
                        ui.add_space(6.0);
                        clicked = ui.horizontal(|ui| buttons(ui, "Cancel", None, &[])).inner;
                    }
                    State::Latest => {
                        ui.heading("You have the latest version");
                        ui.label(format!("CyberTux {current} is the newest version there is."));
                        whats_new(ui);
                        ui.add_space(6.0);
                        clicked = ui.horizontal(|ui| buttons(ui, "OK", None, &[])).inner;
                    }
                    State::Found(r) => {
                        ui.heading(format!("CyberTux {} is available", r.version));
                        ui.label(format!("You have version {current}. Do you want to download the new one?"));
                        whats_new(ui);
                        ui.add_space(6.0);
                        clicked = ui.horizontal(|ui| buttons(ui, "Update Now", Some(accent_fill()), &["Later", "Skip This Version"])).inner;
                    }
                    State::Loading(r, p) => {
                        let (done, total) = (p.done.load(Ordering::Relaxed), p.total.load(Ordering::Relaxed));
                        ui.heading(format!("Downloading CyberTux {}", r.version));
                        ui.add(egui::ProgressBar::new(if total > 0 { done as f32 / total as f32 } else { 0.0 }));
                        small(ui, format!("{} of {}", fmt_size(done), if total > 0 { fmt_size(total) } else { "…".into() }));
                        whats_new(ui);
                        ui.add_space(6.0);
                        clicked = ui.horizontal(|ui| buttons(ui, "Cancel", None, &[])).inner;
                        ctx.request_repaint_after(Duration::from_millis(200));
                    }
                    State::Ready(r, Done::Installed) => {
                        ui.heading(format!("CyberTux {} is installed", r.version));
                        ui.label("It's used from the next time you start CyberTux.");
                        whats_new(ui);
                        ui.add_space(6.0);
                        clicked = ui.horizontal(|ui| buttons(ui, "Restart Now", Some(accent_fill()), &["Later"])).inner;
                    }
                    State::Ready(r, Done::Setup(_)) => {
                        ui.heading(format!("CyberTux {} is ready to install", r.version));
                        ui.label("CyberTux closes for a moment, and starts again when it's done.");
                        small(ui, "If you have more CyberTux windows open, close those first.".into());
                        whats_new(ui);
                        ui.add_space(6.0);
                        clicked = ui.horizontal(|ui| buttons(ui, "Install and Restart", Some(accent_fill()), &["Later"])).inner;
                    }
                    State::Ready(r, Done::Saved(p)) => {
                        ui.heading(format!("CyberTux {} is downloaded", r.version));
                        ui.label(format!("It's in {}", p.display()));
                        let how = if cfg!(target_os = "macos") {
                            "This copy of CyberTux can't replace itself where it is. Open the download, and drag CyberTux to your Applications folder."
                        } else {
                            "This copy of CyberTux can't replace itself, because it was installed by your system or in a protected folder. Start the new one from there, or update it the way you installed it."
                        };
                        small(ui, how.into());
                        whats_new(ui);
                        ui.add_space(6.0);
                        clicked = ui.horizontal(|ui| buttons(ui, "Show in Folder", None, &["Close"])).inner;
                    }
                    State::Failed(r, e) => {
                        ui.heading(if r.is_some() { "The update didn't work" } else { "Couldn't look for a newer version" });
                        ui.label(e);
                        if r.is_some() {
                            small(ui, format!("Nothing has changed: you still have version {current}."));
                        }
                        ui.hyperlink_to("Open the download page", update::RELEASES);
                        ui.add_space(6.0);
                        clicked = ui.horizontal(|ui| buttons(ui, "Try Again", None, &["Close"])).inner;
                    }
                }
            });
        if log {
            self.show_changelog(self.newer_version());
        }
        // Enter is left out on purpose: this can appear while someone is typing.
        if clicked.is_none() && open && !press.esc {
            return;
        }
        match (&self.updates.state, clicked) {
            (State::Found(r), Some(0)) => return self.download_update(r.clone()),
            (State::Found(r), Some(2)) => {
                self.settings.skip_update = r.version.clone();
                self.save_settings();
            }
            (State::Loading(r, p), Some(_)) => {
                p.stop.store(true, Ordering::Relaxed);
                self.updates.state = State::Found(r.clone());
                self.updates.id = self.new_id();
            }
            (State::Ready(_, Done::Saved(p)), Some(0)) => self.open(p.parent().unwrap_or(p)),
            (State::Ready(_, d), Some(0)) => {
                update::at_exit(d, true);
                ctx.send_viewport_cmd(egui::ViewportCommand::Close); // asks first if transfers run
            }
            (State::Failed(Some(r), _), Some(0)) => return self.download_update(r.clone()),
            (State::Failed(None, _), Some(0)) => return self.check_updates(true),
            (State::Checking { .. }, _) => {
                self.updates.id = self.new_id();
                self.updates.state = State::Unknown;
            }
            _ => {}
        }
        self.updates.open = false;
    }
}
