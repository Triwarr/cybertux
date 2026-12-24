//! Tabs: several servers in one window.
//!
//! The tab in front is kept in `CyberTuxApp` itself, the others are parked in a list. What
//! happens on a server that isn't in front is dealt with by putting its tab there for a
//! moment.

use super::*;
use std::mem::swap;

/// What belongs to one server, while another one is in front.
pub(super) struct Tab {
    pub id: u64,
    view: View,
    pub session: Option<Session>,
    conn_gen: u64,
    pub connecting: Option<String>,
    filter: String,
    sort: SortCol,
    sort_asc: bool,
    status: String,
    said: Option<Instant>,
    error: Option<(String, bool)>,
    error_seen: Option<String>,
    pw_prompt: Option<PwPrompt>,
    host_prompt: Option<(HostKeyIssue, Bookmark, Login)>,
    cert_prompt: Option<cert_ui::CertPrompt>,
    rename_dlg: Option<About<(RemoteEntry, String)>>,
    create_dlg: Option<About<(NameFor, String, String)>>,
    goto_dlg: Option<String>,
    delete_dlg: Option<About<Vec<RemoteEntry>>>,
    info_dlg: Option<InfoDialog>,
    moving: Option<SharedRemote>,
    picked: Picked,
    move_hover: Option<String>,
    up_rect: Option<egui::Rect>,
    page: usize,
    reveal: Option<usize>,
    drop_targets: Vec<(egui::Rect, String)>,
    remote_rect: egui::Rect,
    shown: std::cell::RefCell<Option<(ListKey, Arc<Vec<RemoteEntry>>)>>,
    selection: std::cell::RefCell<Option<Selection>>,
    version: u64,
}

impl Tab {
    pub fn new(id: u64) -> Tab {
        Tab {
            id,
            view: View::Bookmarks,
            session: None,
            conn_gen: 0,
            connecting: None,
            filter: String::new(),
            sort: SortCol::Name,
            sort_asc: true,
            status: String::new(),
            said: None,
            error: None,
            error_seen: None,
            pw_prompt: None,
            host_prompt: None,
            cert_prompt: None,
            rename_dlg: None,
            create_dlg: None,
            goto_dlg: None,
            delete_dlg: None,
            info_dlg: None,
            moving: None,
            picked: Picked::default(),
            move_hover: None,
            up_rect: None,
            page: 10,
            reveal: None,
            drop_targets: Vec::new(),
            remote_rect: egui::Rect::NOTHING,
            shown: Default::default(),
            selection: Default::default(),
            version: 0,
        }
    }

    /// It can't go on without the user.
    fn asks(&self) -> bool {
        self.pw_prompt.is_some() || self.host_prompt.is_some() || self.cert_prompt.is_some()
    }

    fn has(&self, r: &SharedRemote) -> bool {
        self.session.as_ref().is_some_and(|s| Arc::ptr_eq(&s.remote, r)) || self.moving.as_ref().is_some_and(|m| Arc::ptr_eq(m, r))
    }
}

/// How a tab looks in the bar.
struct Label {
    text: String,
    tip: String,
    busy: bool,
    /// Something went wrong there, or it asks something.
    mark: bool,
}

impl CyberTuxApp {
    /// Exchange what's in front with what's parked in this place.
    fn exchange(&mut self, i: usize) {
        let Some(mut t) = self.tabs.get_mut(i).map(|t| std::mem::replace(t, Tab::new(0))) else { return };
        swap(&mut self.view, &mut t.view);
        swap(&mut self.session, &mut t.session);
        swap(&mut self.conn_gen, &mut t.conn_gen);
        swap(&mut self.connecting, &mut t.connecting);
        swap(&mut self.filter, &mut t.filter);
        swap(&mut self.sort, &mut t.sort);
        swap(&mut self.sort_asc, &mut t.sort_asc);
        swap(&mut self.status, &mut t.status);
        swap(&mut self.said, &mut t.said);
        swap(&mut self.error, &mut t.error);
        swap(&mut self.error_seen, &mut t.error_seen);
        swap(&mut self.pw_prompt, &mut t.pw_prompt);
        swap(&mut self.host_prompt, &mut t.host_prompt);
        swap(&mut self.cert_prompt, &mut t.cert_prompt);
        swap(&mut self.rename_dlg, &mut t.rename_dlg);
        swap(&mut self.create_dlg, &mut t.create_dlg);
        swap(&mut self.goto_dlg, &mut t.goto_dlg);
        swap(&mut self.delete_dlg, &mut t.delete_dlg);
        swap(&mut self.info_dlg, &mut t.info_dlg);
        swap(&mut self.moving, &mut t.moving);
        swap(&mut self.picked, &mut t.picked);
        swap(&mut self.move_hover, &mut t.move_hover);
        swap(&mut self.up_rect, &mut t.up_rect);
        swap(&mut self.page, &mut t.page);
        swap(&mut self.reveal, &mut t.reveal);
        swap(&mut self.drop_targets, &mut t.drop_targets);
        swap(&mut self.remote_rect, &mut t.remote_rect);
        swap(&mut self.shown, &mut t.shown);
        swap(&mut self.selection, &mut t.selection);
        swap(&mut self.version, &mut t.version);
        self.tabs[i] = t;
    }

    /// Put another tab in front, without the user noticing.
    pub(super) fn turn_to(&mut self, i: usize) {
        if i != self.tab && i < self.tabs.len() {
            self.exchange(self.tab); // park the one in front; its place was empty
            self.exchange(i);
            self.tab = i;
        }
    }

    /// Do something with another tab, and come back.
    pub(super) fn with_tab<T>(&mut self, i: usize, f: impl FnOnce(&mut Self) -> T) -> T {
        let front = self.tab;
        if i == front {
            return f(self);
        }
        let was = std::mem::replace(&mut self.behind, true);
        self.turn_to(i);
        let r = f(self);
        self.turn_to(front);
        self.behind = was;
        r
    }

    /// The user goes to another tab.
    pub(super) fn show_tab(&mut self, i: usize) {
        if i == self.tab || i >= self.tabs.len() {
            return;
        }
        egui::Popup::close_all(&self.ctx);
        self.turn_to(i);
        self.local_active = false;
        self.ctx.request_repaint();
    }

    pub(super) fn new_tab(&mut self) {
        let id = self.new_id();
        let at = (self.tab + 1).min(self.tabs.len());
        self.tabs.insert(at, Tab::new(id));
        self.show_tab(at);
    }

    /// Disconnect, and close the tab if there are others.
    pub(super) fn close_tab(&mut self, i: usize) {
        if i >= self.tabs.len() {
            return;
        }
        self.with_tab(i, |me| {
            if me.session.is_some() || me.connecting.is_some() {
                me.disconnect();
            }
        });
        if self.tabs.len() == 1 {
            return;
        }
        let front = self.tab;
        if i == front {
            self.show_tab(if i + 1 < self.tabs.len() { i + 1 } else { i - 1 });
        }
        self.tabs.remove(i);
        if self.tab > i {
            self.tab -= 1;
        }
    }

    /// The tab in front is needed for something else: is it free?
    pub(super) fn tab_in_use(&self) -> bool {
        self.session.is_some() || self.connecting.is_some() || self.pw_prompt.is_some() || self.host_prompt.is_some() || self.cert_prompt.is_some()
    }

    /// All servers that are connected, the one in front first.
    pub(super) fn sessions(&self) -> impl Iterator<Item = &Session> {
        self.session.iter().chain(self.tabs.iter().filter_map(|t| t.session.as_ref()))
    }

    /// The tab that a connection belongs to.
    pub(super) fn tab_with(&self, r: &SharedRemote) -> Option<usize> {
        let front = self.session.as_ref().is_some_and(|s| Arc::ptr_eq(&s.remote, r)) || self.moving.as_ref().is_some_and(|m| Arc::ptr_eq(m, r));
        if front { Some(self.tab) } else { self.tabs.iter().position(|t| t.has(r)) }
    }

    fn tab_of(&self, ev: &Event) -> Option<usize> {
        let find = |here: bool, there: &dyn Fn(&Tab) -> bool| if here { Some(self.tab) } else { self.tabs.iter().position(there) };
        let search = |s: &Option<Session>, id: u64| s.as_ref().and_then(|s| s.search.as_ref()).is_some_and(|f| f.id == id);
        let info = |i: &Option<InfoDialog>, id: u64| i.as_ref().is_some_and(|i| i.id == id);
        match ev {
            Event::SecretFound { gen, .. } | Event::Connected { gen, .. } | Event::ConnectFailed { gen, .. } => find(self.conn_gen == *gen, &|t| t.conn_gen == *gen),
            Event::Listed { gen, .. } => find(self.session.as_ref().is_some_and(|s| s.list_gen == *gen), &|t| t.session.as_ref().is_some_and(|s| s.list_gen == *gen)),
            Event::SearchFound { id, .. } | Event::SearchDone { id, .. } => find(search(&self.session, *id), &|t| search(&t.session, *id)),
            Event::SizeDone { id, .. } | Event::ModeSet { id, .. } => find(info(&self.info_dlg, *id), &|t| info(&t.info_dlg, *id)),
            Event::OpDone { remote, .. } | Event::MoveDone { remote, .. } | Event::TransferDone { remote, .. } => self.tab_with(remote),
            _ => None,
        }
    }

    /// Something happened: tell the tab it's about.
    pub(super) fn handle_events(&mut self) {
        while let Ok(ev) = self.rx.try_recv() {
            match self.tab_of(&ev) {
                Some(i) => self.with_tab(i, |me| me.event(ev)),
                None => self.event(ev),
            }
        }
        // A password is asked for in a tab that isn't in front: go there, unless the user is
        // busy with another question.
        if !self.modal_open() {
            if let Some(i) = self.tabs.iter().position(Tab::asks) {
                self.show_tab(i);
            }
        }
    }

    fn label(&self, i: usize) -> Label {
        let (session, connecting, mark) = match &self.tabs[i] {
            _ if i == self.tab => (&self.session, &self.connecting, false),
            t => (&t.session, &t.connecting, t.asks() || t.error.is_some()),
        };
        match (session, connecting) {
            (_, Some(c)) => Label { text: c.clone(), tip: format!("Connecting to {c}…"), busy: true, mark },
            (Some(s), None) => Label { text: s.bm.display_name(), tip: format!("{}\n{}", s.bm.subtitle(), s.cwd), busy: s.loading, mark },
            (None, None) => Label { text: "New Tab".into(), tip: "Not connected".into(), busy: false, mark },
        }
    }

    /// The bar with tabs; there's none for a single server.
    pub(super) fn tab_bar(&mut self, ui: &mut egui::Ui, acts: &mut Vec<Action>) {
        let n = self.tabs.len();
        let room = ((ui.available_width() - 34.0) / n as f32).clamp(60.0, 200.0);
        let dragging = self.drag_items.is_some() || self.local.drag.is_some();
        let pointer = ui.ctx().pointer_latest_pos();
        let mut over = None;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            for i in 0..n {
                let l = self.label(i);
                let front = i == self.tab;
                let (rect, _) = ui.allocate_exact_size(Vec2::new(room, 26.0), Sense::hover());
                let r = ui.interact(rect, Id::unique(("tab", self.tabs[i].id)), Sense::click());
                let hot = r.hovered() || dragging && pointer.is_some_and(|p| rect.contains(p));
                if hot && dragging {
                    over = Some(i);
                }
                let fill = if front { bg() } else if hot { hover_bg() } else { toolbar_bg() };
                let round = CornerRadius { nw: 5, ne: 5, sw: 0, se: 0 };
                ui.painter().rect(rect, round, fill, Stroke::new(1.0, if front { border() } else { fill }), egui::StrokeKind::Inside);
                if front {
                    ui.painter().rect_filled(egui::Rect::from_min_size(rect.min, Vec2::new(rect.width(), 2.0)), round, accent());
                }
                let close = egui::Rect::from_center_size(egui::pos2(rect.right() - 13.0, rect.center().y), Vec2::splat(16.0));
                let c = ui.interact(close, Id::unique(("close tab", self.tabs[i].id)), Sense::click());
                let left = if l.busy {
                    ui.put(egui::Rect::from_center_size(egui::pos2(rect.left() + 13.0, rect.center().y), Vec2::splat(12.0)), egui::Spinner::new().size(12.0));
                    24.0
                } else if l.mark {
                    ui.painter().circle_filled(egui::pos2(rect.left() + 12.0, rect.center().y), 3.5, error());
                    22.0
                } else {
                    9.0
                };
                let mut job = egui::text::LayoutJob::simple_singleline(l.text.clone(), egui::FontId::proportional(12.5), if front { text() } else { muted() });
                job.wrap = egui::text::TextWrapping::truncate_at_width((rect.width() - left - 24.0).max(10.0));
                let galley = ui.painter().layout_job(job);
                ui.painter().galley(egui::pos2(rect.left() + left, rect.center().y - galley.size().y / 2.0), galley, text());
                if c.hovered() {
                    ui.painter().rect_filled(close, CornerRadius::same(3), select_bg());
                }
                if front || hot || c.hovered() {
                    icons::paint(ui.painter(), close.shrink(2.0), Icon::Remove, muted());
                }
                if c.clicked() || r.middle_clicked() {
                    acts.push(Action::CloseTab(i));
                } else if r.clicked() {
                    acts.push(Action::ShowTab(i));
                }
                r.context_menu(|ui| {
                    if ui.button("Close Tab").clicked() {
                        acts.push(Action::CloseTab(i));
                    }
                    if ui.add_enabled(n > 1, egui::Button::new("Close Other Tabs")).clicked() {
                        acts.extend((0..n).rev().filter(|k| *k != i).map(Action::CloseTab));
                    }
                    if ui.button("Open the Same Server in a New Tab").clicked() {
                        acts.push(Action::ShowTab(i));
                        acts.push(Action::SameInNewTab);
                    }
                });
                r.on_hover_text(l.tip);
                c.on_hover_text("Close");
            }
            if icons::icon_button(ui, Icon::Plus, false, true, "New Tab").clicked() {
                acts.push(Action::NewTab);
            }
        });
        // Dragged items stay above a tab for a moment: open it, to drop them there.
        match (over.filter(|i| *i != self.tab), self.tab_wait) {
            (Some(i), Some((k, since))) if i == k => {
                if since.elapsed() > Duration::from_millis(500) {
                    self.tab_wait = None;
                    self.show_tab(i);
                }
            }
            (Some(i), _) => self.tab_wait = Some((i, Instant::now())),
            (None, _) => self.tab_wait = None,
        }
    }

    /// The window is called after the server in front.
    pub(super) fn note_title(&mut self) {
        let t = match &self.session {
            Some(s) => format!("{} – CyberTux", s.bm.display_name()),
            None => "CyberTux".into(),
        };
        if t != self.title {
            self.ctx.send_viewport_cmd(egui::ViewportCommand::Title(t.clone()));
            self.title = t;
        }
    }

    /// Copy items from another server into this folder.
    pub(super) fn copy_from(&mut self, from: &SharedRemote, name: String, items: Vec<RemoteEntry>, dest: String, cut: bool) {
        let Some(s) = &self.session else { return };
        let to = s.remote.clone();
        if let (Remote::Cloud(c), "/") = (&*to, dest.as_str()) {
            let what = c.bucket_word();
            self.error = Some((format!("Open a {what} first: files can't be put at the top level."), false));
            return;
        }
        // The same server twice: it may be able to do it by itself.
        if from.server_id() == to.server_id() && !cut {
            return self.copy_items_on(to, items, dest, None);
        }
        if from.server_id() == to.server_id() {
            return self.apply(Action::Move(items, dest, false));
        }
        self.status = format!("Copying {} from {name}…", plural(items.len(), "item"));
        self.queue_job(to, Job::Relay(Arc::new(RelayJob::new(from.clone(), name, items, dest, cut))), None);
    }
}
