//! Puts the hall into an egui window: drawing, mouse, names over racks and robots.
use crate::app::warehouse::detail::{Detail, Watchdog};
use crate::app::warehouse::flip::{apply, inverse, mul, FLAT, M3};
use crate::app::warehouse::hall::{Dragged, Event, Hall};
use crate::app::warehouse::render::{Pane, Renderer};
use crate::app::warehouse::scene::{HallInput, Kind, Scene, Tag, State, Thing};
use egui::{pos2, vec2, Color32, FontFamily, FontId, PointerButton, Pos2, Rect, Sense, Stroke, Ui};
use std::collections::HashSet;
use std::sync::{Arc, Mutex};

pub const TEXT: Color32 = Color32::from_rgb(232, 240, 250);
pub const SOFT: Color32 = Color32::from_rgb(160, 176, 196);
pub const ICE: Color32 = Color32::from_rgb(142, 205, 255);
pub const ORANGE: Color32 = Color32::from_rgb(255, 138, 76);
pub const AMBER: Color32 = Color32::from_rgb(255, 196, 92);
pub const GREEN: Color32 = Color32::from_rgb(98, 230, 150);
pub fn state_col(s: State) -> Color32 {
    match s {
        State::Moving => ICE,
        State::Stopped => ORANGE,
        State::Asking => AMBER,
        State::Arrived => GREEN,
    }
}

/// Colours of the seven kinds in graphs (checked for colour-blind readers on the dark glass; `Other` is a plain grey).
pub fn kind_col(k: Kind) -> Color32 {
    match k {
        Kind::Picture => Color32::from_rgb(0x4d, 0x9d, 0xe6),
        Kind::Document => Color32::from_rgb(0xb8, 0x87, 0x2c),
        Kind::Code => Color32::from_rgb(0x1f, 0xa5, 0x93),
        Kind::Sound => Color32::from_rgb(0x7c, 0x74, 0xe6),
        Kind::Video => Color32::from_rgb(0xd1, 0x68, 0x9f),
        Kind::Archive => Color32::from_rgb(0x7a, 0x9a, 0x2e),
        Kind::Other => Color32::from_rgb(0x76, 0x81, 0x8f),
    }
}

/// The two font weights the look uses.
#[derive(Clone)]
pub struct Fonts {
    pub regular: FontFamily,
    pub bold: FontFamily,
}
impl Fonts {
    pub fn r(&self, s: f32) -> FontId {
        FontId::new(s, self.regular.clone())
    }
    pub fn b(&self, s: f32) -> FontId {
        FontId::new(s, self.bold.clone())
    }
}

/// One pane as laid out in this frame, in points.
#[derive(Clone)]
struct Laid {
    r: Rect,
    radius: f32,
    edge: Option<Color32>,
    m: M3,
    gleam: f32,
}
impl Laid {
    fn seen(&self) -> Rect {
        let mut seen = Rect::NOTHING;
        for c in [self.r.left_top(), self.r.right_top(), self.r.left_bottom(), self.r.right_bottom()] {
            seen.extend_with(apply(&self.m, c));
        }
        seen
    }
    /// `s` pixels per point, `h` height of the window in pixels.
    fn pixels(&self, s: f32, h: f32) -> Pane {
        let px = |r: Rect| [r.min.x * s, h - r.max.y * s, r.max.x * s, h - r.min.y * s];
        // points count from above, pixels from below
        let inv = mul(&mul(&[s, 0.0, 0.0, 0.0, -s, h, 0.0, 0.0, 1.0], &inverse(&self.m)), &[1.0 / s, 0.0, 0.0, 0.0, -1.0 / s, h / s, 0.0, 0.0, 1.0]);
        let edge = self.edge.map_or([0.0; 4], |c| [c.r() as f32 / 255.0, c.g() as f32 / 255.0, c.b() as f32 / 255.0, 1.0]);
        Pane { rect: px(self.r), radius: self.radius * s, edge, inv, bounds: px(self.seen()), glint: self.gleam }
    }
}
/// Draws frosted panes; cheap to clone.
#[derive(Clone)]
pub struct Glass {
    r: Arc<Mutex<Renderer>>,
    /// all panes of this frame; complete before anything gets painted
    laid: Arc<Mutex<Vec<Laid>>>,
}
impl Glass {
    /// A pane at rest.
    pub fn pane(&self, p: &egui::Painter, r: Rect, radius: f32, edge: Option<Color32>) {
        self.pane_turned(p, r, radius, edge, &FLAT, 0.0);
    }
    /// A pane turned or tilted by `m` (see [`crate::app::warehouse::flip::turned`]); `gleam` 0..1 = how much its glass edge catches the light.
    pub fn pane_turned(&self, p: &egui::Painter, r: Rect, radius: f32, edge: Option<Color32>, m: &M3, gleam: f32) {
        let (l, rend) = (Laid { r, radius, edge, m: *m, gleam }, self.r.clone());
        if let Ok(mut v) = self.laid.lock() {
            v.push(l.clone());
        }
        p.add(egui::PaintCallback {
            rect: l.seen().expand(26.0),
            callback: Arc::new(eframe::egui_glow::CallbackFn::new(move |i, p| {
                if let Ok(g) = rend.lock() {
                    g.pane(p.gl(), &l.pixels(i.pixels_per_point, i.screen_size_px[1] as f32), i.screen_size_px.map(|v| v as i32));
                }
            })),
        });
    }
}

pub struct HallView {
    pub hall: Hall,
    pub glass: Glass,
    /** set to true while something from outside (file manager, own list) is dragged over the window */
    pub foreign_drag: bool,
    /** position of the slider */
    pub detail: Detail,
    /** true = the user has not chosen the level; it may go down by itself when the frames stay too slow */
    pub detail_auto: bool,
    drag: Option<Dragged>,
    error: Arc<Mutex<Option<String>>>,
    applied: Option<Detail>,
    watch: Watchdog,
    wanted: std::cell::Cell<Option<f32>>,
    gloss: f32,
    short: HashSet<u64>,
    still: (u64, f64),
    /// drawn by the processor, without a graphics card
    software: bool,
}
impl HallView {
    /// `Err` = this graphics card can't do it; stay with the normal look. Set `detail` from [`crate::app::warehouse::detail::measure`] or from the settings.
    pub fn new(gl: &eframe::glow::Context) -> Result<Self, String> {
        let detail = Detail::default();
        Ok(Self {
            hall: Hall::default(),
            glass: Glass { r: Arc::new(Mutex::new(Renderer::new(gl, detail.quality())?)), laid: Default::default() },
            foreign_drag: false,
            detail,
            detail_auto: true,
            drag: None,
            error: Default::default(),
            applied: None,
            watch: Default::default(),
            wanted: Default::default(),
            gloss: 0.0,
            short: HashSet::new(),
            still: (0, f64::MIN),
            software: {
                use eframe::glow::HasContext as _;
                crate::app::warehouse::detail::is_software(&unsafe { gl.get_parameter_string(eframe::glow::RENDERER) })
            },
        })
    }
    /// Gives the graphics memory back when the look is switched off; the view can't be used afterwards.
    pub fn free(&self, gl: &eframe::glow::Context) {
        if let Ok(mut r) = self.glass.r.lock() {
            r.free(gl);
        }
    }
    /// Set when drawing failed later on: leave the look.
    pub fn error(&self) -> Option<String> {
        self.error.lock().ok()?.clone()
    }

    /// Draws the hall over the whole `rect` and handles the mouse. Call it before the panels. `free` = the part no panel covers.
    pub fn show(&mut self, ui: &mut Ui, rect: Rect, free: Rect, input: &HallInput, now: f64, fonts: &Fonts) -> Vec<Event> {
        let o = rect.min;
        let clock = ui.input(|i| i.time);
        if self.applied != Some(self.detail) {
            let was = self.applied.replace(self.detail);
            self.watch.reset();
            if self.detail == Detail::Still || was == Some(Detail::Still) {
                self.hall.fly_home();
            }
            self.still.0 = 0;
        }
        self.hall.still = self.detail == Detail::Still;
        self.hall.no_sway = self.detail < Detail::Smooth;
        self.hall.step(input, now, [rect.width(), rect.height()], [free.min.x - o.x, free.min.y - o.y, free.max.x - o.x, free.max.y - o.y]);
        let mut ev = self.mouse(ui, rect, input);
        let scene = Arc::new(self.hall.scene(input));
        // the kept picture is drawn anew when something on the racks changes, but not more often than every second and a half
        let still = self.hall.still.then(|| {
            let k = self.hall.still_key(input).max(1);
            if k != self.still.0 && (self.still.0 == 0 || (clock - self.still.1).abs() > 1.5) {
                self.still = (k, clock);
            }
            self.still.0
        });
        let light = ui.input(|i| i.pointer.latest_pos());
        let on = light.is_some() && !self.hall.less_motion && !self.hall.still;
        self.gloss += (if on { 1.0 } else { 0.0 } - self.gloss) * 0.2;
        let (s, r, cam, err, q, gloss) = (scene.clone(), self.glass.r.clone(), self.hall.camera(), self.error.clone(), self.detail.quality(), self.gloss);
        let t = (now % 3600.0) as f32;
        let laid = self.glass.laid.clone();
        if let Ok(mut l) = laid.lock() {
            l.clear();
        }
        ui.painter().add(egui::PaintCallback {
            rect,
            callback: Arc::new(eframe::egui_glow::CallbackFn::new(move |i, p| {
                let v = i.viewport_in_pixels();
                let (ppp, high) = (i.pixels_per_point, i.screen_size_px[1] as f32);
                // the big panes that stand still can go into the kept picture
                let fixed: Vec<Pane> = match (still, laid.lock()) {
                    (Some(_), Ok(l)) => l.iter().filter(|l| l.m == FLAT && l.gleam == 0.0 && l.r.area() > 20_000.0).map(|l| l.pixels(ppp, high)).collect(),
                    _ => vec![],
                };
                if let Ok(mut r) = r.lock() {
                    if let Some(l) = light {
                        r.light = [l.x * i.pixels_per_point, i.screen_size_px[1] as f32 - l.y * i.pixels_per_point, gloss];
                    }
                    if let Err(e) = r.set_quality(p.gl(), q).and_then(|()| r.hall(p.gl(), &s, &cam, t, [v.left_px, v.from_bottom_px, v.width_px, v.height_px], still, &fixed)) {
                        if let Ok(mut x) = err.lock() {
                            *x = Some(e);
                        }
                    }
                }
            })),
        });
        if self.hall.still {
            self.beams(ui, rect, free, now);
        }
        self.names(ui, rect, free, input, &scene, fonts);
        // frames that stay too slow
        let count = self.detail_auto && self.detail > Detail::Still && ui.input(|i| i.focused);
        if self.watch.frame(clock, self.wanted.take().filter(|_| count)) {
            self.watch.reset();
            if let Some(d) = self.detail.lower() {
                self.detail = d;
                ev.push(Event::TooSlow(d));
            }
        }
        ev
    }
    /// The still level: light runs along the routes in use, a point stands for each transfer at its real share.
    fn beams(&self, ui: &Ui, rect: Rect, free: Rect, now: f64) {
        let p = ui.painter().with_clip_rect(free);
        let cam = self.hall.camera();
        let at = |v: [f32; 2]| {
            let q = cam.project([v[0], 0.02, v[1]]);
            rect.min + vec2(q[0], q[1])
        };
        let glow = |c: Color32, k: f32| Color32::from_rgba_premultiplied((c.r() as f32 * k) as u8, (c.g() as f32 * k) as u8, (c.b() as f32 * k) as u8, 0);
        let mut points = vec![];
        for (path, state, share) in self.hall.beams() {
            let c = state_col(state);
            let line: Vec<Pos2> = path.pts.iter().map(|q| at(*q)).collect();
            for (w, k) in [(9.0, 0.07), (4.5, 0.16), (1.6, 0.62)] {
                p.add(egui::Shape::line(line.clone(), Stroke::new(w, glow(c, k))));
            }
            if state == State::Moving && !self.hall.less_motion {
                let len = path.len().max(0.1);
                let mut s = (now * 2.6).rem_euclid(4.2) as f32;
                while s < len {
                    for k in 0..9 {
                        let (a, b) = (s - k as f32 * 0.13, s - (k + 1) as f32 * 0.13);
                        if b < 0.0 {
                            break;
                        }
                        let f = (1.0 - k as f32 / 9.0).powi(2);
                        let seg = [at(path.pos(a / len).0), at(path.pos(b / len).0)];
                        p.line_segment(seg, Stroke::new(7.0, glow(c, 0.22 * f)));
                        p.line_segment(seg, Stroke::new(2.4, glow(Color32::WHITE, 0.95 * f)));
                    }
                    s += 4.2;
                }
            }
            points.push((at(path.pos(share).0), c));
        }
        for (q, c) in points {
            for (r, k) in [(17.0, 0.07), (12.0, 0.12), (8.0, 0.25)] {
                p.circle_filled(q, r, glow(c, k));
            }
            p.circle_filled(q, 4.6, c);
            p.circle_filled(q, 2.4, Color32::WHITE);
        }
    }
    fn mouse(&mut self, ui: &mut Ui, rect: Rect, input: &HallInput) -> Vec<Event> {
        let resp = ui.interact(rect, ui.scope_id().with("hall"), Sense::click_and_drag());
        let mut out = vec![];
        let o = rect.min;
        let px = |p: Pos2| [p.x - o.x, p.y - o.y];
        let ctx = ui.ctx().clone();
        let row = egui::DragAndDrop::payload::<Dragged>(&ctx).map(|d| (*d).clone());
        let outside = row.is_some() || self.foreign_drag;
        let over = resp.contains_pointer();
        let at = ctx.input(|i| i.pointer.latest_pos()).filter(|_| over);
        // nothing under the pointer counts while the view itself is being moved
        let moving = resp.dragged() && self.drag.is_none();
        let scene = at.map(|_| self.hall.scene(input));
        let under = |h: &Hall, p: Pos2| scene.as_ref().and_then(|s| h.pick(s, px(p)));
        let thing = at.filter(|_| !moving).and_then(|p| under(&self.hall, p));
        let target = match &thing {
            Some(Thing::Rack(s, f) | Thing::Box { side: s, folder: f, .. }) => Some((*s, f.clone())),
            _ => None,
        };
        self.hall.hover = if outside || self.drag.is_some() { target.clone().map(|(s, f)| Thing::Rack(s, f)) } else { thing.clone() };
        if let Some(p) = at {
            let (wheel, pinch) = ctx.input(|i| (i.smooth_scroll_delta.y, i.zoom_delta()));
            let k = wheel * 0.0032 + if pinch != 1.0 { pinch.ln() } else { 0.0 };
            if k.abs() > 1e-4 {
                self.hall.zoom(k, px(p));
            }
        }
        if resp.drag_started_by(PointerButton::Primary) {
            if let Some(p) = ctx.input(|i| i.pointer.press_origin()) {
                if let Some(Thing::Box { side, folder, name }) = under(&self.hall, p) {
                    self.drag = Some(Dragged { side, folder, name });
                }
            }
        }
        let d = resp.drag_delta();
        if resp.dragged_by(PointerButton::Secondary) {
            self.hall.turn(d.x, d.y);
        } else if resp.dragged_by(PointerButton::Middle) || (resp.dragged_by(PointerButton::Primary) && self.drag.is_none()) {
            if let (Some(p), true) = (resp.interact_pointer_pos(), d != egui::Vec2::ZERO) {
                self.hall.pan(px(p - d), px(p));
            }
        }
        if resp.drag_stopped() {
            if let (Some(d), Some((side, folder))) = (self.drag.take(), target.clone()) {
                if (d.side, &d.folder) != (side, &folder) {
                    out.push(Event::DropOn { side, folder, what: Some(d) });
                }
            }
        } else if outside && ctx.input(|i| i.pointer.any_released()) {
            if let Some((side, folder)) = target {
                out.push(Event::DropOn { side, folder, what: row });
            }
        }
        if resp.double_clicked() && thing.is_none() {
            self.hall.fly_home();
        } else if resp.clicked() {
            if let Some(t) = &thing {
                out.extend(self.hall.click(input, t));
            }
        }
        if self.drag.is_some() {
            ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
        } else if moving {
            ctx.set_cursor_icon(egui::CursorIcon::Move);
        } else if thing.is_some() {
            ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        out
    }
    fn names(&mut self, ui: &Ui, rect: Rect, free: Rect, input: &HallInput, scene: &Scene, f: &Fonts) {
        let p = ui.painter().with_clip_rect(rect);
        let cam = self.hall.camera();
        let at = |v: [f32; 3]| {
            let q = cam.project(v);
            rect.min + vec2(q[0], q[1])
        };
        let mut taken: Vec<Rect> = vec![];
        let small = free.width() < 860.0;
        let mut short = HashSet::new();
        let is_on = |t: &Tag| matches!(&self.hall.hover, Some(Thing::Rack(s, n) | Thing::Box { side: s, folder: n, .. }) if *s == t.side && *n == t.folder);
        // the one pointed at comes last, over the others
        let (last, first): (Vec<&Tag>, Vec<&Tag>) = scene.tags.iter().partition(|t| is_on(t));
        for t in first.into_iter().chain(last) {
            let c = at(t.at);
            let on = is_on(t);
            let font = f.b(if small { 11.5 } else { 13.0 });
            let wants = |t: &Tag| p.layout_no_wrap(t.text.clone(), font.clone(), TEXT).size().x + 14.0;
            // Two racks stand side by side. Names that don't fit above their own rack start in the middle
            // between the two, and grow away from each other.
            let beside_it = scene.tags.iter().find(|o| o.folder.is_some() && t.folder.is_some() && o.side == t.side && o.folder != t.folder && (o.at[2] - t.at[2]).abs() < 0.1);
            let (mut most, mut from) = (f32::INFINITY, None);
            if let (Some(o), false) = (beside_it, on) {
                let q = at(o.at);
                let apart = (q.x - c.x).abs() - 3.0;
                if wants(t) > apart || wants(o) > apart {
                    let (mid, way) = ((q.x + c.x) / 2.0, if c.x < q.x { -1.0 } else { 1.0 });
                    let end = if t.at[0].abs() < o.at[0].abs() { at([0.0, t.at[1], t.at[2]]).x } else if way < 0.0 { free.min.x - 6.0 } else { free.max.x + 6.0 };
                    most = (end - mid) * way - 3.0;
                    from = Some((mid + way * 1.5, way));
                }
            }
            if most < 34.0 {
                continue;
            }
            let mut job = egui::text::LayoutJob::simple_singleline(t.text.clone(), font, TEXT);
            job.wrap = egui::text::TextWrapping::truncate_at_width(most - 14.0);
            let g = p.layout_job(job);
            let room = (at([t.at[0] + 1.5, t.at[1], t.at[2]]) - at([t.at[0] - 1.5, t.at[1], t.at[2]])).x;
            // in a very small hall only the name, the rest when one points at it
            let m = (t.many && (room.min(most) > 84.0 || on)).then(|| p.layout_no_wrap("many more".into(), f.r(if small { 10.5 } else { 11.5 }), SOFT));
            let gap = 7.0;
            // the words "many more" sit beside the name when there is room, else below it
            let wide = m.as_ref().map_or(0.0, |m| m.size().x + gap);
            let beside = g.size().x + wide + 14.0 < room.min(most);
            let mh = m.as_ref().map_or(0.0, |m| if beside { 0.0 } else { m.size().y - 2.0 });
            let size = vec2(if beside { g.size().x + wide } else { g.size().x.max(wide - gap) } + 14.0, g.size().y + mh + 5.0);
            // growing to one side: the middle of the name moves along
            let c = from.map_or(c, |(x, way)| pos2(x + way * size.x / 2.0, c.y));
            // the name of the table slides in when it would just stick out
            let c = if t.folder.is_none() && free.contains(c) && size.x < free.width() { pos2(c.x.clamp(free.min.x + size.x / 2.0, free.max.x - size.x / 2.0), c.y) } else { c };
            let b = Rect::from_center_size(c - vec2(0.0, if t.folder.is_some() { size.y / 2.0 } else { -size.y / 2.0 }), size);
            if !free.expand(6.0).contains_rect(b) {
                continue;
            }
            p.rect_filled(b, 5.0, Color32::from_rgba_unmultiplied(6, 10, 16, 215));
            p.rect_stroke(b, 5.0, Stroke::new(1.0, Color32::from_rgba_unmultiplied(150, 205, 255, if on { 190 } else { 46 })), egui::StrokeKind::Inside);
            let gy = g.size().y;
            let gx = if beside { b.min.x + 7.0 } else { c.x - g.size().x / 2.0 };
            let w = g.size().x;
            p.galley(pos2(gx, b.min.y + 2.5), g, TEXT);
            if let Some(m) = m {
                let (mw, my) = (m.size().x, m.size().y);
                p.galley(if beside { pos2(gx + w + gap, b.min.y + 2.5 + (gy - my) / 2.0 + 0.5) } else { pos2(c.x - mw / 2.0, b.min.y + gy) }, m, SOFT);
            }
            taken.push(b);
        }
        for (id, pos) in &scene.robots {
            let Some(j) = self.hall.job(*id) else { continue };
            let c = at(*pos);
            if !free.contains(c) {
                continue;
            }
            // the last byte may be there before the vehicle is
            let there = self.hall.delivered(*id);
            let col = if j.state == State::Arrived && !there { ICE } else { state_col(j.state) };
            let told = matches!(j.state, State::Stopped | State::Asking) && !j.note.is_empty();
            let sub = match j.state {
                State::Arrived if there => "arrived".to_string(),
                State::Arrived => "delivering".to_string(),
                State::Stopped => if j.done >= 0.99 { "stopped at the end".to_string() } else { format!("stopped at {:.0} %", j.done * 100.0) },
                State::Asking => "waiting for you".into(),
                State::Moving => format!("{:.0} %", j.done * 100.0),
            };
            let pointed = self.hall.hover == Some(Thing::Robot(*id));
            let (a, b) = (p.layout_no_wrap(j.name.clone(), f.b(if small { 12.0 } else { 13.0 }), TEXT), p.layout_no_wrap(sub, f.r(if small { 12.0 } else { 13.0 }), col));
            let n = told.then(|| p.layout_no_wrap(j.note.clone(), f.r(12.5), TEXT));
            let line = a.size().x + b.size().x + 28.0;
            let size = vec2(n.as_ref().map_or(line, |n| line.max(n.size().x + 20.0)), if told { 44.0 } else { 25.0 });
            // the first free place around the robot
            let spots = [(0.0, -20.0), (0.0, -44.0), (0.6, -16.0), (-0.6, -16.0), (0.0, 62.0), (0.6, 30.0), (-0.6, 30.0), (0.0, -72.0)];
            let place = |s: (f32, f32), size: egui::Vec2| {
                let r = Rect::from_center_size(c + vec2(s.0 * size.x, s.1 - size.y / 2.0), size);
                r.translate(vec2((free.min.x + 4.0 - r.min.x).max(0.0) - (r.max.x - free.max.x + 4.0).max(0.0), 0.0))
            };
            let cost = |r: &Rect, air: f32| {
                taken
                    .iter()
                    .map(|t| {
                        let i = t.expand(air).intersect(*r);
                        if i.is_positive() {
                            i.area()
                        } else {
                            0.0
                        }
                    })
                    .sum::<f32>()
                    + if free.contains_rect(*r) { 0.0 } else { 4000.0 }
            };
            let best = |spots: &[(f32, f32)], size: egui::Vec2| {
                spots
                    .iter()
                    .map(|s| place(*s, size))
                    .fold(None, |best: Option<(f32, Rect)>, r| {
                        let k = cost(&r, 2.0);
                        if best.is_none_or(|b| k < b.0) {
                            Some((k, r))
                        } else {
                            best
                        }
                    })
                    .unwrap_or((0.0, place((0.0, -20.0), size)))
            };
            // where it gets crowded, moving robots only show their share; the whole label comes when one points at them
            let (k, r) = best(&spots, size);
            let was = self.short.contains(id);
            let full = pointed || matches!(j.state, State::Stopped | State::Asking) || (!small && k <= 0.0 && (!was || cost(&r, 14.0) <= 0.0));
            if !full {
                short.insert(*id);
                let size = b.size() + vec2(14.0, 7.0);
                let r = best(&[(0.0, -6.0), (0.75, 14.0), (-0.75, 14.0), (0.0, -30.0), (0.0, 58.0)], size).1;
                taken.push(r);
                p.rect_filled(r, 7.0, Color32::from_rgba_unmultiplied(6, 12, 20, 215));
                p.rect_stroke(r, 7.0, Stroke::new(1.0, col.gamma_multiply(0.7)), egui::StrokeKind::Inside);
                p.galley(r.min + vec2(7.0, 3.5), b, col);
                continue;
            }
            taken.push(r);
            let from = pos2(c.x.clamp(r.min.x + 8.0, r.max.x - 8.0), if r.center().y < c.y { r.max.y } else { r.min.y });
            if (from - c).length() > 6.0 {
                p.line_segment([from, c], Stroke::new(1.2, col.gamma_multiply(0.7)));
            }
            if self.hall.still {
                p.rect_filled(r, 8.0, Color32::from_rgba_unmultiplied(8, 13, 20, 225));
                p.rect_stroke(r, 8.0, Stroke::new(1.0, col.gamma_multiply(0.75)), egui::StrokeKind::Inside);
            } else {
                self.glass.pane(&p, r, 8.0, Some(col));
            }
            let x = a.size().x;
            let y = r.min.y + if told { 5.0 } else { 4.5 };
            p.galley(pos2(r.min.x + 10.0, y), a, TEXT);
            p.galley(pos2(r.min.x + 18.0 + x, y), b, col);
            if let Some(n) = n {
                p.galley(pos2(r.min.x + 10.0, y + 18.0), n, TEXT);
            }
        }
        self.short = short;
        // what is being pointed at or carried along
        let label = match (&self.drag, &self.hall.hover) {
            (Some(d), h) => Some(match h {
                Some(Thing::Rack(s, t)) if (*s, t) != (d.side, &d.folder) => format!("{}  to  {}", d.name, t.clone().unwrap_or_else(|| input.place(*s).name.clone())),
                _ => d.name.clone(),
            }),
            (None, Some(Thing::Box { name, .. })) => Some(name.clone()),
            _ => None,
        };
        if let (Some(l), Some(q)) = (label, ui.ctx().input(|i| i.pointer.latest_pos())) {
            let g = p.layout_no_wrap(l, f.r(13.0), TEXT);
            let r = Rect::from_min_size(q + vec2(14.0, 16.0), g.size() + vec2(16.0, 8.0));
            p.rect_filled(r, 6.0, Color32::from_rgba_unmultiplied(6, 10, 16, 235));
            p.rect_stroke(r, 6.0, Stroke::new(1.0, ICE.gamma_multiply(0.5)), egui::StrokeKind::Inside);
            p.galley(r.min + vec2(8.0, 4.0), g, TEXT);
        }
    }
    /// Seconds until the next frame is worth drawing; hand it to `request_repaint_after` right after `show`. `focused` = the window has the keyboard.
    pub fn next_frame(&self, focused: bool) -> f32 {
        let (busy, less) = (self.hall.busy(), self.hall.less_motion);
        let t = if !focused {
            0.5
        } else {
            match self.detail {
                Detail::Still => {
                    if self.hall.beams().next().is_none() || less {
                        1.0
                    } else {
                        // without a graphics card every picture costs the processor a lot, however little is in it
                        if self.software {
                            1.0 / 8.0
                        } else {
                            1.0 / 15.0
                        }
                    }
                }
                _ if less && !busy => 0.25,
                Detail::Light => {
                    if busy {
                        1.0 / 30.0
                    } else {
                        0.2
                    }
                }
                Detail::Smooth => {
                    if busy {
                        0.012
                    } else {
                        1.0 / 30.0
                    }
                }
                Detail::High => 0.012,
                Detail::Ultra => 0.0,
            }
        };
        self.wanted.set(focused.then_some(t));
        t
    }
}
