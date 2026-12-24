//! Vector icons painted with egui shapes (no icon font needed, crisp at any scale).

use egui::{epaint::PathShape, pos2, Color32, Painter, Pos2, Rect, Stroke, Vec2};
use std::f32::consts::{PI, TAU};

#[allow(dead_code)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Globe,
    Refresh,
    Pencil,
    Upload,
    Download,
    Transfers,
    Eject,
    Gear,
    Book,
    Clock,
    Back,
    Forward,
    Up,
    Search,
    Folder,
    File,
    Stop,
    Remove,
    Broom,
    Play,
    OpenFile,
    ShowFolder,
    Lock,
    Unlock,
    Plus,
    Minus,
    Caret,
    SortUp,
    SortDown,
    Sync,
    Home,
    TwoPanes,
    Trash,
    ArrowUp,
    ArrowDown,
    Copy,
}

struct Pen<'a> {
    p: &'a Painter,
    r: Rect,
    s: Stroke,
}

impl Pen<'_> {
    /// Map unit coordinates (0..1) into the icon rect.
    fn at(&self, x: f32, y: f32) -> Pos2 {
        pos2(self.r.min.x + x * self.r.width(), self.r.min.y + y * self.r.height())
    }
    fn u(&self) -> f32 {
        self.r.width().min(self.r.height())
    }
    fn line(&self, pts: &[(f32, f32)]) {
        let v: Vec<Pos2> = pts.iter().map(|&(x, y)| self.at(x, y)).collect();
        self.p.add(PathShape::line(v, self.s));
    }
    fn closed(&self, pts: &[(f32, f32)], fill: Color32) {
        let v: Vec<Pos2> = pts.iter().map(|&(x, y)| self.at(x, y)).collect();
        self.p.add(PathShape::convex_polygon(v, fill, self.s));
    }
    fn filled(&self, pts: &[(f32, f32)], fill: Color32) {
        let v: Vec<Pos2> = pts.iter().map(|&(x, y)| self.at(x, y)).collect();
        self.p.add(PathShape::convex_polygon(v, fill, Stroke::NONE));
    }
    fn circle(&self, x: f32, y: f32, r: f32) {
        self.p.circle_stroke(self.at(x, y), r * self.u(), self.s);
    }
    fn arc(&self, cx: f32, cy: f32, r: f32, a0: f32, a1: f32) -> Vec<Pos2> {
        let n = 24;
        let c = self.at(cx, cy);
        let rr = r * self.u();
        let v: Vec<Pos2> = (0..=n).map(|i| {
            let a = a0 + (a1 - a0) * i as f32 / n as f32;
            c + Vec2::new(a.cos(), a.sin()) * rr
        }).collect();
        self.p.add(PathShape::line(v.clone(), self.s));
        v
    }
    fn arrow_head(&self, tip: Pos2, dir: Vec2, size: f32) {
        let d = dir.normalized();
        let n = Vec2::new(-d.y, d.x);
        let base = tip - d * size;
        self.p.add(PathShape::convex_polygon(vec![tip, base + n * size * 0.6, base - n * size * 0.6], self.s.color, Stroke::NONE));
    }
}

pub fn paint(painter: &Painter, rect: Rect, icon: Icon, color: Color32) {
    let w = (rect.width() / 13.0).clamp(1.2, 2.2);
    let pen = Pen { p: painter, r: rect, s: Stroke::new(w, color) };
    let bg = pal::bg();
    match icon {
        Icon::Globe => {
            pen.circle(0.5, 0.5, 0.42);
            // Meridian ellipse.
            let c = pen.at(0.5, 0.5);
            let (rx, ry) = (0.18 * pen.u(), 0.42 * pen.u());
            let v: Vec<Pos2> = (0..=32).map(|i| { let a = TAU * i as f32 / 32.0; c + Vec2::new(a.cos() * rx, a.sin() * ry) }).collect();
            painter.add(PathShape::line(v, pen.s));
            pen.line(&[(0.5, 0.08), (0.5, 0.92)]);
            pen.line(&[(0.08, 0.5), (0.92, 0.5)]);
            pen.line(&[(0.17, 0.28), (0.83, 0.28)]);
            pen.line(&[(0.17, 0.72), (0.83, 0.72)]);
        }
        Icon::Refresh => {
            let v = pen.arc(0.5, 0.5, 0.36, -PI * 0.35, PI * 1.45);
            let n = v.len();
            pen.arrow_head(v[n - 1] + (v[n - 1] - v[n - 2]).normalized() * w * 2.5, v[n - 1] - v[n - 2], 0.22 * pen.u());
        }
        Icon::Pencil => {
            pen.closed(&[(0.22, 0.62), (0.62, 0.22), (0.78, 0.38), (0.38, 0.78)], Color32::TRANSPARENT);
            pen.closed(&[(0.22, 0.62), (0.38, 0.78), (0.16, 0.84)], color);
            pen.line(&[(0.54, 0.30), (0.70, 0.46)]);
        }
        Icon::Upload | Icon::Download => {
            let up = icon == Icon::Upload;
            let (a, b) = if up { (0.66, 0.14) } else { (0.14, 0.66) };
            pen.line(&[(0.5, a), (0.5, b + if up { 0.12 } else { -0.12 })]);
            pen.arrow_head(pen.at(0.5, b), if up { Vec2::new(0.0, -1.0) } else { Vec2::new(0.0, 1.0) }, 0.24 * pen.u());
            pen.line(&[(0.16, 0.66), (0.16, 0.86), (0.84, 0.86), (0.84, 0.66)]);
        }
        Icon::Transfers => {
            pen.line(&[(0.34, 0.86), (0.34, 0.30)]);
            pen.arrow_head(pen.at(0.34, 0.12), Vec2::new(0.0, -1.0), 0.22 * pen.u());
            pen.line(&[(0.66, 0.14), (0.66, 0.70)]);
            pen.arrow_head(pen.at(0.66, 0.88), Vec2::new(0.0, 1.0), 0.22 * pen.u());
        }
        Icon::Eject => {
            pen.filled(&[(0.5, 0.14), (0.86, 0.56), (0.14, 0.56)], color);
            pen.filled(&[(0.14, 0.70), (0.86, 0.70), (0.86, 0.84), (0.14, 0.84)], color);
        }
        Icon::Gear => {
            let c = pen.at(0.5, 0.5);
            let u = pen.u();
            for i in 0..8 {
                let a = TAU * i as f32 / 8.0;
                let d = Vec2::new(a.cos(), a.sin());
                painter.line_segment([c + d * 0.30 * u, c + d * 0.44 * u], Stroke::new(w * 2.2, color));
            }
            painter.circle_stroke(c, 0.30 * u, Stroke::new(w * 1.4, color));
            painter.circle_stroke(c, 0.11 * u, pen.s);
        }
        Icon::Book => {
            pen.closed(&[(0.5, 0.24), (0.5, 0.86), (0.10, 0.80), (0.10, 0.18)], Color32::TRANSPARENT);
            pen.closed(&[(0.5, 0.24), (0.90, 0.18), (0.90, 0.80), (0.5, 0.86)], Color32::TRANSPARENT);
            pen.line(&[(0.20, 0.36), (0.40, 0.39)]);
            pen.line(&[(0.20, 0.50), (0.40, 0.53)]);
            pen.line(&[(0.60, 0.39), (0.80, 0.36)]);
            pen.line(&[(0.60, 0.53), (0.80, 0.50)]);
        }
        Icon::Clock => {
            pen.circle(0.5, 0.5, 0.40);
            pen.line(&[(0.5, 0.24), (0.5, 0.5), (0.68, 0.62)]);
        }
        Icon::Back => pen.line(&[(0.62, 0.20), (0.32, 0.5), (0.62, 0.80)]),
        Icon::Forward => pen.line(&[(0.38, 0.20), (0.68, 0.5), (0.38, 0.80)]),
        Icon::Up => {
            pen.line(&[(0.20, 0.58), (0.5, 0.28), (0.80, 0.58)]);
        }
        Icon::Search => {
            pen.circle(0.42, 0.42, 0.26);
            painter.line_segment([pen.at(0.62, 0.62), pen.at(0.86, 0.86)], Stroke::new(w * 1.5, color));
        }
        Icon::Folder | Icon::ShowFolder => {
            let (mut back, mut front) = (Color32::from_rgb(0xe0, 0xa8, 0x2e), Color32::from_rgb(0xff, 0xc8, 0x3d));
            if icon == Icon::ShowFolder && color == pal::disabled() {
                (back, front) = (color.gamma_multiply(0.6), color.gamma_multiply(0.4));
            }
            pen.filled(&[(0.06, 0.20), (0.40, 0.20), (0.48, 0.30), (0.94, 0.30), (0.94, 0.84), (0.06, 0.84)], back);
            pen.filled(&[(0.06, 0.38), (0.94, 0.38), (0.94, 0.84), (0.06, 0.84)], front);
            if icon == Icon::ShowFolder {
                // Dark on the yellow folder, in both themes.
                let ink = Color32::from_gray(60);
                painter.circle_stroke(pen.at(0.52, 0.58), 0.13 * pen.u(), Stroke::new(w, ink));
                painter.line_segment([pen.at(0.61, 0.68), pen.at(0.74, 0.80)], Stroke::new(w * 1.4, ink));
            }
        }
        Icon::File | Icon::OpenFile => {
            let edge = if color == pal::disabled() { color } else { pal::edge() };
            let s = Stroke::new(w * 0.8, edge);
            let v: Vec<Pos2> = [(0.20, 0.08), (0.62, 0.08), (0.82, 0.28), (0.82, 0.92), (0.20, 0.92)].iter().map(|&(x, y)| pen.at(x, y)).collect();
            painter.add(PathShape::convex_polygon(v, bg, s));
            painter.add(PathShape::line(vec![pen.at(0.62, 0.08), pen.at(0.62, 0.28), pen.at(0.82, 0.28)], s));
            if icon == Icon::OpenFile {
                // In the button's own colour, so it turns grey when there's nothing to open.
                pen.line(&[(0.32, 0.50), (0.70, 0.50)]);
                pen.line(&[(0.32, 0.64), (0.70, 0.64)]);
                pen.line(&[(0.32, 0.78), (0.56, 0.78)]);
            }
        }
        Icon::Stop => pen.filled(&[(0.24, 0.24), (0.76, 0.24), (0.76, 0.76), (0.24, 0.76)], color),
        Icon::Remove => {
            pen.line(&[(0.24, 0.24), (0.76, 0.76)]);
            pen.line(&[(0.76, 0.24), (0.24, 0.76)]);
        }
        Icon::Broom => {
            pen.line(&[(0.72, 0.10), (0.48, 0.52)]);
            pen.closed(&[(0.36, 0.46), (0.62, 0.60), (0.50, 0.90), (0.14, 0.72)], Color32::TRANSPARENT);
            pen.line(&[(0.30, 0.66), (0.24, 0.80)]);
            pen.line(&[(0.42, 0.70), (0.36, 0.86)]);
        }
        Icon::Play => pen.filled(&[(0.28, 0.16), (0.82, 0.5), (0.28, 0.84)], color),
        Icon::Lock | Icon::Unlock => {
            pen.filled(&[(0.20, 0.46), (0.80, 0.46), (0.80, 0.90), (0.20, 0.90)], color);
            if icon == Icon::Lock {
                pen.arc(0.5, 0.46, 0.20, PI, TAU);
            } else {
                pen.arc(0.70, 0.40, 0.18, PI * 1.05, TAU);
            }
            let x = if icon == Icon::Lock { 0.30 } else { 0.52 };
            pen.line(&[(x, 0.46), (x, 0.40)]);
            if icon == Icon::Lock {
                pen.line(&[(0.70, 0.46), (0.70, 0.40)]);
            }
        }
        Icon::Plus => {
            pen.line(&[(0.5, 0.20), (0.5, 0.80)]);
            pen.line(&[(0.20, 0.5), (0.80, 0.5)]);
        }
        Icon::Minus => pen.line(&[(0.20, 0.5), (0.80, 0.5)]),
        Icon::Caret => pen.filled(&[(0.22, 0.36), (0.78, 0.36), (0.5, 0.68)], color),
        Icon::SortUp => pen.filled(&[(0.25, 0.65), (0.75, 0.65), (0.5, 0.35)], color),
        Icon::SortDown => pen.filled(&[(0.25, 0.35), (0.75, 0.35), (0.5, 0.65)], color),
        Icon::Sync => {
            for (a0, a1) in [(-PI * 0.95, -PI * 0.15), (PI * 0.05, PI * 0.85)] {
                let v = pen.arc(0.5, 0.5, 0.36, a0, a1);
                let n = v.len();
                let dir = v[n - 1] - v[n - 2];
                pen.arrow_head(v[n - 1] + dir.normalized() * w * 2.5, dir, 0.22 * pen.u());
            }
        }
        Icon::Home => {
            pen.line(&[(0.08, 0.52), (0.5, 0.14), (0.92, 0.52)]);
            pen.line(&[(0.20, 0.44), (0.20, 0.86), (0.80, 0.86), (0.80, 0.44)]);
            pen.line(&[(0.42, 0.86), (0.42, 0.60), (0.58, 0.60), (0.58, 0.86)]);
        }
        Icon::Copy => {
            pen.line(&[(0.34, 0.30), (0.34, 0.12), (0.86, 0.12), (0.86, 0.68), (0.66, 0.68)]);
            pen.closed(&[(0.14, 0.32), (0.64, 0.32), (0.64, 0.88), (0.14, 0.88)], Color32::TRANSPARENT);
        }
        Icon::TwoPanes => {
            pen.closed(&[(0.10, 0.18), (0.90, 0.18), (0.90, 0.82), (0.10, 0.82)], Color32::TRANSPARENT);
            pen.line(&[(0.5, 0.18), (0.5, 0.82)]);
        }
        Icon::Trash => {
            pen.line(&[(0.16, 0.26), (0.84, 0.26)]);
            pen.line(&[(0.38, 0.26), (0.38, 0.14), (0.62, 0.14), (0.62, 0.26)]);
            pen.line(&[(0.24, 0.26), (0.30, 0.88), (0.70, 0.88), (0.76, 0.26)]);
            pen.line(&[(0.42, 0.42), (0.44, 0.72)]);
            pen.line(&[(0.58, 0.42), (0.56, 0.72)]);
        }
        Icon::ArrowUp | Icon::ArrowDown => {
            let up = icon == Icon::ArrowUp;
            let (tip, end) = if up { (0.10, 0.88) } else { (0.90, 0.12) };
            pen.line(&[(0.5, end), (0.5, if up { 0.30 } else { 0.70 })]);
            pen.arrow_head(pen.at(0.5, tip), Vec2::new(0.0, if up { -1.0 } else { 1.0 }), 0.34 * pen.u());
        }
    }
}

/// A small square icon button (path bar, bookmark bar).
pub fn icon_button(ui: &mut egui::Ui, icon: Icon, selected: bool, enabled: bool, tooltip: &str) -> egui::Response {
    let size = Vec2::splat(26.0);
    let (rect, resp) = ui.allocate_exact_size(size, if enabled { egui::Sense::click() } else { egui::Sense::hover() });
    let p = ui.painter();
    if selected {
        p.rect(rect, 3.0, pal::select_bg(), Stroke::new(1.0, pal::hover_stroke()), egui::StrokeKind::Inside);
    } else if enabled && resp.hovered() {
        p.rect(rect, 3.0, pal::hover_bg(), Stroke::new(1.0, pal::hover_stroke()), egui::StrokeKind::Inside);
    }
    let col = if enabled { pal::text() } else { pal::disabled() };
    paint(p, rect.shrink(6.0), icon, col);
    if tooltip.is_empty() { resp } else { resp.on_hover_text(tooltip) }
}

/// Colours for the light (Windows 11 style) and dark themes. Switched once per frame.
pub mod pal {
    use egui::Color32;
    use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

    static DARK: AtomicBool = AtomicBool::new(false);

    pub fn set_dark(d: bool) {
        DARK.store(d, Ordering::Relaxed);
    }
    fn dark() -> bool {
        DARK.load(Ordering::Relaxed)
    }
    fn pick(light: Color32, dark_c: Color32) -> Color32 {
        if dark() { dark_c } else { light }
    }

    /// Which look has the colours now. The Ocean theme has its own light and dark ones, the
    /// warehouse is always dark.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Look {
        Classic,
        Ocean,
        Hall,
    }

    static LOOK: AtomicU8 = AtomicU8::new(0);

    pub fn set_look(l: Look) {
        LOOK.store(l as u8, Ordering::Relaxed);
    }
    pub fn look() -> Look {
        match LOOK.load(Ordering::Relaxed) {
            1 => Look::Ocean,
            2 => Look::Hall,
            _ => Look::Classic,
        }
    }
    fn or_new(usual: Color32, light: u32, dark_c: u32, hall: u32) -> Color32 {
        let c = match look() {
            Look::Classic => return usual,
            Look::Ocean if dark() => dark_c,
            Look::Ocean => light,
            Look::Hall => hall,
        };
        Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8)
    }

    /// Window / list background.
    pub fn bg() -> Color32 { or_new(pick(Color32::WHITE, Color32::from_rgb(0x1f, 0x1f, 0x1f)), 0xFFFFFF, 0x2E2D32, 0x0E151E) }
    /// Main text.
    pub fn text() -> Color32 { or_new(pick(Color32::from_gray(20), Color32::from_gray(230)), 0x10292D, 0xF1F0EC, 0xE8F0FA) }
    /// Secondary text.
    pub fn muted() -> Color32 { or_new(pick(Color32::from_gray(0x60), Color32::from_gray(0xa8)), 0x42585B, 0xA8B9B8, 0xA0B0C4) }
    pub fn disabled() -> Color32 { or_new(pick(Color32::from_gray(175), Color32::from_gray(95)), 0xA3B1B2, 0x5E6566, 0x5C6878) }
    pub fn edge() -> Color32 { or_new(pick(Color32::from_gray(140), Color32::from_gray(150)), 0x7E9193, 0x8A9797, 0x74869B) }
    /// Accent for icons and links.
    pub fn accent() -> Color32 { or_new(pick(Color32::from_rgb(0x00, 0x78, 0xd4), Color32::from_rgb(0x4c, 0xb0, 0xff)), 0x2C6F6C, 0x5FB3AD, 0x8ECDFF) }
    /// Accent behind white text (buttons): same in both themes.
    pub fn accent_fill() -> Color32 { or_new(Color32::from_rgb(0x00, 0x67, 0xc0), 0x10292D, 0x2C7A75, 0x24659E) }
    pub fn danger_fill() -> Color32 { or_new(Color32::from_rgb(0xc4, 0x2b, 0x1c), 0xA92F1B, 0xA92F1B, 0xB9421A) }
    pub fn error() -> Color32 { or_new(pick(Color32::from_rgb(0xc4, 0x2b, 0x1c), Color32::from_rgb(0xff, 0x7b, 0x6e)), 0xA92F1B, 0xFF9A85, 0xFF8F5A) }
    pub fn success() -> Color32 { or_new(pick(Color32::from_rgb(0x10, 0x7c, 0x10), Color32::from_rgb(0x6c, 0xcb, 0x5f)), 0x23774A, 0x7ED3A0, 0x62E696) }
    pub fn select_bg() -> Color32 { or_new(pick(Color32::from_rgb(0xcc, 0xe8, 0xff), Color32::from_rgb(0x1d, 0x45, 0x6b)), 0xBFE2DB, 0x2F5C5A, 0x1E4262) }
    pub fn hover_bg() -> Color32 { or_new(pick(Color32::from_rgb(0xe5, 0xf3, 0xff), Color32::from_rgb(0x2a, 0x34, 0x40)), 0xE6F2EF, 0x3A3A40, 0x182636) }
    pub fn hover_stroke() -> Color32 { or_new(pick(Color32::from_rgb(0x99, 0xd1, 0xff), Color32::from_rgb(0x3d, 0x6e, 0x9e)), 0xA6D3CB, 0x4FA79F, 0x3D6E9E) }
    pub fn toolbar_bg() -> Color32 { or_new(pick(Color32::from_rgb(0xf3, 0xf3, 0xf3), Color32::from_rgb(0x2b, 0x2b, 0x2b)), 0xF1F4F3, 0x29282C, 0x121B26) }
    pub fn border() -> Color32 { or_new(pick(Color32::from_rgb(0xd9, 0xd9, 0xd9), Color32::from_rgb(0x40, 0x40, 0x40)), 0xDCE4E2, 0x3F3E44, 0x26374A) }
    /// Row separators.
    pub fn line() -> Color32 { or_new(pick(Color32::from_gray(235), Color32::from_gray(0x33)), 0xE8EDEC, 0x3A393F, 0x1B2734) }
    /// Progress bar track.
    pub fn track() -> Color32 { or_new(pick(Color32::from_gray(225), Color32::from_gray(0x44)), 0xDCE6E3, 0x46454B, 0x2A3848) }
}
