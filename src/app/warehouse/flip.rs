//! A glass pane that turns around its vertical axis when its contents change.
//! Works with any egui contents: at rest they are drawn untouched; while turning, their finished shapes are bent in perspective.
use crate::app::warehouse::view::Glass;
use egui::epaint::{ClippedPrimitive, ClippedShape, Primitive, Vertex};
use egui::{pos2, Color32, Id, Mesh, Pos2, Rect, Sense, Shape, Ui, UiBuilder};

/// 3x3 matrix, row by row; maps points on the flat pane to the screen.
pub type M3 = [f32; 9];
pub const FLAT: M3 = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0];

pub fn mul(a: &M3, b: &M3) -> M3 {
    let mut o = [0.0; 9];
    for r in 0..3 {
        for c in 0..3 {
            o[r * 3 + c] = (0..3).map(|k| a[r * 3 + k] * b[k * 3 + c]).sum();
        }
    }
    o
}
pub fn apply(m: &M3, p: Pos2) -> Pos2 {
    let w = m[6] * p.x + m[7] * p.y + m[8];
    pos2((m[0] * p.x + m[1] * p.y + m[2]) / w, (m[3] * p.x + m[4] * p.y + m[5]) / w)
}
pub fn inverse(m: &M3) -> M3 {
    let c = |a: usize, b: usize, c: usize, d: usize| m[a] * m[d] - m[b] * m[c];
    let k = [c(4, 5, 7, 8), -c(1, 2, 7, 8), c(1, 2, 4, 5), -c(3, 5, 6, 8), c(0, 2, 6, 8), -c(0, 2, 3, 5), c(3, 4, 6, 7), -c(0, 1, 6, 7), c(0, 1, 3, 4)];
    let det = m[0] * k[0] + m[1] * k[3] + m[2] * k[6];
    let det = if det.abs() < 1e-9 { 1e-9 } else { det };
    k.map(|v| v / det)
}
/// The pane turned by `turn` around its vertical and by `nod` around its horizontal axis, seen from in front.
pub fn turned(r: Rect, turn: f32, nod: f32) -> M3 {
    let (c, far) = (r.center(), r.width().max(r.height()) * 3.2);
    let ((st, ct), (sn, cn)) = (turn.sin_cos(), nod.sin_cos());
    let rot = [ct * far, 0.0, 0.0, st * sn * far, cn * far, 0.0, st * cn, -sn, far];
    mul(&mul(&[1.0, 0.0, c.x, 0.0, 1.0, c.y, 0.0, 0.0, 1.0], &rot), &[1.0, 0.0, -c.x, 0.0, 1.0, -c.y, 0.0, 0.0, 1.0])
}

#[derive(Clone, Default)]
struct Memory {
    face: u64,
    /// what was drawn last, and what turns away
    now: Vec<ClippedShape>,
    old: Vec<ClippedShape>,
    start: f64,
    from: f32,
    turning: bool,
    lean: [f32; 2],
}

pub struct Flip<'a> {
    pub glass: &'a Glass,
    pub radius: f32,
    pub edge: Option<Color32>,
    /// leans a little towards the mouse (for cards)
    pub tilt: bool,
    /// a short fade instead of turning, no leaning
    pub less_motion: bool,
    /// how long a turn takes
    pub secs: f32,
}
impl<'a> Flip<'a> {
    pub fn new(glass: &'a Glass) -> Self {
        Self { glass, radius: 14.0, edge: None, tilt: false, less_motion: false, secs: 0.45 }
    }
    /// Draws the pane and `add`'s contents in `rect`. When `face` differs from the last call, the pane turns over:
    /// the old contents on the way out, the new ones on the way in. The new contents take clicks at once.
    /// Glass panes inside the contents are left out while it turns.
    pub fn show<R>(&self, ui: &mut Ui, id: Id, rect: Rect, face: u64, add: impl FnOnce(&mut Ui, u64) -> R) -> R {
        let ctx = ui.ctx().clone();
        let (now, dt) = ctx.input(|i| (i.time, i.stable_dt.min(0.1)));
        let mut m = ctx.data(|d| d.get_temp::<Memory>(id)).unwrap_or(Memory { face, ..Default::default() });
        let secs = if self.less_motion { 0.16 } else { self.secs.max(0.01) };
        if m.turning && now - m.start >= secs as f64 {
            m.turning = false;
            m.old.clear();
        }
        if m.face != face {
            // turning again half way: go on from the present angle, with what can be seen right now
            let (angle, new_side) = self.angle(&m, now, secs);
            if new_side {
                m.old = std::mem::take(&mut m.now);
                m.from = angle;
                m.start = now;
            }
            m.face = face;
            m.turning = true;
        }
        let (turn, new_side) = self.angle(&m, now, secs);

        // the whole pane keeps the mouse away from what lies behind it
        let over = ui.interact(rect, id.with("pane"), Sense::click_and_drag()).contains_pointer();
        let mouse = ctx.input(|i| i.pointer.hover_pos()).filter(|_| over && self.tilt && !self.less_motion && !m.turning);
        let want = mouse.map_or([0.0; 2], |p| [(p.x - rect.center().x) / rect.width() * -0.11, (p.y - rect.center().y) / rect.height() * -0.09]);
        for (lean, want) in m.lean.iter_mut().zip(want) {
            *lean += (want - *lean) * (1.0 - (-9.0 * dt).exp());
            if (*lean - want).abs() < 0.0004 {
                *lean = want;
            } else {
                ctx.request_repaint();
            }
        }
        let flat = turn == 0.0 && m.lean == [0.0; 2];
        let shape = if self.less_motion || flat { FLAT } else { turned(rect, turn + m.lean[0], m.lean[1]) };
        let gleam = if self.less_motion { 0.0 } else { turn.sin().abs() };
        self.glass.pane_turned(ui.painter(), rect, self.radius, self.edge, &shape, gleam);

        let layer = ui.layer_id();
        let next = |ctx: &egui::Context| ctx.graphics_mut(|g| g.entry(layer).next_idx());
        let first = next(&ctx);
        let mut inner = ui.new_child(UiBuilder::new().max_rect(rect).id_salt((id, face)));
        inner.set_clip_rect(rect.intersect(ui.clip_rect()));
        let out = add(&mut inner, face);
        let last = next(&ctx);
        m.now = ctx.graphics(|g| g.get(layer).map(|l| l.all_entries().skip(first.0).take(last.0 - first.0).cloned().collect()).unwrap_or_default());
        if m.turning || !flat {
            ctx.graphics_mut(|g| (first.0..last.0).for_each(|i| g.entry(layer).reset_shape(egui::layers::ShapeIdx(i))));
            let seen = if m.turning && !new_side { &m.old } else { &m.now };
            let t = ((now - m.start) as f32 / secs).clamp(0.0, 1.0);
            let fade = if self.less_motion && m.turning { (t * 2.0 - 1.0).abs() } else { 1.0 };
            let shade = 1.0 - 0.45 * gleam;
            let painter = ui.painter().with_clip_rect(rect.expand(rect.width() * 0.2));
            for p in ctx.tessellate(seen.clone(), ctx.pixels_per_point()) {
                if let Some(mesh) = bend(p, &shape, shade, fade) {
                    painter.add(Shape::mesh(mesh));
                }
            }
        }
        if m.turning {
            ctx.request_repaint();
        }
        ctx.data_mut(|d| d.insert_temp(id, m));
        out
    }
    /// Present angle, and whether the new contents are the ones to be seen.
    fn angle(&self, m: &Memory, now: f64, secs: f32) -> (f32, bool) {
        if !m.turning {
            return (0.0, true);
        }
        let t = ((now - m.start) as f32 / secs).clamp(0.0, 1.0);
        let e = t * t * (3.0 - 2.0 * t);
        if self.less_motion {
            return (0.0, t >= 0.5);
        }
        let quarter = std::f32::consts::FRAC_PI_2 * 0.985;
        if e < 0.5 {
            (m.from + (quarter - m.from) * e * 2.0, false)
        } else {
            (-quarter * (2.0 - e * 2.0), true)
        }
    }
}

fn mix(a: &Vertex, b: &Vertex, t: f32) -> Vertex {
    let (x, y) = (a.color.to_array(), b.color.to_array());
    let c = |i: usize| (x[i] as f32 + (y[i] as f32 - x[i] as f32) * t).round() as u8;
    Vertex { pos: a.pos + (b.pos - a.pos) * t, uv: a.uv + (b.uv - a.uv) * t, color: Color32::from_rgba_premultiplied(c(0), c(1), c(2), c(3)) }
}
/// Cuts a mesh to its clip rectangle (the graphics card can only clip upright ones) and bends it.
fn bend(p: ClippedPrimitive, shape: &M3, shade: f32, fade: f32) -> Option<Mesh> {
    let Primitive::Mesh(mesh) = p.primitive else { return None };
    let clip = p.clip_rect;
    let mut out = Mesh::with_texture(mesh.texture_id);
    for t in mesh.indices.chunks_exact(3) {
        let mut poly: Vec<Vertex> = t.iter().map(|i| mesh.vertices[*i as usize]).collect();
        if !poly.iter().all(|v| clip.contains(v.pos)) {
            let sides: [fn(Pos2, Rect) -> f32; 4] = [|p, r| p.x - r.min.x, |p, r| r.max.x - p.x, |p, r| p.y - r.min.y, |p, r| r.max.y - p.y];
            for side in sides {
                let from = std::mem::take(&mut poly);
                for (i, a) in from.iter().enumerate() {
                    let b = &from[(i + 1) % from.len()];
                    let (da, db) = (side(a.pos, clip), side(b.pos, clip));
                    if da >= 0.0 {
                        poly.push(*a);
                    }
                    if (da >= 0.0) != (db >= 0.0) {
                        poly.push(mix(a, b, da / (da - db)));
                    }
                }
            }
        }
        if poly.len() < 3 {
            continue;
        }
        let base = out.vertices.len() as u32;
        for k in 2..poly.len() as u32 {
            out.indices.extend([base, base + k - 1, base + k]);
        }
        out.vertices.extend(poly.iter().map(|v| {
            let [r, g, b, a] = v.color.to_array().map(|c| c as f32 * fade);
            Vertex { pos: apply(shape, v.pos), uv: v.uv, color: Color32::from_rgba_premultiplied((r * shade) as u8, (g * shade) as u8, (b * shade) as u8, a as u8) }
        }));
    }
    (!out.indices.is_empty()).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    const R: Rect = Rect { min: pos2(100.0, 50.0), max: pos2(380.0, 250.0) };
    #[test]
    fn stays_put_at_rest_and_narrows_on_the_way() {
        for p in [R.min, R.max, R.center()] {
            assert!((apply(&turned(R, 0.0, 0.0), p) - p).length() < 1e-3);
        }
        let h = turned(R, 1.0, 0.0);
        let (l, r) = (apply(&h, R.left_top()), apply(&h, R.right_top()));
        assert!(r.x - l.x < R.width() * 0.6 && (l.y - r.y).abs() > 5.0 && (apply(&h, R.center()) - R.center()).length() < 1e-3);
        for p in [R.min, R.max] {
            assert!((apply(&inverse(&h), apply(&h, p)) - p).length() < 0.05);
        }
    }
    #[test]
    fn cuts_to_the_clip_rectangle() {
        let mut mesh = Mesh::default();
        mesh.add_colored_rect(Rect::from_min_max(pos2(0.0, 0.0), pos2(100.0, 100.0)), Color32::WHITE);
        let clip = Rect::from_min_max(pos2(20.0, 30.0), pos2(60.0, 80.0));
        let b = bend(ClippedPrimitive { clip_rect: clip, primitive: Primitive::Mesh(mesh) }, &FLAT, 1.0, 1.0).unwrap();
        assert!(b.calc_bounds().min.distance(clip.min) < 0.01 && b.calc_bounds().max.distance(clip.max) < 0.01);
    }
}
