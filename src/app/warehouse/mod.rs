//! "Welcome to the Future": a datacenter in 3D that still runs, years after everyone left. On
//! the left are the folders of this computer, on the right those of the server, and every
//! transfer is a machine that carries a cartridge from one side to the other. In front of it are
//! panes of glass with the lists and the numbers.
//!
//! Everything that's shown is real: the boxes are files, and a number that isn't known isn't
//! there. The hall itself (`scene`, `hall`, `render`, `view`) knows nothing about the rest of
//! the program: it gets a [`scene::HallInput`] and tells what the user did in it.

mod cards;
mod detail;
mod feed;
mod flip;
mod hall;
mod panels;
mod render;
mod rows;
mod scene;
mod shaders;
mod view;

use super::future::look as ocean;
use super::*;
use egui::{pos2, vec2, FontId, Pos2, Rect};
pub(super) use feed::Inside;
use detail::Detail;
use feed::Meter;
use flip::Flip;
use hall::Event as Did;
use scene::Side;
use view::{Fonts, HallView};

/// How long a graph stays.
const CARD_TIME: Duration = Duration::from_secs(25);

/// Room between the panes.
const GAP: f32 = 12.0;

pub(super) struct Warehouse {
    view: Option<HallView>,
    /// This graphics card can't do it.
    broken: Option<String>,
    here: HashMap<PathBuf, Arc<Inside>>,
    there: HashMap<(usize, String), Arc<Inside>>,
    /// Those of `there` that may have changed since.
    old: HashSet<(usize, String)>,
    /// When was last looked into those, and whether there are any left to look into.
    looked: (Option<Instant>, bool),
    /// What was looked into last, so that happens once.
    asked_here: usize,
    asked_there: (usize, usize),
    stop: Arc<AtomicBool>,
    free: Option<(PathBuf, Option<u64>)>,
    free_at: Option<Instant>,
    meter: Meter,
    /// Where a drop would go: a rack under the pointer.
    over: Option<(Side, String)>,
    /// The transfer whose details are shown.
    shown: Option<u64>,
    /// How far the lists were scrolled.
    scrolled: [f32; 2],
    /// Transfers the hall has seen on their way. One that was done before anyone could see it
    /// is still brought by a robot.
    seen: HashSet<u64>,
    /// Every file that was transferred lately, for the graphs.
    pub moved: Vec<crate::moved::Moved>,
    /// The graph that's shown, and how many there were: the pane turns for a new one.
    card: Option<cards::Card>,
    card_nr: u64,
    card_at: Instant,
    pinned: bool,
    /// No graphs until something is transferred again: how many files there were then.
    closed_at: Option<usize>,
    chosen: Option<usize>,
    card_hover: bool,
    /// Names of files that are lit up.
    lit: HashSet<String>,
    /// Back to the whole hall.
    home: bool,
    began: Instant,
}

impl Warehouse {
    pub fn new() -> Warehouse {
        Warehouse {
            view: None,
            broken: None,
            here: HashMap::new(),
            there: HashMap::new(),
            old: HashSet::new(),
            looked: (None, false),
            asked_here: 0,
            asked_there: (0, 0),
            stop: Arc::default(),
            free: None,
            free_at: None,
            meter: Meter::default(),
            over: None,
            shown: None,
            scrolled: [0.0; 2],
            seen: HashSet::new(),
            moved: crate::moved::load(),
            card: None,
            card_nr: 0,
            card_at: Instant::now(),
            pinned: false,
            closed_at: None,
            chosen: None,
            card_hover: false,
            lit: HashSet::new(),
            home: false,
            began: Instant::now(),
        }
    }

    /// Take another graph, if there is one.
    fn next_card(&mut self) -> bool {
        use chrono::{Offset, TimeZone};
        let done: Vec<cards::Done> = self.moved.iter().map(|m| cards::Done { name: m.name.clone(), folder: m.folder.clone(), bytes: m.bytes, secs: m.secs, at: m.at, sent: m.sent, server: m.server.clone() }).collect();
        let zone = |t: i64| chrono::Local.timestamp_opt(t, 0).earliest().map_or(0, |d| d.offset().fix().local_minus_utc());
        let mut all = cards::cards(&done, zone, fmt_size);
        let last = self.card.as_ref().map(|c| c.topic);
        let time = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64);
        let Some(k) = cards::pick(&all, last, time) else { return false };
        let new = all.swap_remove(k);
        if Some(new.topic) != last {
            self.card_nr += 1;
        }
        self.card = Some(new);
        self.chosen = None;
        self.lit.clear();
        true
    }

    /// The folder on the server whose rack is under the pointer.
    pub fn over_server(&self) -> Option<String> {
        self.over.as_ref().filter(|o| o.0 == Side::Server).map(|o| o.1.clone())
    }

    pub fn over_here(&self) -> Option<PathBuf> {
        self.over.as_ref().filter(|o| o.0 == Side::Here).map(|o| PathBuf::from(&o.1))
    }
}

fn fonts() -> Fonts {
    Fonts { regular: egui::FontFamily::Proportional, bold: egui::FontFamily::Name(ocean::SEMI.into()) }
}

fn semi(size: f32) -> FontId {
    ocean::semi(size)
}

fn plain(size: f32) -> FontId {
    ocean::regular(size)
}

/// Menus and questions in the colours of the hall.
pub(super) fn style(s: &mut egui::Style) {
    let mut p = ocean::Pal::new(true);
    (p.ink, p.muted, p.panel, p.land) = (text(), muted(), Color32::from_rgb(0x12, 0x1B, 0x26), bg());
    ocean::style(s, &p);
    let v = &mut s.visuals;
    v.extreme_bg_color = Color32::from_rgba_unmultiplied(4, 8, 13, 170);
    v.text_edit_bg_color = Some(Color32::from_rgba_unmultiplied(4, 8, 13, 150));
    v.hyperlink_color = accent();
    v.selection.bg_fill = select_bg();
    v.window_stroke = Stroke::new(1.0, border());
    v.window_corner_radius = CornerRadius::same(14);
    v.menu_corner_radius = CornerRadius::same(10);
    for x in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open, &mut v.widgets.noninteractive] {
        x.corner_radius = CornerRadius::same(8);
    }
    s.spacing.button_padding = vec2(10.0, 5.0);
    s.spacing.interact_size.y = 27.0;
}

/// Where everything is in the window.
struct Places {
    top: Rect,
    here: Rect,
    there: Rect,
    card: Option<Rect>,
    speed: Rect,
    queue: Rect,
    told: Rect,
    free: Rect,
}

impl Places {
    fn new(r: Rect, card: bool) -> Places {
        let side = (r.width() * 0.205).clamp(214.0, 300.0);
        let low = if r.height() < 620.0 { 112.0 } else { 148.0 };
        let (x0, x1) = (r.left() + GAP, r.right() - GAP);
        let (y, bottom) = (r.top() + 68.0, r.bottom() - GAP - low);
        let tall = bottom - GAP - y;
        let card = if card && tall > 430.0 { 214.0 } else { 0.0 };
        let left = if card > 0.0 { tall - card - GAP } else { tall };
        let w = r.width() - 4.0 * GAP;
        let (sw, qw) = (w * 0.27, w * 0.27);
        Places {
            top: Rect::from_min_max(pos2(x0, r.top() + GAP), pos2(x1, r.top() + 56.0)),
            here: Rect::from_min_size(pos2(x0, y), vec2(side, left)),
            there: Rect::from_min_size(pos2(x1 - side, y), vec2(side, tall)),
            card: (card > 0.0).then(|| Rect::from_min_size(pos2(x0, y + left + GAP), vec2(side, card))),
            speed: Rect::from_min_size(pos2(x0, bottom), vec2(sw, low)),
            queue: Rect::from_min_size(pos2(x0 + sw + GAP, bottom), vec2(qw, low)),
            told: Rect::from_min_max(pos2(x0 + sw + qw + 2.0 * GAP, bottom), pos2(x1, bottom + low)),
            free: Rect::from_min_max(pos2(x0 + side + 6.0, y - 6.0), pos2(x1 - side - 6.0, bottom - 6.0)),
        }
    }
}

impl CyberTuxApp {
    pub(super) fn set_hall(&mut self, on: bool) {
        self.settings.hall = on;
        self.hall.broken = None;
        self.save_settings();
        self.use_settings();
        self.local.changed();
        if on {
            self.local_refresh();
            self.hall.asked_here = 0;
            // What's over is over.
            self.hall.seen = self.queue.items.iter().map(|t| t.id).collect();
            self.hall.asked_there = (0, 0);
        } else {
            self.hall.stop.store(true, Ordering::Relaxed);
            self.hall.lit.clear();
            self.local_active = false;
        }
        if self.session.is_none() {
            self.view = View::Bookmarks;
        }
    }

    /// Give the graphics memory back when we're not in the hall anymore.
    pub(super) fn hall_left(&mut self, frame: &eframe::Frame) {
        if let (Some(v), Some(gl)) = (self.hall.view.take(), frame.gl()) {
            v.free(gl);
        }
    }

    /// Which graph is on the pane.
    fn hall_deal(&mut self, ctx: &egui::Context) {
        let h = &mut self.hall;
        if h.closed_at == Some(h.moved.len()) {
            h.card = None;
            return;
        }
        h.closed_at = None;
        // A new one comes by itself every now and then, but not while the user looks at it.
        let busy = h.pinned || h.chosen.is_some() || h.card_hover;
        if busy || h.card.is_some() && h.card_at.elapsed() < CARD_TIME {
            return;
        }
        let new = h.next_card();
        h.card_at = Instant::now();
        if new {
            ctx.request_repaint();
        }
    }

    pub(super) fn set_hall_detail(&mut self, d: u8) {
        self.settings.hall_detail = Some(d);
        self.settings.hall_chosen = true;
        self.save_settings();
    }

    pub(super) fn set_less_motion(&mut self, on: bool) {
        self.settings.less_motion = on;
        self.save_settings();
    }

    pub(super) fn warehouse_ui(&mut self, ui: &mut egui::Ui, frame: &eframe::Frame, acts: &mut Vec<Action>) {
        let ctx = ui.ctx().clone();
        if self.hall.view.is_none() && self.hall.broken.is_none() {
            match frame.gl().ok_or_else(|| "OpenGL isn't available".to_string()).and_then(|gl| HallView::new(gl)) {
                Ok(v) => self.hall.view = Some(v),
                Err(e) => self.hall.broken = Some(e),
            }
        }
        if let Some(e) = self.hall.view.as_ref().and_then(|v| v.error()) {
            self.hall.broken = Some(e);
        }
        if let (None, Some(gl)) = (self.settings.hall_detail, frame.gl().filter(|_| self.hall.broken.is_none())) {
            // The first time: see what this computer can do.
            let r = ui.max_rect().size() * ctx.pixels_per_point();
            let d = detail::measure(gl, [r.x as i32, r.y as i32]);
            dbg_log(&format!("warehouse: this computer can do {d:?}"));
            self.settings.hall_detail = Some(d as u8);
            self.settings.hall_chosen = false;
            self.save_settings();
        }
        let Some(mut view) = self.hall.view.take().filter(|_| self.hall.broken.is_none()) else {
            let why = self.hall.broken.take().unwrap_or_default();
            dbg_log(&format!("warehouse: {why}"));
            self.set_hall(false);
            self.error = Some(("The 3D datacenter can't be shown on this computer: its graphics driver is missing something it needs. CyberTux is back in its usual layout.".into(), false));
            return;
        };
        self.hall_look_inside();
        self.hall_meter();
        let all = ui.max_rect();
        self.hall_deal(&ctx);
        let at = Places::new(all, self.hall.card.is_some());
        let input = self.hall_input();
        let now = self.hall.began.elapsed().as_secs_f64();
        view.foreign_drag = self.drag_items.is_some() || self.local.drag.is_some();
        view.hall.less_motion = self.settings.less_motion;
        view.detail = Detail::ALL[self.settings.hall_detail.unwrap_or(2).min(4) as usize];
        view.detail_auto = !self.settings.hall_chosen;
        view.hall.highlight(self.hall.lit.iter().cloned());
        if std::mem::take(&mut self.hall.home) {
            view.hall.fly_home();
        }
        let before = view.hall.focus().map(|(s, f)| (s, f.map(str::to_string)));
        let did = view.show(ui, all, at.free, &input, now, &fonts());
        self.hall.over = match &view.hall.hover {
            Some(scene::Thing::Rack(side, folder) | scene::Thing::Box { side, folder, .. }) if view.foreign_drag => self.hall_path(*side, folder.as_deref()).map(|p| (*side, p)),
            _ => None,
        };
        self.hall_panels(ui, &at, &view, acts);
        for d in did {
            self.hall_did(d, before.clone(), acts);
        }
        let focused = ctx.input(|i| i.focused);
        ctx.request_repaint_after(Duration::from_secs_f32(view.next_frame(focused)));
        self.hall.view = Some(view);
        self.internal_drag(&ctx, acts);
        self.local_drag(&ctx, acts);
    }

    /// The path of a folder in the hall. None: the folder that's open.
    fn hall_path(&self, side: Side, folder: Option<&str>) -> Option<String> {
        match side {
            Side::Here => Some(folder.map_or(self.local.dir.clone(), |f| self.local.dir.join(f)).to_string_lossy().into_owned()),
            Side::Server => {
                let s = self.session.as_ref()?;
                let dir = folder.map_or(s.cwd.clone(), |f| join_path(&s.cwd, f));
                (!(s.bm.protocol.is_cloud() && dir == "/")).then_some(dir)
            }
        }
    }

    /// The user did something in the hall. `before`: the rack he was looking at.
    fn hall_did(&mut self, d: Did, before: Option<(Side, Option<String>)>, acts: &mut Vec<Action>) {
        match d {
            Did::OpenFolder(Side::Server, name) if self.session.is_none() => {
                // The racks are places to connect to.
                acts.extend(self.bookmarks.iter().find(|b| b.display_name() == name).map(|b| Action::Connect(b.clone())));
            }
            Did::OpenFolder(side, name) => {
                let Some(path) = self.hall_path(side, Some(&name)) else { return };
                // The first click goes there, the next one opens it.
                let open = before == Some((side, Some(name)));
                self.local_active = side == Side::Here;
                match side {
                    Side::Here if open => acts.push(Action::LocalGo(path.into())),
                    Side::Here => self.local.pick(PathBuf::from(path)),
                    Side::Server if open => acts.push(Action::GoTo(path)),
                    Side::Server => self.hall_pick(path),
                }
            }
            Did::PickFile { side, folder, name } => {
                let Some(dir) = self.hall_path(side, folder.as_deref()) else { return };
                self.local_active = side == Side::Here;
                match (side, folder) {
                    (Side::Here, None) => self.local.pick(Path::new(&dir).join(&name)),
                    (Side::Here, Some(_)) => {
                        self.local.select_after = Some(Path::new(&dir).join(&name));
                        acts.push(Action::LocalGo(dir.into()));
                    }
                    (Side::Server, None) => self.hall_pick(join_path(&dir, &name)),
                    (Side::Server, Some(_)) => {
                        acts.push(Action::GoTo(dir.clone()));
                        self.hall.stop.store(true, Ordering::Relaxed);
                    }
                }
            }
            Did::TooSlow(d) => {
                dbg_log(&format!("warehouse: too slow, down to {d:?}"));
                self.settings.hall_detail = Some(d as u8);
                self.save_settings();
            }
            Did::ShowTransfer(id) => self.hall.shown = Some(id).filter(|i| self.hall.shown != Some(*i)),
            // Rows of the lists are dropped by the lists themselves.
            Did::DropOn { what: None, .. } => {}
            Did::DropOn { side, folder, what: Some(w) } => {
                let (Some(from), Some(to)) = (self.hall_path(w.side, w.folder.as_deref()), self.hall_path(side, folder.as_deref())) else { return };
                match (w.side, side) {
                    (Side::Here, Side::Server) => acts.push(Action::UploadFiles(vec![Path::new(&from).join(&w.name)], to)),
                    (Side::Here, Side::Here) => acts.push(Action::LocalMove(vec![Path::new(&from).join(&w.name)], to.into())),
                    (Side::Server, _) => {
                        let path = join_path(&from, &w.name);
                        let known = self.session.as_ref().and_then(|s| s.entries.iter().find(|e| e.path == path).cloned());
                        let e = known.unwrap_or(RemoteEntry { name: w.name, path, is_dir: false, size: None, modified: None, permissions: None, is_link: false, prec: 1 });
                        acts.push(if side == Side::Here { Action::DownloadInto(vec![e], to.into()) } else { Action::Move(vec![e], to, false) });
                    }
                }
            }
        }
    }

    /// Select one item in the server's list, and scroll to it.
    fn hall_pick(&mut self, path: String) {
        let row = self.visible_entries().iter().position(|e| e.path == path);
        if let Some(s) = self.session.as_mut() {
            s.selected = Arc::new(HashSet::from([path.clone()]));
            (s.anchor, s.cursor) = (Some(path.clone()), Some(path));
        }
        self.reveal = row;
    }
}

use std::path::Path;
