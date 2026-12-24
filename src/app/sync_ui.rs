//! File → Synchronize…: choose folders and direction, review the changes, carry them out.

use super::*;
use crate::schedule::{Every, Schedule};
use crate::store::SyncPair;
use crate::sync::{Act, Direction, Filter, LocalScan, Plan, Roots, WatchSetup};

pub(super) struct SyncDialog {
    /// Changes with every comparison, so a late result isn't mistaken for another one.
    id: u64,
    /// Identifies the dialog.
    key: u64,
    remote: SharedRemote,
    /// The server's name, for display.
    server: String,
    local: String,
    remote_dir: String,
    direction: Direction,
    delete: bool,
    skip: String,
    /// What's deleted on the server goes to a folder there.
    trash: bool,
    /// Afterwards, keep uploading changes as they're made.
    keep: bool,
    /// Again at these times.
    every: Option<Every>,
    /// Show the changes first, each time.
    ask: bool,
    /// The changes are for this schedule.
    schedule: Option<Uuid>,
    server_bm: Bookmark,
    stage: Stage,
    error: Option<String>,
}

enum Stage {
    Setup,
    Comparing { cancel: Arc<AtomicBool>, count: Arc<AtomicUsize> },
    Review(Box<Review>),
}

/// The result of a comparison, with what it was made for.
struct Review {
    local: PathBuf,
    plan: Plan,
    scan: LocalScan,
}

impl SyncDialog {
    pub(super) fn remote(&self) -> &SharedRemote {
        &self.remote
    }

    pub(super) fn window(&self) -> Id {
        match self.stage {
            Stage::Review(_) => Id::unique("sync_review"),
            _ => window_id(Dlg::Sync),
        }
    }
}

impl Drop for SyncDialog {
    /// Nobody waits for the comparison anymore.
    fn drop(&mut self) {
        if let Stage::Comparing { cancel, .. } = &self.stage {
            cancel.store(true, Ordering::Relaxed);
        }
    }
}

/// Ticked changes by kind: (count, bytes).
#[derive(Default)]
struct Totals {
    up: (usize, u64),
    down: (usize, u64),
    delete_here: usize,
    delete_there: usize,
    ticked: usize,
}

fn totals(plan: &Plan) -> Totals {
    let mut t = Totals::default();
    for i in plan.items.iter().filter(|i| i.on) {
        t.ticked += 1;
        match i.act {
            Act::Upload | Act::MkdirRemote => t.up = (t.up.0 + 1, t.up.1 + i.bytes()),
            Act::Download | Act::MkdirLocal => t.down = (t.down.0 + 1, t.down.1 + i.bytes()),
            Act::DeleteLocal => t.delete_here += 1,
            Act::DeleteRemote => t.delete_there += 1,
        }
    }
    t
}

impl CyberTuxApp {
    pub(super) fn open_sync(&mut self, folder: Option<RemoteEntry>) {
        let id = self.new_id();
        let Some(s) = &self.session else { return };
        let remote_dir = folder.map(|e| e.path).unwrap_or_else(|| s.cwd.clone());
        if s.bm.protocol.is_cloud() && remote_dir == "/" {
            let what = if s.bm.protocol == Protocol::AzureBlob { "container" } else { "bucket" };
            self.error = Some((format!("Open a {what} first, or select one: the list of {what}s itself can't be synchronized."), false));
            return;
        }
        // Offer what was used for this folder before.
        let server = s.remote.server_id();
        let earlier = self.settings.sync.iter().find(|p| p.server == server && p.remote == remote_dir).cloned();
        let local = if self.settings.local_pane {
            self.local.dir.clone()
        } else {
            earlier.as_ref().map(|p| p.local.clone()).unwrap_or_default()
        };
        // Settings made for a different local folder don't apply.
        let earlier = earlier.filter(|p| p.local == local);
        self.sync_dlg = Some(SyncDialog {
            id,
            key: id,
            remote: s.remote.clone(),
            server: s.bm.display_name(),
            local: local.to_string_lossy().into_owned(),
            remote_dir,
            direction: earlier.as_ref().map(|p| p.direction).unwrap_or_default(),
            delete: earlier.as_ref().is_some_and(|p| p.delete),
            trash: earlier.as_ref().is_none_or(|p| p.trash || !p.delete),
            skip: earlier.map(|p| p.skip).unwrap_or_default(),
            keep: false,
            every: None,
            ask: true,
            schedule: None,
            server_bm: s.bm.clone(),
            stage: Stage::Setup,
            error: None,
        });
    }

    fn start_compare(&mut self) {
        let id = self.new_id();
        let send = self.send();
        let Some(d) = &mut self.sync_dlg else { return };
        let local = PathBuf::from(crate::sftp::expand_tilde(d.local.trim()));
        if d.local.trim().is_empty() || !local.is_absolute() {
            d.error = Some("Choose a local folder first.".into());
            return;
        }
        d.local = local.to_string_lossy().into_owned();
        d.error = None;
        d.id = id;
        let (cancel, count) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicUsize::new(0)));
        d.stage = Stage::Comparing { cancel: cancel.clone(), count: count.clone() };
        let pair = SyncPair {
            server: d.remote.server_id(),
            remote: d.remote_dir.clone(),
            local: local.clone(),
            direction: d.direction,
            delete: d.delete,
            skip: d.skip.clone(),
            trash: d.trash,
        };
        let roots = Roots { local, remote: d.remote_dir.clone() };
        let (remote, direction, delete, filter) = (d.remote.clone(), d.direction, d.delete, Filter::new(&d.skip));
        self.rt.spawn(async move {
            let result = sync::plan(remote, roots, direction, delete, filter, cancel, count).await.map_err(|e| crate::net::plain(&e));
            send(Event::PlanReady { id, result });
        });
        self.settings.sync.retain(|p| !(p.server == pair.server && p.remote == pair.remote));
        self.settings.sync.insert(0, pair);
        self.settings.sync.truncate(30);
        self.save_settings();
    }

    pub(super) fn plan_ready(&mut self, id: u64, result: Result<(Plan, LocalScan), String>) {
        let Some(d) = self.sync_dlg.as_mut().filter(|d| d.id == id && matches!(d.stage, Stage::Comparing { .. })) else { return };
        match result {
            Ok((plan, scan)) => d.stage = Stage::Review(Box::new(Review { local: PathBuf::from(&d.local), plan, scan })),
            Err(e) => {
                d.stage = Stage::Setup;
                d.error = Some(e);
            }
        }
    }

    /// A folder was chosen for a Synchronize dialog. It's only used if that's still asking
    /// for it: a list of changes belongs to the folder it was made for.
    pub(super) fn picked_sync_dir(&mut self, key: u64, p: PathBuf) {
        if let Some(d) = self.sync_dlg.as_mut().filter(|d| d.key == key && matches!(d.stage, Stage::Setup)) {
            d.local = p.to_string_lossy().into_owned();
            d.error = None;
        }
    }

    /// Carry out the ticked changes.
    fn start_sync(&mut self) {
        let Some(mut d) = self.sync_dlg.take() else { return };
        let Stage::Review(r) = std::mem::replace(&mut d.stage, Stage::Setup) else { return };
        let Review { local, plan, scan } = *r;
        let items: Vec<sync::Item> = plan.items.into_iter().filter(|i| i.on).collect();
        let roots = Roots { local, remote: d.remote_dir.clone() };
        if let (Some(every), None) = (d.every, d.schedule) {
            // An earlier one for the same folders is replaced.
            let same = |s: &Schedule| s.server.id == d.server_bm.id && s.remote == roots.remote && s.local == roots.local;
            let id = crate::schedule::load().iter().find(|s| same(s)).map_or_else(Uuid::new_v4, |s| s.id);
            self.save_schedule(Schedule {
                id,
                server: d.server_bm.clone(),
                local: roots.local.clone(),
                remote: roots.remote.clone(),
                direction: d.direction,
                delete: d.delete && d.direction != Direction::Mirror,
                trash: d.trash,
                skip: d.skip.clone(),
                every,
                ask: d.ask,
                on: true,
                last: chrono::Local::now().timestamp(),
                said: String::new(),
                failed: false,
            });
            d.schedule = Some(id);
        }
        let trash = (d.delete && d.trash && d.direction == Direction::Upload).then(|| sync::trash_place(&d.remote_dir, d.server_bm.protocol.is_cloud()));
        if d.keep && d.every.is_none() && d.direction == Direction::Upload {
            self.start_watch(d.remote.clone(), WatchSetup { roots, filter: Filter::new(&d.skip), delete: d.delete, scan, first: items }, trash.is_some());
            self.transfers_open |= self.settings.open_transfers;
            return;
        }
        if items.is_empty() {
            self.hang_up(&d.remote);
            return;
        }
        let n = items.len();
        let job = Job::Sync(Arc::new(SyncJob { local: roots.local, remote: roots.remote, items, remote_dirs: plan.remote_dirs, watch: None, trash }));
        let req = self.request(d.remote.clone(), job);
        let t = self.queue.push(&self.rt, req);
        self.transfers_open |= self.settings.open_transfers;
        if let Some(id) = d.schedule {
            self.schedule_started(id, t.id, n);
        }
    }

    /// What a scheduled synchronization has found.
    pub(super) fn show_schedule(&mut self, remote: SharedRemote, plan: Plan, scan: LocalScan, s: &Schedule) {
        let id = self.new_id();
        self.sync_dlg = Some(SyncDialog {
            id,
            key: id,
            remote,
            server: s.server.display_name(),
            local: s.local.to_string_lossy().into_owned(),
            remote_dir: s.remote.clone(),
            direction: s.direction,
            delete: s.delete,
            skip: s.skip.clone(),
            trash: s.trash,
            keep: false,
            every: Some(s.every),
            ask: s.ask,
            schedule: Some(s.id),
            server_bm: s.server.clone(),
            stage: Stage::Review(Box::new(Review { local: s.local.clone(), plan, scan })),
            error: None,
        });
    }

    fn start_watch(&mut self, remote: SharedRemote, setup: WatchSetup, trash: bool) {
        // One watcher per pair of folders.
        let (local, remote_dir) = (setup.roots.local.clone(), setup.roots.remote.clone());
        let server = remote.server_id();
        let same = |w: &sync::Watch| w.local == local && w.remote_dir == remote_dir && w.remote.server_id() == server;
        self.watches.iter().filter(|w| same(w)).for_each(|w| w.stop.store(true, Ordering::Relaxed));
        self.watches.retain(|w| !same(w));
        let id = self.new_id();
        let (stop, status) = (Arc::new(AtomicBool::new(false)), Arc::new(std::sync::Mutex::new("Starting…".to_string())));
        let ask: Arc<std::sync::Mutex<sync::Ask>> = Default::default();
        self.status = format!("Keeping {remote_dir} up to date with {}", local.display());
        self.watches.push(sync::Watch { id, local, remote_dir, remote, stop: stop.clone(), status: status.clone(), ask: ask.clone(), trash });
        let send = self.send();
        self.rt.spawn(sync::watch(setup, stop, status, ask, move |items| {
            let (reply, answer) = tokio::sync::oneshot::channel();
            send(Event::WatchJob { id, items, reply });
            answer
        }));
    }

    /// Changes found by a watcher: put them in the queue, and tell it what got done.
    pub(super) fn watch_job(&mut self, id: u64, items: Vec<sync::Item>, reply: tokio::sync::oneshot::Sender<sync::Outcome>) {
        let Some(w) = self.watches.iter().find(|w| w.id == id) else { return };
        // Keep the list short: failed attempts are tried again anyway, and only the most
        // recent uploads are interesting.
        let mine: Vec<(u64, bool)> = self
            .queue
            .items
            .iter()
            .filter(|t| !t.is_active() && matches!(&t.job, Job::Sync(s) if s.watch == Some(id)))
            .map(|t| (t.id, t.status() == Status::Done))
            .collect();
        let done = mine.iter().filter(|m| m.1).count();
        let old: HashSet<u64> = mine.iter().filter(|m| !m.1).chain(mine.iter().filter(|m| m.1).take(done.saturating_sub(10))).map(|m| m.0).collect();
        self.queue.items.retain(|t| !old.contains(&t.id));

        let job = Job::Sync(Arc::new(SyncJob { local: w.local.clone(), remote: w.remote_dir.clone(), items, remote_dirs: HashSet::new(), watch: Some(id), trash: w.trash.then(|| sync::trash_place(&w.remote_dir, matches!(*w.remote, Remote::Cloud(_)))) }));
        let req = self.request(w.remote.clone(), job);
        let tell = req.notify.clone();
        let reply = std::sync::Mutex::new(Some(reply));
        let notify: Notify = Arc::new(move |t: &Transfer, ok| {
            tell(t, ok);
            if let Some(r) = reply.lock().unwrap().take() {
                let _ = r.send(sync::Outcome { done: t.done_items(), stopped: t.status() == Status::Cancelled });
            }
        });
        self.queue.push(&self.rt, Request { notify, ..req });
    }

    pub(super) fn sync_window(&mut self, ctx: &egui::Context) {
        let press = self.press(Dlg::Sync);
        let send = self.send();
        let Some(d) = &mut self.sync_dlg else { return };
        let mut open = true;
        let mut did = Did::default();
        let mut stopped = false;
        let screen = ctx.content_rect();
        let review = matches!(d.stage, Stage::Review(_));
        let size = if review { Vec2::new((screen.width() - 60.0).min(860.0), (screen.height() - 120.0).min(560.0)) } else { Vec2::new(500.0, 0.0) };
        egui::Window::new("Synchronize")
            .id(d.window())
            .open(&mut open)
            .collapsible(false)
            .resizable(review)
            .default_size(size)
            .min_width(420.0)
            .pivot(egui::Align2::CENTER_CENTER)
            .default_pos(screen.center())
            .show(ctx, |ui| match &mut d.stage {
                Stage::Setup => setup_ui(ui, d, &send, press, &mut did),
                Stage::Comparing { cancel, count } => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(format!("Comparing… {} files and folders so far", count.load(Ordering::Relaxed)));
                    });
                    ui.label(RichText::new("Nothing is changed yet.").small().color(muted()));
                    ui.add_space(8.0);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button("  Cancel  ").clicked() {
                            cancel.store(true, Ordering::Relaxed);
                            stopped = true;
                        }
                    });
                    ui.ctx().request_repaint_after(Duration::from_millis(150));
                }
                Stage::Review(_) => review_ui(ui, d, &mut did),
            });
        if stopped || did.back {
            d.stage = Stage::Setup;
        }
        if did.compare {
            self.start_compare();
        } else if did.start {
            self.start_sync();
        } else if did.close || !open || press.esc && !press.typing {
            // One that a schedule made for itself isn't needed anymore.
            if let Some(d) = self.sync_dlg.take().filter(|d| self.tab_with(&d.remote).is_none()) {
                self.hang_up(&d.remote);
            }
        }
    }
}

/// What the user chose in the Synchronize window.
#[derive(Default)]
struct Did {
    compare: bool,
    start: bool,
    back: bool,
    close: bool,
}

fn setup_ui(ui: &mut egui::Ui, d: &mut SyncDialog, send: &(impl Fn(Event) + Send + Clone + 'static), press: Press, did: &mut Did) {
    egui::Grid::new("sync_grid").num_columns(2).spacing([8.0, 8.0]).min_col_width(90.0).show(ui, |ui| {
        ui.label("Local folder");
        ui.horizontal(|ui| {
            ui.add(TextEdit::singleline(&mut d.local).hint_text("Choose a folder on this computer").desired_width(290.0));
            if ui.button("Choose…").clicked() {
                let start = PathBuf::from(d.local.trim());
                let (send, key) = (send.clone(), d.key);
                std::thread::spawn(move || {
                    let mut f = rfd::FileDialog::new().set_title("Synchronize with Folder");
                    if start.is_dir() {
                        f = f.set_directory(start);
                    }
                    if let Some(p) = f.pick_folder() {
                        send(Event::PickedSyncDir(key, p));
                    }
                });
            }
        });
        ui.end_row();
        ui.label("Server folder");
        ui.add(egui::Label::new(format!("{}  ({})", d.remote_dir, d.server)).truncate());
        ui.end_row();
        ui.label("Action");
        ui.vertical(|ui| {
            for (dir, name, what) in [
                (Direction::Upload, "Upload", "Send new and changed files to the server. Files on this computer aren't touched."),
                (Direction::Download, "Download", "Get new and changed files from the server. Files on the server aren't touched."),
                (Direction::Mirror, "Mirror", "Both ways: files missing on one side are copied there, and the newest version wins. Nothing is deleted."),
            ] {
                ui.radio_value(&mut d.direction, dir, name).on_hover_text(what);
                if d.direction == dir {
                    ui.label(RichText::new(what).small().color(muted()));
                }
            }
        });
        ui.end_row();
        ui.label("Skip files");
        ui.add(TextEdit::singleline(&mut d.skip).hint_text("for example: .git; *.tmp; node_modules").desired_width(290.0));
        ui.end_row();
        if d.direction != Direction::Mirror {
            ui.label("");
            let side = if d.direction == Direction::Upload { "on the server that aren't on this computer" } else { "on this computer that aren't on the server (they go to the trash)" };
            ui.vertical(|ui| {
                ui.checkbox(&mut d.delete, format!("Delete files {side}"));
                if d.delete && d.direction == Direction::Upload {
                    ui.indent("sync_trash", |ui| {
                        ui.checkbox(&mut d.trash, "Keep them in a trash folder on the server").on_hover_text(format!("They're moved to {}, with the date. CyberTux never empties it: that's up to you.", parent_path(&sync::trash_place(&d.remote_dir, d.server_bm.protocol.is_cloud()))));
                    });
                }
            });
            ui.end_row();
        }
        ui.label("Repeat");
        schedule_ui::repeat_ui(ui, &mut d.every);
        ui.end_row();
        if d.every.is_some() {
            ui.label("");
            ui.vertical(|ui| {
                ui.checkbox(&mut d.ask, "Show me the changes first, each time");
                let mut hint = if d.ask { "Nothing is changed until you've looked.".to_string() } else { "Changes are made by themselves. Only when much would be deleted, CyberTux still asks.".into() };
                if CyberTuxApp::needs_prompt(&d.server_bm) && !d.server_bm.save_secret {
                    hint.push_str(" The password of this server isn't saved, so this only works after you've connected to it.");
                }
                ui.label(RichText::new(hint).small().color(muted()));
            });
            ui.end_row();
        }
        if d.direction == Direction::Upload && d.every.is_none() {
            ui.label("");
            ui.checkbox(&mut d.keep, "Then keep the server up to date")
                .on_hover_text("Watches the local folder and uploads every change right away, until you stop it or quit.");
            ui.end_row();
        }
    });
    if let Some(e) = &d.error {
        ui.add_space(4.0);
        ui.label(RichText::new(e).color(error()));
    }
    ui.add_space(8.0);
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        let compare = egui::Button::new(RichText::new("  Compare  ").color(Color32::WHITE)).fill(accent_fill());
        did.compare = ui.add(compare).on_hover_text("Shows what would change. Nothing is changed yet.").clicked() || press.enter;
        did.close = ui.button("  Cancel  ").clicked();
    });
}

/// The list of changes.
fn review_ui(ui: &mut egui::Ui, d: &mut SyncDialog, did: &mut Did) {
    let Stage::Review(review) = &mut d.stage else { return };
    let Review { local, plan, .. } = &mut **review;
    let t = totals(plan);
    let new = d.every.is_some() && d.schedule.is_none();
    let keep = d.keep && !new && d.direction == Direction::Upload;
    egui::Panel::bottom("sync_buttons").show_separator_line(false).frame(egui::Frame::new().inner_margin(egui::Margin { top: 8, ..Default::default() })).show(ui, |ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let (label, enabled) = match (keep, plan.items.is_empty()) {
                _ if new => (if t.ticked > 0 { "  Synchronize and Repeat  " } else { "  Save Schedule  " }, true),
                (true, true) => ("  Keep Up to Date  ", true),
                (true, false) => ("  Synchronize and Keep Up to Date  ", true),
                (false, _) => ("  Synchronize  ", t.ticked > 0),
            };
            // Say it on the button when files will be deleted.
            let gone = t.delete_here + t.delete_there;
            let trashed = t.delete_here == 0 && d.trash;
            let (label, fill) = match gone {
                0 => (label.to_string(), accent_fill()),
                _ if trashed => (format!("{}, {gone} to the Trash  ", label.trim_end()), danger_fill()),
                _ => (format!("{} and Delete {gone}  ", label.trim_end()), danger_fill()),
            };
            if (keep || new || !plan.items.is_empty()) && ui.add_enabled(enabled, egui::Button::new(RichText::new(label).color(Color32::WHITE)).fill(fill)).clicked() {
                did.start = true;
            }
            did.back = d.schedule.is_none() && ui.button("  Back  ").clicked();
            did.close = ui.button(if plan.items.is_empty() { "  Close  " } else { "  Cancel  " }).clicked();
        });
    });
    egui::CentralPanel::default().frame(egui::Frame::new()).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.add(egui::Label::new(RichText::new(local.display().to_string()).strong()).truncate());
            let (r, _) = ui.allocate_exact_size(Vec2::new(18.0, 14.0), Sense::hover());
            let arrow = |tip: egui::Pos2, dir: f32| {
                let base = tip - Vec2::new(6.0 * dir, 0.0);
                ui.painter().add(egui::Shape::convex_polygon(vec![tip, base + Vec2::new(0.0, 4.0), base - Vec2::new(0.0, 4.0)], accent(), Stroke::NONE));
            };
            ui.painter().line_segment([r.left_center() + Vec2::new(3.0, 0.0), r.right_center() - Vec2::new(3.0, 0.0)], Stroke::new(1.5, accent()));
            if d.direction != Direction::Download {
                arrow(r.right_center(), 1.0);
            }
            if d.direction != Direction::Upload {
                arrow(r.left_center(), -1.0);
            }
            ui.add(egui::Label::new(RichText::new(format!("{} ({})", d.remote_dir, d.server)).strong()).truncate());
        });
        plan_ui(ui, plan, &t, d.trash);
    });
}

fn plan_ui(ui: &mut egui::Ui, plan: &mut Plan, t: &Totals, trash: bool) {
    let count = |n: usize| plural(n, "item");
    if plan.items.is_empty() {
        ui.add_space(10.0);
        ui.label(RichText::new("Everything is up to date.").size(16.0).color(success()));
        ui.label(RichText::new(format!("{} file{} the same on both sides.", plan.same, if plan.same == 1 { " is" } else { "s are" })).color(muted()));
    } else {
        ui.horizontal_wrapped(|ui| {
            let mut parts: Vec<(String, Color32)> = Vec::new();
            if t.up.0 > 0 {
                parts.push((format!("Upload {} ({})", count(t.up.0), fmt_size(t.up.1)), text()));
            }
            if t.down.0 > 0 {
                parts.push((format!("Download {} ({})", count(t.down.0), fmt_size(t.down.1)), text()));
            }
            if t.delete_there > 0 {
                parts.push(if trash { (format!("Move {} to the trash folder on the server", count(t.delete_there)), error()) } else { (format!("Delete {} on the server", count(t.delete_there)), error()) });
            }
            if t.delete_here > 0 {
                parts.push((format!("Delete {} on this computer", count(t.delete_here)), error()));
            }
            if parts.is_empty() {
                parts.push(("Nothing selected".into(), muted()));
            }
            parts.push((format!("{} unchanged", plan.same), muted()));
            for (i, (p, col)) in parts.into_iter().enumerate() {
                if i > 0 {
                    ui.label(RichText::new("·").color(muted()));
                }
                ui.label(RichText::new(p).color(col));
            }
        });
    }
    if !plan.notes.is_empty() {
        egui::CollapsingHeader::new(format!("{} left out", count(plan.notes.len()))).id_salt("sync_notes").show(ui, |ui| {
            egui::ScrollArea::vertical().id_salt("sync_notes_scroll").max_height(90.0).show(ui, |ui| {
                for n in &plan.notes {
                    ui.label(RichText::new(n).small());
                }
            });
        });
    }
    if plan.items.is_empty() {
        return;
    }
    ui.add_space(4.0);
    let height = ui.available_height() - 30.0;
    TableBuilder::new(ui)
        .id_salt("sync_table")
        .striped(false)
        .cell_layout(Layout::left_to_right(Align::Center))
        .column(Column::exact(22.0))
        .column(Column::exact(22.0))
        .column(Column::remainder().at_least(160.0).clip(true))
        .column(Column::exact(80.0))
        .column(Column::exact(190.0).clip(true))
        .auto_shrink(false)
        .min_scrolled_height(height)
        .max_scroll_height(height)
        .header(24.0, |mut h| {
            h.col(|ui| {
                let mut all = t.ticked == plan.items.len();
                if ui.checkbox(&mut all, "").on_hover_text("Select all or none").changed() {
                    plan.items.iter_mut().for_each(|i| i.on = all);
                }
            });
            h.col(|_| {});
            for l in ["File", "Size", "Reason"] {
                h.col(|ui| {
                    ui.strong(l);
                });
            }
        })
        .body(|body| {
            body.rows(22.0, plan.items.len(), |mut row| {
                let i = &mut plan.items[row.index()];
                let mut flip = false;
                row.col(|ui| {
                    ui.checkbox(&mut i.on, "");
                });
                row.col(|ui| {
                    let (r, resp) = ui.allocate_exact_size(Vec2::splat(16.0), if i.either { Sense::click() } else { Sense::hover() });
                    let (icon, col, tip) = match i.act {
                        Act::Upload | Act::MkdirRemote => (Icon::ArrowUp, success(), if i.replaces { "Upload, replacing the file on the server" } else { "Upload" }),
                        Act::Download | Act::MkdirLocal => (Icon::ArrowDown, accent(), if i.replaces { "Download, replacing the file on this computer" } else { "Download" }),
                        Act::DeleteRemote => (Icon::Trash, error(), if trash && !i.is_dir { "Move to the trash folder on the server" } else { "Delete on the server" }),
                        Act::DeleteLocal => (Icon::Trash, error(), "Move to the trash on this computer"),
                    };
                    if i.either && resp.hovered() {
                        ui.painter().rect(r.expand(2.0), 3.0, hover_bg(), Stroke::new(1.0, hover_stroke()), egui::StrokeKind::Inside);
                    }
                    icons::paint(ui.painter(), r, icon, if i.on { col } else { disabled() });
                    let tip = if i.either { format!("{tip}.\nClick to choose the other direction.") } else { tip.to_string() };
                    flip = resp.on_hover_text(tip).clicked();
                });
                let col = if i.on { text() } else { muted() };
                row.col(|ui| {
                    let (r, _) = ui.allocate_exact_size(Vec2::splat(15.0), Sense::hover());
                    icons::paint(ui.painter(), r, if i.is_dir { Icon::Folder } else { Icon::File }, muted());
                    ui.label(RichText::new(&i.rel).color(col)).on_hover_text(details(i));
                });
                row.col(|ui| {
                    let n = if i.act.is_delete() { i.lsize.max(i.rsize) } else { i.bytes() };
                    ui.label(RichText::new(if i.is_dir { "--".into() } else { fmt_size(n) }).color(muted()));
                });
                row.col(|ui| {
                    ui.label(RichText::new(i.why).color(muted())).on_hover_text(details(i));
                });
                if flip {
                    i.flip();
                }
            });
        });
}

/// Both versions of a file, for the tooltip.
fn details(i: &sync::Item) -> String {
    let side = |size: u64, date: Option<i64>| format!("{}, {}", fmt_size(size), date.map(fmt_time).unwrap_or_else(|| "date unknown".into()));
    let mut s = i.rel.clone();
    let here = i.replaces || matches!(i.act, Act::Upload | Act::DeleteLocal);
    let there = i.replaces || matches!(i.act, Act::Download | Act::DeleteRemote);
    if !i.is_dir {
        s.push_str(&format!("\nOn this computer: {}", if here { side(i.lsize, i.lmod) } else { "–".into() }));
        s.push_str(&format!("\nOn the server: {}", if there { side(i.rsize, i.rmod) } else { "–".into() }));
    }
    s
}
