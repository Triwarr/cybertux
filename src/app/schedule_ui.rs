//! Synchronizations at set times: starting them, and the window that lists them.

use super::*;
use crate::schedule::{self, Every, Schedule, DAYS};
use crate::sync::{Direction, LocalScan, Plan};

/// What one of them found.
pub(super) type Found = (SharedRemote, Plan, LocalScan);

#[derive(Default)]
pub(super) struct Schedules {
    pub open: bool,
    list: Vec<Schedule>,
    polled: Option<Instant>,
    /// Comparing now; and how to stop that.
    busy: HashMap<Uuid, Arc<AtomicBool>>,
    /// Changes the user has to look at.
    waiting: HashMap<Uuid, Found>,
    /// Transfers that belong to one, and how many changes they make.
    jobs: HashMap<u64, (Uuid, usize)>,
}

impl CyberTuxApp {
    pub(super) fn load_schedules(&mut self) {
        self.schedules.list = schedule::load();
        self.schedules.polled = Some(Instant::now());
    }

    /// Start those whose time it is.
    pub(super) fn poll_schedules(&mut self) {
        if self.schedules.polled.is_some_and(|t| t.elapsed() < Duration::from_secs(15)) {
            return;
        }
        self.load_schedules();
        let due: Vec<Uuid> = self.schedules.list.iter().filter(|s| s.due() && !self.schedule_busy(s.id)).map(|s| s.id).collect();
        for id in due {
            self.run_schedule(id, false, false);
        }
    }

    /// There are some, so the window has to look at the clock now and then.
    pub(super) fn has_schedules(&self) -> bool {
        self.schedules.list.iter().any(|s| s.on)
    }

    fn schedule_busy(&self, id: Uuid) -> bool {
        self.schedules.busy.contains_key(&id) || self.schedules.waiting.contains_key(&id) || self.schedules.jobs.values().any(|j| j.0 == id)
    }

    /// `now`: the user asked for it. `look`: only show what would change.
    fn run_schedule(&mut self, id: Uuid, now: bool, look: bool) {
        let mut s = match schedule::take(id, now) {
            Ok(Some(s)) => s,
            // Another window was faster.
            Ok(None) => return self.load_schedules(),
            Err(e) => {
                self.status = first_line(&format!("{e:#}"));
                return;
            }
        };
        if let Some(b) = self.bookmarks.iter().find(|b| b.id == s.server.id) {
            s.server = b.clone();
        }
        self.known_cert(&mut s.server);
        let known = self.same_login(&s.server).iter().find_map(|(id, _)| self.session_secrets.get(id).cloned());
        let cancel = Arc::new(AtomicBool::new(false));
        self.schedules.busy.insert(id, cancel.clone());
        self.status = format!("Scheduled synchronization: comparing {}…", s.local.display());
        let send = self.send();
        self.rt.spawn(async move {
            let key = s.server.id;
            let secret = match known {
                Some(k) => Some(k),
                None => tokio::task::spawn_blocking(move || store::get_secret(key)).await.ok().flatten(),
            };
            let result = schedule::look(&s, secret, cancel).await.map_err(|e| crate::net::plain(&e));
            send(Event::ScheduleLooked { id, look, result: result.map(Box::new) });
        });
    }

    pub(super) fn schedule_looked(&mut self, id: Uuid, look: bool, result: Result<Box<Found>, String>) {
        self.schedules.busy.remove(&id);
        let Some(s) = schedule::load().into_iter().find(|s| s.id == id) else { return };
        match result {
            Err(e) => {
                self.say(format!("Scheduled synchronization failed: {}", first_line(&e)));
                schedule::tell(id, e, true);
            }
            Ok(f) => {
                let n = f.1.items.iter().filter(|i| i.on).count();
                let odd = schedule::suspicious(&f.1);
                if look {
                    self.schedules.waiting.insert(id, *f);
                    self.review_schedule(id);
                } else if n == 0 {
                    schedule::tell(id, schedule::summary(&f.1), false);
                    self.say("Scheduled synchronization: everything is up to date".into());
                    self.hang_up(&f.0);
                } else if s.ask || odd {
                    let why = if odd { "It would delete so much that you should look first." } else { "Look at them before they're made." };
                    schedule::tell(id, format!("{} found. {why}", plural(n, "change")), odd && !s.ask);
                    self.schedules.waiting.insert(id, *f);
                    self.say(format!("Scheduled synchronization: {} waiting for you", plural(n, "change")));
                    self.ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(egui::UserAttentionType::Informational));
                } else {
                    let (remote, plan, _) = *f;
                    self.carry_out_schedule(&s, remote, plan);
                }
            }
        }
        self.load_schedules();
    }

    fn carry_out_schedule(&mut self, s: &Schedule, remote: SharedRemote, plan: Plan) {
        let items: Vec<sync::Item> = plan.items.into_iter().filter(|i| i.on).collect();
        let n = items.len();
        let job = Job::Sync(Arc::new(SyncJob { local: s.local.clone(), remote: s.remote.clone(), items, remote_dirs: plan.remote_dirs, watch: None, trash: s.trash_place() }));
        let req = self.request(remote, job);
        let t = self.queue.push(&self.rt, req);
        self.schedules.jobs.insert(t.id, (s.id, n));
    }

    /// A transfer has ended.
    pub(super) fn schedule_done(&mut self, id: u64, result: &Status) {
        let Some((s, n)) = self.schedules.jobs.remove(&id) else { return };
        match result {
            Status::Done => schedule::tell(s, format!("{} made", plural(n, "change")), false),
            Status::Failed(e) => schedule::tell(s, e.clone(), true),
            _ => schedule::tell(s, "Stopped".into(), true),
        }
        // It used a connection of its own: what's on the screen can be of the same server.
        let server = self.queue.items.iter().find(|t| t.id == id).map(|t| t.remote.server_id());
        if self.session.as_ref().is_some_and(|x| Some(x.remote.server_id()) == server && !x.loading && x.search.is_none()) {
            self.refresh();
        }
        self.load_schedules();
    }

    /// The changes go into the Synchronize window.
    fn review_schedule(&mut self, id: Uuid) {
        if self.sync_dlg.is_some() {
            return;
        }
        let (Some((remote, plan, scan)), Some(s)) = (self.schedules.waiting.remove(&id), self.schedules.list.iter().find(|s| s.id == id).cloned()) else { return };
        self.show_schedule(remote, plan, scan, &s);
        self.schedules.open = false;
    }

    /// Something in the Synchronize window was carried out for a schedule.
    pub(super) fn schedule_started(&mut self, id: Uuid, transfer: u64, n: usize) {
        self.schedules.jobs.insert(transfer, (id, n));
    }

    pub(super) fn save_schedule(&mut self, s: Schedule) {
        let what = format!("{}: {}", s.every, s.local.display());
        let r = schedule::change(|all| match all.iter_mut().find(|o| o.id == s.id) {
            Some(o) => *o = s,
            None => all.push(s),
        });
        match r {
            Ok(()) => self.say(format!("Scheduled. {what}")),
            Err(e) => self.error = Some((format!("The schedule wasn't saved: {e:#}"), false)),
        }
        self.load_schedules();
    }

    /// In the status bar: changes that wait for the user.
    pub(super) fn schedule_status(&mut self, ui: &mut egui::Ui) {
        let Some((id, n)) = self.schedules.waiting.iter().next().map(|(id, f)| (*id, f.1.items.len())) else { return };
        let r = ui.add(egui::Label::new(RichText::new(format!("Review {}", plural(n, "scheduled change"))).size(12.0).color(accent()).underline()).sense(Sense::click()));
        if r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
            self.review_schedule(id);
        }
    }

    pub(super) fn schedules_window(&mut self, ctx: &egui::Context) {
        if !self.schedules.open {
            return;
        }
        let press = self.press(Dlg::Schedules);
        let mut open = true;
        let mut run: Option<(Uuid, bool)> = None;
        let (mut review, mut stop, mut remove, mut turn) = (None, None, None, None);
        let busy = |s: &Schedules, id: Uuid| s.busy.contains_key(&id) || s.jobs.values().any(|j| j.0 == id);
        egui::Window::new("Scheduled Synchronizations").id(window_id(Dlg::Schedules)).open(&mut open).collapsible(false).resizable(true).default_width(560.0).pivot(egui::Align2::CENTER_CENTER).default_pos(ctx.content_rect().center()).show(ctx, |ui| {
            if self.schedules.list.is_empty() {
                ui.add_space(6.0);
                ui.label("There are none yet.");
                ui.label(RichText::new("Open a folder on a server, choose File → Synchronize…, and pick how often under Repeat.").color(muted()));
                ui.add_space(6.0);
                return;
            }
            egui::ScrollArea::vertical().max_height((ctx.content_rect().height() - 180.0).max(160.0)).show(ui, |ui| {
                for s in &self.schedules.list {
                    egui::Frame::new().fill(toolbar_bg()).corner_radius(6).inner_margin(10.0).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            let mut on = s.on;
                            if ui.checkbox(&mut on, "").on_hover_text("On or off").changed() {
                                turn = Some((s.id, on));
                            }
                            let arrow = match s.direction {
                                Direction::Upload => "→",
                                Direction::Download => "←",
                                Direction::Mirror => "↔",
                            };
                            ui.add(egui::Label::new(RichText::new(format!("{}  {arrow}  {}: {}", s.local.display(), s.server.display_name(), s.remote)).strong()).truncate());
                        });
                        let mut about = s.every.to_string();
                        if s.delete {
                            about.push_str(if s.trash || s.direction == Direction::Download { " · deleted files are kept in the trash" } else { " · deletes" });
                        }
                        if s.ask {
                            about.push_str(" · asks first");
                        }
                        ui.label(RichText::new(about).size(12.0).color(muted()));
                        if s.on {
                            let n = s.next();
                            let when = if n <= chrono::Local::now() { "now".into() } else { fmt_time(n.timestamp()) };
                            ui.label(RichText::new(format!("Next: {when}")).size(12.0).color(muted()));
                        }
                        if !s.said.is_empty() {
                            ui.label(RichText::new(format!("{}: {}", fmt_time(s.last), s.said)).size(12.0).color(if s.failed { error() } else { muted() }));
                        }
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            if self.schedules.waiting.contains_key(&s.id) {
                                if ui.add(egui::Button::new(RichText::new("Review Changes").color(Color32::WHITE)).fill(accent_fill())).clicked() {
                                    review = Some(s.id);
                                }
                            } else if busy(&self.schedules, s.id) {
                                ui.spinner();
                                if self.schedules.busy.contains_key(&s.id) && ui.button("Stop").clicked() {
                                    stop = Some(s.id);
                                }
                            } else {
                                if ui.button("Preview").on_hover_text("Shows what would change. Nothing is changed.").clicked() {
                                    run = Some((s.id, true));
                                }
                                if ui.button("Run Now").clicked() {
                                    run = Some((s.id, false));
                                }
                            }
                            if ui.button("Remove").clicked() {
                                remove = Some(s.id);
                            }
                        });
                    });
                    ui.add_space(4.0);
                }
            });
            ui.label(RichText::new("They run while CyberTux is open. One that was missed runs the next time you start it.").small().color(muted()));
        });
        if let Some((id, look)) = run {
            self.run_schedule(id, true, look);
        }
        if let Some(id) = review {
            self.review_schedule(id);
        }
        if let Some(c) = stop.and_then(|id| self.schedules.busy.get(&id)) {
            c.store(true, Ordering::Relaxed);
        }
        if let Some((id, on)) = turn {
            let r = schedule::change(|all| all.iter_mut().filter(|s| s.id == id).for_each(|s| (s.on, s.last) = (on, chrono::Local::now().timestamp())));
            if let Err(e) = r {
                self.error = Some((format!("{e:#}"), false));
            }
            self.load_schedules();
        }
        if let Some(id) = remove {
            let r = schedule::change(|all| all.retain(|s| s.id != id));
            if let Err(e) = r {
                self.error = Some((format!("{e:#}"), false));
            }
            if let Some(f) = self.schedules.waiting.remove(&id) {
                self.hang_up(&f.0);
            }
            self.load_schedules();
        }
        if !open || press.esc && !press.typing {
            self.schedules.open = false;
        }
    }
}

/// "Repeat" in the Synchronize window. None: only now.
pub(super) fn repeat_ui(ui: &mut egui::Ui, every: &mut Option<Every>) {
    ui.horizontal(|ui| {
        let kind = |e: &Option<Every>| match e {
            None => "Only now".to_string(),
            Some(Every::Day { .. }) => "Every day".into(),
            Some(Every::Week { .. }) => "Every week".into(),
            Some(e) => e.to_string(),
        };
        let (h, m) = match *every {
            Some(Every::Day { hour, minute } | Every::Week { hour, minute, .. }) => (hour, minute),
            _ => (2, 0),
        };
        egui::ComboBox::from_id_salt("sync_repeat").width(140.0).selected_text(kind(every)).show_ui(ui, |ui| {
            let all = [None, Some(Every::Minutes(15)), Some(Every::Minutes(60)), Some(Every::Minutes(360)), Some(Every::Day { hour: h, minute: m }), Some(Every::Week { day: 0, hour: h, minute: m })];
            for e in all {
                if ui.selectable_label(kind(every) == kind(&e), kind(&e)).clicked() {
                    *every = e;
                }
            }
        });
        if let Some(Every::Week { day, .. }) = every {
            egui::ComboBox::from_id_salt("sync_day").width(100.0).selected_text(DAYS[(*day as usize).min(6)]).show_ui(ui, |ui| {
                for (i, d) in DAYS.iter().enumerate() {
                    ui.selectable_value(day, i as u32, *d);
                }
            });
        }
        if let Some(Every::Day { hour, minute } | Every::Week { hour, minute, .. }) = every {
            ui.label("at");
            let two = |n: f64, _: std::ops::RangeInclusive<usize>| format!("{n:02}");
            ui.add(egui::DragValue::new(hour).range(0..=23).custom_formatter(two));
            ui.label(":");
            ui.add(egui::DragValue::new(minute).range(0..=59).custom_formatter(two));
        }
    });
}
