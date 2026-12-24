//! The Ocean theme: another layout.
//!
//! There are two shores: on the left this computer, on the right a server, with the coastline
//! in between. What you pick is in your hand, and stays there while you look for the place to
//! put it. What travels does so in the crossing at the bottom, from one shore to the other.
//! A penguin looks after the coast; behind him is the home screen with all places.
//!
//! It's another way to show what the classic layout has: servers are the same tabs, and
//! everything is done by the same actions.

mod add;
mod home;
mod keep;
pub(super) mod look;
mod outlines;
mod shore;
mod strip;

use super::*;
use egui::{pos2, vec2, Pos2, Rect};
use keep::Notes;
use look::{Coast, Kind, Pal, Sign, Tint};
use shore::{Did, Item, Laid, Scene};
pub(super) use keep::{delete_all, kept_dir, Told, Undo};

/// From this many items on, tight lines are shown, unless the user wants it otherwise.
const MANY: usize = 60;
/// Room above the lists.
const HEAD: f32 = 142.0;

/// What was picked. It stays in the hand when another folder is opened.
#[derive(Clone, Default)]
pub(super) enum Hand {
    #[default]
    Empty,
    /// Files on this computer.
    Land { from: PathBuf, items: Vec<LocalEntry> },
    /// Items on the server of this tab.
    Water { tab: u64, from: String, items: Vec<RemoteEntry> },
}

impl Hand {
    fn keys(&self) -> HashSet<String> {
        match self {
            Hand::Empty => HashSet::new(),
            Hand::Land { items, .. } => items.iter().map(|e| e.path.to_string_lossy().into_owned()).collect(),
            Hand::Water { items, .. } => items.iter().map(|e| e.path.clone()).collect(),
        }
    }
    fn len(&self) -> usize {
        match self {
            Hand::Empty => 0,
            Hand::Land { items, .. } => items.len(),
            Hand::Water { items, .. } => items.len(),
        }
    }
    fn size(&self) -> Option<u64> {
        match self {
            Hand::Land { items, .. } if items.iter().all(|e| !e.is_dir) => Some(items.iter().map(|e| e.size).sum()),
            Hand::Water { items, .. } if items.iter().all(|e| !e.is_dir) => items.iter().map(|e| e.size).sum(),
            _ => None,
        }
    }
    fn kinds(&self) -> Vec<Kind> {
        let names: Vec<&str> = match self {
            Hand::Empty => vec![],
            Hand::Land { items, .. } => items.iter().take(3).map(|e| e.name.as_str()).collect(),
            Hand::Water { items, .. } => items.iter().take(3).map(|e| e.name.as_str()).collect(),
        };
        names.into_iter().map(Kind::of).collect()
    }
    fn paths(&self) -> Vec<PathBuf> {
        if let Hand::Land { items, .. } = self { items.iter().map(|e| e.path.clone()).collect() } else { vec![] }
    }
}

/// Somewhere things can be put.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Spot {
    Land(PathBuf),
    Water { tab: u64, dir: String },
    /// A folder of a place that may not be connected.
    Island { bookmark: Uuid, dir: String },
}

/// What's drawn on one shore, made when the list or the width changes.
struct Built {
    source: (usize, u64, i32, bool, i64),
    laid: Laid,
}

pub(super) struct Future {
    pub home: bool,
    /// The server on the left shore. None: this computer.
    left: Option<u64>,
    /// The server on the right shore.
    right: u64,
    /// The shore that's being used.
    on_left: bool,
    /// Where the coast is, as part of the width.
    split: f32,
    hand: Hand,
    /// Where the keyboard is, and where selecting several started.
    cursor: Option<String>,
    anchor: Option<String>,
    reveal: Option<String>,
    /// The keyboard was used last: show where it is.
    by_keys: bool,
    /// Tab was pressed.
    pub tab_key: bool,
    /// The hand is being moved with the mouse.
    carrying: bool,
    /// Places to put things, as they were on screen last.
    spots: Vec<(Rect, Spot, String)>,
    over: Option<usize>,
    dense: HashMap<String, bool>,
    built: [Option<Arc<Built>>; 2],
    /// What's in folders: place and path.
    inside: HashMap<String, HashMap<String, Vec<Kind>>>,
    notes: Notes,
    pub told: std::collections::VecDeque<Told>,
    told_open: bool,
    /// Something arrived: a wave.
    ripple: Option<Instant>,
    fresh: Option<Arc<Vec<LocalEntry>>>,
    fresh_at: Option<Instant>,
    find_place: String,
    add: add::Adding,
    /// The connection that was seen last, to notice a new one.
    seen: usize,
    /// How far each transfer was drawn, so it never goes back.
    drawn: HashMap<u64, f32>,
    pub on: bool,
}

impl Future {
    pub fn new() -> Future {
        Future {
            home: true,
            left: None,
            right: 0,
            on_left: false,
            split: 0.39,
            hand: Hand::Empty,
            cursor: None,
            anchor: None,
            reveal: None,
            by_keys: false,
            tab_key: false,
            carrying: false,
            spots: vec![],
            over: None,
            dense: HashMap::new(),
            built: [None, None],
            inside: HashMap::new(),
            notes: Notes::load(),
            told: Default::default(),
            told_open: false,
            ripple: None,
            fresh: None,
            fresh_at: None,
            find_place: String::new(),
            add: Default::default(),
            seen: 0,
            drawn: HashMap::new(),
            on: false,
        }
    }

}

/// Something to do on the server of a tab (None: whatever is in front).
type Acts = Vec<(Option<u64>, Action)>;

/// Measures of the window.
struct Frame {
    all: Rect,
    pal: Pal,
    coast: Coast,
    strip: f32,
    /// Only one shore fits.
    narrow: bool,
}

fn address<T: ?Sized>(a: &Arc<T>) -> usize {
    Arc::as_ptr(a) as *const () as usize
}

fn spot_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.display().to_string())
}

fn dir_name(d: &str) -> String {
    if d == "/" || d.is_empty() { "the top folder".into() } else { file_name(d) }
}

use std::path::Path;

/// "8.4 MB": more isn't needed to recognise a file.
fn short_size(n: u64) -> String {
    let mut v = n as f64;
    for u in ["bytes", "KB", "MB", "GB"] {
        if v < 999.5 {
            return if u == "bytes" || v >= 99.5 { format!("{v:.0} {u}") } else { format!("{} {u}", format!("{v:.1}").trim_end_matches(".0")) };
        }
        v /= 1000.0;
    }
    format!("{v:.1} TB")
}

impl CyberTuxApp {
    /// Switch between the classic layout and this one.
    pub(super) fn set_theme(&mut self, theme: store::Theme) {
        let on = theme == store::Theme::Ocean;
        self.settings.theme = theme;
        self.settings.hall = false;
        self.save_settings();
        self.use_settings();
        self.future.home = self.session.is_none();
        self.local.changed();
        if on {
            self.local_refresh();
        } else {
            self.local.filter.clear();
            self.local_active = false;
            if self.session.is_none() {
                self.view = View::Bookmarks;
            }
        }
    }

    fn tab_index(&self, id: u64) -> Option<usize> {
        self.tabs.iter().position(|t| t.id == id)
    }

    fn front_id(&self) -> u64 {
        self.tabs[self.tab].id
    }

    /// Make sure both shores show something that exists. The tab in front is the one that's
    /// being used.
    fn settle(&mut self) {
        let front = self.front_id();
        if self.future.left.is_some_and(|l| self.tab_index(l).is_none()) {
            self.future.left = None;
        }
        if self.tab_index(self.future.right).is_none() {
            self.future.right = front;
        }
        if self.future.left == Some(self.future.right) {
            self.future.left = None;
        }
        // Somewhere else a tab was put in front (a new connection, a question): show it.
        if Some(front) != self.future.left && front != self.future.right {
            self.future.right = front;
            self.future.on_left = false;
        }
        if self.future.left == Some(front) {
            self.future.on_left = true;
        } else if self.future.left.is_some() {
            self.future.on_left = false;
        }
        self.local_active = self.future.on_left && self.future.left.is_none();
        if self.session.is_some() {
            self.view = View::Browser;
        }
        let now = self.session.as_ref().map_or(0, |s| address(&s.remote));
        if now != self.future.seen {
            self.future.seen = now;
            if now != 0 {
                self.future.home = false;
            }
        }
    }

    /// The user turns to this shore.
    fn use_shore(&mut self, left: bool) {
        self.future.on_left = left;
        let tab = match (left, self.future.left) {
            (true, Some(t)) => Some(t),
            (true, None) => None,
            (false, _) => Some(self.future.right),
        };
        if let Some(i) = tab.and_then(|t| self.tab_index(t)) {
            self.show_tab(i);
        }
        self.local_active = left && self.future.left.is_none();
    }

    /// The colours of the server in front.
    fn tint_here(&mut self, pal: &Pal) -> Tint {
        match &self.session {
            Some(s) => {
                let bm = s.bm.clone();
                pal.tint(self.future.notes.tint(&bm))
            }
            None => pal.tint(0),
        }
    }

    // ------------------------------------------------------------------ the whole window

    pub(super) fn future_ui(&mut self, ui: &mut egui::Ui, acts: &mut Vec<Action>) {
        let ctx = ui.ctx().clone();
        self.settle();
        self.future_keys(&ctx, acts);
        let pal = Pal::new(ctx.theme() == egui::Theme::Dark);
        let all = ui.max_rect();
        let narrow = all.width() < 900.0;
        let home = self.future.home;
        let lanes = self.queue.active_count().min(3);
        let strip_h = if home && lanes == 0 && all.height() > 620.0 && !self.future.told.is_empty() { 128.0 } else { match lanes { 0 => 40.0, 1 => 66.0, 2 => 97.0, _ => 128.0 } };
        let strip_h = ctx.animate_value_with_time(Id::unique("strip"), strip_h, 0.2);
        let strip = all.bottom() - strip_h;
        let base = match (home, narrow) {
            (true, true) => all.left() + 74.0,
            (true, false) => all.left() + (all.width() * 0.306).clamp(300.0, 420.0),
            (false, true) if self.future.on_left => all.right() - 74.0,
            (false, true) => all.left() + 74.0,
            (false, false) => all.left() + (all.width() * self.future.split).clamp(330.0, (all.width() - 420.0).max(331.0)),
        };
        let base = ctx.animate_value_with_time(Id::unique("coast"), base, 0.26);
        // The coast bends towards where things are going.
        let bend = match (&self.future.hand, self.future.over.and_then(|i| self.future.spots.get(i))) {
            (Hand::Land { .. }, Some((r, Spot::Water { .. }, _))) if self.future.carrying && r.width() < 400.0 => Some((r.center().y, 34.0)),
            (Hand::Water { .. }, Some((r, Spot::Land(_), _))) if self.future.carrying && r.width() < 400.0 => Some((r.center().y, -34.0)),
            _ => None,
        };
        let height = ctx.animate_value_with_time(Id::unique("bulge"), bend.map_or(0.0, |b| b.1), 0.22);
        let at = ctx.animate_value_with_time(Id::unique("bulge at"), bend.map_or_else(|| ctx.data(|d| d.get_temp(Id::unique("bulge y"))).unwrap_or(300.0), |b| b.0), 0.16);
        if let Some((y, _)) = bend {
            ctx.data_mut(|d| d.insert_temp(Id::unique("bulge y"), y));
        }
        let wave = self.future.ripple.map(|t| t.elapsed().as_secs_f32() / 0.6).filter(|t| *t < 1.0);
        if wave.is_some() {
            ctx.request_repaint();
        } else {
            self.future.ripple = None;
        }
        let coast = Coast {
            base,
            amp: if narrow { 0.5 } else { 1.0 },
            bulges: [look::Bulge { at, height, radius: 52.0 }, look::Bulge { at: strip - 60.0, height: wave.map_or(0.0, |t| 14.0 * (t * std::f32::consts::PI).sin()), radius: 80.0 }],
            straight: strip,
        };
        let f = Frame { all, pal, coast, strip, narrow };

        let right_tint = if home { pal.tint(0) } else { self.with_shore(false, |me| me.tint_here(&pal)) };
        let left_tint = if !home && self.future.left.is_some() { self.with_shore(true, |me| me.tint_here(&pal)) } else { pal.land_tint() };
        look::shores(ui.painter(), &pal, all, &f.coast, strip, left_tint, right_tint, !home && self.future.left.is_some());

        let mut mine: Acts = Vec::new();
        let mut spots = Vec::new();
        if home {
            self.home_ui(ui, &f, &mut mine, &mut spots);
        } else {
            self.shore_ui(ui, &f, true, left_tint, &mut mine, &mut spots);
            self.shore_ui(ui, &f, false, right_tint, &mut mine, &mut spots);
        }
        self.crossing(ui, &f, &mut mine);
        self.coast_ui(ui, &f);
        self.capsule(ui, &f, &mut mine);
        self.future.spots = spots;
        self.carry(ui, &f, &mut mine);
        self.outside(&f);
        for (tab, a) in mine {
            match tab.and_then(|t| self.tab_index(t)) {
                // What it asks has to be on screen.
                Some(i) if self.tab != i => {
                    self.show_tab(i);
                    self.apply(a);
                }
                _ => self.apply(a),
            }
        }
        // Files picked by something else than the mouse: a new folder, a renamed file.
        self.adopt_selection();
    }

    /// Do something with the server on this shore.
    fn with_shore<T>(&mut self, left: bool, f: impl FnOnce(&mut Self) -> T) -> T {
        let id = if left { self.future.left } else { Some(self.future.right) };
        let i = id.and_then(|t| self.tab_index(t)).unwrap_or(self.tab);
        self.with_tab(i, f)
    }

    /// What the rest of the program selected goes into the hand.
    fn adopt_selection(&mut self) {
        let ids: Vec<u64> = self.future.left.into_iter().chain([self.future.right]).collect();
        for tab in ids {
            let Some(i) = self.tab_index(tab) else { continue };
            let got = self.with_tab(i, |me| {
                let v = me.selected_entries();
                let s = me.session.as_mut().filter(|_| !v.is_empty())?;
                let from = s.cwd.clone();
                s.unselect();
                Some((from, v.to_vec()))
            });
            if let Some((from, items)) = got {
                self.future.cursor = items.first().map(|e| e.path.clone());
                self.future.reveal = self.future.cursor.clone();
                // The folder we came from isn't picked up.
                if !matches!(&items[..], [one] if one.is_dir) {
                    self.future.hand = Hand::Water { tab, from, items };
                }
            }
        }
        if let Some(items) = self.local.take_selection() {
            self.future.cursor = items.first().map(|e| e.path.to_string_lossy().into_owned());
            self.future.reveal = self.future.cursor.clone();
            if !matches!(&items[..], [one] if one.is_dir) {
                self.future.hand = Hand::Land { from: self.local.dir.clone(), items };
            }
        }
    }

    /// Dropping files of other programs works as in the classic layout: tell it where things
    /// are on screen.
    fn outside(&mut self, f: &Frame) {
        if self.future.home {
            self.remote_rect = Rect::NOTHING;
            self.local.rect = Rect::NOTHING;
            return;
        }
        let water = Rect::from_min_max(pos2(f.coast.base, f.all.top()), pos2(f.all.right(), f.strip));
        let folders: Vec<(Rect, String)> = self.future.spots.iter().filter_map(|(r, s, _)| if let Spot::Water { tab, dir } = s { (*tab == self.future.right).then(|| (*r, dir.clone())) } else { None }).filter(|(r, _)| r.width() < 700.0).collect();
        self.with_shore(false, |me| {
            me.remote_rect = water;
            me.drop_targets = folders;
        });
        self.local.rect = if self.future.left.is_none() { Rect::from_min_max(f.all.min, pos2(f.coast.base, f.strip)) } else { Rect::NOTHING };
    }

    // ------------------------------------------------------------------ one shore

    /// Files of the server in front, as they're shown.
    fn water_items(&mut self) -> Vec<Item> {
        let Some(s) = &self.session else { return vec![] };
        let all = self.visible_entries();
        let mut v: Vec<Item> = all.iter().map(|e| Item { name: e.name.clone(), key: e.path.clone(), is_dir: e.is_dir, size: e.size, modified: e.modified, kind: Kind::of(&e.name), coming: false }).collect();
        for t in self.queue.items.iter().filter(|t| t.is_active() && Arc::ptr_eq(&t.remote, &s.remote) && t.job.changes_remote() && t.job.remote_dir() == s.cwd) {
            let names: Vec<(String, bool, Option<u64>)> = match &t.job {
                Job::Upload { local, .. } => vec![(crate::files::name_of(local), local.is_dir(), None)],
                j => j.items().iter().map(|e| (e.name.clone(), e.is_dir, e.size)).collect(),
            };
            for (name, is_dir, size) in names {
                if !v.iter().any(|i| i.name == name) {
                    v.push(Item { kind: Kind::of(&name), key: format!("coming {name}"), name, is_dir, size, modified: Some(i64::MAX), coming: true });
                }
            }
        }
        v
    }

    fn land_items(&mut self) -> Vec<Item> {
        let all = self.local.entries(self.settings.show_hidden);
        let mut v: Vec<Item> = all
            .iter()
            .map(|e| Item { name: e.name.clone(), key: e.path.to_string_lossy().into_owned(), is_dir: e.is_dir, size: (!e.is_dir).then_some(e.size), modified: e.modified, kind: Kind::of(&e.name), coming: false })
            .collect();
        for t in self.queue.items.iter().filter(|t| t.is_active() && t.job.local_dir().is_some_and(|d| d == self.local.dir)) {
            if let Job::Download { remote, is_dir, known, .. } = &t.job {
                let name = local_name(&file_name(remote));
                if !v.iter().any(|i| i.name == name) {
                    v.push(Item { kind: Kind::of(&name), key: format!("coming {name}"), name, is_dir: *is_dir, size: known.as_ref().and_then(|k| k.size), modified: Some(i64::MAX), coming: true });
                }
            }
        }
        v
    }

    fn building(&mut self, left: bool, land: bool, width: f32, place: &str) -> Arc<Built> {
        let (count, source) = if land {
            let a = self.local.entries(self.settings.show_hidden);
            (a.len(), address(&a))
        } else {
            let a = self.visible_entries();
            (a.len(), address(&a))
        };
        let dense = self.future.dense.get(place).copied().unwrap_or(count > MANY);
        let moving = self.queue.items.iter().filter(|t| t.is_active()).fold(0, |h: u64, t| h.wrapping_mul(31).wrapping_add(t.id));
        let now = chrono::Local::now().timestamp();
        let source = (source, moving, width as i32, dense, now / 600);
        let side = !left as usize;
        if let Some(b) = self.future.built[side].as_ref().filter(|b| b.source == source) {
            return b.clone();
        }
        let items = if land { self.land_items() } else { self.water_items() };
        let b = Arc::new(Built { source, laid: shore::lay_out(items, width, dense, now) });
        self.future.built[side] = Some(b.clone());
        b
    }

    fn shore_ui(&mut self, ui: &mut egui::Ui, f: &Frame, left: bool, tint: Tint, acts: &mut Acts, spots: &mut Vec<(Rect, Spot, String)>) {
        let (x0, x1) = if left { (f.all.left() + 28.0, f.coast.base - 60.0) } else { (f.coast.base + 72.0, f.all.right() - 24.0) };
        if x1 - x0 < 160.0 {
            return self.glimpse(ui, f, left, tint, spots);
        }
        let land = left && self.future.left.is_none();
        let id = if left { self.future.left } else { Some(self.future.right) };
        let area = Rect::from_min_max(pos2(x0, f.all.top()), pos2(x1, f.strip));
        if land {
            self.land_ui(ui, f, area, tint, acts, spots);
            return;
        }
        let Some(tab) = id else { return };
        self.places_row(ui, f, left, tint, acts, spots);
        let Some(i) = self.tab_index(tab) else { return };
        self.with_tab(i, |me| me.water_ui(ui, f, left, tab, area, tint, acts, spots));
    }

    /// The other shore, when there's only room for one.
    fn glimpse(&mut self, ui: &mut egui::Ui, f: &Frame, left: bool, tint: Tint, spots: &mut Vec<(Rect, Spot, String)>) {
        let r = if left { Rect::from_min_max(f.all.min, pos2(f.coast.base - 8.0, f.strip)) } else { Rect::from_min_max(pos2(f.coast.base + 8.0, f.all.top()), pos2(f.all.right(), f.strip)) };
        let resp = ui.interact(r, Id::unique(("glimpse", left)), Sense::click());
        let land = left && self.future.left.is_none();
        let (items, spot, name) = if land {
            (self.land_items(), Some(Spot::Land(self.local.dir.clone())), spot_name(&self.local.dir))
        } else {
            let tab = if left { self.future.left.unwrap_or_default() } else { self.future.right };
            let (v, d) = self.with_shore(left, |me| (me.water_items(), me.session.as_ref().map(|s| s.cwd.clone())));
            (v, d.clone().map(|dir| Spot::Water { tab, dir }), d.map(|d| dir_name(&d)).unwrap_or_default())
        };
        let mut files: Vec<&Item> = items.iter().filter(|i| !i.is_dir).collect();
        files.sort_by_key(|i| std::cmp::Reverse(i.modified));
        let room = ((f.strip - f.all.top() - 120.0) / 46.0) as usize;
        for (k, i) in files.iter().take(room.min(7)).enumerate() {
            look::pebble(ui.painter(), &f.pal, i.kind, pos2(r.center().x, f.all.top() + 110.0 + k as f32 * 46.0), look::diameter(i.size), look::State::Lying, tint.water);
        }
        if resp.clicked() {
            self.use_shore(left);
        }
        if let Some(s) = spot {
            spots.push((r, s, name.clone()));
        }
        resp.on_hover_text(if name.is_empty() { "The other side".into() } else { format!("Go to {name}") });
    }

    /// Path, name of the folder, and its buttons.
    #[allow(clippy::too_many_arguments)]
    fn heading(&mut self, ui: &mut egui::Ui, f: &Frame, area: Rect, parents: &[(String, String)], title: &str, busy: bool, tint: Tint, note: Option<String>, dense: bool) -> (Option<String>, bool, bool, egui::Response) {
        let p = ui.painter().clone();
        let top = f.all.top();
        let mut go = None;
        // The steps from the top to here; the first ones go when there's no room.
        let widths: Vec<f32> = parents.iter().map(|(n, _)| look::width(&p, n, look::medium(13.0)) + 16.0).collect();
        let mut from = 0;
        while widths[from..].iter().sum::<f32>() > area.width() - 20.0 && from + 1 < parents.len() {
            from += 1;
        }
        let mut x = area.left();
        for (k, (name, target)) in parents.iter().enumerate().skip(from) {
            let r = Rect::from_min_size(pos2(x - 4.0, top + 78.0), vec2(widths[k] - 8.0, 22.0));
            let resp = ui.interact(r, Id::unique(("step", area.left() as i32, k)), Sense::click());
            look::text(&p, x, top + 93.0, name, look::medium(13.0), if resp.hovered() { f.pal.ink } else { f.pal.muted }, area.right() - x);
            if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                go = Some(target.clone());
            }
            x += widths[k];
            if k + 1 < parents.len() {
                look::text(&p, x - 11.0, top + 93.0, "/", look::medium(13.0), f.pal.muted, 20.0);
            }
        }
        let small = f.all.height() < 600.0;
        let w = look::text(&p, area.left() - 1.0, top + 125.0, title, look::semi(if small { 25.0 } else { 29.0 }), f.pal.ink, area.width() - 116.0);
        if busy {
            ui.put(Rect::from_center_size(pos2(area.left() + w + 20.0, top + 116.0), vec2(16.0, 16.0)), egui::Spinner::new().size(16.0).color(f.pal.muted));
        } else if let Some(n) = note {
            look::text(&p, area.left() + w + 14.0, top + 125.0, &n, look::regular(13.0), f.pal.muted, area.right() - area.left() - w - 130.0);
        }
        let y = top + 115.0;
        let lines = self.round(ui, f, pos2(area.right() - 96.0, y), if dense { Sign::Pebbles } else { Sign::Lines }, tint.water, if dense { "Show pebbles (Ctrl+D)" } else { "Show tight lines (Ctrl+D)" });
        let new = self.round(ui, f, pos2(area.right() - 56.0, y), Sign::NewFolder, tint.water, "New folder (Ctrl+Shift+N)");
        let more = self.round(ui, f, pos2(area.right() - 16.0, y), Sign::More, tint.water, "More");
        (go, lines.clicked(), new.clicked(), more)
    }

    /// A round button with only a sign.
    fn round(&self, ui: &mut egui::Ui, f: &Frame, at: Pos2, s: Sign, under: Color32, tip: &str) -> egui::Response {
        let r = Rect::from_center_size(at, vec2(36.0, 36.0));
        let resp = ui.interact(r, Id::unique(("round", at.x as i32, at.y as i32)), Sense::click());
        if resp.hovered() {
            ui.painter().circle_filled(at, 18.0, f.pal.quiet(true));
        }
        look::icon(ui.painter(), s, at, f.pal.ink, under);
        resp.on_hover_text(tip)
    }

    /// What the user did with a list becomes what's in the hand. `pick` puts these items in it.
    fn picked_up(&mut self, ui: &egui::Ui, laid: &Laid, did: &Did, left: bool, here: bool, pick: &mut dyn FnMut(&mut Self, &HashSet<String>)) {
        if did.used {
            self.future.by_keys = false;
            self.use_shore(left);
        }
        let m = ui.input(|i| i.modifiers);
        let now = if here { self.future.hand.keys() } else { HashSet::new() };
        let key = |i: usize| laid.items[i].key.clone();
        if let Some(i) = did.click {
            let k = key(i);
            let next: HashSet<String> = if m.command {
                let mut n = now.clone();
                if !n.remove(&k) {
                    n.insert(k.clone());
                }
                self.future.anchor = Some(k.clone());
                n
            } else if m.shift {
                let from = self.future.anchor.as_ref().and_then(|a| laid.items.iter().position(|x| x.key == *a)).unwrap_or(i);
                (from.min(i)..=from.max(i)).filter(|i| !laid.items[*i].coming).map(key).collect()
            } else {
                self.future.anchor = Some(k.clone());
                HashSet::from([k.clone()])
            };
            self.future.cursor = Some(k);
            pick(self, &next);
        }
        for i in did.right.into_iter().chain(did.drag) {
            let k = key(i);
            if !now.contains(&k) {
                self.future.anchor = Some(k.clone());
                self.future.cursor = Some(k.clone());
                pick(self, &HashSet::from([k]));
            }
        }
        if did.drag.is_some() {
            self.future.carrying = true;
        }
        if let Some((hit, _)) = &did.sweep {
            let mut next: HashSet<String> = hit.iter().map(|i| key(*i)).collect();
            if m.command || m.shift {
                next.extend(now.iter().cloned());
            }
            if next != now {
                pick(self, &next);
            }
        }
        if did.empty && here {
            self.future.hand = Hand::Empty;
            self.future.cursor = None;
        }
    }

    fn land_ui(&mut self, ui: &mut egui::Ui, f: &Frame, area: Rect, tint: Tint, acts: &mut Acts, spots: &mut Vec<(Rect, Spot, String)>) {
        // The pill at the top: what this shore is.
        let top = f.all.top();
        let pill = self.pill(ui, f, pos2(area.left() - 4.0, top + 20.0), "This computer", Some(Sign::Computer), None, false);
        self.left_menu(&pill, acts);
        let dir = self.local.dir.clone();
        spots.push((Rect::from_min_max(f.all.min, pos2(f.coast.base, f.strip)), Spot::Land(dir.clone()), spot_name(&dir)));
        let place = format!("local {}", dir.display());
        let list = Rect::from_min_max(pos2(area.left() - 8.0, top + HEAD - 9.0), pos2(area.right() + 8.0, f.strip - 4.0));
        let b = self.building(true, true, list.width(), &place);
        let up: Vec<(String, String)> = {
            let mut v: Vec<(String, String)> = dir.ancestors().skip(1).map(|a| (spot_name(a), a.to_string_lossy().into_owned())).collect();
            v.reverse();
            // Inside the home folder, that's where it starts.
            let home = store::dirs_home().to_string_lossy().into_owned();
            if let Some(i) = v.iter().position(|x| x.1 == home) {
                v.drain(..i);
                v[0].0 = "Home".into();
            }
            v
        };
        let title = if dir == store::dirs_home() { "Home".to_string() } else { spot_name(&dir) };
        let note = Some(self.local.filter.clone()).filter(|s| !s.is_empty()).map(|s| format!("“{s}”"));
        let (go, lines, new, more) = self.heading(ui, f, area, &up, &title, false, tint, note, b.laid.dense);
        if let Some(d) = go {
            acts.push((None, Action::LocalGo(d.into())));
        }
        if lines {
            self.future.dense.insert(place.clone(), !b.laid.dense);
        }
        if new {
            self.use_shore(true);
            acts.push((None, Action::LocalNewFolder));
        }
        let mut menu_acts: Vec<Action> = Vec::new();
        egui::Popup::menu(&more).show(|ui| {
            let sel = if matches!(&self.future.hand, Hand::Land { .. }) { self.future.hand.paths() } else { vec![] };
            self.local_menu(ui, &mut menu_acts, &sel);
        });
        let here = matches!(&self.future.hand, Hand::Land { from, .. } if *from == dir);
        let keys = if here { self.future.hand.keys() } else { HashSet::new() };
        let leaving: HashSet<String> = self.queue.items.iter().filter(|t| t.is_active()).filter_map(|t| if let Job::Upload { local, .. } = &t.job { Some(local.to_string_lossy().into_owned()) } else { None }).collect();
        let none = HashMap::new();
        let inside = self.future.inside.get("local").cloned().unwrap_or_default();
        let kinds = self.future.hand.kinds();
        let over = self.over_folder(|s| if let Spot::Land(d) = s { Some(d.to_string_lossy().into_owned()) } else { None });
        let find = |k: &Option<String>| k.as_ref().and_then(|k| b.laid.items.iter().position(|i| i.key == *k));
        let scene = Scene {
            pal: &f.pal,
            tint,
            laid: &b.laid,
            hand: &keys,
            leaving: &leaving,
            cursor: find(&self.future.cursor).filter(|_| self.future.on_left && self.future.by_keys),
            reveal: find(&self.future.reveal),
            over: over.as_ref().map(|(k, n)| (k.as_str(), kinds.as_slice(), n.as_str())),
            sort: (self.local.sort, self.local.asc),
            now: chrono::Local::now().timestamp(),
            inside: if inside.is_empty() { &none } else { &inside },
        };
        if scene.reveal.is_some() {
            self.future.reveal = None;
        }
        let paths = self.future.hand.paths();
        let did = shore::list(ui, Id::unique(("land", &place)), list, &scene, &mut |ui, i| {
            let one = i.map(|i| PathBuf::from(&b.laid.items[i].key));
            let sel = match one {
                Some(p) if !paths.contains(&p) => vec![p],
                Some(_) => paths.clone(),
                None => vec![],
            };
            self.local_menu(ui, &mut menu_acts, &sel);
        });
        acts.extend(menu_acts.into_iter().map(|a| (None, a)));
        let entries = self.local.entries(self.settings.show_hidden);
        self.picked_up(ui, &b.laid, &did, true, here, &mut |me, keys| {
            let items: Vec<LocalEntry> = entries.iter().filter(|e| keys.contains(&*e.path.to_string_lossy())).cloned().collect();
            me.future.hand = if items.is_empty() { Hand::Empty } else { Hand::Land { from: dir.clone(), items } };
        });
        if let Some(i) = did.double {
            let (key, is_dir) = (PathBuf::from(&b.laid.items[i].key), b.laid.items[i].is_dir);
            if is_dir {
                self.future.hand = Hand::Empty;
            }
            acts.push((None, if is_dir { Action::LocalGo(key) } else { Action::LocalOpen(key) }));
        }
        if let Some(c) = did.sort {
            self.local.sort_by(c);
        }
        spots.extend(did.folders.iter().map(|(r, i)| (*r, Spot::Land(b.laid.items[*i].key.clone().into()), b.laid.items[*i].name.clone())));
        if b.laid.items.is_empty() {
            let msg = if self.local.filter.is_empty() { "Nothing here yet." } else { "Nothing here is called that. Esc shows everything again." };
            look::text(ui.painter(), area.left(), top + HEAD + 26.0, msg, look::regular(14.0), f.pal.muted, area.width());
        }
    }

    /// The folder that would take what's in the hand: its key, and what's said about it.
    fn over_folder(&self, key: impl Fn(&Spot) -> Option<String>) -> Option<(String, String)> {
        let (_, s, _) = self.future.spots.get(self.future.over.filter(|_| self.future.carrying)?)?;
        Some((key(s)?, format!("Let go to {}", self.verb(s).1)))
    }

    #[allow(clippy::too_many_arguments)]
    fn water_ui(&mut self, ui: &mut egui::Ui, f: &Frame, left: bool, tab: u64, area: Rect, tint: Tint, acts: &mut Acts, spots: &mut Vec<(Rect, Spot, String)>) {
        let top = f.all.top();
        let Some(s) = &self.session else {
            return self.empty_water(ui, f, area, acts);
        };
        let (cwd, name, loading) = (s.cwd.clone(), s.bm.display_name(), s.loading);
        let key = keep::place_key(&s.bm);
        let searching = s.search.as_ref().map(|q| (q.query.clone(), q.running, q.found.len(), q.folders));
        let failed = s.failed.clone();
        let whole = if left { Rect::from_min_max(f.all.min, pos2(f.coast.base, f.strip)) } else { Rect::from_min_max(pos2(f.coast.base, f.all.top()), pos2(f.all.right(), f.strip)) };
        if searching.is_none() {
            spots.push((whole, Spot::Water { tab, dir: cwd.clone() }, dir_name(&cwd)));
        }
        let place = format!("{key} {cwd}");
        let list = Rect::from_min_max(pos2(area.left() - 8.0, top + HEAD - 9.0), pos2(area.right() + 8.0, f.strip - 4.0));
        let b = self.building(left, false, list.width(), &place);
        let mut up: Vec<(String, String)> = Vec::new();
        let mut d = cwd.clone();
        while d != "/" {
            d = parent_path(&d);
            up.push((if d == "/" { name.clone() } else { file_name(&d) }, d.clone()));
        }
        up.reverse();
        let (title, note) = match &searching {
            Some((q, running, n, folders)) => (format!("“{q}”"), Some(if *running { format!("{n} found, looked in {}", plural(*folders, "folder")) } else { format!("{n} found below {}", dir_name(&cwd)) })),
            None if cwd == "/" => (name.clone(), None),
            None => (file_name(&cwd), None),
        };
        let note = note.or_else(|| Some(self.filter.trim()).filter(|s| !s.is_empty()).map(|_| "Enter looks in the folders below too".to_string()));
        if searching.is_some() {
            up.push((dir_name(&cwd), cwd.clone()));
        }
        let (go, lines, new, more) = self.heading(ui, f, area, &up, &title, loading, tint, note, b.laid.dense);
        if let Some(d) = go {
            acts.push((Some(tab), if searching.is_some() && d == cwd { Action::CloseSearch } else { Action::GoTo(d) }));
        }
        if lines {
            self.future.dense.insert(place.clone(), !b.laid.dense);
        }
        if new {
            acts.push((Some(tab), Action::NewFolder));
        }
        let hand = match &self.future.hand {
            Hand::Water { tab: t, items, .. } if *t == tab => items.clone(),
            _ => vec![],
        };
        let mut menu_acts: Vec<Action> = Vec::new();
        egui::Popup::menu(&more).show(|ui| self.place_menu(ui, &mut menu_acts, &hand));
        let here = matches!(&self.future.hand, Hand::Water { tab: t, from, .. } if *t == tab && (*from == cwd || searching.is_some()));
        let keys = if here { self.future.hand.keys() } else { HashSet::new() };
        let session = self.session.as_ref().map(|s| s.remote.clone());
        let mine = |r: &SharedRemote| session.as_ref().is_some_and(|s| Arc::ptr_eq(s, r));
        let mut leaving: HashSet<String> = HashSet::new();
        for t in self.queue.items.iter().filter(|t| t.is_active()) {
            match &t.job {
                Job::Download { remote, .. } if mine(&t.remote) => {
                    leaving.insert(remote.clone());
                }
                Job::Relay(r) if mine(&r.from) => leaving.extend(r.items.iter().map(|e| e.path.clone())),
                _ => {}
            }
        }
        if let Some((v, true)) = self.clip_items() {
            leaving.extend(v.iter().map(|e| e.path.clone()));
        }
        let kinds = self.future.hand.kinds();
        let over = self.over_folder(|s| if let Spot::Water { tab: t, dir } = s { (*t == tab).then(|| dir.clone()) } else { None });
        let inside = self.future.inside.get(&key).cloned().unwrap_or_default();
        let find = |k: &Option<String>| k.as_ref().and_then(|k| b.laid.items.iter().position(|i| i.key == *k));
        let scene = Scene {
            pal: &f.pal,
            tint,
            laid: &b.laid,
            hand: &keys,
            leaving: &leaving,
            cursor: find(&self.future.cursor).filter(|_| self.future.on_left == left && self.future.by_keys),
            reveal: find(&self.future.reveal),
            over: over.as_ref().map(|(k, n)| (k.as_str(), kinds.as_slice(), n.as_str())),
            sort: (self.sort, self.sort_asc),
            now: chrono::Local::now().timestamp(),
            inside: &inside,
        };
        if scene.reveal.is_some() {
            self.future.reveal = None;
        }
        let entries = self.visible_entries();
        let did = shore::list(ui, Id::unique(("water", left, &place)), list, &scene, &mut |ui, i| {
            let one = i.and_then(|i| entries.iter().find(|e| e.path == b.laid.items[i].key));
            let sel = match one {
                Some(e) if !hand.iter().any(|h| h.path == e.path) => vec![e.clone()],
                Some(_) => hand.clone(),
                None => vec![],
            };
            match &sel[..] {
                [] => self.place_menu(ui, &mut menu_acts, &[]),
                _ => self.entry_menu(ui, &mut menu_acts, &sel),
            }
        });
        acts.extend(menu_acts.into_iter().map(|a| (Some(tab), a)));
        let from = cwd.clone();
        self.picked_up(ui, &b.laid, &did, left, here, &mut |me, keys| {
            let items: Vec<RemoteEntry> = entries.iter().filter(|e| keys.contains(&e.path)).cloned().collect();
            me.future.hand = if items.is_empty() { Hand::Empty } else { Hand::Water { tab, from: from.clone(), items } };
        });
        if let Some(e) = did.double.and_then(|i| entries.iter().find(|e| e.path == b.laid.items[i].key)) {
            if e.is_dir {
                self.future.hand = Hand::Empty;
            }
            acts.push((Some(tab), if e.is_dir { Action::Open(e.clone()) } else { Action::Edit(e.clone()) }));
        }
        if let Some(c) = did.sort {
            self.sort_asc = if self.sort == c { !self.sort_asc } else { true };
            self.sort = c;
        }
        spots.extend(did.folders.iter().map(|(r, i)| (*r, Spot::Water { tab, dir: b.laid.items[*i].key.clone() }, b.laid.items[*i].name.clone())));
        if b.laid.items.is_empty() && !loading {
            let msg = match (&searching, &failed) {
                (Some((_, true, ..)), _) => String::new(),
                (Some(_), _) => "Nothing found.".into(),
                (None, Some(why)) => format!("This folder can't be shown. {why}"),
                (None, None) if !self.filter.trim().is_empty() => "Nothing here is called that. Enter looks in the folders below too.".into(),
                _ => "Nothing here yet. Drop files here.".into(),
            };
            look::text(ui.painter(), area.left(), top + HEAD + 26.0, &msg, look::regular(14.0), f.pal.muted, area.width());
        }
    }

    fn empty_water(&mut self, ui: &mut egui::Ui, f: &Frame, area: Rect, _acts: &mut Acts) {
        let top = f.all.top();
        let busy = self.connecting.clone();
        look::text(ui.painter(), area.left(), top + 125.0, &busy.as_ref().map_or("No place here yet".to_string(), |c| format!("Going to {c}…")), look::semi(26.0), f.pal.ink, area.width());
        if busy.is_none() {
            look::text(ui.painter(), area.left(), top + 152.0, "Choose where your files need to go.", look::regular(14.5), f.pal.muted, area.width());
            if self.button(ui, f, pos2(area.left(), top + 172.0), "Show my places", true).clicked() {
                self.future.home = true;
            }
        } else {
            ui.put(Rect::from_center_size(pos2(area.left() + 10.0, top + 154.0), vec2(20.0, 20.0)), egui::Spinner::new().size(20.0).color(f.pal.muted));
            if self.button(ui, f, pos2(area.left(), top + 176.0), "Cancel", false).clicked() {
                self.cancel_connecting();
            }
        }
    }

    // ------------------------------------------------------------------ pills and buttons

    fn pill(&self, ui: &mut egui::Ui, f: &Frame, at: Pos2, label: &str, sign: Option<Sign>, dot: Option<Color32>, on: bool) -> egui::Response {
        let w = look::width(ui.painter(), label, look::semi(14.0)).min(170.0);
        let left = if sign.is_some() { 40.0 } else { 31.0 };
        let r = Rect::from_min_size(at, vec2(w + left + 16.0, 36.0));
        let resp = ui.interact(r, Id::unique(("pill", label, at.x as i32)), Sense::click());
        let p = ui.painter();
        if sign.is_some() || on || resp.hovered() {
            p.rect_filled(r, 18.0, if on { f.pal.ink.gamma_multiply(0.13) } else { f.pal.quiet(resp.hovered()) });
        }
        if let Some(s) = sign {
            look::icon(p, s, at + vec2(22.0, 18.0), f.pal.ink, f.pal.land);
        }
        if let Some(c) = dot {
            p.circle_filled(at + vec2(18.0, 18.0), 5.5, c);
        }
        look::text(p, at.x + left, at.y + 23.0, label, if on || sign.is_some() { look::semi(14.0) } else { look::medium(14.0) }, f.pal.ink, 170.0);
        resp
    }

    /// `strong`: the one thing to do here.
    fn button(&self, ui: &mut egui::Ui, f: &Frame, at: Pos2, label: &str, strong: bool) -> egui::Response {
        let w = look::width(ui.painter(), label, look::semi(14.0));
        let r = Rect::from_min_size(at, vec2(w + 32.0, 34.0));
        let resp = ui.interact(r, Id::unique(("button", label, at.x as i32, at.y as i32)), Sense::click());
        let (fill, ink) = if strong { (f.pal.yolk, look::ON_YOLK) } else { (f.pal.quiet(resp.hovered()), f.pal.ink) };
        let rim = if strong && !f.pal.dark { Stroke::new(if resp.hovered() { 2.2 } else { 1.4 }, f.pal.yolk_rim) } else { Stroke::NONE };
        ui.painter().rect(r, 17.0, fill, rim, egui::StrokeKind::Inside);
        look::text(ui.painter(), at.x + 16.0, at.y + 22.0, label, look::semi(14.0), ink, w + 4.0);
        resp
    }

    /// The left shore can show this computer, or a second server.
    fn left_menu(&mut self, pill: &egui::Response, acts: &mut Acts) {
        let mut to = None;
        egui::Popup::menu(pill).show(|ui| {
            ui.set_min_width(210.0);
            if ui.radio(self.future.left.is_none(), "This computer").clicked() {
                to = Some(None);
            }
            for i in 0..self.tabs.len() {
                let id = self.tabs[i].id;
                let (name, there) = self.with_tab(i, |me| (me.session.as_ref().map(|s| s.bm.display_name()).unwrap_or_default(), me.session.is_some()));
                if there && id != self.future.right && ui.radio(self.future.left == Some(id), name).clicked() {
                    to = Some(Some(id));
                }
            }
            if self.future.left.is_none() {
                ui.separator();
                if ui.button("Another folder…").clicked() {
                    acts.push((None, Action::LocalPick));
                }
                for (name, path) in self.local.places.clone().unwrap_or_default() {
                    if ui.button(name).clicked() {
                        acts.push((None, Action::LocalGo(path)));
                    }
                }
            }
        });
        if pill.clicked() && self.local.places.is_none() {
            self.find_places();
        }
        if let Some(l) = to {
            // The right shore stays as it is.
            self.use_shore(false);
            self.future.left = l;
            self.future.hand = Hand::Empty;
            self.future.built = [None, None];
            self.use_shore(true);
        }
    }

    /// The servers that are open, above the water.
    fn places_row(&mut self, ui: &mut egui::Ui, f: &Frame, left: bool, tint: Tint, acts: &mut Acts, spots: &mut Vec<(Rect, Spot, String)>) {
        let y = f.all.top() + 20.0;
        if left {
            let name = self.with_shore(true, |me| me.session.as_ref().map(|s| s.bm.display_name()).unwrap_or_default());
            let pill = self.pill(ui, f, pos2(f.all.left() + 24.0, y), &name, None, Some(tint.mark), true);
            self.left_menu(&pill, acts);
            return;
        }
        let mut x = f.coast.base + if f.narrow { 58.0 } else { 72.0 };
        let limit = f.all.right() - 24.0 - if f.all.width() < 1000.0 { 120.0 } else { 260.0 };
        let mut hidden = Vec::new();
        for i in 0..self.tabs.len() {
            let id = self.tabs[i].id;
            if Some(id) == self.future.left {
                continue;
            }
            let on = id == self.future.right;
            let (name, mark, dir) = self.with_tab(i, |me| {
                let t = me.tint_here(&f.pal);
                (me.session.as_ref().map(|s| s.bm.display_name()).or(me.connecting.clone()), t.mark, me.session.as_ref().map(|s| s.cwd.clone()))
            });
            let Some(name) = name else { continue };
            let w = look::width(ui.painter(), &name, look::semi(14.0)).min(170.0) + 47.0;
            if x + w > limit && !on {
                hidden.push((i, name));
                continue;
            }
            let r = self.pill(ui, f, pos2(x, y), &name, None, Some(mark), on);
            if let (Some(dir), false) = (dir, on) {
                let label = format!("{} at {name}", dir_name(&dir));
                spots.push((r.rect, Spot::Water { tab: id, dir }, label));
            }
            if self.future.carrying && self.future.over.and_then(|k| self.future.spots.get(k)).is_some_and(|s| s.0 == r.rect) {
                ui.painter().rect_stroke(r.rect, 18.0, Stroke::new(3.0, f.pal.yolk), egui::StrokeKind::Inside);
            }
            if r.clicked() {
                self.future.right = id;
                self.use_shore(false);
            }
            if r.middle_clicked() {
                acts.push((None, Action::CloseTab(i)));
            }
            r.context_menu(|ui| {
                if ui.button("Leave this place").clicked() {
                    acts.push((None, Action::CloseTab(i)));
                }
                if !on && ui.button("Show it on the left").clicked() {
                    self.future.left = Some(id);
                    self.future.built = [None, None];
                }
            });
            x += w + 4.0;
        }
        let plus = self.round(ui, f, pos2(x + 16.0, y + 18.0), Sign::Plus, tint.water, "Another place (Alt+Home)");
        if plus.clicked() {
            self.future.home = true;
        }
        if !hidden.is_empty() {
            let more = self.round(ui, f, pos2(x + 54.0, y + 18.0), Sign::More, tint.water, "Other places that are open");
            egui::Popup::menu(&more).show(|ui| {
                for (i, name) in &hidden {
                    if ui.button(name).clicked() {
                        self.future.right = self.tabs[*i].id;
                        self.use_shore(false);
                    }
                }
            });
        }
        self.find_pill(ui, f, y, acts);
    }

    /// The field at the top right: finds what's in this folder, and with Enter below it.
    fn find_pill(&mut self, ui: &mut egui::Ui, f: &Frame, y: f32, acts: &mut Acts) {
        let wide = f.all.width() >= 1000.0;
        let w = if wide { 172.0 } else { 36.0 };
        let menu_at = pos2(f.all.right() - 42.0, y + 18.0);
        let more = self.round(ui, f, menu_at, Sign::Lines, f.pal.land, "Menu");
        self.main_menu(&more, acts);
        let r = Rect::from_min_size(pos2(f.all.right() - 72.0 - w, y), vec2(w, 36.0));
        let id = Id::unique("future find");
        let (text, focused) = self.with_shore(false, |me| (me.filter.clone(), ui.ctx().memory(|m| m.has_focus(id))));
        if !wide && text.is_empty() && !focused {
            if self.round(ui, f, r.center(), Sign::Find, f.pal.land, "Find (just start typing)").clicked() {
                ui.ctx().memory_mut(|m| m.request_focus(id));
            }
            return;
        }
        let r = if wide { r } else { Rect::from_min_size(pos2(r.right() - 150.0, y), vec2(150.0, 36.0)) };
        ui.painter().rect_filled(r, 18.0, if wide { f.pal.quiet(focused) } else { f.pal.panel });
        look::icon(ui.painter(), Sign::Find, r.min + vec2(20.0, 18.0), f.pal.ink, f.pal.land);
        let inner = Rect::from_min_max(r.min + vec2(36.0, 9.5), r.max - vec2(10.0, 4.0));
        let hint = RichText::new("Find anything").color(f.pal.ink.gamma_multiply(0.8));
        let mut t = text.clone();
        let resp = ui.put(inner, TextEdit::singleline(&mut t).id(id).frame(egui::Frame::NONE).hint_text(hint).font(look::semi(14.0)).text_color(f.pal.ink).desired_width(inner.width()).margin(egui::Margin::ZERO));
        let enter = resp.lost_focus() && ui.input(|i| key(i, Key::Enter));
        let esc = (resp.has_focus() || resp.lost_focus()) && ui.input(|i| i.key_pressed(Key::Escape));
        if t != text || enter || esc {
            self.with_shore(false, |me| {
                if me.session.as_ref().is_some_and(|s| s.search.is_some()) && (t != text || esc) {
                    me.close_search();
                }
                me.filter = if esc { String::new() } else { t };
            });
        }
        if enter {
            acts.push((Some(self.future.right), Action::Search));
        }
        resp.on_hover_text("Type to find something in this folder. Enter looks in the folders below too.");
    }

    /// Everything that isn't about files.
    fn main_menu(&mut self, at: &egui::Response, acts: &mut Acts) {
        egui::Popup::menu(at).show(|ui| {
            ui.set_min_width(250.0);
            let mut item = |ui: &mut egui::Ui, label: &str, k: &'static str, a: Action| {
                let b = egui::Button::new(label);
                if ui.add(if k.is_empty() { b } else { b.shortcut_text(keys(k)) }).clicked() {
                    acts.push((None, a));
                }
            };
            item(ui, "Open a connection…", "Ctrl+O", Action::OpenConnection);
            item(ui, "Take over sites from other programs…", "", Action::Import);
            item(ui, "Transfers", "Ctrl+T", Action::ShowTransfers);
            ui.separator();
            item(ui, "Preferences…", "Ctrl+,", Action::Preferences);
            item(ui, "What's new", "", Action::Changelog);
            item(ui, &self.update_menu_text(), "", Action::Update);
            item(ui, "About CyberTux", "", Action::About);
            ui.separator();
            let mut hidden = self.settings.show_hidden;
            if ui.checkbox(&mut hidden, "Hidden files").changed() {
                acts.push((None, Action::ToggleHidden));
            }
            ui.menu_button("Appearance", |ui| {
                let mut picked = Vec::new();
                ui.menu_button("Themes", |ui| super::menus::theme_menu(ui, self.settings.theme, &mut picked));
                acts.extend(picked.into_iter().map(|a| (None, a)));
                ui.separator();
                for a in [store::Appearance::System, store::Appearance::Light, store::Appearance::Dark] {
                    if ui.radio(self.settings.appearance == a, a.label()).clicked() {
                        self.settings.appearance = a;
                        self.save_settings();
                        self.use_settings();
                    }
                }
            });
            ui.menu_button("Size", |ui| {
                for (l, by) in [("Larger", 0.1), ("Smaller", -0.1)] {
                    if ui.button(l).clicked() {
                        self.set_text_size(self.settings.text_size + by);
                    }
                }
                if ui.button("Normal").clicked() {
                    self.set_text_size(1.0);
                }
            });
            ui.separator();
            if ui.button("Back to the classic layout").clicked() {
                acts.push((None, Action::SetTheme(store::Theme::Classic)));
            }
        });
    }

    /// The menu of a folder on a server.
    fn place_menu(&mut self, ui: &mut egui::Ui, acts: &mut Vec<Action>, hand: &[RemoteEntry]) {
        if !hand.is_empty() {
            return self.entry_menu(ui, acts, hand);
        }
        let Some(s) = &self.session else { return };
        let (cwd, ssh) = (s.cwd.clone(), s.bm.protocol == Protocol::Sftp);
        let mut item = |ui: &mut egui::Ui, label: &str, k: &'static str, a: Action| {
            let b = egui::Button::new(label);
            if ui.add(if k.is_empty() { b } else { b.shortcut_text(keys(k)) }).clicked() {
                acts.push(a);
            }
        };
        item(ui, &self.paste_label("Paste".into()), "Ctrl+V", Action::Paste(cwd.clone()));
        item(ui, "New folder…", "Ctrl+Shift+N", Action::NewFolder);
        item(ui, "New file…", "", Action::NewFile);
        item(ui, "Send files…", "", Action::Upload { folder: false });
        item(ui, "Make both sides the same…", "", Action::Synchronize(None));
        ui.separator();
        item(ui, "Go to a folder…", "Ctrl+G", Action::GotoFolder);
        item(ui, "Look again", "F5", Action::Refresh);
        if ssh {
            item(ui, "Open a terminal here", "", Action::Terminal(cwd));
        }
        ui.separator();
        item(ui, "Keep this place…", "Ctrl+Shift+B", Action::NewBookmark);
        item(ui, "Leave this place", "", Action::CloseTab(self.tab));
    }

    // ------------------------------------------------------------------ the coast

    /// The penguin, and moving the coast.
    fn coast_ui(&mut self, ui: &mut egui::Ui, f: &Frame) {
        let home = self.future.home;
        let top = f.all.top();
        if !home && !f.narrow {
            let r = Rect::from_min_max(pos2(f.coast.base - 18.0, top + 90.0), pos2(f.coast.base + 18.0, f.strip - 10.0));
            let near = ui.ctx().pointer_latest_pos().is_some_and(|p| r.contains(p) && (p.x - f.coast.x(p.y, 0.0)).abs() < 7.0);
            let id = Id::unique("coast grip");
            if near || ui.ctx().is_being_dragged(id) {
                let y = ui.ctx().pointer_latest_pos().map_or(top, |p| p.y);
                let grip = Rect::from_center_size(pos2(f.coast.x(y, 0.0), y), vec2(14.0, 40.0));
                let g = ui.interact(grip, id, Sense::click_and_drag()).on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
                if let (true, Some(p)) = (g.dragged(), g.interact_pointer_pos()) {
                    self.future.split = ((p.x - f.all.left()) / f.all.width()).clamp(0.2, 0.75);
                }
                if g.double_clicked() {
                    self.future.split = 0.39;
                }
            }
        }
        let (y, s) = if home { (55.0, 1.3) } else if f.narrow { (34.0, 0.8) } else { (46.0, 1.02) };
        let at = pos2(f.coast.x(top + y + 2.0, 0.0) - 2.0, top + y);
        // He hops when something has arrived.
        let hop = self.future.ripple.map_or(0.0, |t| ((t.elapsed().as_secs_f32() / 0.28).min(1.0) * std::f32::consts::PI).sin() * 6.0);
        let r = Rect::from_center_size(at, vec2(40.0, 60.0) * s);
        let resp = ui.interact(r, Id::unique("penguin"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
        let only_left = {
            let mut a = self.queue.items.iter().filter(|t| t.is_active()).peekable();
            a.peek().is_some() && a.all(|t| t.job.kind() == Kind2::Download)
        };
        look::penguin(ui.painter(), &f.pal, at - vec2(0.0, hop + if resp.hovered() { 1.5 } else { 0.0 }), s, only_left);
        if resp.clicked() {
            self.future.home = !home;
        }
        resp.on_hover_text(if home { "Back to the files" } else { "All places (Alt+Home)" });
    }

    // ------------------------------------------------------------------ the hand

    /// Where the main button of the capsule sends things: the folder on the other shore.
    fn across(&mut self) -> Option<Spot> {
        let water = |me: &mut Self, left: bool| {
            let tab = if left { me.future.left? } else { me.future.right };
            me.with_shore(left, |me| me.session.as_ref().filter(|s| !(s.bm.protocol.is_cloud() && s.cwd == "/")).map(|s| Spot::Water { tab, dir: s.cwd.clone() }))
        };
        match &self.future.hand {
            Hand::Empty => None,
            Hand::Land { .. } => water(self, false),
            Hand::Water { tab, .. } if Some(*tab) == self.future.left => water(self, false),
            Hand::Water { .. } if self.future.left.is_some() => water(self, true),
            Hand::Water { .. } => Some(Spot::Land(self.local.dir.clone())),
        }
    }

    /// Another folder is open on the shore where the things in the hand are from.
    fn beside(&mut self) -> Option<Spot> {
        match self.future.hand.clone() {
            Hand::Land { from, .. } if from != self.local.dir => Some(Spot::Land(self.local.dir.clone())),
            Hand::Water { tab, from, .. } => {
                let i = self.tab_index(tab)?;
                let dir = self.with_tab(i, |me| me.session.as_ref().filter(|s| s.search.is_none()).map(|s| s.cwd.clone()))?;
                (dir != from).then_some(Spot::Water { tab, dir })
            }
            _ => None,
        }
    }

    /// What happens when things are put there: (it's possible, "send 3").
    fn verb(&self, to: &Spot) -> (bool, String) {
        let n = self.future.hand.len();
        let shift = self.ctx.input(|i| i.modifiers.shift);
        let ctrl = self.ctx.input(|i| i.modifiers.command);
        match (&self.future.hand, to) {
            (Hand::Land { from, items }, Spot::Land(d)) => (from != d && !items.iter().any(|e| d.starts_with(&e.path)), format!("move {n}")),
            (Hand::Land { .. }, _) => (true, format!("send {n}")),
            (Hand::Water { .. }, Spot::Land(_)) => (true, format!("bring {n}")),
            (Hand::Water { tab, from, items }, Spot::Water { tab: t, dir }) if tab == t => {
                let inside = items.iter().any(|e| *dir == e.path || dir.starts_with(&format!("{}/", e.path)));
                (from != dir && !inside, format!("{} {n}", if ctrl { "copy" } else { "move" }))
            }
            (Hand::Water { .. }, Spot::Water { .. }) => (true, format!("{} {n}", if shift { "move" } else { "copy" })),
            _ => (false, String::new()),
        }
    }

    /// Put what's in the hand there.
    fn put(&mut self, to: Spot, acts: &mut Acts) {
        if !self.verb(&to).0 {
            return;
        }
        let (ctrl, shift) = self.ctx.input(|i| (i.modifiers.command, i.modifiers.shift));
        let hand = std::mem::take(&mut self.future.hand);
        let run = |me: &mut Self, tab: u64, a: Action| {
            if let Some(i) = me.tab_index(tab) {
                me.with_tab(i, |me| me.apply(a));
            }
        };
        match (hand, to) {
            (Hand::Land { items, .. }, Spot::Land(d)) => acts.push((None, Action::LocalMove(items.into_iter().map(|e| e.path).collect(), d))),
            (Hand::Land { items, .. }, Spot::Water { tab, dir }) => run(self, tab, Action::UploadFiles(items.into_iter().map(|e| e.path).collect(), dir)),
            (Hand::Land { items, .. }, Spot::Island { bookmark, dir }) => self.send_to_place(bookmark, dir, items.into_iter().map(|e| e.path).collect()),
            (Hand::Water { tab, items, .. }, Spot::Land(d)) => run(self, tab, Action::DownloadInto(items, d)),
            (Hand::Water { tab, items, .. }, Spot::Water { tab: t, dir }) if tab == t => run(self, tab, if ctrl { Action::CopyInto(items, dir) } else { Action::Move(items, dir, false) }),
            (Hand::Water { tab, items, .. }, Spot::Water { tab: t, dir }) => {
                let from = self.tab_index(tab).and_then(|i| self.with_tab(i, |me| me.session.as_ref().map(|s| (s.remote.clone(), s.bm.display_name()))));
                if let Some((remote, from)) = from {
                    run(self, t, Action::CopyFrom(Dragged { items: Arc::new(items), remote, from }, dir, shift));
                }
            }
            (h, _) => self.future.hand = h,
        }
    }

    /// Carrying things with the mouse.
    fn carry(&mut self, ui: &egui::Ui, f: &Frame, acts: &mut Acts) {
        let ctx = ui.ctx().clone();
        if !self.future.carrying {
            self.future.over = None;
            return;
        }
        let pos = ctx.pointer_latest_pos();
        let (up, esc) = ctx.input(|i| (i.pointer.primary_released() || !i.pointer.primary_down(), i.key_pressed(Key::Escape)));
        // What was put there last lies on top.
        let over = pos.and_then(|p| self.future.spots.iter().rposition(|(r, s, _)| r.contains(p) && self.verb(s).0));
        self.future.over = over;
        if esc || self.future.hand.len() == 0 {
            self.future.carrying = false;
            return;
        }
        if up {
            self.future.carrying = false;
            if let Some((_, s, _)) = over.map(|i| self.future.spots.remove(i)) {
                self.put(s, acts);
            }
            self.future.over = None;
            return;
        }
        let Some(p) = pos else { return };
        ctx.request_repaint();
        if !f.all.contains(p) {
            return; // the pointer says the rest
        }
        let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, Id::unique("carried")));
        let label = match over.map(|i| (&self.future.spots[i], self.verb(&self.future.spots[i].1).1)) {
            Some(((r, ..), _)) if r.width() < 400.0 && r.height() > 40.0 => String::new(), // the folder says it
            Some(((_, _, name), verb)) => format!("{} to {name}", verb[..1].to_uppercase() + &verb[1..]),
            None => "Esc lets go".into(),
        };
        let kinds = self.future.hand.kinds();
        let at = p + vec2(26.0, 34.0);
        if !label.is_empty() {
            look::stones(&painter, &f.pal, at, &kinds);
            let n = self.future.hand.len();
            if n > 1 {
                let c = at + vec2(26.0, -26.0);
                painter.circle_filled(c, 10.0, f.pal.capsule);
                painter.text(c, egui::Align2::CENTER_CENTER, n.to_string(), look::semi(12.5), f.pal.capsule_text);
            }
            let w = look::width(&painter, &label, look::semi(13.0));
            let r = Rect::from_min_size(at + vec2(-w / 2.0 - 12.0, 8.0), vec2(w + 24.0, 26.0));
            let r = r.translate(vec2((f.all.left() + 6.0 - r.left()).max(0.0) - (r.right() - f.all.right() + 6.0).max(0.0), 0.0));
            painter.rect_filled(r, 13.0, f.pal.capsule);
            look::text(&painter, r.left() + 12.0, r.top() + 17.5, &label, look::semi(13.0), f.pal.capsule_text, w + 4.0);
        }
    }

    /// What's being carried with the mouse: items on a server, or files that are here.
    pub(super) fn future_carried(&self) -> Option<(Option<SharedRemote>, Vec<RemoteEntry>, Vec<PathBuf>)> {
        if !self.future.carrying {
            return None;
        }
        match &self.future.hand {
            Hand::Empty => None,
            Hand::Land { items, .. } => Some((None, vec![], items.iter().map(|e| e.path.clone()).collect())),
            Hand::Water { tab, items, .. } => {
                let s = if *tab == self.front_id() { self.session.as_ref() } else { self.tabs.iter().find(|t| t.id == *tab)?.session.as_ref() };
                Some((Some(s?.remote.clone()), items.clone(), vec![]))
            }
        }
    }

    /// What's in the hand, and what can be done with it.
    fn capsule(&mut self, ui: &mut egui::Ui, f: &Frame, acts: &mut Acts) {
        let n = self.future.hand.len();
        let shown = ui.ctx().animate_bool_with_time(Id::unique("capsule"), n > 0 && !self.future.carrying, 0.14);
        if n == 0 || shown < 0.01 {
            return;
        }
        let on_land = matches!(self.future.hand, Hand::Land { .. });
        let left = on_land || matches!(&self.future.hand, Hand::Water { tab, .. } if Some(*tab) == self.future.left);
        let (across, beside) = (self.across().filter(|_| !self.future.home), self.beside().filter(|_| !self.future.home));
        let name = |s: &Spot| match s {
            Spot::Land(d) => spot_name(d),
            Spot::Water { dir, .. } => dir_name(dir),
            Spot::Island { dir, .. } => dir_name(dir),
        };
        let p = ui.painter().clone();
        let one = n == 1;
        let is_dir = match &self.future.hand {
            Hand::Land { items, .. } => items[0].is_dir,
            Hand::Water { items, .. } => items[0].is_dir,
            Hand::Empty => false,
        };
        let count = format!("{n} picked");
        let size = self.future.hand.size().map(short_size).unwrap_or_default();
        let main = across.as_ref().map(|s| format!("{} to {}", if matches!(s, Spot::Land(_)) { "Bring" } else { "Send" }, name(s)));
        let second = beside.as_ref().map(|_| "Move here".to_string());
        let w = |s: &str| look::width(&p, s, look::semi(14.0));
        let mut verbs: Vec<&str> = vec![];
        if one {
            verbs.push("Open");
            verbs.push("Rename");
        }
        verbs.push("Delete");
        let main_w = main.as_ref().map_or(0.0, |m| w(m).min(190.0) + 32.0);
        let second_w = second.as_ref().map_or(0.0, |m| w(m) + 32.0);
        let start = 22.0 + w(&count) + 9.0 + look::width(&p, &size, look::regular(14.0)) + 22.0;
        let (x0, x1) = if self.future.home { (f.all.left() + 20.0, f.all.right() - 20.0) } else if left { (f.all.left() + 20.0, f.coast.base + 44.0) } else { (f.coast.base + 58.0, f.all.right() - 20.0) };
        let (x0, x1) = if f.narrow { (f.all.left() + 14.0, f.all.right() - 14.0) } else { (x0, x1) };
        // As many verbs as fit; the rest is in the menu.
        let need = |v: &[&str]| start + v.iter().map(|s| w(s) + 24.0).sum::<f32>() + 36.0 + second_w + if second_w > 0.0 { 6.0 } else { 0.0 } + main_w + 10.0;
        let max = (x1 - x0).max(300.0);
        while !verbs.is_empty() && need(&verbs) > max {
            verbs.pop();
        }
        let wide = need(&verbs).min(max);
        let r = Rect::from_min_size(pos2(x0, f.strip - 62.0 + (1.0 - shown) * 12.0), vec2(wide, 48.0));
        // Clicks don't go through it.
        ui.interact(r, Id::unique("capsule"), Sense::click());
        look::shadow(&p, r, 24.0, f.pal.dark);
        p.rect_filled(r, 24.0, f.pal.capsule);
        let mut x = r.left() + 22.0;
        x += look::text(&p, x, r.top() + 29.0, &count, look::semi(15.0), f.pal.capsule_text, 200.0) + 9.0;
        look::text(&p, x, r.top() + 29.0, &size, look::regular(14.0), f.pal.capsule_muted, 100.0);
        let mut x = r.left() + start;
        let hand = self.future.hand.clone();
        let tab = if let Hand::Water { tab, .. } = &hand { Some(*tab) } else { None };
        for v in verbs {
            let vw = w(v);
            let b = Rect::from_min_size(pos2(x - 10.0, r.top() + 7.0), vec2(vw + 20.0, 34.0));
            let resp = ui.interact(b, Id::unique(("verb", v)), Sense::click());
            if resp.hovered() {
                p.rect_filled(b, 17.0, f.pal.capsule_text.gamma_multiply(0.14));
            }
            look::text(&p, x, r.top() + 29.0, v, look::semi(14.0), f.pal.capsule_text, vw + 4.0);
            if resp.clicked() {
                let a = match (&hand, v) {
                    (Hand::Land { items, .. }, "Open") => Some(if is_dir { Action::LocalGo(items[0].path.clone()) } else { Action::LocalOpen(items[0].path.clone()) }),
                    (Hand::Land { items, .. }, "Rename") => Some(Action::LocalRename(items[0].path.clone())),
                    (Hand::Land { items, .. }, _) => Some(Action::LocalDelete(items.iter().map(|e| e.path.clone()).collect())),
                    (Hand::Water { items, .. }, "Open") => Some(if is_dir { Action::Open(items[0].clone()) } else { Action::Edit(items[0].clone()) }),
                    (Hand::Water { items, .. }, "Rename") => Some(Action::Rename(items[0].clone())),
                    (Hand::Water { items, .. }, _) => Some(Action::Delete(items.clone())),
                    (Hand::Empty, _) => None,
                };
                if v != "Rename" {
                    self.future.hand = Hand::Empty;
                }
                acts.extend(a.map(|a| (tab, a)));
            }
            x += vw + 24.0;
        }
        // More.
        let c = pos2(x + 8.0, r.center().y);
        let more = ui.interact(Rect::from_center_size(c, vec2(32.0, 34.0)), Id::unique("capsule more"), Sense::click());
        if more.hovered() {
            p.circle_filled(c, 16.0, f.pal.capsule_text.gamma_multiply(0.14));
        }
        look::icon(&p, Sign::More, c, f.pal.capsule_text, f.pal.capsule);
        let mut chosen: Vec<Action> = Vec::new();
        egui::Popup::menu(&more).show(|ui| match &hand {
            Hand::Land { items, .. } => self.local_menu(ui, &mut chosen, &items.iter().map(|e| e.path.clone()).collect::<Vec<_>>()),
            Hand::Water { tab, items, .. } => {
                if let Some(i) = self.tab_index(*tab) {
                    self.with_tab(i, |me| me.entry_menu(ui, &mut chosen, items));
                }
            }
            Hand::Empty => {}
        });
        acts.extend(chosen.into_iter().map(|a| (tab, a)));
        let mut x = r.right() - 6.0;
        if let (Some(m), Some(to)) = (main, across) {
            x -= main_w;
            let b = Rect::from_min_size(pos2(x, r.top() + 6.0), vec2(main_w, 36.0));
            let resp = ui.interact(b, Id::unique("capsule send"), Sense::click());
            p.rect_filled(b, 18.0, if resp.hovered() { look::mix(f.pal.yolk, Color32::WHITE, 0.25) } else { f.pal.yolk });
            look::text(&p, x + 16.0, r.top() + 29.0, &m, look::semi(14.0), look::ON_YOLK, main_w - 30.0);
            if resp.on_hover_text(format!("Ctrl+Enter also {}", if matches!(to, Spot::Land(_)) { "brings it" } else { "sends it" })).clicked() {
                self.put(to, acts);
            }
        }
        if let (Some(m), Some(to)) = (second, beside) {
            x -= second_w + 6.0;
            let b = Rect::from_min_size(pos2(x, r.top() + 6.0), vec2(second_w, 36.0));
            let resp = ui.interact(b, Id::unique("capsule here"), Sense::click());
            p.rect_filled(b, 18.0, f.pal.capsule_text.gamma_multiply(if resp.hovered() { 0.26 } else { 0.16 }));
            look::text(&p, x + 16.0, r.top() + 29.0, &m, look::semi(14.0), f.pal.capsule_text, second_w);
            if resp.clicked() {
                self.put(to, acts);
            }
        }
    }

    // ------------------------------------------------------------------ the keyboard

    fn future_keys(&mut self, ctx: &egui::Context, acts: &mut Vec<Action>) {
        let paste = ctx.input(|i| self.keys.paste(i));
        if self.modal_open() {
            return;
        }
        const ALT: egui::Modifiers = egui::Modifiers::ALT;
        let (mut home, mut find) = (false, false);
        ctx.input(|i| {
            for (m, k, a) in [
                (CTRL, Key::N, Action::NewBrowser),
                (CTRL, Key::O, Action::OpenConnection),
                (CTRL_SHIFT, Key::B, Action::NewBookmark),
                (CTRL, Key::T, Action::ShowTransfers),
                (CTRL, Key::Comma, Action::Preferences),
            ] {
                if pressed(i, m, k) {
                    acts.push(a);
                }
            }
            if pressed(i, CTRL, Key::W) && self.session.is_some() {
                acts.push(Action::CloseTab(self.tab));
            }
            home = pressed(i, ALT, Key::Home);
            find = pressed(i, CTRL, Key::F);
        });
        if home {
            self.future.home = !self.future.home;
            return;
        }
        if find {
            let id = if self.future.home { "find place" } else { "future find" };
            ctx.memory_mut(|m| m.request_focus(Id::unique(id)));
            return;
        }
        if self.focus != Focus::Nowhere || ctx.egui_wants_keyboard_input() || egui::Popup::is_any_open(ctx) {
            return;
        }
        // Ctrl+1 to 9: the places.
        const DIGITS: [Key; 9] = [Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5, Key::Num6, Key::Num7, Key::Num8, Key::Num9];
        if let Some(k) = ctx.input(|i| DIGITS.iter().position(|d| pressed(i, CTRL, *d))) {
            return self.go_to_place(k);
        }
        if ctx.input(|i| pressed(i, CTRL, Key::Z)) {
            return self.put_back_last();
        }
        if self.future.home {
            return self.home_keys(ctx);
        }
        let left = self.future.on_left;
        let land = left && self.future.left.is_none();
        let typed: String = ctx.input(|i| i.events.iter().filter_map(|e| if let egui::Event::Text(t) = e { Some(t.as_str()) } else { None }).collect());
        let filter = if land { &mut self.local.filter } else { &mut self.filter };
        let finding = !filter.is_empty();
        let mut changed = false;
        if !typed.is_empty() && (finding || !typed.trim().is_empty()) {
            filter.push_str(&typed);
            changed = true;
        }
        let (back, esc) = ctx.input(|i| (key(i, Key::Backspace), key(i, Key::Escape)));
        if back && finding {
            filter.pop();
            changed = true;
        }
        if esc && finding {
            filter.clear();
            changed = true;
        }
        if changed {
            self.local.changed();
            self.future.cursor = None;
        }
        if std::mem::take(&mut self.future.tab_key) {
            self.future.by_keys = true;
            self.future.cursor = None;
            return self.use_shore(!left);
        }
        let searching = self.session.as_ref().is_some_and(|s| s.search.is_some());
        if esc && !finding {
            if !land && searching {
                acts.push(Action::CloseSearch);
            } else if self.future.home {
                self.future.home = false;
            } else {
                self.future.hand = Hand::Empty;
            }
        }
        let up = ctx.input(|i| pressed(i, ALT, Key::ArrowUp)) || back && !finding;
        if up {
            // Remember where we came from.
            acts.push(if land { Action::LocalUp } else { Action::Up });
        }
        ctx.input(|i| {
            if !land && pressed(i, ALT, Key::ArrowLeft) {
                acts.push(Action::Back);
            }
            if !land && pressed(i, ALT, Key::ArrowRight) {
                acts.push(Action::Forward);
            }
            if key(i, Key::F5) || pressed(i, CTRL, Key::R) {
                acts.push(if land { Action::LocalRefresh } else { Action::Refresh });
            }
            if pressed(i, CTRL_SHIFT, Key::N) {
                acts.push(if land { Action::LocalNewFolder } else { Action::NewFolder });
            }
            if pressed(i, CTRL, Key::G) && !land {
                acts.push(Action::GotoFolder);
            }
            if hidden_key(i) {
                acts.push(Action::ToggleHidden);
            }
        });
        if ctx.input(|i| pressed(i, CTRL, Key::Enter)) {
            if let Some(to) = self.across() {
                let mut mine = Vec::new();
                self.put(to, &mut mine);
                acts.extend(mine.into_iter().map(|a| a.1));
            }
            return;
        }
        self.hand_keys(ctx, acts, land, left, paste);
    }

    /// Keys about what's on the shore that's being used, and what's in the hand.
    fn hand_keys(&mut self, ctx: &egui::Context, acts: &mut Vec<Action>, land: bool, left: bool, paste: bool) {
        let Some(b) = self.future.built[!left as usize].clone() else { return };
        let laid = &b.laid;
        let tab = self.front_id();
        let at = self.future.cursor.as_ref().and_then(|k| laid.items.iter().position(|i| i.key == *k));
        let (dir, shift, page) = ctx.input(|i| {
            let mut d = None;
            for e in &i.events {
                if let egui::Event::Key { key: k, pressed: true, modifiers: m, .. } = e {
                    if m.alt || m.command {
                        continue;
                    }
                    d = match k {
                        Key::ArrowUp => Some(vec2(0.0, -1.0)),
                        Key::ArrowDown => Some(vec2(0.0, 1.0)),
                        Key::ArrowLeft if !laid.dense => Some(vec2(-1.0, 0.0)),
                        Key::ArrowRight if !laid.dense => Some(vec2(1.0, 0.0)),
                        _ => d,
                    };
                }
            }
            let page = if key(i, Key::PageDown) { 1 } else if key(i, Key::PageUp) { -1 } else if key(i, Key::End) { 2 } else if key(i, Key::Home) { -2 } else { 0 };
            (d, i.modifiers.shift, page)
        });
        let mut to = dir.and_then(|d| shore::step(laid, at, d));
        if page != 0 && !laid.items.is_empty() {
            let last = laid.items.len() - 1;
            to = Some(match page {
                2 => last,
                -2 => 0,
                n => (0..10).fold(at.unwrap_or(0), |i, _| shore::step(laid, Some(i), vec2(0.0, n as f32)).unwrap_or(i)),
            });
        }
        let pick = |me: &mut Self, keys: &HashSet<String>| {
            me.future.hand = if land {
                let items: Vec<LocalEntry> = me.local.entries(me.settings.show_hidden).iter().filter(|e| keys.contains(&*e.path.to_string_lossy())).cloned().collect();
                Hand::Land { from: me.local.dir.clone(), items }
            } else {
                let items: Vec<RemoteEntry> = me.visible_entries().iter().filter(|e| keys.contains(&e.path)).cloned().collect();
                Hand::Water { tab, from: me.session.as_ref().map(|s| s.cwd.clone()).unwrap_or_default(), items }
            };
        };
        if let Some(i) = to {
            let k = laid.items[i].key.clone();
            if shift {
                let from = self.future.anchor.as_ref().and_then(|a| laid.items.iter().position(|x| x.key == *a)).or(at).unwrap_or(i);
                self.future.anchor = Some(laid.items[from].key.clone());
                pick(self, &laid.items[from.min(i)..=from.max(i)].iter().filter(|i| !i.coming).map(|i| i.key.clone()).collect());
            } else {
                self.future.anchor = Some(k.clone());
                pick(self, &HashSet::from([k.clone()]));
            }
            self.future.cursor = Some(k.clone());
            self.future.by_keys = true;
            self.future.reveal = Some(k);
        }
        let hand = self.future.hand.clone();
        let mine = match &hand {
            Hand::Land { .. } => land,
            Hand::Water { tab: t, .. } => !land && *t == tab,
            Hand::Empty => false,
        };
        let (enter, all, del, f2, copy, cut, info, dense, edit) = ctx.input(|i| {
            (
                key(i, Key::Enter),
                pressed(i, CTRL, Key::A),
                delete_key(i),
                key(i, Key::F2),
                i.events.iter().any(|e| matches!(e, egui::Event::Copy)),
                i.events.iter().any(|e| matches!(e, egui::Event::Cut)),
                pressed(i, egui::Modifiers::ALT, Key::Enter) || pressed(i, CTRL, Key::I),
                pressed(i, CTRL, Key::D),
                pressed(i, CTRL, Key::E),
            )
        });
        if all {
            pick(self, &laid.items.iter().filter(|i| !i.coming).map(|i| i.key.clone()).collect());
        }
        if dense {
            let place = if land { format!("local {}", self.local.dir.display()) } else { self.session.as_ref().map(|s| format!("{} {}", keep::place_key(&s.bm), s.cwd)).unwrap_or_default() };
            self.future.dense.insert(place, !laid.dense);
        }
        if paste {
            acts.push(match &self.session {
                Some(s) if !land => Action::Paste(s.cwd.clone()),
                _ => Action::LocalPaste,
            });
        }
        let filtering = !land && !self.filter.trim().is_empty();
        if enter && filtering && !mine {
            acts.push(Action::Search);
            return;
        }
        if !mine {
            return;
        }
        match hand {
            Hand::Land { items, .. } => {
                let paths: Vec<PathBuf> = items.iter().map(|e| e.path.clone()).collect();
                if let ([one], true) = (&items[..], enter) {
                    acts.push(if one.is_dir { Action::LocalGo(one.path.clone()) } else { Action::LocalOpen(one.path.clone()) });
                    if one.is_dir {
                        self.future.hand = Hand::Empty;
                        self.local.filter.clear();
                    }
                }
                if let ([one], true) = (&paths[..], f2) {
                    acts.push(Action::LocalRename(one.clone()));
                }
                if copy {
                    acts.push(Action::LocalCopy(paths.clone()));
                }
                if del {
                    self.future.hand = Hand::Empty;
                    acts.push(Action::LocalDelete(paths));
                }
            }
            Hand::Water { items, .. } => {
                if let ([one], true) = (&items[..], enter || edit) {
                    acts.push(if one.is_dir { Action::Open(one.clone()) } else { Action::Edit(one.clone()) });
                    if one.is_dir {
                        self.future.hand = Hand::Empty;
                    }
                }
                if let ([one], true) = (&items[..], f2) {
                    acts.push(Action::Rename(one.clone()));
                }
                if info {
                    acts.push(Action::Info(items.clone()));
                }
                if cut {
                    acts.push(Action::Cut(items.clone()));
                }
                if copy {
                    acts.push(Action::Copy(items.clone()));
                }
                if del {
                    self.future.hand = Hand::Empty;
                    acts.push(Action::Delete(items));
                }
            }
            Hand::Empty => {}
        }
    }

    /// A folder was listed: note what's in it, and that we were there.
    pub(super) fn future_listed(&mut self) {
        let Some(s) = &self.session else { return };
        let key = keep::place_key(&s.bm);
        let (bm, cwd) = (s.bm.clone(), s.cwd.clone());
        let kinds = main_kinds(s.entries.iter().filter(|e| !e.is_dir).map(|e| e.name.as_str()));
        self.future.inside.entry(key).or_default().insert(cwd.clone(), kinds);
        let local = self.local.dir.clone();
        self.future.notes.visited(&bm, &cwd, &local);
    }

    pub(super) fn future_listed_here(&mut self) {
        if !self.settings.ocean() {
            return;
        }
        let dirs: Vec<PathBuf> = self.local.entries(true).iter().filter(|e| e.is_dir).take(300).map(|e| e.path.clone()).collect();
        let send = self.send();
        self.rt.spawn_blocking(move || {
            let look = |d: &PathBuf| -> Option<(String, Vec<Kind>)> {
                let names: Vec<String> = std::fs::read_dir(d).ok()?.flatten().take(80).filter(|e| e.file_type().is_ok_and(|t| t.is_file())).map(|e| e.file_name().to_string_lossy().into_owned()).collect();
                Some((d.to_string_lossy().into_owned(), main_kinds(names.iter().map(String::as_str))))
            };
            send(Event::Inside(dirs.iter().filter_map(look).collect()));
        });
    }

    pub(super) fn future_fresh(&mut self, v: Vec<LocalEntry>) {
        self.future.fresh = Some(Arc::new(v));
    }

    pub(super) fn future_inside(&mut self, m: HashMap<String, Vec<Kind>>) {
        self.future.inside.entry("local".into()).or_default().extend(m);
    }
}

use crate::transfers::Kind as Kind2;

/// The three kinds there are most of.
fn main_kinds<'a>(names: impl Iterator<Item = &'a str>) -> Vec<Kind> {
    let mut n: Vec<(Kind, usize)> = Vec::new();
    for k in names.filter(|n| !n.starts_with('.')).map(Kind::of) {
        match n.iter_mut().find(|x| x.0 == k) {
            Some(x) => x.1 += 1,
            None => n.push((k, 1)),
        }
    }
    n.sort_by_key(|x| std::cmp::Reverse(x.1));
    let total: usize = n.iter().map(|x| x.1).sum();
    let mut out: Vec<Kind> = n.iter().map(|x| x.0).take(3).collect();
    // As many stones as files, up to three.
    while out.len() < total.min(3) {
        out.push(n[0].0);
    }
    out
}
