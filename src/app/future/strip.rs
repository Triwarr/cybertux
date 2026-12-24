//! The crossing at the bottom: what travels from one shore to the other, and what happened
//! before.

use super::shore::ago;
use super::*;
use crate::transfers::Question;

/// "20 seconds", "2 minutes": roughly is enough.
pub(super) fn in_words(s: u64) -> String {
    match s {
        0..90 => plural(s.max(1) as usize, "second"),
        90..5400 => plural(s.div_ceil(60) as usize, "minute"),
        _ => format!("{:.1} hours", s as f64 / 3600.0),
    }
}

impl CyberTuxApp {
    pub(super) fn crossing(&mut self, ui: &mut egui::Ui, f: &Frame, acts: &mut Acts) {
        let r = Rect::from_min_max(pos2(f.all.left(), f.strip), f.all.max);
        let active: Vec<Arc<Transfer>> = self.queue.items.iter().filter(|t| t.is_active()).cloned().collect();
        self.future.drawn.retain(|id, _| active.iter().any(|t| t.id == *id));
        if self.future.told_open {
            self.everything(ui, f, acts);
        } else if active.is_empty() {
            self.last_things(ui, f, r, acts);
        } else {
            // Those that move first.
            let mut order = active.clone();
            order.sort_by_key(|t| (t.status() != Status::Running, t.id));
            for (i, t) in order.iter().take(3).enumerate() {
                let y = f.strip + if active.len() == 1 { 33.0 } else { 32.0 + 31.0 * i as f32 };
                if y < f.all.bottom() - 10.0 {
                    self.lane(ui, f, t, y, if i == 2 && order.len() > 3 { order.len() - 3 } else { 0 }, acts);
                }
            }
            ui.ctx().request_repaint_after(Duration::from_millis(50));
        }
    }

    /// Which way it goes: true from left to right.
    fn rightward(&self, t: &Transfer) -> bool {
        match &t.job {
            Job::Download { .. } => false,
            Job::Relay(_) => self.future.left.is_none() || self.tab_with(&t.remote).map(|i| self.tabs[i].id) != self.future.left,
            _ => true,
        }
    }

    fn lane(&mut self, ui: &mut egui::Ui, f: &Frame, t: &Arc<Transfer>, y: f32, more: usize, acts: &mut Acts) {
        let p = ui.painter().clone();
        let pal = &f.pal;
        let (left, right) = (f.all.left() + 28.0, f.all.right());
        // The coast is exactly half way, so it can be seen from afar how far it is.
        let start = left + 180.0;
        let half = (f.coast.base - start).min(right - 230.0 - f.coast.base);
        let (a, b) = if half > 90.0 { (f.coast.base - half, f.coast.base + half) } else { (left + if f.narrow { 130.0 } else { 180.0 }, right - if f.narrow { 170.0 } else { 230.0 }) };
        look::text(&p, left, y + 5.0, &t.job.label(), look::medium(14.0), pal.ink, a - left - 14.0);
        let asks = self.questions.front().is_some_and(|q| Arc::ptr_eq(&q.transfer, t));
        let ((done, total), files) = (t.bytes(), (t.files_done.load(Ordering::Relaxed), t.files_total.load(Ordering::Relaxed)));
        let part = if total > 0 { done as f32 / total as f32 } else if files.1 > 0 { files.0 as f32 / files.1 as f32 } else { 0.0 };
        let was = self.future.drawn.get(&t.id).copied().unwrap_or(0.0);
        // Towards the real value, never back.
        let step = ui.input(|i| i.stable_dt).min(0.1) * 6.0;
        let part = (was + (part.clamp(0.0, 1.0) - was).max(0.0) * step.min(1.0)).max(was);
        self.future.drawn.insert(t.id, part);
        let to_right = self.rightward(t);
        let at = if asks { (a + b) / 2.0 } else if to_right { look::lerp(a, b, part) } else { look::lerp(b, a, part) };
        let n = ((b - a) / 11.0) as usize;
        let ahead = |x: f32| if to_right { x > at + 16.0 } else { x < at - 16.0 };
        look::dots(&p, (0..=n).map(|k| pos2(a + (b - a) * k as f32 / n.max(1) as f32, y)).filter(|q| ahead(q.x)), 1.5, pal.muted.gamma_multiply(0.6));
        let from = if to_right { a } else { b };
        let running = t.status() == Status::Running;
        if (at - from).abs() > 2.0 {
            let line = [pos2(from, y), pos2(at, y)];
            if !pal.dark {
                look::round_line(&p, &line, 7.0, pal.yolk_rim);
            }
            look::round_line(&p, &line, 4.4, pal.yolk);
        }
        let c = pos2(at, y);
        p.circle(c, 13.5, if running { pal.yolk } else { pal.panel }, Stroke::new(1.4, pal.yolk_rim));
        let dir = match &t.job {
            Job::Download { is_dir, .. } => *is_dir,
            Job::Upload { local, .. } => files.1 > 1 || local.is_dir(),
            j => j.items().len() > 1 || j.items().iter().any(|e| e.is_dir),
        };
        if asks {
            p.text(c, egui::Align2::CENTER_CENTER, "?", look::semi(17.0), look::ON_YOLK);
        } else if dir {
            look::pocket(&p, pal, c + vec2(0.0, -0.5), 0.44, Tint { mark: look::ON_YOLK, back: look::rgb(0x1F4A50), water: pal.yolk, strip: pal.yolk }, &[], false);
        } else {
            look::sign(&p, Kind::of(&t.job.label()), c, 0.62, 1.75, if running { look::ON_YOLK } else { pal.ink });
        }
        let says = match (asks, t.status(), t.note()) {
            (true, ..) => "needs an answer".to_string(),
            (_, Status::Queued, _) => "waits for its turn".into(),
            (_, _, Some(n)) => n,
            _ => {
                let left = t.time_left().map(|s| format!("{} left", in_words(s)));
                let count = (files.1 > 1).then(|| format!("{} of {}", files.0, files.1));
                [count, left].into_iter().flatten().collect::<Vec<_>>().join(", ")
            }
        };
        let says = if more > 0 { format!("{says}  +{more} waiting") } else { says };
        let room = right - 62.0 - b - 18.0;
        let w = look::width(&p, &says, look::regular(14.0)).min(room);
        look::text(&p, right - 62.0 - w, y + 5.0, &says, if asks { look::medium(14.0) } else { look::regular(14.0) }, pal.ink, room);
        let x = pos2(right - 36.0, y);
        let stop = ui.interact(Rect::from_center_size(x, vec2(30.0, 28.0)), Id::unique(("stop lane", t.id)), Sense::click());
        if stop.hovered() {
            p.circle_filled(x, 14.0, pal.quiet(true));
        }
        look::icon(&p, Sign::Close, x, pal.ink, pal.land);
        if stop.on_hover_text("Stop").clicked() {
            t.stop();
        }
        let hover = Rect::from_min_max(pos2(left, y - 14.0), pos2(right - 60.0, y + 14.0));
        let h = ui.interact(hover, Id::unique(("lane", t.id)), Sense::click());
        let speed = format!("{} of {}, {}/s", short_size(done), short_size(total), short_size(t.speed() as u64));
        if h.on_hover_text(format!("{}\n{speed}", t.job.detail())).clicked() {
            acts.push((None, Action::ShowTransfers));
        }
    }

    /// Nothing travels: what happened last.
    fn last_things(&mut self, ui: &mut egui::Ui, f: &Frame, r: Rect, acts: &mut Acts) {
        let p = ui.painter().clone();
        let pal = &f.pal;
        let now = chrono::Local::now().timestamp();
        let tall = r.height() > 110.0;
        if self.future.told.is_empty() {
            let old = self.leftovers.iter().filter(|l| !l.waits()).count();
            let msg = if self.leftovers.len() > old {
                format!("{} as soon as the place is open.", if self.leftovers.len() - old == 1 { "1 file goes".to_string() } else { format!("{} files go", self.leftovers.len() - old) })
            } else if old == 0 {
                if self.status.is_empty() || !self.said.is_some_and(|t| t.elapsed() < Duration::from_secs(8)) { if self.future.home { "Click a place to go there." } else { "Drag things across the coast, or pick them and press Send." }.to_string() } else { self.status.clone() }
            } else {
                String::new()
            };
            look::text(&p, r.left() + 28.0, r.top() + if tall { 42.0 } else { 25.0 }, &msg, look::regular(14.0), pal.muted, if f.narrow { r.width() - 60.0 } else { f.coast.base - r.left() - 48.0 });
            if old > 0 && self.leftovers.len() == old {
                let n = old;
                let y = r.top() + if tall { 42.0 } else { 25.0 };
                let w = look::text(&p, r.left() + 28.0, y, &format!("{} not finished last time", if n == 1 { "1 transfer was".into() } else { format!("{n} transfers were") }), look::medium(14.0), pal.ink, 320.0);
                if self.button(ui, f, pos2(r.left() + 44.0 + w, y - 22.0), "Go on", true).clicked() {
                    acts.push((None, Action::ResumeLeftovers(self.leftovers.iter().map(|l| l.id()).collect())));
                }
            }
            return;
        }
        let mut open = false;
        if tall {
            // On the home screen there's room for the last three.
            let y = r.top() + 30.0;
            let n = ((r.width() - 56.0) / 11.0) as usize;
            look::dots(&p, (0..n).map(|k| pos2(r.left() + 28.0 + k as f32 * 11.0, y)), 1.4, pal.muted.gamma_multiply(0.55));
            // One on land, the others on the water: the coast shouldn't run through the words.
            let cols = if r.width() > 1000.0 { 4 } else if r.width() > 760.0 { 3 } else { 2 };
            let land = f.coast.base - r.left() - 28.0;
            let wide = (r.right() - f.coast.base - 52.0) / (cols - 1) as f32;
            let mut back = None;
            for (k, t) in self.future.told.iter().take(cols).enumerate() {
                let (x, wide) = if k == 0 && land > 180.0 { (r.left() + 28.0, land) } else { (f.coast.base + 28.0 + (k as f32 - if land > 180.0 { 1.0 } else { 0.0 }) * wide, wide) };
                if x + 60.0 > r.right() {
                    break;
                }
                let under = if x + 12.0 < f.coast.base { pal.land_strip } else { pal.tint(0).strip };
                p.circle_filled(pos2(x + 15.0, y), 21.0, under);
                look::pebble(&p, pal, t.kind, pos2(x + 15.0, y), 30.0, look::State::Lying, under);
                look::text(&p, x, r.top() + 70.0, &t.text, look::semi(14.5), if t.bad { pal.danger } else { pal.ink }, wide - 26.0);
                look::text(&p, x, r.top() + 88.0, &[t.detail.clone(), ago(t.at, now)].iter().filter(|s| !s.is_empty()).cloned().collect::<Vec<_>>().join(", "), look::regular(12.5), pal.muted, wide - 26.0);
                if t.undo.is_some() {
                    back = back.or(Some((t.id, pos2(x, r.top() + 94.0))).filter(|(_, at)| self.button(ui, f, *at, "Put it back", false).clicked()).map(|b| b.0));
                }
            }
            if let Some(id) = back {
                self.put_back(id);
            }
            let l = "Everything that happened";
            let w = look::width(&p, l, look::semi(13.5));
            let b = Rect::from_min_size(pos2(r.right() - w - 44.0, r.bottom() - 32.0), vec2(w + 20.0, 26.0));
            let resp = ui.interact(b, Id::unique("everything"), Sense::click());
            if self.future.told.len() > cols {
                look::text(&p, b.left() + 10.0, b.top() + 18.0, l, look::semi(13.5), if resp.hovered() { pal.muted } else { pal.ink }, w + 4.0);
                open = resp.clicked();
            }
        } else {
            let t = &self.future.told[0];
            let y = r.center().y;
            let under = pal.land_strip;
            look::pebble(&p, pal, t.kind, pos2(r.left() + 40.0, y), 21.0, look::State::Lying, under);
            let mut x = r.left() + 60.0;
            x += look::text(&p, x, y + 5.0, &t.text, look::medium(14.0), if t.bad { pal.danger } else { pal.ink }, r.width() * 0.5) + 10.0;
            x += look::text(&p, x, y + 5.0, &[t.detail.clone(), ago(t.at, now)].iter().filter(|s| !s.is_empty()).cloned().collect::<Vec<_>>().join(", "), look::regular(12.5), pal.muted, (r.right() - x - 170.0).max(40.0)) + 14.0;
            let (id, undo) = (t.id, t.undo.is_some());
            if undo && self.button(ui, f, pos2(x, y - 17.0), "Put it back", false).clicked() {
                self.put_back(id);
            }
            if self.round(ui, f, pos2(r.right() - 36.0, y), Sign::More, pal.land, "Everything that happened").clicked() {
                open = true;
            }
            ui.ctx().request_repaint_after(Duration::from_secs(20));
        }
        self.future.told_open |= open;
    }

    /// The whole log.
    fn everything(&mut self, ui: &mut egui::Ui, f: &Frame, _acts: &mut Acts) {
        let pal = f.pal;
        let h = (f.all.height() * 0.6).min(60.0 + self.future.told.len() as f32 * 46.0 + 20.0).max(160.0);
        let r = Rect::from_min_max(pos2(f.all.left() + 12.0, f.all.bottom() - h - 12.0), pos2(f.all.right() - 12.0, f.all.bottom() - 12.0));
        let mut close = false;
        let mut back = None;
        let mut show = None;
        egui::Area::new(Id::unique("told")).order(egui::Order::Foreground).fixed_pos(r.min).show(ui.ctx(), |ui| {
            let (rect, _) = ui.allocate_exact_size(r.size(), Sense::click_and_drag());
            let p = ui.painter().clone();
            look::shadow(&p, rect, 22.0, pal.dark);
            p.rect_filled(rect, 22.0, pal.panel);
            look::text(&p, rect.left() + 24.0, rect.top() + 36.0, "Everything that happened", look::semi(18.0), pal.ink, rect.width() - 100.0);
            let inner = Frame { all: rect, pal, coast: f.coast.clone(), strip: f.strip, narrow: f.narrow };
            close = self.round(ui, &inner, pos2(rect.right() - 32.0, rect.top() + 30.0), Sign::Close, pal.panel, "Close").clicked();
            let list = Rect::from_min_max(rect.min + vec2(14.0, 54.0), rect.max - vec2(14.0, 10.0));
            let now = chrono::Local::now().timestamp();
            ui.scope_builder(egui::UiBuilder::new().max_rect(list), |ui| {
                egui::ScrollArea::vertical().auto_shrink(false).show_rows(ui, 46.0, self.future.told.len(), |ui, range| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    for k in range {
                        let t = &self.future.told[k];
                        let (row, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 46.0), Sense::click());
                        let p = ui.painter().clone();
                        if resp.hovered() && t.show.is_some() {
                            p.rect_filled(row, 14.0, pal.quiet(false));
                        }
                        look::pebble(&p, &pal, t.kind, pos2(row.left() + 26.0, row.center().y), 27.0, look::State::Lying, pal.panel);
                        let room = row.width() - 60.0 - if t.undo.is_some() { 130.0 } else { 10.0 };
                        look::text(&p, row.left() + 52.0, row.center().y - 3.0, &t.text, look::semi(14.5), if t.bad { pal.danger } else { pal.ink }, room);
                        look::text(&p, row.left() + 52.0, row.center().y + 14.0, &[t.detail.clone(), ago(t.at, now)].iter().filter(|s| !s.is_empty()).cloned().collect::<Vec<_>>().join(", "), look::regular(12.5), pal.muted, room);
                        if t.undo.is_some() && self.button(ui, &inner, pos2(row.right() - 124.0, row.center().y - 17.0), "Put it back", false).clicked() {
                            back = Some(t.id);
                        } else if resp.clicked() {
                            show = t.show.clone();
                        }
                    }
                });
            });
        });
        if let Some(id) = back {
            self.put_back(id);
        }
        if let Some(s) = show {
            self.go_to_spot(s);
            close = true;
        }
        let outside = ui.input(|i| i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|p| !r.contains(p)));
        if close || outside || ui.input(|i| i.key_pressed(Key::Escape)) {
            self.future.told_open = false;
        }
    }

    fn go_to_spot(&mut self, s: Spot) {
        match s {
            Spot::Land(d) => {
                self.future.home = false;
                self.future.left = None;
                self.use_shore(true);
                self.local_go(d);
            }
            Spot::Water { tab, dir } => {
                if let Some(i) = self.tab_index(tab) {
                    self.future.home = false;
                    if self.future.left != Some(tab) {
                        self.future.right = tab;
                    }
                    self.show_tab(i);
                    self.go(dir);
                }
            }
            Spot::Island { .. } => {}
        }
    }

    /// "Which one stays?": two halves, one for each shore. Gives the button of the usual
    /// question that this answer stands for: Replace, Keep Both, Skip or Stop.
    pub(in crate::app) fn which_one(&self, ctx: &egui::Context, q: &Question, all: &mut bool) -> Option<usize> {
        let pal = Pal::new(ctx.theme() == egui::Theme::Dark);
        let mut clicked = None;
        let id = Id::unique("which one");
        let area = egui::Modal::default_area(id).anchor(egui::Align2::CENTER_BOTTOM, vec2(0.0, -120.0));
        let frame = egui::Frame::new().fill(pal.panel).corner_radius(24).inner_margin(0).shadow(egui::Shadow { offset: [0, 8], blur: 30, spread: 0, color: Color32::from_black_alpha(60) });
        Modal::new(id).area(area).frame(frame).backdrop_color(Color32::from_black_alpha(if pal.dark { 110 } else { 50 })).show(ctx, |ui| {
            let wide = 560.0f32.min(ctx.content_rect().width() - 24.0);
            let (r, _) = ui.allocate_exact_size(vec2(wide, 250.0), Sense::hover());
            let p = ui.painter().clone();
            look::text(&p, r.left() + 24.0, r.top() + 36.0, &format!("{} is already there. Which one stays?", q.name), look::semi(18.0), pal.ink, wide - 48.0);
            let c = Rect::from_min_size(r.min + vec2(14.0, 56.0), vec2(wide - 28.0, 116.0));
            let mid = c.center().x;
            let wave = |y: f32| mid + 6.0 * ((y - c.top()) / 17.0 + 0.6).sin();
            let steps: Vec<f32> = (0..=29).map(|k| c.top() + k as f32 * 4.0).collect();
            let edge: Vec<Pos2> = steps.iter().map(|y| pos2(wave(*y), *y)).collect();
            let water = pal.tint(0);
            p.rect_filled(Rect::from_min_max(c.min, pos2(mid - 6.0, c.bottom())), CornerRadius { nw: 14, sw: 14, ne: 0, se: 0 }, pal.land_strip);
            p.rect_filled(Rect::from_min_max(pos2(mid + 6.0, c.top()), c.max), CornerRadius { nw: 0, sw: 0, ne: 14, se: 14 }, water.water);
            let side = |x: f32| steps.iter().map(|y| pos2(x, *y)).collect::<Vec<_>>();
            look::band(&p, &side(mid - 7.0), &edge, pal.land_strip);
            look::band(&p, &edge, &side(mid + 7.0), water.water);
            p.add(egui::epaint::PathShape::line(edge, Stroke::new(2.5, pal.coast)));
            let now = chrono::Local::now().timestamp();
            // On the left what's on this side, on the right the server's.
            let (mine, theirs) = if q.on_server { (&q.new, &q.there) } else { (&q.there, &q.new) };
            let relay = matches!(q.transfer.job, Job::Relay(_));
            let newer = match (mine.modified, theirs.modified) {
                (Some(a), Some(b)) if (a - b).abs() > 2 => Some(a > b),
                _ => None,
            };
            for (k, l) in [mine, theirs].into_iter().enumerate() {
                let h = if k == 0 { Rect::from_min_max(c.min, pos2(mid - 10.0, c.bottom())) } else { Rect::from_min_max(pos2(mid + 10.0, c.top()), c.max) };
                let resp = ui.interact(h, id.with(k), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                if resp.hovered() {
                    p.rect_stroke(h.shrink(2.0), 13.0, Stroke::new(3.0, pal.yolk), egui::StrokeKind::Inside);
                }
                let name = match (k, relay) {
                    (0, true) => "The one that comes",
                    (0, _) => "Mine",
                    (_, true) => "The one that's there",
                    _ => "Theirs",
                };
                let x = h.left() + 74.0;
                look::pebble(&p, &pal, Kind::of(&q.name), pos2(h.left() + 38.0, h.center().y), 44.0, look::State::Lying, pal.land);
                let room = h.right() - x - 8.0;
                look::text(&p, x, h.top() + 40.0, name, look::semi(16.0), pal.ink, room);
                let when = l.modified.map(|m| ago(m, now)).unwrap_or_else(|| "date unknown".into());
                let is_newer = newer == Some(k == 0);
                look::text(&p, x, h.top() + 62.0, &if is_newer { format!("{when}, the newer one") } else { when }, look::medium(13.0), pal.ink, room);
                look::text(&p, x, h.top() + 82.0, &l.size.map(fmt_size).unwrap_or_default(), look::regular(13.0), pal.muted, room);
                if resp.clicked() {
                    // The new one replaces the other, or stays where it is.
                    let new = (k == 0) == q.on_server;
                    clicked = Some(if new { 0 } else { 2 });
                }
            }
            let f = Frame { all: r, pal, coast: Coast { base: 0.0, amp: 0.0, bulges: [look::Bulge { at: 0.0, height: 0.0, radius: 1.0 }; 2], straight: 0.0 }, strip: 0.0, narrow: false };
            let y = r.bottom() - 54.0;
            let both = self.button(ui, &f, pos2(r.left() + 20.0, y), "Keep both", false);
            if both.clicked() {
                clicked = Some(1);
            }
            if self.button(ui, &f, pos2(both.rect.right() + 8.0, y), "Stop", false).clicked() {
                clicked = Some(3);
            }
            if q.more {
                let b = Rect::from_min_max(pos2(both.rect.right() + 100.0, y), pos2(r.right() - 16.0, y + 36.0));
                ui.scope_builder(egui::UiBuilder::new().max_rect(b).layout(Layout::right_to_left(Align::Center)), |ui| ui.checkbox(all, "The same for all of them"));
            }
        });
        clicked
    }
}
