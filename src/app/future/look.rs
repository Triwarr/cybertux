//! How the new layout looks: colours, fonts, and everything that's drawn. Land is what's on
//! this computer, water is a server, and yolk yellow is only for what's in your hand or on
//! its way.

use super::outlines::{self as o, Outline};
use egui::epaint::{Mesh, PathShape, PathStroke, Vertex};
use egui::{pos2, vec2, Color32, CornerRadius, FontFamily, FontId, Painter, Pos2, Rect, Shape, Stroke, StrokeKind};
use std::sync::Arc;

pub const fn rgb(c: u32) -> Color32 {
    Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8)
}

pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let f = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(f(a.r(), b.r()), f(a.g(), b.g()), f(a.b(), b.b()))
}

/// The colours that depend on light or dark.
#[derive(Debug, Clone, Copy)]
pub struct Pal {
    pub dark: bool,
    pub land: Color32,
    pub land_strip: Color32,
    pub ink: Color32,
    pub muted: Color32,
    pub coast: Color32,
    pub depth: Color32,
    pub yolk: Color32,
    pub yolk_rim: Color32,
    pub capsule: Color32,
    pub capsule_text: Color32,
    pub capsule_muted: Color32,
    pub panel: Color32,
    pub danger: Color32,
}

/// Text and signs on yolk.
pub const ON_YOLK: Color32 = rgb(0x10292D);

impl Pal {
    pub fn new(dark: bool) -> Pal {
        if dark {
            Pal {
                dark,
                land: rgb(0x232226),
                land_strip: rgb(0x1B1A1D),
                ink: rgb(0xF1F0EC),
                muted: rgb(0xA8B9B8),
                coast: rgb(0x5FB3AD),
                depth: rgb(0x3C8B8B),
                yolk: rgb(0xFFC335),
                yolk_rim: rgb(0xFFC335),
                capsule: rgb(0xF1F0EC),
                capsule_text: rgb(0x10292D),
                capsule_muted: rgb(0x4C6063),
                panel: rgb(0x2E2D32),
                danger: rgb(0xFF9A85),
            }
        } else {
            Pal {
                dark,
                land: rgb(0xF6F7F6),
                land_strip: rgb(0xE8EBEA),
                ink: rgb(0x10292D),
                muted: rgb(0x42585B),
                coast: rgb(0xFFFFFF),
                depth: rgb(0x5FA79D),
                yolk: rgb(0xFFBE1A),
                yolk_rim: rgb(0xB87900),
                capsule: rgb(0x10292D),
                capsule_text: rgb(0xF6F7F6),
                capsule_muted: rgb(0xA9BCBC),
                panel: rgb(0xFFFFFF),
                danger: rgb(0xA92F1B),
            }
        }
    }

    /// Behind buttons and pills.
    pub fn quiet(&self, hovered: bool) -> Color32 {
        self.ink.gamma_multiply(if self.dark { 0.10 } else { 0.07 } + if hovered { 0.05 } else { 0.0 })
    }

    pub fn tint(&self, i: usize) -> Tint {
        TINTS[i % TINTS.len()][self.dark as usize]
    }

    /// This computer.
    pub fn land_tint(&self) -> Tint {
        if self.dark {
            Tint { water: self.land, strip: self.land_strip, mark: rgb(0x7F8C90), back: rgb(0x4F5559) }
        } else {
            Tint { water: self.land, strip: self.land_strip, mark: rgb(0x5B7476), back: rgb(0x384849) }
        }
    }
}

/// The colours of a place.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tint {
    pub water: Color32,
    pub strip: Color32,
    pub mark: Color32,
    /// The back of a folder.
    pub back: Color32,
}

const fn t(water: u32, strip: u32, mark: u32, back: u32) -> Tint {
    Tint { water: rgb(water), strip: rgb(strip), mark: rgb(mark), back: rgb(back) }
}

/// Glacier, lilac, sky, rose, moss, sand: light and dark.
const TINTS: [[Tint; 2]; 6] = [
    [t(0xBFE2DB, 0xA6D3CB, 0x2C6F6C, 0x1B4543), t(0x0E4349, 0x0A353A, 0x4FA79F, 0x2D7372)],
    [t(0xDCD3F0, 0xD2C5E8, 0x74479C, 0x482C61), t(0x3B3157, 0x2E2644, 0xC7A3EC, 0x7E689F)],
    [t(0xC6DCF4, 0xB7CFED, 0x2F5DB0, 0x1D3A6D), t(0x1D3E61, 0x17304C, 0x8FB4F5, 0x5477A8)],
    [t(0xF4D0D6, 0xEFC1C9, 0xBE3B55, 0x762535), t(0x562D3C, 0x43232F, 0xF2899A, 0xA15969)],
    [t(0xD5E4B6, 0xC7D8A7, 0x4C6B1C, 0x2F4211), t(0x36461F, 0x2A3718, 0xA9CB6B, 0x6D8643)],
    [t(0xF1DCBB, 0xE9CDAA, 0xA24312, 0x642A0B), t(0x4F3920, 0x3E2C19, 0xF2A274, 0x9D6B47)],
];

// ------------------------------------------------------------------ fonts

pub const MEDIUM: &str = "medium";
pub const SEMI: &str = "semibold";

pub fn regular(size: f32) -> FontId {
    FontId::proportional(size)
}
pub fn medium(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(MEDIUM.into()))
}
pub fn semi(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(SEMI.into()))
}

/// The fonts, with Fira Sans for everything in the new layout. What it can't write comes
/// from the usual ones.
pub fn install_fonts(ctx: &egui::Context, future: bool) {
    let mut f = egui::FontDefinitions::default();
    let all: [(&str, &'static [u8]); 3] = [
        ("fira", include_bytes!("../../../assets/fonts/FiraSans-Regular.ttf")),
        ("fira-medium", include_bytes!("../../../assets/fonts/FiraSans-Medium.ttf")),
        ("fira-semibold", include_bytes!("../../../assets/fonts/FiraSans-SemiBold.ttf")),
    ];
    for (n, bytes) in all {
        f.font_data.insert(n.into(), Arc::new(egui::FontData::from_static(bytes)));
    }
    let usual = f.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let with = |n: &str| std::iter::once(n.to_string()).chain(usual.iter().cloned()).collect::<Vec<_>>();
    f.families.insert(FontFamily::Name(MEDIUM.into()), with("fira-medium"));
    f.families.insert(FontFamily::Name(SEMI.into()), with("fira-semibold"));
    if future {
        f.families.insert(FontFamily::Proportional, with("fira"));
    }
    ctx.set_fonts(f);
}

/// Windows, menus and questions in the style of the new layout.
pub fn style(s: &mut egui::Style, p: &Pal) {
    use egui::TextStyle::*;
    for (k, f) in [(Small, regular(12.0)), (Body, regular(14.0)), (Button, medium(14.0)), (Heading, semi(20.0))] {
        s.text_styles.insert(k, f);
    }
    s.spacing.button_padding = vec2(14.0, 7.0);
    s.spacing.interact_size.y = 32.0;
    s.spacing.item_spacing = vec2(8.0, 6.0);
    s.spacing.menu_margin = egui::Margin::same(8);
    s.spacing.window_margin = egui::Margin::same(18);
    let v = &mut s.visuals;
    v.window_corner_radius = CornerRadius::same(22);
    v.menu_corner_radius = CornerRadius::same(16);
    v.window_fill = p.panel;
    v.panel_fill = p.panel;
    v.window_stroke = Stroke::NONE;
    v.window_shadow = egui::Shadow { offset: [0, 8], blur: 30, spread: 0, color: Color32::from_black_alpha(if p.dark { 110 } else { 45 }) };
    v.popup_shadow = egui::Shadow { offset: [0, 5], blur: 18, spread: 0, color: Color32::from_black_alpha(if p.dark { 100 } else { 38 }) };
    v.extreme_bg_color = if p.dark { rgb(0x232226) } else { rgb(0xEEF2F1) };
    v.text_edit_bg_color = None;
    v.faint_bg_color = p.quiet(false);
    v.hyperlink_color = if p.dark { rgb(0x5FB3AD) } else { rgb(0x2C6F6C) };
    v.selection.bg_fill = if p.dark { rgb(0x2F6E6B) } else { rgb(0xBFE2DB) };
    v.selection.stroke = Stroke::new(1.0, p.ink);
    let w = &mut v.widgets;
    for x in [&mut w.inactive, &mut w.hovered, &mut w.active, &mut w.open, &mut w.noninteractive] {
        x.corner_radius = CornerRadius::same(12);
        x.bg_stroke = Stroke::NONE;
        x.fg_stroke = Stroke::new(1.6, p.ink);
        x.expansion = 0.0;
    }
    w.noninteractive.bg_stroke = Stroke::new(1.0, p.ink.gamma_multiply(0.10));
    w.noninteractive.fg_stroke.width = 1.0;
    w.inactive.weak_bg_fill = p.quiet(false);
    w.inactive.bg_fill = p.ink.gamma_multiply(0.12);
    w.hovered.weak_bg_fill = p.quiet(true);
    w.hovered.bg_fill = p.ink.gamma_multiply(0.18);
    w.active.weak_bg_fill = p.ink.gamma_multiply(0.20);
    w.active.bg_fill = p.ink.gamma_multiply(0.24);
    w.open.weak_bg_fill = p.quiet(true);
}

// ------------------------------------------------------------------ strokes and fills

/// egui ends lines flat: put dots at the ends and corners.
pub fn round_line(p: &Painter, pts: &[Pos2], w: f32, c: Color32) {
    match pts {
        [] => {}
        [one] => {
            p.circle_filled(*one, w / 2.0, c);
        }
        _ => {
            p.add(PathShape { points: pts.to_vec(), closed: false, fill: Color32::TRANSPARENT, stroke: PathStroke::new(w, c) });
            if c.a() == 255 && pts.len() < 12 {
                pts.iter().for_each(|x| {
                    p.circle_filled(*x, w / 2.0, c);
                });
            }
        }
    }
}

/// A filled strip between two lines, for shapes that aren't convex.
pub fn band(p: &Painter, a: &[Pos2], b: &[Pos2], c: Color32) {
    let mut m = Mesh::default();
    for (x, y) in a.iter().zip(b) {
        let n = m.vertices.len() as u32;
        for v in [x, y] {
            m.vertices.push(Vertex { pos: *v, uv: egui::epaint::WHITE_UV, color: c });
        }
        if n >= 2 {
            m.indices.extend([n - 2, n - 1, n, n - 1, n, n + 1]);
        }
    }
    p.add(Shape::mesh(m));
}

fn place(outline: Outline, at: Pos2, d: f32) -> Vec<Pos2> {
    outline.iter().map(|(x, y)| at + vec2(*x, *y) * d).collect()
}

fn filled(p: &Painter, outline: Outline, at: Pos2, d: f32, c: Color32, rim: Stroke) {
    p.add(PathShape::convex_polygon(place(outline, at, d), c, rim));
}

/// Dots along a line, in one piece.
pub fn dots(p: &Painter, pts: impl Iterator<Item = Pos2>, r: f32, c: Color32) {
    let mut m = Mesh::default();
    let clip = p.clip_rect();
    for at in pts.filter(|x| clip.contains(*x)) {
        let n = m.vertices.len() as u32;
        for k in 0..8 {
            let a = std::f32::consts::TAU * k as f32 / 8.0;
            m.vertices.push(Vertex { pos: at + vec2(a.cos(), a.sin()) * r, uv: egui::epaint::WHITE_UV, color: c });
        }
        (1..7).for_each(|k| m.indices.extend([n, n + k, n + k + 1]));
    }
    p.add(Shape::mesh(m));
}

// ------------------------------------------------------------------ the coast

#[derive(Debug, Clone, Copy)]
pub struct Bulge {
    pub at: f32,
    pub height: f32,
    pub radius: f32,
}

/// Where land ends and water begins.
#[derive(Debug, Clone)]
pub struct Coast {
    pub base: f32,
    pub amp: f32,
    pub bulges: [Bulge; 2],
    /// Below this it's straight, so half way across is half way there.
    pub straight: f32,
}

impl Coast {
    pub fn x(&self, y: f32, off: f32) -> f32 {
        let mut x = self.base + off;
        let calm = (1.0 - (y - self.straight + 110.0) / 110.0).clamp(0.0, 1.0);
        let calm = calm * calm * (3.0 - 2.0 * calm);
        x += self.amp * calm * (1.0 - off / 110.0) * (15.0 * (y / 92.0 + 0.5).sin() + 6.0 * (y / 37.0 + 2.0).sin());
        for b in &self.bulges {
            x += (1.0 - off / 170.0) * b.height * calm * (-((y - b.at) / b.radius).powi(2)).exp();
        }
        x
    }

    pub fn line(&self, top: f32, bottom: f32, off: f32) -> Vec<Pos2> {
        let n = ((bottom - top) / 4.0).ceil().max(1.0) as usize;
        (0..=n).map(|i| top + (bottom - top) * i as f32 / n as f32).map(|y| pos2(self.x(y, off), y)).collect()
    }
}

/// Both shores, from edge to edge.
pub fn shores(p: &Painter, pal: &Pal, r: Rect, coast: &Coast, strip: f32, left: Tint, right: Tint, left_is_water: bool) {
    let top = r.top() - 4.0;
    p.rect_filled(r, 0.0, left.water);
    let edge = coast.line(top, r.bottom() + 4.0, 0.0);
    let wall: Vec<Pos2> = edge.iter().map(|q| pos2(r.right(), q.y)).collect();
    band(p, &edge, &wall, right.water);
    let depth = |c: Color32, off: f32, a: f32| {
        p.add(PathShape::line(coast.line(top, strip, off), Stroke::new(1.6, c.gamma_multiply(a))));
    };
    for (off, a) in [(13.0, 0.55), (28.0, 0.32), (46.0, 0.17)] {
        depth(right.mark, off, a * 0.8);
        if left_is_water {
            depth(left.mark, -off, a * 0.6);
        }
    }
    if strip < r.bottom() {
        let edge = coast.line(strip, r.bottom() + 4.0, 0.0);
        let side = |x: f32| edge.iter().map(|q| pos2(x, q.y)).collect::<Vec<_>>();
        band(p, &side(r.left()), &edge, left.strip);
        band(p, &edge, &side(r.right()), right.strip);
    }
    p.add(PathShape::line(edge, Stroke::new(3.0, pal.coast)));
}

// ------------------------------------------------------------------ pebbles

/// What a file is, as far as it matters for how it looks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    Picture,
    Document,
    Code,
    Sound,
    Video,
    Archive,
    Other,
}

impl Kind {
    pub fn of(name: &str) -> Kind {
        let ext = name.rsplit_once('.').map(|(_, e)| e.to_lowercase()).unwrap_or_default();
        match ext.as_str() {
            "jpg" | "jpeg" | "png" | "gif" | "webp" | "avif" | "heic" | "svg" | "bmp" | "tif" | "tiff" | "ico" | "raw" | "cr2" | "nef" | "arw" | "dng" | "psd" | "xcf" | "kra" | "ai" | "eps" => Kind::Picture,
            "txt" | "md" | "pdf" | "doc" | "docx" | "odt" | "rtf" | "xls" | "xlsx" | "ods" | "csv" | "ppt" | "pptx" | "odp" | "epub" | "tex" | "log" | "pages" | "numbers" | "key" => Kind::Document,
            "html" | "htm" | "css" | "scss" | "js" | "mjs" | "ts" | "tsx" | "jsx" | "php" | "py" | "rb" | "rs" | "go" | "c" | "h" | "cpp" | "hpp" | "cs" | "java" | "kt" | "swift" | "lua" | "pl" | "sh" | "bash" | "zsh"
            | "fish" | "bat" | "ps1" | "sql" | "json" | "xml" | "yml" | "yaml" | "toml" | "ini" | "conf" | "cfg" | "env" | "vue" | "svelte" | "twig" | "htaccess" | "service" => Kind::Code,
            "mp3" | "wav" | "flac" | "ogg" | "opus" | "m4a" | "aac" | "wma" | "aiff" | "mid" => Kind::Sound,
            "mp4" | "mkv" | "mov" | "avi" | "webm" | "m4v" | "mpg" | "mpeg" | "wmv" | "flv" | "ts2" => Kind::Video,
            "zip" | "gz" | "tgz" | "xz" | "bz2" | "zst" | "7z" | "rar" | "tar" | "iso" | "img" | "dmg" | "deb" | "rpm" | "jar" | "apk" | "appimage" => Kind::Archive,
            _ => Kind::Other,
        }
    }

    pub fn hue(self, dark: bool) -> Color32 {
        let (l, d) = match self {
            Kind::Picture => (0xBE3B55, 0xF2899A),
            Kind::Document => (0x2F5DB0, 0x8FB4F5),
            Kind::Code => (0x23774A, 0x7ED3A0),
            Kind::Sound => (0x74479C, 0xC7A3EC),
            Kind::Video => (0xA24312, 0xF2A274),
            Kind::Archive => (0x70552F, 0xD6B98C),
            Kind::Other => (0x4F6063, 0xB4C2C4),
        };
        rgb(if dark { d } else { l })
    }

    fn outline(self) -> Outline {
        match self {
            Kind::Picture => o::PICTURE,
            Kind::Document => o::DOCUMENT,
            Kind::Code => o::CODE,
            Kind::Sound => o::SOUND,
            Kind::Video => o::VIDEO,
            Kind::Archive => o::ARCHIVE,
            Kind::Other => o::OTHER,
        }
    }
}

/// The sign on a pebble. `k` is 1 for a pebble of 34 points.
pub fn sign(p: &Painter, kind: Kind, at: Pos2, k: f32, w: f32, c: Color32) {
    let l = |pts: &[(f32, f32)]| round_line(p, &pts.iter().map(|(x, y)| at + vec2(*x, *y) * k).collect::<Vec<_>>(), w, c);
    match kind {
        Kind::Picture => {
            l(&[(-9.0, 5.0), (-3.0, -3.0), (1.5, 2.0), (4.0, -0.5), (9.0, 5.0)]);
            p.circle_filled(at + vec2(6.0, -5.0) * k, 1.9 * k, c);
        }
        Kind::Document => {
            l(&[(-5.0, -6.0), (5.0, -6.0)]);
            l(&[(-5.0, 0.0), (5.0, 0.0)]);
            l(&[(-5.0, 6.0), (1.0, 6.0)]);
        }
        Kind::Code => {
            l(&[(-3.0, -5.0), (-8.0, 0.0), (-3.0, 5.0)]);
            l(&[(3.0, -5.0), (8.0, 0.0), (3.0, 5.0)]);
        }
        Kind::Sound => [(-7.0, 2.0), (-2.3, 6.5), (2.3, 3.5), (7.0, 5.0)].iter().for_each(|(x, h)| l(&[(*x, -h), (*x, *h)])),
        Kind::Video => {
            let t = [(-4.0, -5.5), (6.0, 0.0), (-4.0, 5.5)].iter().map(|(x, y)| at + vec2(*x, *y) * k).collect();
            p.add(PathShape::convex_polygon(t, c, Stroke::new(1.5 * k, c)));
        }
        Kind::Archive => {
            l(&[(-10.0, -3.0), (10.0, -3.0)]);
            l(&[(0.0, -3.0), (0.0, 4.0)]);
        }
        Kind::Other => {
            p.circle_filled(at, 2.2 * k, c);
        }
    }
}

/// How a pebble looks at this moment.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum State {
    Lying,
    InHand,
    /// It's on its way to here.
    Coming,
    /// Cut, or on its way from here.
    Leaving,
}

/// Size by how large the file is.
pub fn diameter(size: Option<u64>) -> f32 {
    match size {
        Some(s) if s >= 100_000_000 => 39.0,
        Some(s) if s >= 5_000_000 => 34.0,
        Some(s) if s >= 100_000 => 29.0,
        _ => 24.0,
    }
}

/// `scale`: 1 in the list. `under`: the colour it lies on.
pub fn pebble(p: &Painter, pal: &Pal, kind: Kind, at: Pos2, d: f32, state: State, under: Color32) {
    let hue = kind.hue(pal.dark);
    let (fill, glyph, rim) = match state {
        State::Lying => (hue, if pal.dark { rgb(0x1B1A1D) } else { rgb(0xFFFFFF) }, Stroke::NONE),
        State::InHand => (ON_YOLK, pal.yolk, Stroke::NONE),
        State::Coming => (under, pal.muted, Stroke::new(1.6, pal.yolk_rim)),
        State::Leaving => (mix(hue, under, 0.62), mix(hue, under, 0.05), Stroke::NONE),
    };
    filled(p, kind.outline(), at, d, fill, rim);
    let k = d / 34.0;
    sign(p, kind, at, k, 1.9 * k.max(0.72), glyph);
}

// ------------------------------------------------------------------ folders

/// The lip of a pocket: its upper edge is a wave.
fn lip(p: &Painter, at: Pos2, s: f32, c: Color32, wide: f32, up: f32, wave: f32, down: f32) {
    let top: Vec<Pos2> = (0..=16).map(|i| i as f32 / 16.0).map(|u| at + vec2(-wide / 2.0 + wide * u, up + wave * (6.0 * u + 0.4).sin()) * s).collect();
    let low: Vec<Pos2> = top.iter().map(|q| pos2(q.x, at.y + (down - 9.0) * s)).collect();
    band(p, &top, &low, c);
    p.add(PathShape::line(top, Stroke::new(1.0, c)));
    let r = Rect::from_min_max(at + vec2(-wide / 2.0, down - 9.5) * s, at + vec2(wide / 2.0, down) * s);
    let n = (9.0 * s) as u8;
    p.rect_filled(r, CornerRadius { nw: 0, ne: 0, sw: n, se: n }, c);
}

/// A folder. The stones in it are only drawn when it's known what's inside.
pub fn pocket(p: &Painter, pal: &Pal, at: Pos2, s: f32, tint: Tint, inside: &[Kind], faint: bool) {
    let f = |c: Color32| if faint { mix(c, tint.water, 0.55) } else { c };
    p.rect_filled(Rect::from_min_size(at + vec2(-19.0, -15.0) * s, vec2(38.0, 32.0) * s), 9.0 * s, f(tint.back));
    let spots = [(-9.5, -8.0, 6.2), (9.5, -7.5, 6.2), (0.0, -10.0, 7.2)];
    for ((x, y, r), k) in spots.iter().zip(inside) {
        let c = if pal.dark { k.hue(true) } else { mix(k.hue(false), Color32::WHITE, 0.34) };
        p.circle(at + vec2(*x, *y) * s, r * s, f(c), Stroke::new(1.6 * s, f(tint.back)));
    }
    lip(p, at, s, f(tint.mark), 38.0, -3.0, 2.2, 17.0);
}

/// A folder that takes what's in the hand.
pub fn open_pocket(p: &Painter, pal: &Pal, at: Pos2, carried: &[Kind]) {
    p.rect_filled(Rect::from_min_size(at + vec2(-24.0, -15.0), vec2(48.0, 36.0)), 11.0, rgb(0x1F4A50));
    stones(p, pal, at, carried);
    lip(p, at, 1.0, ON_YOLK, 52.0, 1.0, 2.6, 21.0);
}

/// Up to three things that are being carried.
pub fn stones(p: &Painter, pal: &Pal, at: Pos2, carried: &[Kind]) {
    let spots: &[(f32, f32)] = match carried.len() {
        0 | 1 => &[(0.0, -13.0)],
        2 => &[(-9.0, -12.0), (9.0, -13.0)],
        _ => &[(-16.0, -11.0), (16.0, -11.0), (0.0, -15.0)],
    };
    for ((x, y), k) in spots.iter().zip(carried) {
        let c = at + vec2(*x, *y);
        filled(p, k.outline(), c, 25.4, pal.yolk, Stroke::new(8.0, pal.yolk));
        pebble(p, pal, *k, c, 25.4, State::Lying, pal.yolk);
    }
}

// ------------------------------------------------------------------ the penguin

pub fn penguin(p: &Painter, pal: &Pal, at: Pos2, s: f32, to_left: bool) {
    let m = if to_left { -1.0 } else { 1.0 };
    let put = |x: f32, y: f32| at + vec2(x * m, y) * s;
    let yellow = rgb(0xFFBE1A);
    for x in [-6.0, 7.0] {
        p.add(egui::epaint::EllipseShape::filled(put(x, 25.0), vec2(6.0, 2.8) * s, yellow));
    }
    let shape = |o: Outline| o.iter().map(|(x, y)| put(*x, *y)).collect::<Vec<_>>();
    p.add(PathShape::convex_polygon(shape(o::BODY), rgb(0x10292D), if pal.dark { Stroke::new(1.6, rgb(0x7CCBC2)) } else { Stroke::NONE }));
    p.add(PathShape::convex_polygon(shape(o::BELLY), rgb(0xF6F7F6), Stroke::NONE));
    p.add(PathShape::convex_polygon(shape(o::BIB), yellow, Stroke::NONE));
    p.add(PathShape::convex_polygon(vec![put(8.0, -20.0), put(19.0, -15.5), put(8.0, -12.5)], yellow, Stroke::new(2.0 * s, yellow)));
    p.circle_filled(put(5.0, -19.0), 2.1 * s, rgb(0xF6F7F6));
}

// ------------------------------------------------------------------ islands

/// The outline of an island in this box. `v` picks one of four shapes.
pub fn island(r: Rect, v: usize, grow: f32) -> Vec<Pos2> {
    let (lop, e, rot) = [(0.02, 3.4, -1.5f32), (-0.03, 3.0, 1.2), (0.03, 3.8, -0.8), (-0.02, 3.2, 1.8)][v % 4];
    let (rx, ry) = (r.width() / 2.0 + grow, r.height() / 2.0 + grow);
    let (sin, cos) = rot.to_radians().sin_cos();
    // More points where the corners are.
    (0..72)
        .map(|i| {
            let a = std::f32::consts::TAU * (i as f32 + 0.5) / 72.0;
            let f = |v: f32| v.signum() * v.abs().powf(2.0 / e);
            let (x, y) = (rx * f(a.cos()), ry * f(a.sin()));
            let x = x * (1.0 + lop * y / ry);
            r.center() + vec2(x * cos - y * sin, x * sin + y * cos)
        })
        .collect()
}

/// Points at even distances along a closed line.
pub fn along(outline: &[Pos2], every: f32) -> Vec<Pos2> {
    let mut out = Vec::new();
    let mut left = 0.0;
    for (i, a) in outline.iter().enumerate() {
        let b = outline[(i + 1) % outline.len()];
        let len = a.distance(b);
        while left < len {
            out.push(*a + (b - *a) * (left / len.max(0.001)));
            left += every;
        }
        left -= len;
    }
    out
}

// ------------------------------------------------------------------ small signs

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Sign {
    Find,
    Plus,
    Computer,
    More,
    NewFolder,
    Close,
    Lines,
    Pebbles,
}

/// `under`: the colour behind it.
pub fn icon(p: &Painter, s: Sign, at: Pos2, c: Color32, under: Color32) {
    let l = |pts: &[(f32, f32)]| round_line(p, &pts.iter().map(|(x, y)| at + vec2(*x, *y)).collect::<Vec<_>>(), 1.9, c);
    let pen = Stroke::new(1.9, c);
    match s {
        Sign::Find => {
            p.circle_stroke(at + vec2(-1.5, -1.5), 5.6, pen);
            l(&[(2.8, 2.8), (7.0, 7.0)]);
        }
        Sign::Plus => {
            l(&[(-6.0, 0.0), (6.0, 0.0)]);
            l(&[(0.0, -6.0), (0.0, 6.0)]);
        }
        Sign::Computer => {
            p.rect_stroke(Rect::from_min_size(at + vec2(-8.0, -7.0), vec2(16.0, 10.5)), 2.5, pen, StrokeKind::Middle);
            l(&[(-10.0, 7.0), (10.0, 7.0)]);
        }
        Sign::More => [-6.0, 0.0, 6.0].iter().for_each(|x| {
            p.circle_filled(at + vec2(*x, 0.0), 1.7, c);
        }),
        Sign::NewFolder => {
            p.rect_stroke(Rect::from_min_size(at + vec2(-9.0, -7.0), vec2(15.0, 14.0)), 4.0, pen, StrokeKind::Middle);
            p.circle_filled(at + vec2(7.0, 6.0), 6.5, under);
            l(&[(3.5, 6.0), (10.5, 6.0)]);
            l(&[(7.0, 2.5), (7.0, 9.5)]);
        }
        Sign::Close => {
            l(&[(-4.5, -4.5), (4.5, 4.5)]);
            l(&[(4.5, -4.5), (-4.5, 4.5)]);
        }
        Sign::Lines => [-5.0, 0.0, 5.0].iter().for_each(|y| l(&[(-7.0, *y), (7.0, *y)])),
        Sign::Pebbles => [(-4.5, -4.5, 3.4), (4.5, -3.8, 2.8), (-4.0, 4.6, 2.8), (4.8, 4.8, 3.4)].iter().for_each(|(x, y, r)| {
            p.circle_stroke(at + vec2(*x, *y), *r, Stroke::new(1.7, c));
        }),
    }
}

/// Text that's cut with an ellipsis when there's no room. `y` is the baseline. Gives how wide
/// it became.
pub fn text(p: &Painter, x: f32, y: f32, s: &str, font: FontId, c: Color32, room: f32) -> f32 {
    let mut job = egui::text::LayoutJob::simple_singleline(s.to_string(), font, c);
    job.wrap = egui::text::TextWrapping::truncate_at_width(room.max(8.0));
    let g = p.layout_job(job);
    let (w, base) = (g.size().x, g.rows.first().and_then(|r| r.glyphs.first().map(|g| g.pos.y)).unwrap_or(g.size().y * 0.78));
    p.galley(pos2(x, y - base), g, c);
    w
}

pub fn width(p: &Painter, s: &str, font: FontId) -> f32 {
    p.layout_no_wrap(s.to_string(), font, Color32::WHITE).size().x
}

/// The soft edge around a panel.
pub fn shadow(p: &Painter, r: Rect, radius: f32, dark: bool) {
    p.add(egui::Shadow { offset: [0, 6], blur: 26, spread: 0, color: Color32::from_black_alpha(if dark { 110 } else { 46 }) }.as_shape(r, radius));
}

pub fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}
