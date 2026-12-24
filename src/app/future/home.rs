//! The home screen: every place is an island in the sea.

use super::keep::place_key;
use super::shore::ago;
use super::*;

/// A server to go to.
struct Place {
    bm: Bookmark,
    /// It's only known because it was used, not because the user kept it.
    passing: bool,
    last: i64,
    dirs: Vec<String>,
    tint: usize,
    /// Its tab, if it's open.
    tab: Option<u64>,
    going: bool,
    /// How far what's going there or coming from there is, and how long it takes.
    busy: Option<(f32, Option<u64>)>,
}

const GAP: f32 = 34.0;

impl CyberTuxApp {
    /// All places, the one used last first.
    fn places_known(&mut self) -> Vec<Place> {
        let mut seen: HashSet<String> = HashSet::new();
        let kept: Vec<(Bookmark, bool)> = self.bookmarks.iter().cloned().map(|b| (b, false)).chain(self.history.iter().cloned().map(|b| (b, true))).collect();
        let mut out: Vec<Place> = Vec::new();
        for (bm, passing) in kept {
            let key = place_key(&bm);
            // Several bookmarks of one server stay apart; what's from the history doesn't repeat them.
            if passing && !seen.insert(key.clone()) {
                continue;
            }
            seen.insert(key);
            let tint = self.future.notes.tint(&bm);
            let n = self.future.notes.get(&bm).cloned().unwrap_or_default();
            let mut dirs = n.dirs.clone();
            if dirs.is_empty() && !bm.path.trim().is_empty() {
                dirs.push(norm_path(&bm.path));
            }
            out.push(Place { bm, passing, last: n.last, dirs, tint, tab: None, going: false, busy: None });
        }
        for i in 0..self.tabs.len() {
            let id = self.tabs[i].id;
            let (key, remote, going) = self.with_tab(i, |me| (me.session.as_ref().map(|s| place_key(&s.bm)), me.session.as_ref().map(|s| s.remote.clone()), me.connecting.clone()));
            let busy = remote.and_then(|r| {
                let ts: Vec<_> = self.queue.items.iter().filter(|t| t.is_active() && Arc::ptr_eq(&t.remote, &r)).collect();
                let (done, total) = ts.iter().map(|t| t.bytes()).fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1));
                (!ts.is_empty()).then(|| (done as f32 / total.max(1) as f32, ts.iter().filter_map(|t| t.time_left()).max()))
            });
            for p in &mut out {
                if key.as_ref().is_some_and(|k| *k == place_key(&p.bm)) {
                    p.tab = Some(id);
                    p.busy = busy;
                } else if going.as_ref().is_some_and(|g| *g == p.bm.display_name()) {
                    p.going = true;
                }
            }
        }
        out.sort_by_key(|p| std::cmp::Reverse(p.last));
        out
    }

    /// Go to a place: where it was left, or into this folder.
    fn dock(&mut self, bm: &Bookmark, dir: Option<String>, tab: Option<u64>) {
        self.use_shore(false);
        self.future.hand = match std::mem::take(&mut self.future.hand) {
            h @ Hand::Land { .. } => h,
            _ => Hand::Empty,
        };
        if let Some((id, i)) = tab.and_then(|t| Some((t, self.tab_index(t)?))) {
            if self.future.left == Some(id) {
                self.future.left = None;
            }
            self.future.right = id;
            self.show_tab(i);
            self.future.home = false;
            if let Some(d) = dir.filter(|d| self.session.as_ref().is_some_and(|s| s.cwd != *d)) {
                self.go(d);
            }
            return;
        }
        let note = self.future.notes.get(bm).cloned().unwrap_or_default();
        // The folder here that belongs to it comes back too.
        if dir.is_none() && note.last > 0 && note.local.is_dir() && note.local != self.local.dir {
            self.local_go(note.local.clone());
        }
        let path = dir.or_else(|| note.dirs.first().cloned()).unwrap_or_else(|| bm.path.clone());
        self.connect_to(Bookmark { path, ..bm.clone() }, None);
    }

    pub(super) fn go_to_place(&mut self, k: usize) {
        let all = self.places_known();
        if let Some(p) = all.get(k) {
            self.dock(&p.bm.clone(), None, p.tab);
        }
    }

    pub(super) fn home_keys(&mut self, ctx: &egui::Context) {
        let typed: String = ctx.input(|i| i.events.iter().filter_map(|e| if let egui::Event::Text(t) = e { Some(t.as_str()) } else { None }).collect());
        let (enter, back, esc) = ctx.input(|i| (key(i, Key::Enter), key(i, Key::Backspace), key(i, Key::Escape)));
        if self.future.add.open {
            return;
        }
        if !typed.trim().is_empty() || !self.future.find_place.is_empty() {
            self.future.find_place.push_str(&typed);
        }
        if back {
            self.future.find_place.pop();
        }
        if esc {
            if self.future.find_place.is_empty() {
                self.future.home = self.session.is_none();
                self.future.hand = Hand::Empty;
            }
            self.future.find_place.clear();
        }
        if enter && !self.future.find_place.is_empty() {
            self.first_match();
        }
    }

    fn first_match(&mut self) {
        let q = std::mem::take(&mut self.future.find_place);
        let all = self.places_known();
        if let Some(p) = all.iter().find(|p| fits(&p.bm, &q)) {
            self.dock(&p.bm.clone(), None, p.tab);
        } else if let Some(f) = add::read_text(&q) {
            self.add_place(&f);
        }
    }

    /// Files dropped on an island: they go there as soon as it's connected.
    pub(super) fn send_to_place(&mut self, id: Uuid, dir: String, files: Vec<PathBuf>) {
        let Some(p) = self.places_known().into_iter().find(|p| p.bm.id == id) else { return };
        match p.tab.and_then(|t| self.tab_index(t)) {
            Some(i) => self.with_tab(i, |me| me.apply(Action::UploadFiles(files, dir))),
            None => self.send_later(p.bm, dir, files),
        }
    }

    /// The newest files in the folders where new files usually are.
    pub(super) fn look_for_fresh(&mut self) {
        if self.future.fresh_at.is_some_and(|t| t.elapsed() < Duration::from_secs(20)) {
            return;
        }
        self.future.fresh_at = Some(Instant::now());
        let send = self.send();
        let hidden = self.settings.show_hidden;
        let last = self.local.dir.clone();
        std::thread::spawn(move || {
            let mut dirs = vec![last];
            if let Some(u) = directories::UserDirs::new() {
                dirs.extend([u.download_dir(), u.desktop_dir(), u.document_dir()].into_iter().flatten().map(Path::to_path_buf));
            }
            let mut seen = HashSet::new();
            dirs.retain(|d| seen.insert(d.clone()));
            let mut all: Vec<LocalEntry> = dirs.iter().filter_map(|d| local_pane::read_folder(d).ok()).flat_map(|r| r.0).filter(|e| !e.is_dir && (hidden || !e.hidden)).collect();
            all.sort_by_key(|e| std::cmp::Reverse(e.modified));
            all.truncate(12);
            send(Event::Fresh(all));
        });
    }

    pub(super) fn home_ui(&mut self, ui: &mut egui::Ui, f: &Frame, acts: &mut Acts, spots: &mut Vec<(Rect, Spot, String)>) {
        self.look_for_fresh();
        if self.local.places.is_none() {
            self.find_places();
        }
        if f.coast.base - f.all.left() > 200.0 {
            self.home_land(ui, f, acts);
        }
        self.home_water(ui, f, acts, spots);
    }

    fn home_land(&mut self, ui: &mut egui::Ui, f: &Frame, acts: &mut Acts) {
        let p = ui.painter().clone();
        let (x, top) = (f.all.left() + 28.0, f.all.top());
        let w = f.coast.base - x - 34.0;
        look::text(&p, x - 1.0, top + 62.0, "This computer", look::semi(29.0), f.pal.ink, w);
        let mut y = top + 106.0;
        let bottom = f.strip - 60.0;
        let now = chrono::Local::now().timestamp();
        let fresh = self.future.fresh.clone().unwrap_or_default();
        let room = ((bottom - y - 180.0) / 46.0).clamp(0.0, 5.0) as usize;
        let hand = self.future.hand.keys();
        if !fresh.is_empty() && room > 0 {
            look::text(&p, x, y, "Fresh here", look::semi(13.0), f.pal.muted, w);
            y += 10.0;
            for e in fresh.iter().take(room) {
                let r = Rect::from_min_size(pos2(x - 14.0, y), vec2(w + 14.0, 44.0));
                let k = e.path.to_string_lossy().into_owned();
                let held = hand.contains(&k);
                let resp = ui.interact(r, Id::unique(("fresh", &k)), Sense::click_and_drag());
                let d = format!("{}, {}", short_size(e.size), e.modified.map(|m| ago(m, now)).unwrap_or_default());
                let name_w = look::width(&p, &e.name, look::medium(15.0)).max(look::width(&p, &d, look::regular(12.5)));
                let hug = Rect::from_min_size(r.min, vec2((name_w + 80.0).clamp(150.0, r.width()), 44.0));
                if held {
                    p.rect(hug, 17.0, f.pal.yolk, Stroke::new(if f.pal.dark { 0.0 } else { 1.4 }, f.pal.yolk_rim), egui::StrokeKind::Inside);
                } else if resp.hovered() {
                    p.rect_filled(hug, 17.0, f.pal.quiet(false));
                }
                let (ink, muted) = if held { (look::ON_YOLK, look::ON_YOLK) } else { (f.pal.ink, f.pal.muted) };
                look::pebble(&p, &f.pal, Kind::of(&e.name), pos2(x + 16.0, r.center().y), look::diameter(Some(e.size)), if held { look::State::InHand } else { look::State::Lying }, f.pal.land);
                look::text(&p, x + 46.0, r.center().y - 3.0, &e.name, look::medium(15.0), ink, w - 50.0);
                look::text(&p, x + 46.0, r.center().y + 14.0, &d, look::regular(12.5), muted, w - 50.0);
                let pick = |me: &mut Self, add: bool| {
                    let mut items = match std::mem::take(&mut me.future.hand) {
                        Hand::Land { items, .. } if add => items,
                        _ => vec![],
                    };
                    if items.iter().any(|i| i.path == e.path) {
                        items.retain(|i| i.path != e.path);
                    } else {
                        items.push(e.clone());
                    }
                    // They can be from several folders.
                    me.future.hand = if items.is_empty() { Hand::Empty } else { Hand::Land { from: PathBuf::new(), items } };
                };
                if resp.double_clicked() {
                    acts.push((None, Action::LocalOpen(e.path.clone())));
                } else if resp.clicked() {
                    pick(self, ui.input(|i| i.modifiers.command));
                }
                if resp.drag_started_by(egui::PointerButton::Primary) {
                    if !held {
                        pick(self, false);
                    }
                    self.future.carrying = true;
                }
                y += 46.0;
            }
            y += 30.0;
        }
        let folders = self.local.places.clone().unwrap_or_default();
        if !folders.is_empty() {
            look::text(&p, x, y, "Folders", look::semi(13.0), f.pal.muted, w);
            y += 10.0;
            let n = ((w / 150.0) as usize).max(1);
            let rows = (((bottom - y) / 54.0).max(1.0)) as usize;
            for (k, (name, path)) in folders.iter().take(n * rows).enumerate() {
                let r = Rect::from_min_size(pos2(x - 8.0 + (k % n) as f32 * w / n as f32, y + (k / n) as f32 * 54.0), vec2(w / n as f32 - 4.0, 52.0));
                let resp = ui.interact(r, Id::unique(("home folder", path)), Sense::click());
                if resp.hovered() {
                    p.rect_filled(r, 17.0, f.pal.quiet(false));
                }
                let kinds = self.future.inside.get("local").and_then(|m| m.get(&*path.to_string_lossy())).cloned().unwrap_or_default();
                look::pocket(&p, &f.pal, pos2(r.left() + 27.0, r.center().y), 0.95, f.pal.land_tint(), &kinds, false);
                look::text(&p, r.left() + 55.0, r.center().y + 5.0, name, look::semi(15.0), f.pal.ink, r.width() - 60.0);
                if resp.clicked() {
                    self.future.home = false;
                    self.use_shore(true);
                    acts.push((None, Action::LocalGo(path.clone())));
                }
            }
            y += folders.len().min(n * rows).div_ceil(n) as f32 * 54.0 + 10.0;
        }
        if y < f.strip - 48.0 && self.button(ui, f, pos2(x, y), "Look around", false).clicked() {
            self.future.home = false;
            self.use_shore(true);
        }
    }

    fn home_water(&mut self, ui: &mut egui::Ui, f: &Frame, acts: &mut Acts, spots: &mut Vec<(Rect, Spot, String)>) {
        let top = f.all.top();
        let more = self.round(ui, f, pos2(f.all.right() - 42.0, top + 38.0), Sign::Lines, f.pal.land, "Menu");
        self.main_menu(&more, acts);
        self.find_place_pill(ui, f, top + 20.0);
        let all = self.places_known();
        let q = self.future.find_place.trim().to_string();
        let shown: Vec<usize> = (0..all.len()).filter(|i| fits(&all[*i].bm, &q)).collect();
        let (x0, x1) = (f.coast.base + if f.narrow { 54.0 } else { 74.0 }, f.all.right() - 26.0);
        let bottom = f.strip - 16.0;
        let first = all.is_empty();
        if first {
            // Nothing is known yet: only what to do.
            look::text(ui.painter(), x0, top + 128.0, "Where do your files need to go?", look::semi(29.0), f.pal.ink, x1 - x0);
            look::text(ui.painter(), x0, top + 158.0, "Paste the address of the server, or the whole e-mail you were given.", look::regular(15.0), f.pal.muted, x1 - x0);
        }
        // Sizes in the order they're placed; None is the island that isn't there yet.
        let big = (f.all.width() >= 1000.0 && f.all.height() >= 640.0 && q.is_empty()) as usize * 2;
        let mut order: Vec<Option<usize>> = shown.iter().copied().map(Some).collect();
        if q.is_empty() {
            order.insert(order.len().min(2), None);
        }
        let (mut x, mut y, mut row) = (x0, top + if first { 190.0 } else { 96.0 }, 0.0f32);
        let mut rest: Vec<usize> = Vec::new();
        let mut add = false;
        for (n, o) in order.iter().enumerate() {
            let size = match o {
                None if first => vec2((x1 - x0).min(440.0), 150.0),
                None => vec2(if big > 0 { 176.0 } else { 200.0 }, if big > 0 { 168.0 } else { 122.0 }),
                Some(_) if n < big => vec2(272.0, 172.0),
                Some(_) => vec2(232.0, 122.0),
            };
            let size = vec2(size.x.min(x1 - x0), size.y);
            if x + size.x > x1 + 1.0 && x > x0 {
                x = x0;
                y += row + GAP;
                row = 0.0;
            }
            // Below there has to be room for those that don't fit.
            let room = if order.len() > n + 1 { 88.0 } else { 0.0 };
            if y + size.y > bottom - room && y > top + 200.0 {
                rest.extend(order[n..].iter().flatten());
                add = order[n..].contains(&None);
                break;
            }
            let r = Rect::from_min_size(pos2(x, y + if n % 2 == 1 { 5.0 } else { 0.0 }), size);
            match o {
                None => self.empty_island(ui, f, r),
                Some(i) => {
                    let number = shown.iter().position(|s| s == i).filter(|_| q.is_empty());
                    self.island(ui, f, r, &all[*i], *i, number, acts, spots);
                }
            }
            row = row.max(size.y + 5.0);
            x += size.x + GAP;
        }
        if !q.is_empty() && shown.is_empty() {
            let text = if add::read_text(&q).is_some() { "Enter adds this place." } else { "No place is called that." };
            look::text(ui.painter(), x0, top + 120.0, text, look::regular(15.0), f.pal.muted, x1 - x0);
        }
        if !rest.is_empty() || add {
            self.small_islands(ui, f, &all, &rest, (x0, x1, y + row + GAP), add, acts);
        }
    }

    fn find_place_pill(&mut self, ui: &mut egui::Ui, f: &Frame, y: f32) {
        let w = (f.all.right() - 72.0 - f.coast.base - 60.0).min(240.0);
        let r = Rect::from_min_size(pos2(f.all.right() - 72.0 - w, y), vec2(w, 36.0));
        let id = Id::unique("find place");
        ui.painter().rect_filled(r, 18.0, f.pal.quiet(ui.ctx().memory(|m| m.has_focus(id))));
        look::icon(ui.painter(), Sign::Find, r.min + vec2(20.0, 18.0), f.pal.ink, f.pal.land);
        let inner = Rect::from_min_max(r.min + vec2(38.0, 9.5), r.max - vec2(10.0, 4.0));
        let hint = RichText::new("Find a place").color(f.pal.ink.gamma_multiply(0.8));
        let resp = ui.put(inner, TextEdit::singleline(&mut self.future.find_place).id(id).frame(egui::Frame::NONE).hint_text(hint).font(look::semi(14.0)).text_color(f.pal.ink).desired_width(inner.width()).margin(egui::Margin::ZERO));
        if resp.lost_focus() && ui.input(|i| key(i, Key::Enter)) {
            self.first_match();
        }
        if resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Escape)) {
            self.future.find_place.clear();
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn island(&mut self, ui: &mut egui::Ui, f: &Frame, r: Rect, place: &Place, shape: usize, number: Option<usize>, acts: &mut Acts, spots: &mut Vec<(Rect, Spot, String)>) {
        let pal = &f.pal;
        let tint = pal.tint(place.tint);
        let resp = ui.interact(r, Id::unique(("island", place.bm.id)), Sense::click());
        let grow = ui.ctx().animate_bool_with_time(Id::unique(("grow", place.bm.id)), resp.hovered(), 0.12) * 3.0;
        let p = ui.painter().clone();
        for (by, a) in [(16.0, 0.22), (8.0, 0.45)] {
            p.add(egui::epaint::PathShape::closed_line(look::island(r, shape, by + grow * 1.6), Stroke::new(1.6, pal.depth.gamma_multiply(a))));
        }
        // The first colour is that of the sea.
        let fill = if place.tint == 0 { look::rgb(if pal.dark { 0x124F56 } else { 0xD6EEE9 }) } else { tint.water };
        let edge = look::island(r, shape, grow);
        p.add(egui::epaint::PathShape::convex_polygon(edge.clone(), fill, Stroke::new(3.0, pal.coast)));
        if let Some((part, _)) = place.busy {
            // What's going there fills its edge.
            let line = look::along(&edge, 3.0);
            let from = line.iter().enumerate().min_by(|a, b| (a.1.y + (a.1.x - r.center().x).abs()).total_cmp(&(b.1.y + (b.1.x - r.center().x).abs()))).map_or(0, |a| a.0);
            let n = ((line.len() as f32 * part.clamp(0.02, 1.0)) as usize).max(2);
            let pts: Vec<Pos2> = (0..n).map(|k| line[(from + k) % line.len()]).collect();
            if !pal.dark {
                p.add(egui::epaint::PathShape::line(pts.clone(), Stroke::new(8.0, pal.yolk_rim)));
            }
            p.add(egui::epaint::PathShape::line(pts.clone(), Stroke::new(5.4, pal.yolk)));
            p.circle(pts[pts.len() - 1], 8.0, pal.yolk, Stroke::new(if pal.dark { 0.0 } else { 1.4 }, pal.yolk_rim));
            ui.ctx().request_repaint_after(Duration::from_millis(100));
        }
        let large = r.height() > 150.0;
        let ny = if large { 40.0 } else { 36.0 };
        look::text(&p, r.left() + 28.0, r.top() + ny, &place.bm.display_name(), look::semi(if large { 20.0 } else { 17.0 }), pal.ink, r.width() - 72.0);
        if let Some(n) = number.filter(|n| *n < 9) {
            let t = (n + 1).to_string();
            let w = look::width(&p, &t, look::medium(13.0));
            look::text(&p, r.right() - 28.0 - w, r.top() + ny, &t, look::medium(13.0), pal.muted, 20.0);
        }
        let line = match (place.busy, place.going, place.tab, place.last) {
            (Some((part, left)), ..) => (format!("{:.0}% there{}", part * 100.0, left.map(|l| format!(", {} left", strip::in_words(l))).unwrap_or_default()), true),
            (_, true, ..) => ("Going there…".into(), true),
            (_, _, Some(_), _) => ("Open".into(), false),
            (.., 0) => (place.bm.subtitle(), false),
            (.., t) => {
                let a = ago(t, chrono::Local::now().timestamp());
                (a[..1].to_uppercase() + &a[1..], false)
            }
        };
        look::text(&p, r.left() + 28.0, r.top() + ny + 20.0, &line.0, if line.1 { look::medium(12.5) } else { look::regular(12.5) }, if line.1 { pal.ink } else { pal.muted }, r.width() - 52.0);
        // The folders used last. Clicking one goes right there, dropping files sends them.
        let key = place_key(&place.bm);
        let mut to = None;
        for (k, d) in place.dirs.iter().take(if large { 2 } else { 1 }).enumerate() {
            let b = Rect::from_min_size(pos2(r.left() + 20.0, r.top() + ny + 28.0 + k as f32 * 37.0), vec2(r.width() - 44.0, 35.0));
            let fr = ui.interact(b, Id::unique(("island folder", place.bm.id, k)), Sense::click());
            let label = if d == "/" { "Top folder".to_string() } else { file_name(d) };
            let spot = Spot::Island { bookmark: place.bm.id, dir: d.clone() };
            let hot = self.future.carrying && self.future.over.and_then(|i| self.future.spots.get(i)).is_some_and(|s| s.1 == spot);
            let ink = if hot { look::ON_YOLK } else { pal.ink };
            if hot {
                p.rect(b, 15.0, pal.yolk, Stroke::new(if pal.dark { 0.0 } else { 1.4 }, pal.yolk_rim), egui::StrokeKind::Inside);
            } else if fr.hovered() {
                p.rect_filled(b, 15.0, pal.quiet(false));
            }
            let kinds = self.future.inside.get(&key).and_then(|m| m.get(d)).cloned().unwrap_or_default();
            look::pocket(&p, pal, pos2(b.left() + 23.0, b.center().y), 0.78, tint, &kinds, false);
            look::text(&p, b.left() + 48.0, b.center().y + 5.0, &label, look::medium(14.5), ink, b.width() - 54.0);
            spots.push((b, spot, format!("{label} at {}", place.bm.display_name())));
            if fr.on_hover_text(d.as_str()).clicked() {
                to = Some(d.clone());
            }
        }
        if place.dirs.is_empty() {
            spots.push((r, Spot::Island { bookmark: place.bm.id, dir: norm_path(&place.bm.path) }, place.bm.display_name()));
        }
        if to.is_some() || resp.clicked() {
            return self.dock(&place.bm.clone(), to, place.tab);
        }
        self.island_menu(&resp, place, acts);
        resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(place.bm.url());
    }

    fn island_menu(&mut self, resp: &egui::Response, place: &Place, acts: &mut Acts) {
        let id = place.bm.id;
        resp.context_menu(|ui| {
            if ui.button("Go there").clicked() {
                self.dock(&place.bm.clone(), None, place.tab);
            }
            if place.passing {
                if ui.button("Keep this place…").clicked() {
                    let password = self.session_secrets.get(&id).cloned().unwrap_or_default();
                    self.bm_editor = Some(BookmarkEditor::new(Bookmark { id: Uuid::new_v4(), ..place.bm.clone() }, password, true));
                }
                if ui.button("Forget it").clicked() {
                    self.history.retain(|h| place_key(h) != place_key(&place.bm));
                    self.forget_secrets([id].into_iter());
                    let _ = store::save_history(&self.history);
                }
                return;
            }
            if ui.button("Change…").clicked() {
                acts.push((None, Action::EditBookmark(id)));
            }
            if ui.button("Make a copy").clicked() {
                acts.push((None, Action::DuplicateBookmark(id)));
            }
            self.folder_menu(ui, id);
            if ui.button("Remove…").clicked() {
                acts.push((None, Action::DeleteBookmark(id)));
            }
        });
    }

    /// The island that isn't on the map yet.
    fn empty_island(&mut self, ui: &mut egui::Ui, f: &Frame, r: Rect) {
        let pal = &f.pal;
        let resp = ui.interact(r, Id::unique("empty island"), Sense::click());
        let p = ui.painter().clone();
        let o = look::island(r, 2, 0.0);
        p.add(egui::epaint::PathShape::convex_polygon(o.clone(), pal.coast.gamma_multiply(if resp.hovered() || self.future.add.open { 0.30 } else { 0.14 }), Stroke::NONE));
        look::dots(&p, look::along(&o, 8.0).into_iter(), 1.3, if pal.dark { pal.depth } else { pal.ink.gamma_multiply(0.6) });
        if resp.hovered() {
            self.look_at_clipboard();
        }
        let (x, w) = (r.left() + 24.0, r.width() - 44.0);
        look::icon(&p, Sign::Plus, pos2(x + 6.0, r.top() + 36.0), pal.ink, pal.land);
        look::text(&p, x + 20.0, r.top() + 42.0, "Add a place", look::semi(17.0), pal.ink, w - 18.0);
        let copied = self.future.add.copied.as_ref().and_then(|c| c.1.clone()).filter(|_| !self.future.add.open && r.width() > 150.0);
        if let Some(found) = copied {
            let y = if r.height() > 140.0 {
                look::text(&p, x, r.top() + 66.0, "You copied", look::regular(12.5), pal.muted, w);
                83.0
            } else {
                64.0
            };
            // Never the password.
            let shown = found.address.rsplit('@').next().unwrap_or_default().trim_start_matches("sftp://").trim_start_matches("ftp://").to_string();
            look::text(&p, x, r.top() + y, &shown, look::medium(13.5), pal.ink, w);
            if self.button(ui, f, pos2(x, r.top() + y + 9.0), "Add that", false).clicked() {
                self.add_place(&found);
            }
            return;
        }
        let id = Id::unique("add place");
        let b = Rect::from_min_size(pos2(x - 4.0, r.top() + 58.0), vec2(w + 6.0, 34.0));
        ui.painter().rect_filled(b, 17.0, pal.quiet(true));
        // What's pasted can have many lines, which a field for one line would lose.
        let pasted = if ui.ctx().memory(|m| m.has_focus(id)) {
            ui.input(|i| i.events.iter().find_map(|e| if let egui::Event::Paste(t) = e { t.trim().contains('\n').then(|| t.clone()) } else { None }))
        } else {
            None
        };
        let hint = RichText::new("Paste an address").color(pal.muted);
        let inner = Rect::from_min_max(b.min + vec2(13.0, 8.5), b.max - vec2(8.0, 2.0));
        let field = ui.put(inner, TextEdit::singleline(&mut self.future.add.text).id(id).frame(egui::Frame::NONE).hint_text(hint).font(look::medium(14.0)).text_color(pal.ink).desired_width(inner.width()).margin(egui::Margin::ZERO));
        self.future.add.open = field.has_focus();
        if resp.clicked() {
            field.request_focus();
        }
        if let Some(t) = pasted {
            match add::read_text(&t) {
                Some(f) => self.add_place(&f),
                None => self.error = Some(("There's no address of a server in that text.".into(), false)),
            }
            self.future.add.text.clear();
        }
        if field.lost_focus() && ui.input(|i| key(i, Key::Enter)) {
            let t = self.future.add.text.trim().to_string();
            if t.is_empty() {
                self.apply(Action::OpenConnection);
            } else {
                let found = add::read_text(&t).unwrap_or(add::Found { address: t, ..Default::default() });
                self.add_place(&found);
            }
        }
        if r.height() > 140.0 && self.button(ui, f, pos2(x - 4.0, r.top() + 104.0), if w > 170.0 { "Fill in a form instead" } else { "Or a form" }, false).clicked() {
            self.apply(Action::OpenConnection);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn small_islands(&mut self, ui: &mut egui::Ui, f: &Frame, all: &[Place], rest: &[usize], (x0, x1, y): (f32, f32, f32), add: bool, acts: &mut Acts) {
        let y = y.min(f.strip - 58.0);
        let p = ui.painter().clone();
        if !rest.is_empty() && !add {
            look::text(&p, x0, y - 6.0, "Not visited lately", look::semi(13.0), f.pal.muted, 200.0);
        }
        let mut x = x0;
        if add {
            let b = self.button(ui, f, pos2(x, y + 4.0), "Add a place", false);
            if b.clicked() {
                acts.push((None, Action::OpenConnection));
            }
            x = b.rect.right() + 12.0;
        }
        for (n, i) in rest.iter().enumerate() {
            let place = &all[*i];
            let name = place.bm.display_name();
            let w = look::width(&p, &name, look::medium(14.0)).min(180.0) + 48.0;
            let left = rest.len() - n;
            if x + w > x1 - if left > 1 { 84.0 } else { 0.0 } {
                let b = self.button(ui, f, pos2(x, y + 4.0), &format!("{left} more"), false);
                egui::Popup::menu(&b).show(|ui| {
                    egui::ScrollArea::vertical().max_height((f.all.height() - 160.0).max(150.0)).show(ui, |ui| {
                        for i in &rest[n..] {
                            if ui.button(all[*i].bm.display_name()).clicked() {
                                self.dock(&all[*i].bm.clone(), None, all[*i].tab);
                                ui.close();
                            }
                        }
                    });
                });
                break;
            }
            let r = Rect::from_min_size(pos2(x, y + 2.0), vec2(w, 38.0));
            let resp = ui.interact(r, Id::unique(("small island", place.bm.id)), Sense::click());
            let t = f.pal.tint(place.tint);
            let fill = if place.tint == 0 { look::rgb(if f.pal.dark { 0x124F56 } else { 0xD6EEE9 }) } else { t.water };
            p.add(egui::epaint::PathShape::convex_polygon(look::island(r, *i, if resp.hovered() { 2.0 } else { 0.0 }), fill, Stroke::new(2.0, f.pal.coast)));
            p.circle_filled(pos2(r.left() + 19.0, r.center().y), 4.5, t.mark);
            look::text(&p, r.left() + 30.0, r.center().y + 5.0, &name, look::medium(14.0), f.pal.ink, 180.0);
            if resp.clicked() {
                self.dock(&place.bm.clone(), None, place.tab);
            }
            self.island_menu(&resp, place, acts);
            x += w + 12.0;
        }
    }
}

fn fits(b: &Bookmark, q: &str) -> bool {
    let q = q.trim();
    q.is_empty() || [b.display_name(), b.host.clone(), b.username.clone(), b.folder.clone()].iter().any(|s| sync::name_matches(q, s))
}
