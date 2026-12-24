//! Small graph cards from finished transfers. Every number is counted from the list, nothing is guessed;
//! a card only exists when there is enough to show.
use crate::app::warehouse::scene::Kind;
use crate::app::warehouse::view::{kind_col, Fonts, ICE, SOFT, TEXT};
use egui::{pos2, vec2, Align2, Color32, FontId, Id, Pos2, Rect, Sense, Stroke, Ui};
use std::collections::{BTreeMap, HashMap};

/// One finished transfer.
#[derive(Clone, Debug)]
pub struct Done {
    pub name: String,
    pub folder: String,
    pub bytes: u64,
    /// measured for this very file, otherwise none
    pub secs: Option<f32>,
    /// unix time of the end
    pub at: i64,
    /// true = to the server
    pub sent: bool,
    pub server: String,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Topic {
    Kinds,
    Sizes,
    Directions,
    Hours,
    Series,
    Records,
    Folders,
}
/// One part of a card: a slice, a bar or a row.
#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    pub label: String,
    pub count: usize,
    pub bytes: u64,
    /// the exact figures in words
    pub text: String,
    /// the files behind it
    pub names: Vec<String>,
    pub kind: Option<Kind>,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Card {
    pub topic: Topic,
    pub title: String,
    /// one line under the graph
    pub summary: String,
    pub parts: Vec<Part>,
}
#[derive(Clone, Debug, PartialEq)]
pub enum CardEvent {
    /// light these files up; an empty list = none any more
    Highlight(Vec<String>),
    Pin,
    Next,
    Close,
}
type Size<'a> = &'a dyn Fn(u64) -> String;

fn files(n: usize) -> String {
    if n == 1 {
        "1 file".into()
    } else {
        format!("{n} files")
    }
}
fn transfers(n: usize) -> String {
    if n == 1 {
        "1 transfer".into()
    } else {
        format!("{n} transfers")
    }
}
fn bytes(of: &[&Done]) -> u64 {
    of.iter().map(|d| d.bytes).sum()
}
fn part(label: impl Into<String>, of: &[&Done], text: String, kind: Option<Kind>) -> Part {
    let mut names: Vec<String> = of.iter().map(|d| d.name.clone()).collect();
    names.sort();
    names.dedup();
    Part { label: label.into(), count: of.len(), bytes: bytes(of), text, names, kind }
}
/// A file that went over twice counts once, with its latest size.
fn once(done: &[Done]) -> Vec<&Done> {
    let mut last: HashMap<(&str, &str, &str, bool), &Done> = HashMap::new();
    for d in done {
        let e = last.entry((&d.server, &d.folder, &d.name, d.sent)).or_insert(d);
        if d.at >= e.at {
            *e = d;
        }
    }
    let mut v: Vec<&Done> = last.into_values().collect();
    v.sort_by(|a, b| (&a.folder, &a.name, a.at).cmp(&(&b.folder, &b.name, b.at)));
    v
}

/// All cards the list is good for. `zone` = seconds east of Greenwich at a given unix time; `size` writes a number of bytes the way the program does.
pub fn cards(done: &[Done], zone: impl Fn(i64) -> i32, size: impl Fn(u64) -> String) -> Vec<Card> {
    let size: Size = &size;
    [kinds(done, size), sizes(done, size), directions(done, size), hours(done, zone, size), series(done, size), records(done, size), folders(done, size)].into_iter().flatten().collect()
}
/// Which card comes next: any that qualifies, but not the one that was just there if there is a choice. `random` = any number.
pub fn pick(cards: &[Card], last: Option<Topic>, random: u64) -> Option<usize> {
    let mut free: Vec<usize> = (0..cards.len()).filter(|i| Some(cards[*i].topic) != last).collect();
    if free.is_empty() {
        free = (0..cards.len()).collect();
    }
    // stir the number, so that a clock works too
    let r = random.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 33;
    (!free.is_empty()).then(|| free[r as usize % free.len()])
}

/// From 5 files of at least 2 kinds.
fn kinds(done: &[Done], size: Size) -> Option<Card> {
    let all = once(done);
    let mut parts = vec![];
    for k in Kind::ALL {
        let of: Vec<&Done> = all.iter().copied().filter(|d| Kind::of(&d.name) == k).collect();
        if !of.is_empty() {
            parts.push(part(k.name(), &of, format!("{}: {}, {}", k.name(), files(of.len()), size(bytes(&of))), Some(k)));
        }
    }
    (all.len() >= 5 && parts.len() >= 2).then(|| Card { topic: Topic::Kinds, title: "Files by kind".into(), summary: format!("{}, {} together", files(all.len()), size(bytes(&all))), parts })
}
/// From 5 files in at least 2 size classes.
fn sizes(done: &[Done], size: Size) -> Option<Card> {
    let all = once(done);
    let steps = [("< 100 KB", 100_000), ("< 1 MB", 1_000_000), ("< 10 MB", 10_000_000), ("< 100 MB", 100_000_000), ("< 1 GB", 1_000_000_000), ("1 GB +", u64::MAX)];
    let (mut low, mut parts) = (0, vec![]);
    for (l, high) in steps {
        let of: Vec<&Done> = all.iter().copied().filter(|d| d.bytes >= low && (d.bytes < high || high == u64::MAX)).collect();
        low = high;
        parts.push(part(l, &of, format!("{l}: {}, {}", files(of.len()), size(bytes(&of))), None));
    }
    let used: Vec<usize> = (0..parts.len()).filter(|i| parts[*i].count > 0).collect();
    if all.len() < 5 || used.len() < 2 {
        return None;
    }
    let parts = parts[used[0]..=used[used.len() - 1]].to_vec();
    let (small, big) = (all.iter().map(|d| d.bytes).min()?, all.iter().map(|d| d.bytes).max()?);
    Some(Card { topic: Topic::Sizes, title: "Files by size".into(), summary: format!("{}, from {} to {}", files(all.len()), size(small), size(big)), parts })
}
/// From 5 transfers, with some in both directions.
fn directions(done: &[Done], size: Size) -> Option<Card> {
    let parts = [("To the server", true), ("To this computer", false)].map(|(l, s)| {
        let of: Vec<&Done> = done.iter().filter(|d| d.sent == s).collect();
        part(l, &of, format!("{}, {}", transfers(of.len()), size(bytes(&of))), None)
    });
    let ok = done.len() >= 5 && parts.iter().all(|p| p.count > 0 && p.bytes > 0);
    ok.then(|| Card { topic: Topic::Directions, title: "Sent and received".into(), summary: format!("{} together, by amount of data", size(done.iter().map(|d| d.bytes).sum())), parts: parts.into() })
}
/// From 5 transfers in at least 2 different hours of the day.
fn hours(done: &[Done], zone: impl Fn(i64) -> i32, size: Size) -> Option<Card> {
    let mut by: Vec<Vec<&Done>> = vec![vec![]; 24];
    for d in done {
        by[((d.at + zone(d.at) as i64).rem_euclid(86_400) / 3600) as usize].push(d);
    }
    let used = by.iter().filter(|b| !b.is_empty()).count();
    let most = by.iter().map(Vec::len).max().unwrap_or(0);
    let top: Vec<usize> = (0..24).filter(|h| by[*h].len() == most).collect();
    let span = |h: usize| format!("{h:02}:00 to {:02}:00", (h + 1) % 24);
    let parts = by.iter().enumerate().map(|(h, of)| part(h.to_string(), of, format!("{}: {}, {}", span(h), transfers(of.len()), size(bytes(of))), None)).collect();
    let summary = if top.len() == 1 { format!("Busiest from {}: {}", span(top[0]), transfers(most)) } else { format!("{} in {used} different hours", transfers(done.len())) };
    (done.len() >= 5 && used >= 2).then(|| Card { topic: Topic::Hours, title: "Transfers by time of day".into(), summary, parts })
}
/// `IMG_0214.jpg` -> (`IMG_`, 214, `0214`, `.jpg`)
fn numbered(name: &str) -> Option<(&str, u64, &str, &str)> {
    let stem = name.rfind('.').filter(|i| *i > 0).unwrap_or(name.len());
    let end = name[..stem].rfind(|c: char| c.is_ascii_digit())? + 1;
    let start = name[..end].char_indices().rev().take_while(|(_, c)| c.is_ascii_digit()).last()?.0;
    let n = name[start..end].parse().ok()?;
    (start > 0).then(|| (&name[..start], n, &name[start..end], &name[end..]))
}
/// From one row of at least 3 file names that differ only in their number.
fn series(done: &[Done], size: Size) -> Option<Card> {
    let all = once(done);
    let mut by: BTreeMap<(&str, String), BTreeMap<u64, Vec<&Done>>> = BTreeMap::new();
    for d in &all {
        if let Some((a, n, _, z)) = numbered(&d.name) {
            by.entry((a, z.to_ascii_lowercase())).or_default().entry(n).or_default().push(d);
        }
    }
    let mut parts = vec![];
    for m in by.values().filter(|m| m.len() >= 3) {
        let ((low, first), (high, last)) = (m.first_key_value()?, m.last_key_value()?);
        let (first, last) = (first[0], last[0]);
        let stem = first.name.rsplit_once('.').map_or(first.name.as_str(), |x| x.0);
        let of: Vec<&Done> = m.values().flatten().copied().collect();
        let holes = (high - low + 1).saturating_sub(m.len() as u64);
        let mut text = format!("{}, {}", files(of.len()), size(bytes(&of)));
        if holes > 0 {
            text += &format!(", {holes} {} not among them", if holes == 1 { "number" } else { "numbers" });
        }
        parts.push(part(format!("{stem} to {}", numbered(&last.name)?.2), &of, text, Some(Kind::of(&first.name))));
    }
    parts.sort_by(|a: &Part, b| b.count.cmp(&a.count).then(a.label.cmp(&b.label)));
    let n = parts.len();
    parts.truncate(4);
    let summary = match n {
        1 => "Names that belong together".into(),
        2..=4 => format!("{n} series of names that belong together"),
        _ => format!("The 4 longest of {n} series"),
    };
    (n > 0).then(|| Card { topic: Topic::Series, title: "Series".into(), summary, parts })
}
/// From 3 files that aren't all the same size. The fastest needs 3 files with their own time of at least half a second.
fn records(done: &[Done], size: Size) -> Option<Card> {
    let all = once(done);
    let (big, small) = (all.iter().copied().max_by_key(|d| d.bytes)?, all.iter().copied().min_by_key(|d| d.bytes)?);
    if all.len() < 3 || big.bytes == small.bytes {
        return None;
    }
    let mut parts = vec![part("Biggest", &[big], format!("{}\n{}", big.name, size(big.bytes)), None)];
    let mut timed: Vec<(f64, &Done)> = done.iter().filter_map(|d| d.secs.filter(|s| s.is_finite() && *s >= 0.5).map(|s| (d.bytes as f64 / s as f64, d))).collect();
    timed.sort_by(|a, b| b.0.total_cmp(&a.0));
    if timed.len() >= 3 {
        let (v, d) = timed[0];
        parts.push(part("Fastest", &[d], format!("{}\n{}/s", d.name, size(v as u64)), None));
    }
    parts.push(part("Smallest", &[small], format!("{}\n{}", small.name, size(small.bytes)), None));
    Some(Card { topic: Topic::Records, title: "Records".into(), summary: format!("Among {}", files(all.len())), parts })
}
/// From 5 transfers in at least 2 folders.
fn folders(done: &[Done], size: Size) -> Option<Card> {
    let mut by: BTreeMap<&str, Vec<&Done>> = BTreeMap::new();
    for d in done {
        by.entry(&d.folder).or_default().push(d);
    }
    let mut parts: Vec<Part> = by.iter().map(|(f, of)| part(*f, of, format!("{}, {}", transfers(of.len()), size(bytes(of))), None)).collect();
    parts.sort_by(|a, b| b.count.cmp(&a.count).then(a.label.cmp(&b.label)));
    let n = parts.len();
    parts.truncate(4);
    let summary = if n > 4 { format!("The 4 busiest of {n} folders") } else { format!("{} in {n} folders", transfers(done.len())) };
    (done.len() >= 5 && n >= 2).then(|| Card { topic: Topic::Folders, title: "Busiest folders".into(), summary, parts })
}

/// Text that ends in "…" when it gets too wide.
fn cut(p: &egui::Painter, at: Pos2, w: f32, t: &str, f: FontId, c: Color32) {
    let mut j = egui::text::LayoutJob::simple_singleline(t.into(), f, c);
    j.wrap = egui::text::TextWrapping::truncate_at_width(w.max(1.0));
    let g = p.layout_job(j);
    p.galley(at - vec2(0.0, g.size().y / 2.0), g, c);
}
/// A bar with light on its upper edge.
fn bar(p: &egui::Painter, r: Rect, c: Color32, round: egui::CornerRadius) {
    p.rect_filled(r, round, c);
    if r.width() > 3.0 && r.height() > 3.0 {
        let hi = Rect::from_min_max(r.min, pos2(r.max.x, r.min.y + (r.height() * 0.45).min(14.0)));
        p.rect_filled(hi, egui::CornerRadius { sw: 0, se: 0, ..round }, Color32::from_white_alpha(26));
    }
}
#[derive(Clone, Copy, PartialEq)]
enum Sign {
    Pin(bool),
    Next,
    Close,
}
fn button(ui: &Ui, c: Pos2, id: Id, s: Sign, tip: &str) -> bool {
    let area = Rect::from_center_size(c, vec2(24.0, 24.0));
    let r = ui.interact(area, id, Sense::click());
    let p = ui.painter();
    if r.hovered() {
        p.rect_filled(area, 6.0, Color32::from_white_alpha(18));
    }
    let col = if s == Sign::Pin(true) {
        ICE
    } else if r.hovered() {
        TEXT
    } else {
        SOFT
    };
    let line = |a: [f32; 2], b: [f32; 2]| {
        p.line_segment([c + vec2(a[0], a[1]), c + vec2(b[0], b[1])], Stroke::new(1.5, col));
    };
    match s {
        Sign::Pin(on) => {
            let head = Rect::from_min_max(c + vec2(-3.0, -6.0), c + vec2(3.0, 0.5));
            if on {
                p.rect_filled(head, 1.5, col);
            } else {
                p.rect_stroke(head, 1.5, Stroke::new(1.4, col), egui::StrokeKind::Inside);
            }
            line([-5.0, 1.0], [5.0, 1.0]);
            line([0.0, 1.0], [0.0, 6.5]);
        }
        Sign::Next => {
            line([-2.0, -4.5], [2.5, 0.0]);
            line([2.5, 0.0], [-2.0, 4.5]);
        }
        Sign::Close => {
            line([-4.0, -4.0], [4.0, 4.0]);
            line([-4.0, 4.0], [4.0, -4.0]);
        }
    }
    r.on_hover_text(tip).clicked()
}

/// Draws a card's contents in `rect` (best about 284 x 200; the pane behind it comes from [`crate::app::warehouse::flip::Flip`]).
/// `chosen` = the part that was clicked; keep it next to the card and set it to none (and end the highlight) when another card comes.
pub fn draw(ui: &mut Ui, rect: Rect, card: &Card, chosen: &mut Option<usize>, pinned: bool, f: &Fonts) -> Option<CardEvent> {
    let id = ui.scope_id().with(("card", card.topic));
    let p = ui.painter().clone();
    let mut out = None;
    let (x0, x1, top) = (rect.min.x + 18.0, rect.max.x - 16.0, rect.min.y + 24.0);
    cut(&p, pos2(x0, top), x1 - x0 - 80.0, &card.title, f.b(15.0), TEXT);
    if button(ui, pos2(x1 - 58.0, top), id.with("pin"), Sign::Pin(pinned), if pinned { "Let it go" } else { "Keep this card" }) {
        out = Some(CardEvent::Pin);
    }
    if button(ui, pos2(x1 - 32.0, top), id.with("next"), Sign::Next, "Another card") {
        out = Some(CardEvent::Next);
    }
    if button(ui, pos2(x1 - 6.0, top), id.with("close"), Sign::Close, "Close") {
        out = Some(CardEvent::Close);
    }
    let body = Rect::from_min_max(pos2(x0, rect.min.y + 46.0), pos2(x1, rect.max.y - 34.0));
    let areas = match card.topic {
        Topic::Kinds => beside_ring(body, card.parts.len()),
        Topic::Sizes | Topic::Hours => columns(body, card.parts.len()),
        _ => rows(body, card.parts.len()),
    };
    // pointing and clicking: the rows or columns, and the slices of the ring themselves
    let (mut hover, mut clicked) = (None, None);
    for (i, a) in areas.iter().enumerate().filter(|(i, _)| card.parts[*i].count > 0) {
        let r = ui.interact(*a, id.with(("part", i)), Sense::click());
        hover = if r.hovered() { Some(i) } else { hover };
        clicked = if r.clicked() { Some(i) } else { clicked };
    }
    if card.topic == Topic::Kinds {
        let (o, rad) = ring_place(body);
        let r = ui.interact(Rect::from_center_size(o, vec2(rad * 2.0, rad * 2.0)), id.with("ring"), Sense::click());
        if let Some(i) = r.hover_pos().and_then(|q| slice_at(card, q - o, rad)) {
            hover = Some(i);
            clicked = if r.clicked() { Some(i) } else { clicked };
        }
    }
    if hover.is_some() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if clicked.is_some() {
        *chosen = if *chosen == clicked { None } else { clicked };
        out = Some(CardEvent::Highlight(chosen.map_or(vec![], |i| card.parts[i].names.clone())));
    }
    let chosen = chosen.filter(|i| *i < card.parts.len());
    let lit = |i: usize| hover == Some(i) || chosen == Some(i);
    let quiet = |i: usize, c: Color32| if (hover.is_some() || chosen.is_some()) && !lit(i) { c.gamma_multiply(0.45) } else { c };
    let blue = |i: usize| quiet(i, if lit(i) { Color32::WHITE.lerp_to_gamma(ICE, 0.4) } else { ICE });
    let most = card.parts.iter().map(|q| q.count).max().unwrap_or(1).max(1) as f32;
    match card.topic {
        Topic::Kinds => {
            let (o, rad) = ring_place(body);
            let total: usize = card.parts.iter().map(|q| q.count).sum();
            let mut a0 = -std::f32::consts::FRAC_PI_2;
            for (i, q) in card.parts.iter().enumerate() {
                let a1 = a0 + q.count as f32 / total as f32 * std::f32::consts::TAU;
                slice(&p, o, if lit(i) { rad + 3.0 } else { rad }, rad - 14.0, a0, a1, quiet(i, q.kind.map_or(ICE, kind_col)));
                a0 = a1;
            }
            p.text(o - vec2(0.0, 5.0), Align2::CENTER_CENTER, total.to_string(), f.b(21.0), TEXT);
            p.text(o + vec2(0.0, 12.0), Align2::CENTER_CENTER, "files", f.r(12.0), SOFT);
            for (i, (a, q)) in areas.iter().zip(&card.parts).enumerate() {
                let y = a.center().y;
                if lit(i) {
                    p.rect_filled(*a, 5.0, ICE.gamma_multiply(0.12));
                }
                p.rect_filled(Rect::from_center_size(pos2(a.min.x + 8.0, y), vec2(9.0, 9.0)), 2.5, quiet(i, q.kind.map_or(ICE, kind_col)));
                p.text(pos2(a.min.x + 19.0, y), Align2::LEFT_CENTER, &q.label, f.r(13.0), TEXT);
                p.text(pos2(a.max.x - 5.0, y), Align2::RIGHT_CENTER, q.count.to_string(), f.b(13.0), TEXT);
            }
        }
        Topic::Sizes | Topic::Hours => {
            let base = body.max.y - 16.0;
            p.hline(body.x_range(), base, Stroke::new(1.0, Color32::from_white_alpha(28)));
            let peak = card.parts.iter().position(|q| q.count as f32 == most);
            for (i, (a, q)) in areas.iter().zip(&card.parts).enumerate() {
                let x = a.center().x;
                if q.count > 0 {
                    let (w, h) = ((a.width() - 2.0).min(30.0), (base - body.min.y - 15.0) * q.count as f32 / most);
                    let r = Rect::from_min_max(pos2(x - w / 2.0, base - h.max(2.0)), pos2(x + w / 2.0, base));
                    let k = (w / 2.0).min(4.0) as u8;
                    bar(&p, r, blue(i), egui::CornerRadius { nw: k, ne: k, sw: 0, se: 0 });
                    if card.topic == Topic::Sizes || Some(i) == peak {
                        p.text(pos2(x, r.min.y - 2.0), Align2::CENTER_BOTTOM, q.count.to_string(), f.b(12.0), TEXT);
                    }
                }
                if card.topic == Topic::Sizes || i % 6 == 0 {
                    p.text(pos2(x, base + 9.0), Align2::CENTER_CENTER, &q.label, f.r(if areas.len() == 6 { 9.5 } else { 11.0 }), SOFT);
                }
            }
            if card.topic == Topic::Hours {
                p.text(pos2(body.max.x, base + 9.0), Align2::RIGHT_CENTER, "24", f.r(11.0), SOFT);
            }
        }
        Topic::Records => {
            for (i, (a, q)) in areas.iter().zip(&card.parts).enumerate() {
                if lit(i) {
                    p.rect_filled(a.expand2(vec2(6.0, 0.0)), 6.0, ICE.gamma_multiply(0.12));
                }
                let (name, value) = q.text.split_once('\n').unwrap_or((&q.text, ""));
                let y = a.center().y;
                p.text(pos2(a.min.x, y - 8.0), Align2::LEFT_CENTER, &q.label, f.r(12.0), SOFT);
                let left = p.text(pos2(a.max.x, y), Align2::RIGHT_CENTER, value, f.b(15.0), TEXT).min.x;
                cut(&p, pos2(a.min.x, y + 8.0), left - a.min.x - 10.0, name, f.r(13.5), TEXT);
            }
        }
        _ => {
            let by_data = card.topic == Topic::Directions;
            let value = |q: &Part| if by_data { q.bytes as f32 } else { q.count as f32 };
            let top = card.parts.iter().map(value).fold(1.0, f32::max);
            for (i, (a, q)) in areas.iter().zip(&card.parts).enumerate() {
                // two lines of text where there is room, else only the number beside the name
                let tall = a.height() > 40.0;
                let y = a.max.y - if tall { 38.0 } else { 18.0 };
                let left = if tall { a.max.x } else { p.text(pos2(a.max.x, y), Align2::RIGHT_CENTER, q.count.to_string(), f.b(13.0), TEXT).min.x };
                cut(&p, pos2(a.min.x, y), left - a.min.x - 10.0, &q.label, f.r(13.5), TEXT);
                if tall {
                    cut(&p, pos2(a.min.x, y + 16.0), a.width(), &q.text, f.r(12.5), SOFT);
                }
                let line = Rect::from_min_size(pos2(a.min.x, a.max.y - 9.0), vec2(a.width(), 5.0));
                p.rect_filled(line, 2.5, Color32::from_white_alpha(18));
                let on = Rect::from_min_size(line.min, vec2((line.width() * value(q) / top).max(3.0), 5.0));
                p.rect_filled(on.expand(1.5), 4.0, ICE.gamma_multiply(if lit(i) { 0.30 } else { 0.12 }));
                bar(&p, on, blue(i), 2.into());
            }
        }
    }
    let told = hover.or(chosen).filter(|_| card.topic != Topic::Records).map(|i| &card.parts[i]);
    let own_name = matches!(card.topic, Topic::Kinds | Topic::Sizes | Topic::Hours);
    let line = told.map_or(card.summary.clone(), |q| if own_name { q.text.clone() } else { format!("{}: {}", q.label, q.text) });
    cut(&p, pos2(x0, rect.max.y - 18.0), x1 - x0, &line, f.r(12.5), if told.is_some() { TEXT } else { SOFT });
    out
}
/// One slice of the ring, with light from the upper left and soft edges.
fn slice(p: &egui::Painter, o: Pos2, r1: f32, r0: f32, a0: f32, a1: f32, c: Color32) {
    let gap = (1.0 / r1).min((a1 - a0) * 0.3);
    let steps = (((a1 - a0) * 16.0) as usize).max(2);
    let mut m = egui::Mesh::default();
    for k in 0..=steps {
        let a = a0 + gap + (a1 - a0 - 2.0 * gap) * k as f32 / steps as f32;
        let c = c.lerp_to_gamma(Color32::WHITE, (0.5 + 0.5 * (a + 2.2).cos()).powi(4) * 0.38);
        let clear = Color32::TRANSPARENT;
        for (r, c) in [(r1 + 0.7, clear), (r1 - 0.3, c), (r0, c.lerp_to_gamma(Color32::BLACK, 0.18)), (r0 - 1.0, clear)] {
            m.colored_vertex(o + r * vec2(a.cos(), a.sin()), c);
        }
        if k > 0 {
            let b = k as u32 * 4;
            for j in 0..3 {
                m.add_triangle(b + j - 4, b + j - 3, b + j);
                m.add_triangle(b + j - 3, b + j, b + j + 1);
            }
        }
    }
    p.add(m);
}
fn ring_place(b: Rect) -> (Pos2, f32) {
    let r = (b.height() / 2.0 - 3.0).min((b.width() - 128.0) / 2.0).clamp(20.0, 54.0);
    (pos2(b.min.x + r + 2.0, b.center().y), r)
}
fn slice_at(card: &Card, v: egui::Vec2, rad: f32) -> Option<usize> {
    if v.length() > rad + 3.0 || v.length() < rad - 16.0 {
        return None;
    }
    let total: usize = card.parts.iter().map(|q| q.count).sum();
    let at = (v.y.atan2(v.x) + std::f32::consts::FRAC_PI_2).rem_euclid(std::f32::consts::TAU) / std::f32::consts::TAU * total as f32;
    let mut sum = 0.0;
    card.parts.iter().position(|q| {
        sum += q.count as f32;
        at < sum
    })
}
fn beside_ring(b: Rect, n: usize) -> Vec<Rect> {
    let (o, r) = ring_place(b);
    let x = o.x + r + 14.0;
    let h = (b.height() / n as f32).min(22.0);
    (0..n).map(|i| Rect::from_min_size(pos2(x, b.center().y - h * n as f32 / 2.0 + h * i as f32), vec2(b.max.x + 5.0 - x, h))).collect()
}
fn columns(b: Rect, n: usize) -> Vec<Rect> {
    let w = b.width() / n.max(1) as f32;
    (0..n).map(|i| Rect::from_min_size(pos2(b.min.x + w * i as f32, b.min.y), vec2(w, b.height()))).collect()
}
fn rows(b: Rect, n: usize) -> Vec<Rect> {
    let h = (b.height() / n.max(1) as f32).min(56.0);
    (0..n).map(|i| Rect::from_min_size(pos2(b.min.x, b.min.y + h * i as f32), vec2(b.width(), h))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    fn d(name: &str, bytes: u64) -> Done {
        Done { name: name.into(), folder: "a".into(), bytes, secs: None, at: 0, sent: true, server: "s".into() }
    }
    fn b(n: u64) -> String {
        format!("{n} B")
    }
    fn counts(c: &Card) -> Vec<(&str, usize, u64)> {
        c.parts.iter().map(|p| (p.label.as_str(), p.count, p.bytes)).collect()
    }
    #[test]
    fn kinds_counts_each_file_once() {
        let mut v = vec![d("a.jpg", 10), d("b.png", 20), d("c.pdf", 5), d("d.rs", 1), d("e.zip", 4)];
        v.push(Done { at: 9, bytes: 12, ..d("a.jpg", 0) });
        let c = kinds(&v, &b).unwrap();
        assert_eq!(counts(&c), [("Pictures", 2, 32), ("Documents", 1, 5), ("Code", 1, 1), ("Archives", 1, 4)]);
        assert_eq!(c.summary, "5 files, 42 B together");
        assert_eq!(c.parts[0].names, ["a.jpg", "b.png"]);
        assert!(kinds(&v[1..5], &b).is_none(), "4 files are too few");
        assert!(kinds(&["1.jpg", "2.jpg", "3.jpg", "4.jpg", "5.jpg"].map(|n| d(n, 1)), &b).is_none(), "one kind only");
    }
    #[test]
    fn sizes_classes_and_limits() {
        let v = [d("a", 99_999), d("b", 100_000), d("c", 999_999), d("d", 50_000_000), d("e", 2_000_000_000)];
        let c = sizes(&v, &b).unwrap();
        assert_eq!(c.parts.iter().map(|p| p.count).collect::<Vec<_>>(), [1, 2, 0, 1, 0, 1]);
        assert_eq!(c.summary, "5 files, from 99999 B to 2000000000 B");
        assert!(sizes(&v[..4], &b).is_none());
        assert!(sizes(&["a", "b", "c", "d", "e"].map(|n| d(n, 7)), &b).is_none());
        let small = sizes(&[d("a", 200_000), d("b", 1), d("c", 2), d("d", 3), d("e", 4)], &b).unwrap();
        assert_eq!(counts(&small), [("< 100 KB", 4, 10), ("< 1 MB", 1, 200_000)]);
    }
    #[test]
    fn directions_need_both() {
        let mut v = vec![d("a", 10), d("b", 20), d("c", 30), d("d", 40)];
        assert!(directions(&v, &b).is_none());
        v.push(Done { sent: false, ..d("e", 7) });
        let c = directions(&v, &b).unwrap();
        assert_eq!(counts(&c), [("To the server", 4, 100), ("To this computer", 1, 7)]);
        assert_eq!(c.parts[1].text, "1 transfer, 7 B");
        assert!(directions(&v[1..], &b).is_none(), "4 are too few");
    }
    #[test]
    fn hours_use_the_local_time_of_each_moment() {
        // the zone changes from +1 to +2 hours at 100000
        let zone = |t: i64| if t < 100_000 { 3600 } else { 7200 };
        let at = |n: &str, t: i64| Done { at: t, ..d(n, 1) };
        let v = [at("a", 0), at("b", 1800), at("c", 3599), at("d", 86_400 * 2), at("e", 82_800)];
        let c = hours(&v, zone, &b).unwrap();
        assert_eq!((c.parts[1].count, c.parts[2].count, c.parts[0].count), (3, 1, 1));
        assert_eq!(c.summary, "Busiest from 01:00 to 02:00: 3 transfers");
        assert!(hours(&v[..4], zone, &b).is_none());
        assert!(hours(&["a", "b", "c", "d", "e"].map(|n| at(n, 5)), zone, &b).is_none(), "one hour only");
        let tie = hours(&[at("a", 0), at("b", 1), at("c", 4000), at("d", 4001), at("e", 9000)], |_| 0, &b).unwrap();
        assert_eq!(tie.summary, "5 transfers in 3 different hours");
        assert_eq!(hours(&[at("a", -1), at("b", 0), at("c", 1), at("d", 2), at("e", 3)], |_| 0, &b).unwrap().parts[23].count, 1);
    }
    #[test]
    fn series_of_names() {
        assert_eq!(numbered("IMG_0214.jpg"), Some(("IMG_", 214, "0214", ".jpg")));
        assert_eq!(numbered("été12 b.jpg"), Some(("été", 12, "12", " b.jpg")));
        assert_eq!(numbered("0214.jpg"), None);
        assert_eq!(numbered("notes.mp3"), None);
        let v = [d("IMG_0001.jpg", 1), d("IMG_0002.JPG", 2), d("IMG_0005.jpg", 4), d("x1.txt", 1), d("x2.txt", 1)];
        let c = series(&v, &b).unwrap();
        assert_eq!(counts(&c), [("IMG_0001 to 0005", 3, 7)]);
        assert_eq!(c.parts[0].text, "3 files, 7 B, 2 numbers not among them");
        assert!(series(&v[1..], &b).is_none(), "two of a row are no series");
    }
    #[test]
    fn records_never_use_a_time_that_was_not_measured() {
        let t = |n: &str, bytes: u64, s: f32| Done { secs: Some(s), ..d(n, bytes) };
        let v = [d("big", 1000), t("a", 100, 1.0), t("b", 300, 1.0), t("quick", 90, 0.1), t("nan", 95, f32::NAN)];
        let c = records(&v, &b).unwrap();
        assert_eq!(c.parts.iter().map(|p| p.text.as_str()).collect::<Vec<_>>(), ["big\n1000 B", "quick\n90 B"], "only two usable times");
        let c = records(&[d("big", 1000), t("a", 100, 1.0), t("b", 300, 1.5), t("c", 90, 2.0)], &b).unwrap();
        assert_eq!((c.parts[1].label.as_str(), c.parts[1].text.as_str()), ("Fastest", "b\n200 B/s"));
        assert!(records(&[d("a", 1), d("b", 2)], &b).is_none() && records(&[d("a", 1), d("b", 1), d("c", 1)], &b).is_none() && records(&[], &b).is_none());
    }
    #[test]
    fn folders_busiest_first() {
        let f = |n: &str, f: &str| Done { folder: f.into(), ..d(n, 2) };
        let v = [f("a", "x"), f("b", "y"), f("c", "y"), f("d", "z"), f("a", "y")];
        let c = folders(&v, &b).unwrap();
        assert_eq!(counts(&c), [("y", 3, 6), ("x", 1, 2), ("z", 1, 2)]);
        assert_eq!(c.summary, "5 transfers in 3 folders");
        assert!(folders(&v[..4], &b).is_none() && folders(&["a", "b", "c", "d", "e"].map(|n| f(n, "x")), &b).is_none());
    }
    #[test]
    fn picks_another_one_when_there_is_a_choice() {
        let v: Vec<Done> = (0..6).map(|i| Done { at: i * 4000, folder: format!("f{}", i % 2), sent: i > 1, ..d(&format!("p{i}.{}", if i > 2 { "jpg" } else { "pdf" }), 1 << (i * 5)) }).collect();
        let c = cards(&v, |_| 0, b);
        assert!(c.len() >= 6);
        let seen: HashSet<usize> = (0..200).filter_map(|r| pick(&c, Some(Topic::Kinds), r)).collect();
        assert_eq!(seen.len(), c.len() - 1);
        assert!(seen.iter().all(|i| c[*i].topic != Topic::Kinds));
        assert_eq!(pick(&c[..1], Some(c[0].topic), 3), Some(0));
        assert_eq!(pick(&[], None, 3), None);
        assert!(cards(&[], |_| 0, b).is_empty());
    }
}
