//! The panes of glass in front of the hall.

use super::feed::{short, SECONDS};
use super::rows::{cut_text, percent};
use super::scene::State;
use super::view::{state_col, AMBER, GREEN, ORANGE};
use super::*;
use egui::{Align2, UiBuilder};

/// "8.4 MB"
fn size(n: f64) -> String {
    fmt_size(n.max(0.0) as u64)
}

/// "0:48", "1:02:10"
fn clock(s: u64) -> String {
    let (h, m, s) = (s / 3600, s / 60 % 60, s % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m}:{s:02}") }
}

/// What all transfers together still have to do.
#[derive(Debug, Default, PartialEq)]
struct Sum {
    moving: usize,
    waiting: usize,
    stopped: usize,
    done: usize,
    asking: usize,
    /// Bytes that are there, and all of them, of what's moving and waiting.
    bytes: (u64, u64),
    /// Of something it isn't known yet how much it is.
    open: bool,
}

impl Sum {
    fn add(&mut self, state: Option<State>, active: bool, bytes: (u64, u64)) {
        match state {
            Some(State::Moving) => self.moving += 1,
            Some(State::Asking) => self.asking += 1,
            Some(State::Stopped) => self.stopped += 1,
            Some(State::Arrived) => self.done += 1,
            None if active => self.waiting += 1,
            None => {}
        }
        if active {
            self.open |= bytes.1 == 0;
            self.bytes = (self.bytes.0 + bytes.0, self.bytes.1 + bytes.1);
        }
    }

    /// Seconds left at this many bytes per second.
    fn left(&self, speed: f64) -> Option<u64> {
        let rest = self.bytes.1.saturating_sub(self.bytes.0);
        (speed > 1.0 && rest > 0 && !self.open).then(|| (rest as f64 / speed).ceil() as u64)
    }
}

/// The highest value on the scale of a graph: 1, 2 or 5 with zeros.
fn scale(max: f64) -> f64 {
    let max = max.max(1000.0);
    let ten = 10f64.powf(max.log10().floor());
    [1.0, 2.0, 5.0, 10.0].iter().map(|k| k * ten).find(|v| *v >= max).unwrap_or(10.0 * ten)
}

impl CyberTuxApp {
    pub(super) fn hall_panels(&mut self, ui: &mut egui::Ui, at: &Places, view: &HallView, acts: &mut Vec<Action>) {
        let p = ui.painter().clone();
        for r in [at.top, at.here, at.speed, at.told] {
            view.glass.pane(&p, r, 13.0, None);
            // Clicks and the wheel are for the pane, not for the hall behind it.
            ui.interact(r, ui.scope_id().with(("pane", r.min.x as i32, r.min.y as i32)), Sense::click_and_drag());
        }
        let inside = |ui: &mut egui::Ui, r: Rect, f: &mut dyn FnMut(&mut egui::Ui)| {
            let mut c = ui.new_child(UiBuilder::new().max_rect(r).layout(Layout::top_down(Align::Min)));
            c.set_clip_rect(r.expand(3.0).intersect(ui.clip_rect()));
            f(&mut c);
        };
        inside(ui, at.top.shrink2(vec2(10.0, 6.0)), &mut |ui| self.hall_top(ui, acts));
        inside(ui, at.here.shrink2(vec2(9.0, 10.0)), &mut |ui| self.hall_here(ui, acts));
        let flip = Flip { radius: 13.0, less_motion: self.settings.less_motion, ..Flip::new(&view.glass) };
        // The pane turns over for another server, or for the bookmarks.
        let face = match self.view {
            View::Bookmarks => 0,
            View::History => 1,
            View::Browser => 2 + self.tabs[self.tab].id,
        };
        flip.show(ui, Id::unique("hall there"), at.there, face, |ui, _| inside(ui, at.there.shrink2(vec2(9.0, 10.0)), &mut |ui| self.hall_there(ui, acts)));
        if let Some(r) = at.card {
            self.hall_card(ui, r, view);
        }
        self.local.rect = at.here;
        self.hall_speed(&p, at.speed);
        let face = self.hall.shown.map_or(0, |id| 1 + id);
        flip.show(ui, Id::unique("hall queue pane"), at.queue, face, |ui, _| self.hall_queue(ui, at.queue, acts));
        self.hall_told(ui, at.told);
    }

    /// A graph of what was transferred.
    fn hall_card(&mut self, ui: &mut egui::Ui, r: Rect, view: &HallView) {
        let Some(card) = self.hall.card.clone() else { return };
        let flip = Flip { radius: 13.0, less_motion: self.settings.less_motion, tilt: true, ..Flip::new(&view.glass) };
        let (mut chosen, pinned) = (self.hall.chosen, self.hall.pinned);
        let did = flip.show(ui, Id::unique("hall card"), r, self.hall.card_nr, |ui, _| cards::draw(ui, r, &card, &mut chosen, pinned, &fonts()));
        self.hall.chosen = chosen;
        self.hall.card_hover = ui.ctx().pointer_latest_pos().is_some_and(|p| r.contains(p));
        match did {
            Some(cards::CardEvent::Highlight(v)) => self.hall.lit = v.into_iter().collect(),
            Some(cards::CardEvent::Pin) => self.hall.pinned = !pinned,
            Some(cards::CardEvent::Next) => {
                self.hall.pinned = false;
                self.hall.next_card();
                self.hall.card_at = Instant::now();
            }
            Some(cards::CardEvent::Close) => {
                (self.hall.pinned, self.hall.chosen) = (false, None);
                self.hall.lit.clear();
                self.hall.closed_at = Some(self.hall.moved.len());
            }
            None => {}
        }
    }

    fn hall_top(&mut self, ui: &mut egui::Ui, acts: &mut Vec<Action>) {
        let r = ui.max_rect();
        ui.horizontal_centered(|ui| {
            ui.scope(|ui| {
                ui.set_max_width(430.0);
                self.menu_bar(ui, acts);
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let w = (r.width() * 0.17).clamp(110.0, 260.0);
                if self.view == View::Browser {
                    self.file_search(ui, acts, w);
                } else {
                    self.bookmark_search(ui, acts, w);
                }
                self.hall_menu(ui, acts);
                if (self.session.is_some() || self.connecting.is_some()) && ui.button("Disconnect").clicked() {
                    acts.push(Action::Disconnect);
                }
            });
        });
        // In the middle: where we are.
        let Some(s) = &self.session else { return };
        let (c, mid) = (r.center(), r.width() - 2.0 * 450.0);
        if mid < 160.0 {
            return;
        }
        let p = ui.painter();
        let name = p.layout_no_wrap(short(&s.bm.display_name(), 40), semi(14.5), text());
        let how = p.layout_no_wrap(s.bm.protocol.label().to_string(), plain(13.0), muted());
        let all = name.size().x + how.size().x + 28.0;
        let x = c.x - all / 2.0;
        p.circle_filled(pos2(x + 4.0, c.y), 4.0, if s.loading { AMBER } else { GREEN });
        let (nw, nh, hh) = (name.size().x, name.size().y, how.size().y);
        p.galley(pos2(x + 16.0, c.y - nh / 2.0), name, text());
        p.galley(pos2(x + 28.0 + nw, c.y - hh / 2.0), how, muted());
    }

    /// The hall itself: how beautiful, how lively.
    fn hall_menu(&mut self, ui: &mut egui::Ui, acts: &mut Vec<Action>) {
        let b = ui.button("Hall     ");
        caret(ui, b.rect.right() - 17.0, b.rect.center().y, text());
        egui::Popup::menu(&b).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
            ui.set_min_width(250.0);
            self.hall_choices(ui, acts);
            ui.separator();
            if ui.button("Show the Whole Hall").on_hover_text("Double-click the floor does it too").clicked() {
                self.hall.home = true;
                ui.close();
            }
            if ui.button("Leave the Datacenter").clicked() {
                acts.push(Action::SetHall(false));
                ui.close();
            }
        });
    }

    /// Also in Preferences.
    pub(in crate::app) fn hall_choices(&self, ui: &mut egui::Ui, acts: &mut Vec<Action>) {
        const NAMES: [(&str, &str); 5] = [
            ("Still", "A picture of the hall in which only the light moves. Costs next to nothing."),
            ("Light", "The machines drive, with less shine and no swaying."),
            ("Smooth", "Everything moves."),
            ("High", "With depth of field, wet floors and better shadows."),
            ("Ultra", "Everything on, as sharp and smooth as your screen can show."),
        ];
        let now = self.settings.hall_detail.unwrap_or(2).min(4);
        let mut d = now;
        ui.label(RichText::new(format!("Detail: {}", NAMES[now as usize].0)).font(semi(14.0)));
        ui.scope(|ui| {
            ui.spacing_mut().slider_width = 230.0;
            ui.add(egui::Slider::new(&mut d, 0..=4).show_value(false).step_by(1.0));
        });
        ui.label(RichText::new(NAMES[now as usize].1).small().color(muted()));
        if !self.settings.hall_chosen && self.settings.hall_detail.is_some() {
            ui.label(RichText::new("Chosen for this computer. Move the slider to decide yourself.").small().color(muted()));
        } else if ui.add(egui::Button::new(RichText::new("Let CyberTux choose").small())).on_hover_text("Measures again what this computer can do").clicked() {
            acts.push(Action::HallMeasure);
        }
        if d != now {
            acts.push(Action::HallDetail(d));
        }
        let mut less = self.settings.less_motion;
        if ui.checkbox(&mut less, "Less motion").on_hover_text("The camera stands still, and things don't glide").changed() {
            acts.push(Action::LessMotion(less));
        }
    }

    fn hall_here(&mut self, ui: &mut egui::Ui, acts: &mut Vec<Action>) {
        let r = ui.max_rect();
        ui.horizontal(|ui| {
            ui.add_space(4.0);
            ui.label(RichText::new("This computer").font(semi(16.5)));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                self.sort_button(ui, Side::Here);
                let room = ui.available_rect_before_wrap();
                let name = self.local.dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                if room.width() > 40.0 {
                    cut_text(ui.painter(), room.left() + 2.0, room.center().y + 1.0, room.width() - 6.0, &name, plain(13.0), muted());
                }
            });
        });
        ui.horizontal(|ui| self.local_bar(ui, acts));
        ui.add_space(4.0);
        let foot = 24.0;
        let list = Rect::from_min_max(pos2(r.left(), ui.cursor().top()), pos2(r.right(), r.bottom() - foot));
        self.on_glass(ui, list, |me, ui| me.hall_local_list(ui, acts));
        let list = self.local.entries(self.settings.show_hidden);
        let bytes: u64 = list.iter().filter(|e| !e.is_dir).map(|e| e.size).sum();
        let mut say = count(list.iter().filter(|e| e.is_dir).count(), list.iter().filter(|e| !e.is_dir).count(), Some(bytes));
        if let Some(t) = self.local.summary().filter(|_| self.on_local()) {
            say = t;
        }
        self.foot(ui, r, &say, self.hall.free.as_ref().and_then(|f| f.1).map(|n| format!("{} free", fmt_size(n))));
    }

    /// A list between its two lines.
    fn on_glass(&mut self, ui: &mut egui::Ui, r: Rect, f: impl FnOnce(&mut Self, &mut egui::Ui)) {
        let line = Stroke::new(1.0, Color32::from_white_alpha(20));
        ui.painter().hline(r.x_range().shrink(6.0), r.top() - 1.0, line);
        ui.painter().hline(r.x_range().shrink(6.0), r.bottom() + 1.0, line);
        let mut c = ui.new_child(UiBuilder::new().max_rect(r.shrink2(vec2(0.0, 2.0))));
        f(self, &mut c);
    }

    fn foot(&self, ui: &egui::Ui, r: Rect, left: &str, right: Option<String>) {
        let p = ui.painter();
        let y = r.bottom() - 8.0;
        let edge = right.map_or(r.right() - 6.0, |t| p.text(pos2(r.right() - 6.0, y), Align2::RIGHT_CENTER, t, plain(12.5), muted()).left() - 10.0);
        cut_text(p, r.left() + 6.0, y, edge - r.left() - 6.0, left, plain(12.5), muted());
    }

    fn sort_button(&mut self, ui: &mut egui::Ui, side: Side) {
        let b = icons::icon_button(ui, Icon::SortDown, false, true, "Sort");
        egui::Popup::menu(&b).show(|ui| {
            let (now, asc) = if side == Side::Here { (self.local.sort, self.local.asc) } else { (self.sort, self.sort_asc) };
            for (c, l) in [(SortCol::Name, "Name"), (SortCol::Size, "Size"), (SortCol::Modified, "Date")] {
                let label = if now == c { format!("{l} {}", if asc { "↑" } else { "↓" }) } else { l.to_string() };
                if ui.selectable_label(now == c, label).clicked() {
                    match side {
                        Side::Here => self.local.sort_by(c),
                        Side::Server => {
                            self.sort_asc = if now == c { !asc } else { true };
                            self.sort = c;
                        }
                    }
                    ui.close();
                }
            }
        });
    }

    fn hall_there(&mut self, ui: &mut egui::Ui, acts: &mut Vec<Action>) {
        let r = ui.max_rect();
        if self.tabs.len() > 1 {
            self.tab_bar(ui, acts);
        }
        let connected = self.session.is_some();
        let title = match (&self.session, &self.connecting) {
            (Some(s), _) => s.bm.display_name(),
            (None, Some(_)) => "Connecting…".into(),
            _ => "Where to?".into(),
        };
        ui.horizontal(|ui| {
            ui.add_space(4.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let on = self.view;
                if icons::icon_button(ui, Icon::Clock, on == View::History, true, "History").clicked() {
                    acts.push(Action::SetView(View::History));
                }
                if icons::icon_button(ui, Icon::Book, on == View::Bookmarks, true, "Bookmarks").clicked() {
                    acts.push(Action::SetView(View::Bookmarks));
                }
                if on == View::Browser {
                    self.sort_button(ui, Side::Server);
                    if icons::icon_button(ui, Icon::Refresh, false, connected, "Refresh").clicked() {
                        acts.push(Action::Refresh);
                    }
                }
                let room = ui.available_rect_before_wrap();
                cut_text(ui.painter(), room.left(), room.center().y, room.width() - 4.0, &title, semi(16.5), text());
            });
        });
        if self.view != View::Browser || !connected {
            ui.horizontal(|ui| {
                let f = ui.add(TextEdit::singleline(&mut self.quick).hint_text("Server or address").desired_width(ui.available_width() - 74.0));
                let go = f.lost_focus() && ui.input(|i| key(i, Key::Enter));
                if (ui.button("Connect").clicked() || go) && !self.quick.trim().is_empty() {
                    acts.push(Action::QuickConnect(self.quick.clone()));
                }
            });
            ui.add_space(4.0);
            let list = Rect::from_min_max(pos2(r.left(), ui.cursor().top()), r.max);
            let history = self.view == View::History;
            self.remote_rect = Rect::NOTHING;
            self.on_glass(ui, list, |me, ui| me.bookmark_list(ui, acts, history));
            return;
        }
        let (cwd, back) = self.session.as_ref().map(|s| (s.cwd.clone(), !s.back.is_empty())).unwrap_or_default();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            if icons::icon_button(ui, Icon::Back, false, back, "Back").clicked() {
                acts.push(Action::Back);
            }
            let up = icons::icon_button(ui, Icon::Up, false, cwd != "/", "Enclosing Folder (drop items here to move them up)");
            self.up_rect = (cwd != "/").then_some(up.rect);
            if up.clicked() {
                acts.push(Action::Up);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| self.path_field(ui, acts, &cwd));
        });
        ui.add_space(4.0);
        let list = Rect::from_min_max(pos2(r.left(), ui.cursor().top()), pos2(r.right(), r.bottom() - 24.0));
        self.on_glass(ui, list, |me, ui| me.hall_server_list(ui, acts));
        let all = self.visible_entries();
        let files = all.iter().filter(|e| !e.is_dir);
        let bytes = files.clone().map(|e| e.size).sum::<Option<u64>>();
        let picked = self.selected_entries();
        let say = match &self.session {
            Some(s) if s.loading => "Opening…".into(),
            _ if !self.on_local() && !picked.is_empty() => selection_summary(&picked).unwrap_or_default(),
            _ => count(all.iter().filter(|e| e.is_dir).count(), files.count(), bytes),
        };
        self.foot(ui, r, &say, None);
    }

    fn hall_speed(&self, p: &egui::Painter, r: Rect) {
        let m = &self.hall.meter.seconds;
        let (up, down) = m.back().copied().unwrap_or_default();
        let (x, y) = (r.left() + 16.0, r.top() + 22.0);
        p.text(pos2(x, y), Align2::LEFT_CENTER, "Speed", semi(14.5), text());
        let now = size(up + down);
        let (n, unit) = now.split_once(' ').unwrap_or((&now, ""));
        let big = p.text(pos2(x, y + 36.0), Align2::LEFT_CENTER, n, plain(34.0), text());
        p.text(pos2(big.right() + 7.0, y + 44.0), Align2::LEFT_CENTER, format!("{unit}/s"), plain(14.0), muted());
        if r.height() > 130.0 {
            for (k, (v, l)) in [(up, "to the server"), (down, "to this computer")].into_iter().enumerate() {
                p.text(pos2(x, y + 78.0 + 20.0 * k as f32), Align2::LEFT_CENTER, format!("{}/s {l}", size(v)), plain(12.5), muted());
            }
        }
        let g = Rect::from_min_max(pos2(r.left() + (r.width() * 0.46).max(186.0), r.top() + 20.0), pos2(r.right() - 16.0, r.bottom() - 30.0));
        if g.width() < 70.0 {
            return;
        }
        let top = scale(m.iter().map(|s| s.0 + s.1).fold(0.0, f64::max));
        for k in 0..=2 {
            let y = g.bottom() - g.height() * k as f32 / 2.0;
            p.hline(g.x_range(), y, Stroke::new(1.0, Color32::from_white_alpha(if k == 0 { 40 } else { 18 })));
            if k > 0 {
                p.text(pos2(g.left(), y - 7.0), Align2::LEFT_CENTER, format!("{}/s", size(top * k as f64 / 2.0)), plain(10.5), muted().gamma_multiply(0.8));
            }
        }
        p.text(pos2(g.left(), g.bottom() + 12.0), Align2::LEFT_CENTER, if g.width() > 120.0 { "1 minute ago" } else { "1 min" }, plain(11.5), muted());
        p.text(pos2(g.right(), g.bottom() + 12.0), Align2::RIGHT_CENTER, "now", plain(11.5), muted());
        let at = |k: usize, v: f64| pos2(g.right() - (m.len() - 1 - k) as f32 * g.width() / SECONDS as f32, g.bottom() - (v / top) as f32 * g.height());
        let pts: Vec<Pos2> = m.iter().enumerate().map(|(k, s)| at(k, s.0 + s.1)).collect();
        if pts.len() < 2 {
            return;
        }
        let mut mesh = egui::Mesh::default();
        for (k, q) in pts.iter().enumerate() {
            mesh.colored_vertex(*q, accent().gamma_multiply(0.38));
            mesh.colored_vertex(pos2(q.x, g.bottom()), Color32::TRANSPARENT);
            if k > 0 {
                let i = 2 * k as u32;
                mesh.add_triangle(i - 2, i - 1, i);
                mesh.add_triangle(i - 1, i, i + 1);
            }
        }
        p.add(mesh);
        let last = pts[pts.len() - 1];
        p.add(egui::Shape::line(pts, Stroke::new(1.8, accent())));
        p.circle_filled(last, 3.2, text());
    }

    fn hall_queue(&mut self, ui: &mut egui::Ui, r: Rect, acts: &mut Vec<Action>) {
        let shown = self.hall.shown.and_then(|id| self.queue.items.iter().find(|t| t.id == id).cloned());
        if let Some(t) = shown {
            return self.hall_transfer(ui, r, &t, acts);
        }
        self.hall.shown = None;
        let mut s = Sum::default();
        let few = self.queue.items.iter().filter(|t| t.is_active()).count() <= 50;
        for t in &self.queue.items {
            let mut bytes = t.bytes();
            // One that waits hasn't looked yet how much it is.
            if bytes.1 == 0 && few && t.status() == Status::Queued {
                bytes.1 = known_size(&t.job).unwrap_or(0);
            }
            s.add(self.hall_state(t), t.is_active(), bytes);
        }
        let p = ui.painter().clone();
        let (x0, x1, y) = (r.left() + 16.0, r.right() - 16.0, r.top() + 22.0);
        let title = p.text(pos2(x0, y), Align2::LEFT_CENTER, "Queue", semi(14.5), text()).right() + 12.0;
        // In a narrow window there's room for less.
        let wide = |s: &str, f: FontId| p.layout_no_wrap(s.to_string(), f, text()).size().x;
        let busy = s.moving + s.waiting + s.asking;
        if busy > 0 && s.bytes.1 > 0 {
            let of = if s.open { format!("{} so far", fmt_size(s.bytes.0)) } else { format!("{} of {}", fmt_size(s.bytes.0), fmt_size(s.bytes.1)) };
            let of = if wide(&of, plain(12.5)) < x1 - title { of } else if s.open { fmt_size(s.bytes.0) } else { percent(s.bytes.0 as f32 / s.bytes.1 as f32) };
            p.text(pos2(x1, y), Align2::RIGHT_CENTER, of, plain(12.5), muted());
        }
        // The average of the last seconds is steadier than the last one.
        let m = &self.hall.meter.seconds;
        let n = m.len().min(5);
        let speed = m.iter().rev().take(n).map(|v| v.0 + v.1).sum::<f64>() / n.max(1) as f64;
        match s.left(speed) {
            Some(t) if busy > 0 => {
                let b = p.text(pos2(x0, y + 36.0), Align2::LEFT_CENTER, clock(t), plain(34.0), text());
                let x = b.right() + 12.0;
                let left = if wide("left at this speed", plain(12.5)) < x1 - x { "left at this speed" } else { "left" };
                p.text(pos2(x, y + 42.0), Align2::LEFT_CENTER, left, plain(12.5), muted());
            }
            _ => {
                let say = if s.asking > 0 { "Waits for your answer" } else if busy > 0 { "On its way" } else if s.stopped > 0 { "Something stopped" } else { "Nothing to move" };
                p.text(pos2(x0, y + 36.0), Align2::LEFT_CENTER, say, plain((19.0 * (x1 - x0) / wide(say, plain(19.0))).min(19.0)), if busy > 0 || s.stopped > 0 { text() } else { muted() });
            }
        }
        let bar = Rect::from_min_max(pos2(x0, y + 64.0), pos2(x1, y + 70.0));
        p.rect_filled(bar, 3.0, Color32::from_white_alpha(22));
        if busy > 0 && s.bytes.1 > 0 && !s.open {
            p.rect_filled(bar.with_max_x(bar.left() + bar.width() * (s.bytes.0 as f32 / s.bytes.1 as f32).min(1.0)), 3.0, accent());
        }
        if r.height() > 130.0 {
            let mut x = x0;
            for (n, l, c) in [(s.moving, "moving", accent()), (s.waiting, "waiting", muted()), (s.asking, "asking", AMBER), (s.stopped, "stopped", ORANGE), (s.done, "done", GREEN)] {
                if n > 0 && x < x1 - 50.0 {
                    p.circle_filled(pos2(x + 4.0, y + 96.0), 3.5, c);
                    x = p.text(pos2(x + 13.0, y + 96.0), Align2::LEFT_CENTER, format!("{n} {l}"), plain(12.5), text()).right() + 16.0;
                }
            }
        }
        let whole = ui.interact(r, Id::unique("hall queue"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text("Open the Transfers window");
        if whole.clicked() {
            acts.push(Action::ShowTransfers);
        }
    }

    /// One transfer: clicked in the hall.
    fn hall_transfer(&mut self, ui: &mut egui::Ui, r: Rect, t: &Arc<Transfer>, acts: &mut Vec<Action>) {
        let p = ui.painter().clone();
        let (x0, x1, y) = (r.left() + 16.0, r.right() - 16.0, r.top() + 22.0);
        let state = self.hall_state(t);
        let col = state.map_or(muted(), state_col);
        cut_text(&p, x0, y, x1 - x0 - 30.0, &t.job.label(), semi(14.5), text());
        cut_text(&p, x0, y + 21.0, x1 - x0, &t.job.detail(), plain(12.0), muted());
        let ((done, total), part) = (t.bytes(), Self::hall_part(t));
        let says = match t.status() {
            Status::Failed(e) => first_line(&e),
            Status::Done => format!("Done, {} at {}/s", fmt_size(t.moved()), size(t.speed())),
            Status::Queued => "Waits for its turn".into(),
            Status::Cancelled => "Stopped".into(),
            Status::Running => {
                let mut v = vec![percent(part), format!("{} of {}", fmt_size(done), fmt_size(total)), format!("{}/s", size(t.speed()))];
                v.extend(t.time_left().map(|s| format!("{} left", clock(s))));
                v.join("   ")
            }
        };
        cut_text(&p, x0, y + 43.0, x1 - x0, &says, plain(13.0), if state == Some(State::Stopped) { col } else { text() });
        let bar = Rect::from_min_max(pos2(x0, y + 58.0), pos2(x1, y + 64.0));
        p.rect_filled(bar, 3.0, Color32::from_white_alpha(22));
        p.rect_filled(bar.with_max_x(bar.left() + bar.width() * part), 3.0, col);
        let mut c = ui.new_child(UiBuilder::new().max_rect(Rect::from_min_max(pos2(x0, y + 72.0), pos2(x1, r.bottom() - 6.0))));
        c.horizontal(|ui| {
            let failed = matches!(t.status(), Status::Failed(_) | Status::Cancelled);
            if t.is_active() && ui.button("Stop").clicked() {
                t.stop();
            }
            if failed && ui.button("Try Again").clicked() {
                acts.push(Action::Retry(vec![t.id], false));
            }
            if failed && ui.button("Remove").clicked() {
                self.queue.items.retain(|x| x.id != t.id);
            }
            if ui.button("All Transfers").clicked() {
                acts.push(Action::ShowTransfers);
            }
        });
        let x = Rect::from_center_size(pos2(x1 - 4.0, y), vec2(24.0, 24.0));
        let b = ui.interact(x, Id::unique("hall close transfer"), Sense::click()).on_hover_text("Back to the queue");
        ocean::icon(&p, ocean::Sign::Close, x.center(), if b.hovered() { text() } else { muted() }, bg());
        if b.clicked() {
            self.hall.shown = None;
        }
    }

    /// What really happened, with the time.
    fn hall_told(&mut self, ui: &mut egui::Ui, r: Rect) {
        let p = ui.painter().with_clip_rect(r);
        let (x0, x1, y) = (r.left() + 16.0, r.right() - 16.0, r.top() + 22.0);
        p.text(pos2(x0, y), Align2::LEFT_CENTER, "What happened", semi(14.5), text());
        let clock = chrono::Local::now();
        p.text(pos2(x1, y), Align2::RIGHT_CENTER, clock.format("%H:%M:%S").to_string(), plain(12.5), muted());
        if self.future.told.is_empty() {
            p.text(pos2(x0, y + 44.0), Align2::LEFT_CENTER, "Nothing yet. What you do shows up here.", plain(13.0), muted());
            return;
        }
        let n = (((x1 - x0) / 150.0) as usize).clamp(1, 8);
        let w = (x1 - x0) / n as f32;
        let ly = y + 32.0;
        p.hline(x0..=x1, ly, Stroke::new(1.5, accent().gamma_multiply(0.35)));
        let line = |x: f32, y: f32, s: &str, f: FontId, c: Color32| {
            let mut job = egui::text::LayoutJob::simple(s.to_string(), f, c, w - 14.0);
            job.wrap.max_rows = if r.height() > 130.0 { 2 } else { 1 };
            let g = p.layout_job(job);
            let h = g.size().y;
            p.galley(pos2(x, y), g, c);
            y + h
        };
        let mut undo = None;
        for (k, t) in self.future.told.iter().take(n).collect::<Vec<_>>().into_iter().rev().enumerate() {
            let x = x0 + k as f32 * w;
            let c = if t.bad { ORANGE } else { GREEN };
            p.circle_filled(pos2(x + 5.0, ly), 7.0, c.gamma_multiply(0.25));
            p.circle_filled(pos2(x + 5.0, ly), 3.6, c);
            use chrono::TimeZone;
            let when = chrono::Local.timestamp_opt(t.at, 0).single().map(|d| if d.date_naive() == clock.date_naive() { d.format("%H:%M:%S") } else { d.format("%d/%m %H:%M") }.to_string()).unwrap_or_default();
            let y = line(x, ly + 13.0, &when, plain(11.5), muted());
            let y = line(x, y + 1.0, &t.text, semi(12.5), text());
            if !t.detail.is_empty() && y < r.bottom() - 18.0 {
                line(x, y + 1.0, &t.detail, plain(12.0), if t.bad { c } else { muted() });
            }
            if t.undo.is_some() {
                let b = Rect::from_min_size(pos2(x + 62.0, ly + 10.0), vec2(46.0, 18.0));
                let hit = ui.interact(b, Id::unique(("hall undo", t.id)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                p.text(b.center(), Align2::CENTER_CENTER, "Undo", semi(12.0), if hit.hovered() { text() } else { accent() });
                if hit.clicked() {
                    undo = Some(t.id);
                }
            }
        }
        if let Some(id) = undo {
            self.put_back(id);
        }
    }
}

/// The size of a single file that still has to be transferred.
fn known_size(j: &Job) -> Option<u64> {
    match j {
        Job::Download { is_dir: false, known, .. } => known.as_ref()?.size,
        Job::Upload { local, .. } => std::fs::metadata(local).ok().filter(|m| m.is_file()).map(|m| m.len()),
        _ => None,
    }
}

fn count(folders: usize, files: usize, bytes: Option<u64>) -> String {
    let mut v = Vec::new();
    if folders > 0 {
        v.push(plural(folders, "folder"));
    }
    if files > 0 || folders == 0 {
        v.push(plural(files, "file"));
    }
    match bytes.filter(|_| files > 0) {
        Some(n) => format!("{} ({})", v.join(", "), fmt_size(n)),
        None => v.join(", "),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_add_up() {
        let mut s = Sum::default();
        s.add(Some(State::Moving), true, (30, 100));
        s.add(None, true, (0, 50));
        s.add(Some(State::Arrived), false, (70, 70));
        s.add(Some(State::Stopped), false, (5, 90));
        assert_eq!((s.moving, s.waiting, s.stopped, s.done, s.bytes), (1, 1, 1, 1, (30, 150)));
        assert_eq!(s.left(10.0), Some(12));
        assert_eq!(s.left(0.0), None);
        // A folder that's still being counted: nobody knows how long it takes.
        s.add(Some(State::Moving), true, (0, 0));
        assert_eq!(s.left(10.0), None);
    }

    #[test]
    fn the_scale_fits() {
        assert_eq!((scale(0.0), scale(1200.0), scale(4.9e6), scale(5.1e6)), (1000.0, 2000.0, 5e6, 1e7));
        assert_eq!((clock(48), clock(3730)), ("0:48".to_string(), "1:02:10".into()));
    }

    #[test]
    fn counting() {
        assert_eq!(count(2, 1, Some(1000)), "2 folders, 1 file (1 kB)");
        assert_eq!((count(0, 0, Some(0)), count(3, 0, None)), ("0 files".to_string(), "3 folders".into()));
    }
}
