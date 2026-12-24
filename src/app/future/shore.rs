//! What lies on a shore: the files and folders of one place, as pebbles and pockets or as
//! tight lines, and how they react to the mouse.

use super::look::{self, Kind, Pal, State, Tint};
use super::*;
use egui::{pos2, vec2, Pos2, Rect};

/// A file or folder, wherever it is.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub name: String,
    /// The whole path.
    pub key: String,
    pub is_dir: bool,
    pub size: Option<u64>,
    pub modified: Option<i64>,
    pub kind: Kind,
    /// It isn't there yet: it's on its way.
    pub coming: bool,
}

/// Where everything lies.
pub struct Laid {
    pub items: Vec<Item>,
    /// One for each item, in the order they're read.
    pub cells: Vec<Rect>,
    pub labels: Vec<(Pos2, &'static str)>,
    pub height: f32,
    pub dense: bool,
}

const DAY: i64 = 86_400;

/// How long ago, in words.
pub fn ago(t: i64, now: i64) -> String {
    use chrono::{Datelike, Local, TimeZone};
    let (Some(then), Some(today)) = (Local.timestamp_opt(t, 0).single(), Local.timestamp_opt(now, 0).single()) else { return String::new() };
    let secs = now - t;
    let days = (today.date_naive() - then.date_naive()).num_days();
    match secs {
        ..-120 => then.format("%-d %B %Y").to_string(),
        ..60 => "just now".into(),
        ..3600 => format!("{} ago", plural((secs / 60) as usize, "minute")),
        _ if days <= 0 => format!("{} ago", plural((secs / 3600) as usize, "hour")),
        _ if days == 1 => "yesterday".into(),
        _ if days < 7 => then.format("%A").to_string(),
        _ if then.year() == today.year() => then.format("%-d %B").to_string(),
        _ => then.format("%-d %b %Y").to_string(),
    }
}

fn group(t: Option<i64>, now: i64) -> usize {
    match t.map(|t| now - t) {
        Some(..DAY) => 0,
        Some(d) if d < 7 * DAY => 1,
        _ => 2,
    }
}

/// `items`: folders first, in the order for tight lines. `width`: the room there is.
pub fn lay_out(mut items: Vec<Item>, width: f32, dense: bool, now: i64) -> Laid {
    let mut cells = Vec::with_capacity(items.len());
    let mut labels = Vec::new();
    if dense {
        for i in 0..items.len() {
            cells.push(Rect::from_min_size(pos2(0.0, 26.0 + i as f32 * 26.0), vec2(width, 26.0)));
        }
        let height = 26.0 * (items.len() + 1) as f32;
        return Laid { items, cells, labels, height, dense };
    }
    // The newest files first: those are mostly the ones it's about.
    items.sort_by(|a, b| {
        b.is_dir.cmp(&a.is_dir).then_with(|| if a.is_dir { natural_cmp(&a.name, &b.name) } else { group(a.modified, now).cmp(&group(b.modified, now)).then(b.modified.cmp(&a.modified)).then_with(|| natural_cmp(&a.name, &b.name)) })
    });
    let dirs = items.iter().filter(|i| i.is_dir).count();
    let mut y = 0.0;
    let mut rows = |from: usize, to: usize, y: &mut f32, wide: f32, high: f32| {
        let n = ((width / wide) as usize).max(1);
        let w = (width / n as f32).min(wide * 1.5);
        for k in 0..to - from {
            cells.push(Rect::from_min_size(pos2((k % n) as f32 * w, *y + (k / n) as f32 * high), vec2(w, high)));
        }
        *y += (to - from).div_ceil(n) as f32 * high;
    };
    rows(0, dirs, &mut y, 165.0, 58.0);
    let mut at = dirs;
    let files = items.len() - dirs;
    for (g, name) in ["Today", "This week", "Older"].into_iter().enumerate() {
        let n = items[at..].iter().take_while(|i| group(i.modified, now) == g).count();
        if n == 0 {
            continue;
        }
        // One group doesn't need a name.
        if n < files || g < 2 {
            y += if y > 0.0 { 22.0 } else { 14.0 };
            labels.push((pos2(8.0, y), name));
            y += 8.0;
        } else if y > 0.0 {
            y += 8.0;
        }
        rows(at, at + n, &mut y, 270.0, 46.0);
        at += n;
    }
    Laid { items, cells, labels, height: y, dense }
}

/// What the user did in a list.
#[derive(Default)]
pub struct Did {
    pub click: Option<usize>,
    pub double: Option<usize>,
    pub right: Option<usize>,
    pub drag: Option<usize>,
    pub empty: bool,
    /// Items inside the frame that's being drawn with the mouse, and whether that has ended.
    pub sweep: Option<(Vec<usize>, bool)>,
    /// Anything at all, so this is the shore that's being used.
    pub used: bool,
    /// Folders on screen, to drop things on.
    pub folders: Vec<(Rect, usize)>,
    /// A column title of the tight list.
    pub sort: Option<SortCol>,
}

/// Everything the list has to know to draw itself.
pub struct Scene<'a> {
    pub pal: &'a Pal,
    pub tint: Tint,
    pub laid: &'a Laid,
    /// Items in the hand.
    pub hand: &'a HashSet<String>,
    /// On their way from here.
    pub leaving: &'a HashSet<String>,
    /// Cut, and waiting to be pasted.
    pub cursor: Option<usize>,
    pub reveal: Option<usize>,
    /// The folder under what's being carried, and what that is.
    pub over: Option<(&'a str, &'a [Kind], &'a str)>,
    pub sort: (SortCol, bool),
    pub now: i64,
    /// What's in a folder, as far as it's known.
    pub inside: &'a HashMap<String, Vec<Kind>>,
}

fn detail(i: &Item, now: i64) -> String {
    let size = i.size.map(short_size);
    let when = i.modified.map(|m| ago(m, now)).filter(|s| !s.is_empty());
    [size, when].into_iter().flatten().collect::<Vec<_>>().join(", ")
}

pub fn list(ui: &mut egui::Ui, id: Id, r: Rect, s: &Scene, menu: &mut dyn FnMut(&mut egui::Ui, Option<usize>)) -> Did {
    let mut did = Did::default();
    let laid = s.laid;
    ui.scope_builder(egui::UiBuilder::new().max_rect(r).id_salt(id), |ui| {
        ui.set_clip_rect(Rect::from_min_max(r.min - vec2(10.0, 9.0), r.max + vec2(10.0, 2.0)).intersect(ui.clip_rect()));
        let mut area = egui::ScrollArea::vertical().id_salt(id).auto_shrink(false).max_height(r.height());
        if let Some(i) = s.reveal.filter(|i| *i < laid.cells.len()) {
            let state = egui::containers::scroll_area::State::load(ui.ctx(), ui.make_persistent_id(id)).unwrap_or_default();
            let c = laid.cells[i].translate(vec2(0.0, 9.0));
            let now = state.unclamped_offset().y;
            if c.top() < now {
                area = area.vertical_scroll_offset((c.top() - 30.0).max(0.0));
            } else if c.bottom() > now + r.height() - 70.0 {
                area = area.vertical_scroll_offset(c.bottom() + 80.0 - r.height());
            }
        }
        area.show(ui, |ui| {
            let tall = (laid.height + 90.0).max(r.height());
            let (all, _) = ui.allocate_exact_size(vec2(r.width(), tall), Sense::hover());
            // A little room for what's drawn around the first row.
            let o = all.min + vec2(0.0, 9.0);
            let bg = ui.interact(all, id.with("bg"), Sense::click_and_drag());
            let visible = ui.clip_rect().translate(-o.to_vec2());
            let seen: Vec<usize> = (0..laid.cells.len()).filter(|i| laid.cells[*i].intersects(visible)).collect();
            sweeping(ui, id, o, &bg, laid, s.pal, &mut did);
            if bg.clicked() {
                did.empty = true;
            }
            did.used |= bg.clicked() || bg.secondary_clicked() || bg.drag_started();
            bg.context_menu(|ui| menu(ui, None));
            let p = ui.painter().clone();
            for (at, l) in &laid.labels {
                look::text(&p, o.x + at.x, o.y + at.y, l, look::semi(13.0), s.pal.muted, 300.0);
            }
            if laid.dense {
                titles(ui, id, o, r.width(), s, &mut did);
            }
            // How wide each one is: names decide.
            let wide = |i: usize| -> f32 {
                let (c, it) = (laid.cells[i], &laid.items[i]);
                if laid.dense {
                    return c.width();
                }
                let name = look::width(&p, &it.name, if it.is_dir { look::semi(15.0) } else { look::medium(15.0) });
                let more = if it.is_dir { 0.0 } else { look::width(&p, &detail(it, s.now), look::regular(12.5)) };
                (name.max(more) + 74.0).clamp(96.0, c.width() - 4.0)
            };
            let boxes: Vec<(usize, Rect)> = seen.iter().map(|&i| {
                let c = laid.cells[i].translate(o.to_vec2());
                (i, Rect::from_min_size(c.min + vec2(0.0, 1.0), vec2(wide(i), c.height() - 2.0)))
            }).collect();
            held(&p, s, laid, &boxes);
            for &(i, b) in &boxes {
                let it = &laid.items[i];
                let resp = ui.interact(b, id.with(&it.key), Sense::click_and_drag());
                let in_hand = s.hand.contains(&it.key);
                let over = s.over.filter(|(k, ..)| *k == it.key);
                if it.is_dir {
                    did.folders.push((b, i));
                }
                if resp.hovered() && !in_hand && over.is_none() {
                    p.rect_filled(b, if laid.dense { 8.0 } else { 16.0 }, s.pal.quiet(false));
                }
                if s.cursor == Some(i) && !in_hand {
                    p.rect_stroke(b, if laid.dense { 8.0 } else { 16.0 }, Stroke::new(1.6, s.pal.ink), egui::StrokeKind::Inside);
                }
                draw(&p, s, it, b, laid.cells[i].width(), in_hand, over.map(|o| (o.1, o.2)));
                if it.coming {
                    resp.on_hover_text("On its way");
                    continue;
                }
                did.used |= resp.clicked() || resp.secondary_clicked() || resp.drag_started();
                if resp.double_clicked() {
                    did.double = Some(i);
                } else if resp.clicked() {
                    did.click = Some(i);
                }
                if resp.secondary_clicked() {
                    did.right = Some(i);
                }
                if resp.drag_started_by(egui::PointerButton::Primary) {
                    did.drag = Some(i);
                }
                resp.context_menu(|ui| menu(ui, Some(i)));
            }
        });
    });
    did
}

/// Pulling a frame around several of them.
fn sweeping(ui: &egui::Ui, id: Id, o: Pos2, bg: &egui::Response, laid: &Laid, pal: &Pal, did: &mut Did) {
    let from_id = id.with("sweep");
    if bg.drag_started_by(egui::PointerButton::Primary) {
        if let Some(p) = ui.input(|i| i.pointer.press_origin()) {
            ui.data_mut(|d| d.insert_temp(from_id, p - o.to_vec2()));
        }
    }
    let Some(from) = ui.data(|d| d.get_temp::<Pos2>(from_id)) else { return };
    let end = bg.drag_stopped() || !bg.dragged();
    if let Some(p) = ui.ctx().pointer_latest_pos() {
        // Beyond the edge it goes on.
        let clip = ui.clip_rect();
        let push = if p.y < clip.top() + 14.0 { 9.0 } else if p.y > clip.bottom() - 14.0 { -9.0 } else { 0.0 };
        if push != 0.0 && !end {
            ui.scroll_with_delta_animation(vec2(0.0, push), egui::style::ScrollAnimation::none());
            ui.ctx().request_repaint();
        }
        let frame = Rect::from_two_pos(from, p - o.to_vec2());
        let hit = (0..laid.cells.len()).filter(|i| !laid.items[*i].coming && frame.intersects(laid.cells[*i].shrink2(vec2(4.0, 6.0)))).collect();
        did.sweep = Some((hit, end));
        if !end {
            let r = frame.translate(o.to_vec2());
            ui.painter().rect(r, 10.0, pal.yolk.gamma_multiply(0.16), Stroke::new(1.6, pal.yolk_rim), egui::StrokeKind::Inside);
        }
    }
    if end {
        ui.data_mut(|d| d.remove::<Pos2>(from_id));
    }
}

/// One yellow shape for neighbours that are in the hand together.
fn held(p: &egui::Painter, s: &Scene, laid: &Laid, boxes: &[(usize, Rect)]) {
    let mut runs: Vec<Rect> = Vec::new();
    for (i, b) in boxes {
        if !s.hand.contains(&laid.items[*i].key) {
            continue;
        }
        match runs.iter_mut().rev().find(|r| (r.left() - b.left()).abs() < 1.0 && (b.top() - r.bottom()).abs() < 4.0) {
            Some(r) => *r = r.union(*b),
            None => runs.push(*b),
        }
    }
    let rim = if s.pal.dark { Stroke::NONE } else { Stroke::new(1.4, s.pal.yolk_rim) };
    for r in runs {
        p.rect(r, if laid.dense { 9.0 } else { 17.0 }, s.pal.yolk, rim, egui::StrokeKind::Inside);
    }
}

/// `room`: up to where the text may go. `taking`: it's about to take what's in the hand.
fn draw(p: &egui::Painter, s: &Scene, it: &Item, b: Rect, room: f32, in_hand: bool, taking: Option<(&[Kind], &str)>) {
    let pal = s.pal;
    let (ink, muted) = if in_hand || taking.is_some() { (look::ON_YOLK, look::ON_YOLK) } else { (pal.ink, pal.muted) };
    let state = match () {
        _ if in_hand => State::InHand,
        _ if it.coming => State::Coming,
        _ if s.leaving.contains(&it.key) => State::Leaving,
        _ => State::Lying,
    };
    let ink = if it.coming { muted } else { ink };
    let mid = b.center().y;
    if s.laid.dense {
        if let Some((_, _)) = taking {
            p.rect_filled(b, 9.0, pal.yolk);
        }
        let c = pos2(b.left() + 20.0, mid);
        if it.is_dir {
            look::pocket(p, pal, c + vec2(0.0, -0.5), 0.52, s.tint, &[], it.coming);
        } else {
            look::pebble(p, pal, it.kind, c, look::diameter(it.size) * 0.56, state, s.tint.water);
        }
        let (size_x, date_x) = columns(b.width());
        look::text(p, b.left() + 40.0, mid + 5.0, &it.name, if it.is_dir { look::semi(14.0) } else { look::regular(14.0) }, ink, size_x - 40.0 - 76.0);
        if let Some(n) = it.size {
            let t = short_size(n);
            let w = look::width(p, &t, look::regular(13.0));
            look::text(p, b.left() + size_x - w, mid + 4.5, &t, look::regular(13.0), muted, 90.0);
        }
        if let Some(m) = it.modified.filter(|_| date_x > 0.0) {
            look::text(p, b.left() + date_x, mid + 4.5, &fmt_time(m), look::regular(13.0), muted, b.width() - date_x - 6.0);
        }
        return;
    }
    let left = b.left();
    if it.is_dir {
        if let Some((carried, note)) = taking {
            let r = Rect::from_min_max(b.min - vec2(2.0, 6.0), pos2(b.right().max(left + 176.0), b.bottom() + 8.0));
            p.rect(r, 22.0, pal.yolk, Stroke::new(if pal.dark { 0.0 } else { 1.5 }, pal.yolk_rim), egui::StrokeKind::Inside);
            look::open_pocket(p, pal, pos2(left + 32.0, mid + 4.0), carried);
            look::text(p, left + 66.0, mid - 1.0, &it.name, look::semi(15.0), look::ON_YOLK, 106.0);
            look::text(p, left + 66.0, mid + 16.0, note, look::medium(12.5), look::ON_YOLK, 106.0);
            return;
        }
        let known = s.inside.get(&it.key).map(Vec::as_slice).unwrap_or(&[]);
        if in_hand {
            look::pocket(p, pal, pos2(left + 28.0, mid), 1.0, Tint { mark: look::ON_YOLK, back: look::rgb(0x1F4A50), water: pal.yolk, strip: pal.yolk }, known, false);
        } else {
            look::pocket(p, pal, pos2(left + 28.0, mid), 1.0, s.tint, known, state != State::Lying);
        }
        look::text(p, left + 58.0, mid + 5.0, &it.name, look::semi(15.0), ink, room - 66.0);
        return;
    }
    look::pebble(p, pal, it.kind, pos2(left + 30.0, mid), look::diameter(it.size), state, s.tint.water);
    look::text(p, left + 60.0, mid - 3.0, &it.name, look::medium(15.0), ink, room - 68.0);
    let note = if it.coming { "on its way".to_string() } else { detail(it, s.now) };
    look::text(p, left + 60.0, mid + 14.0, &note, look::regular(12.5), muted, room - 68.0);
}

/// Where size ends and where the date starts, in the tight list. 0: there's no room for it.
fn columns(w: f32) -> (f32, f32) {
    if w > 420.0 { (w - 150.0, w - 130.0) } else { (w - 10.0, 0.0) }
}

fn titles(ui: &egui::Ui, id: Id, o: Pos2, w: f32, s: &Scene, did: &mut Did) {
    let (size_x, date_x) = columns(w);
    let p = ui.painter();
    let mut title = |label: &str, col: SortCol, x: f32, right: bool| {
        let tw = look::width(p, label, look::semi(12.5));
        let x = o.x + if right { x - tw } else { x };
        let r = Rect::from_min_size(pos2(x - 6.0, o.y), vec2(tw + 24.0, 24.0));
        let resp = ui.interact(r, id.with(label), Sense::click());
        look::text(p, x, o.y + 16.0, label, look::semi(12.5), if resp.hovered() { s.pal.ink } else { s.pal.muted }, 100.0);
        if s.sort.0 == col {
            let y = o.y + 12.0;
            let d = if s.sort.1 { -2.5 } else { 2.5 };
            look::round_line(p, &[pos2(x + tw + 5.0, y - d), pos2(x + tw + 9.0, y + d), pos2(x + tw + 13.0, y - d)], 1.6, s.pal.muted);
        }
        if resp.clicked() {
            did.sort = Some(col);
            did.used = true;
        }
    };
    title("Name", SortCol::Name, 40.0, false);
    title("Size", SortCol::Size, size_x, true);
    if date_x > 0.0 {
        title("Changed", SortCol::Modified, date_x, false);
    }
}

/// The next item in this direction.
pub fn step(laid: &Laid, at: Option<usize>, dir: egui::Vec2) -> Option<usize> {
    let ok = |i: &usize| !laid.items[*i].coming;
    let Some(at) = at.filter(|i| *i < laid.cells.len()) else { return (0..laid.cells.len()).find(ok) };
    if dir.x != 0.0 {
        let to = at as i64 + dir.x as i64;
        return usize::try_from(to).ok().filter(|i| *i < laid.cells.len()).filter(ok).or(Some(at));
    }
    let c = laid.cells[at].center();
    let ahead = |r: &Rect| (r.center().y - c.y) * dir.y > 4.0;
    // The nearest row in that direction, and in it what's closest.
    let row = laid.cells.iter().filter(|r| ahead(r)).map(|r| (r.center().y - c.y).abs()).fold(f32::INFINITY, f32::min);
    (0..laid.cells.len())
        .filter(ok)
        .filter(|i| ahead(&laid.cells[*i]) && ((laid.cells[*i].center().y - c.y).abs() - row).abs() < 6.0)
        .min_by(|a, b| (laid.cells[*a].left() - laid.cells[at].left()).abs().total_cmp(&(laid.cells[*b].left() - laid.cells[at].left()).abs()))
        .or(Some(at))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(name: &str, is_dir: bool, modified: i64) -> Item {
        Item { name: name.into(), key: format!("/{name}"), is_dir, size: Some(1), modified: Some(modified), kind: Kind::of(name), coming: false }
    }

    #[test]
    fn where_things_lie() {
        let now = 100 * DAY;
        let all = vec![item("b", true, 0), item("a", true, 0), item("old.txt", false, 0), item("new.txt", false, now - 60), item("newer.txt", false, now - 5), item("week.txt", false, now - 3 * DAY)];
        let l = lay_out(all.clone(), 600.0, false, now);
        let names: Vec<&str> = l.items.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(names, ["a", "b", "newer.txt", "new.txt", "week.txt", "old.txt"]);
        assert_eq!(l.labels.iter().map(|l| l.1).collect::<Vec<_>>(), ["Today", "This week", "Older"]);
        assert!(l.cells.iter().enumerate().all(|(i, a)| l.cells[i + 1..].iter().all(|b| !a.shrink(0.5).intersects(b.shrink(0.5)))));
        // From the first folder down to the first file, and further to the next group.
        let down = |i| step(&l, Some(i), vec2(0.0, 1.0)).unwrap();
        assert_eq!((down(0), down(2), down(4), down(5)), (2, 4, 5, 5));
        assert_eq!((step(&l, Some(2), vec2(1.0, 0.0)), step(&l, Some(0), vec2(-1.0, 0.0)), step(&l, None, vec2(0.0, 1.0))), (Some(3), Some(0), Some(0)));
        let d = lay_out(all, 600.0, true, now);
        assert_eq!((d.items[0].name.as_str(), d.cells.len(), d.height), ("b", 6, 182.0));
    }

    #[test]
    fn times_in_words() {
        let now = chrono::Local::now().timestamp();
        assert_eq!(ago(now - 5, now), "just now");
        assert_eq!(ago(now - 60, now), "1 minute ago");
        assert_eq!(ago(now - 1500, now), "25 minutes ago");
        assert!(ago(now - 400 * DAY, now).ends_with(char::is_numeric));
    }
}
