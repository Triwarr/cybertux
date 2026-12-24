//! Draws the hall with OpenGL inside egui's paint callback: shadow, small light map, mirror, hall, glow, final picture.
//! How much of that happens is up to [`Quality`]. The blur chain also feeds the frosted panes. What it costs: see COST.md.
use crate::app::warehouse::detail::Quality;
use crate::app::warehouse::scene::{self, Camera, Inst, Scene};
use crate::app::warehouse::shaders as sh;
use eframe::glow::{self, HasContext as _};
use std::cell::RefCell;
use std::collections::HashMap;

type Tex = glow::Texture;
struct Target {
    fbo: glow::Framebuffer,
    tex: Tex,
    w: i32,
    h: i32,
}
impl Target {
    unsafe fn free(self, gl: &glow::Context) {
        gl.delete_framebuffer(self.fbo);
        gl.delete_texture(self.tex);
    }
}
/// What a picture stores.
#[derive(Clone, Copy, PartialEq)]
enum Store {
    /// distance, for looking up
    Depth,
    /// distance, for soft shadow edges
    Shadow,
    /// light, 4 bytes a pixel
    Light,
    /// light and one more value, 8 bytes
    LightAlpha,
    /// ordinary colours
    Plain,
}
struct Mesh {
    vao: glow::VertexArray,
    inst: glow::Buffer,
    count: i32,
}
struct Sized {
    ms: glow::Framebuffer,
    ms_rb: [glow::Renderbuffer; 2],
    full: Target,
    /// distances and the two half-size steps of the focus blur
    focus: Option<(Tex, [Target; 2])>,
    refl: Option<(Target, glow::Renderbuffer)>,
    b: Vec<[Target; 2]>,
    frost: [Target; 2],
}
struct Programs {
    lit: glow::Program,
    /// the hall as the floor mirrors it: the simplest variant is enough
    mirror: glow::Program,
    floor: glow::Program,
}
/// Everything on the graphics card. Lives as long as the look is on; call [`Renderer::free`] when it goes.
pub struct Renderer {
    hall: Programs,
    blur: glow::Program,
    last: glow::Program,
    glass: glow::Program,
    copy: glow::Program,
    bright: glow::Program,
    split: glow::Program,
    gather: glow::Program,
    haze: glow::Program,
    air: glow::Program,
    bake: glow::Program,
    cube: Mesh,
    wheel: Mesh,
    disc: Mesh,
    quad: glow::VertexArray,
    empty: glow::VertexArray,
    noise: Tex,
    air_map: Target,
    ground: Option<(u64, Target)>,
    shadow: Target,
    sized: Option<((i32, i32), Sized)>,
    still: Option<(u64, Target)>,
    /// the kept picture with the panes that don't move already in it, and the panes of the last frame
    dressed: Option<(Vec<Pane>, Target)>,
    fixed: Vec<Pane>,
    quality: Quality,
    area: [i32; 4],
    places: RefCell<HashMap<(glow::Program, &'static str), Option<glow::UniformLocation>>>,
    /// Mouse light on the panes: position in pixels from the lower left, strength 0..1.
    pub light: [f32; 3],
}
/// A frosted pane. `rect` in pixels from the lower left; `inv` maps a pixel to the flat pane (row by row), for tilted panes.
#[derive(Clone, PartialEq, Debug)]
pub struct Pane {
    pub rect: [f32; 4],
    pub radius: f32,
    pub edge: [f32; 4],
    pub inv: [f32; 9],
    /// pixels that may be touched
    pub bounds: [f32; 4],
    /// extra gleam while it turns
    pub glint: f32,
}

unsafe fn program(gl: &glow::Context, vs: &str, fs: &str, q: i32) -> Result<glow::Program, String> {
    let head = if gl.version().is_embedded { "#version 300 es\nprecision highp float;\nprecision highp int;\nprecision highp sampler2DShadow;\n" } else { "#version 330\n" };
    let head = format!("{head}#define Q {q}\n");
    let p = gl.create_program()?;
    for (ty, src) in [(glow::VERTEX_SHADER, vs), (glow::FRAGMENT_SHADER, fs)] {
        let s = gl.create_shader(ty)?;
        gl.shader_source(s, &format!("{head}{src}"));
        gl.compile_shader(s);
        if !gl.get_shader_compile_status(s) {
            return Err(gl.get_shader_info_log(s));
        }
        gl.attach_shader(p, s);
        gl.delete_shader(s);
    }
    gl.link_program(p);
    if !gl.get_program_link_status(p) {
        return Err(gl.get_program_info_log(p));
    }
    Ok(p)
}
fn bytes<T: Copy>(v: &[T]) -> &[u8] {
    unsafe { std::slice::from_raw_parts(v.as_ptr().cast(), std::mem::size_of_val(v)) }
}

unsafe fn mesh(gl: &glow::Context, v: &[[f32; 6]], idx: &[u16]) -> Result<Mesh, String> {
    let vao = gl.create_vertex_array()?;
    gl.bind_vertex_array(Some(vao));
    let vb = gl.create_buffer()?;
    gl.bind_buffer(glow::ARRAY_BUFFER, Some(vb));
    gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, bytes(v), glow::STATIC_DRAW);
    for i in 0..2 {
        gl.enable_vertex_attrib_array(i);
        gl.vertex_attrib_pointer_f32(i, 3, glow::FLOAT, false, 24, i as i32 * 12);
    }
    let ib = gl.create_buffer()?;
    gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(ib));
    gl.buffer_data_u8_slice(glow::ELEMENT_ARRAY_BUFFER, bytes(idx), glow::STATIC_DRAW);
    let inst = gl.create_buffer()?;
    gl.bind_buffer(glow::ARRAY_BUFFER, Some(inst));
    for i in 0..5 {
        gl.enable_vertex_attrib_array(2 + i);
        gl.vertex_attrib_pointer_f32(2 + i, 4, glow::FLOAT, false, std::mem::size_of::<Inst>() as i32, i as i32 * 16);
        gl.vertex_attrib_divisor(2 + i, 1);
    }
    gl.bind_vertex_array(None);
    Ok(Mesh { vao, inst, count: idx.len() as i32 })
}
/// Box with softened edges: 3 vertices per corner, faces + edge strips + corner triangles.
fn cube() -> (Vec<[f32; 6]>, Vec<u16>) {
    let mut v = vec![];
    let mut ix = vec![];
    let s = |b: usize, k: usize| if b >> k & 1 == 1 { 1.0f32 } else { -1.0 };
    for b in 0..8 {
        for ax in 0..3 {
            let mut p = [s(b, 0), s(b, 1), s(b, 2), 0.0, 0.0, 0.0];
            p[3 + ax] = s(b, ax);
            v.push(p);
        }
    }
    let id = |b: usize, ax: usize| (b * 3 + ax) as u16;
    for ax in 0..3 {
        let (u, w) = (1 << ((ax + 1) % 3), 1 << ((ax + 2) % 3));
        for side in [0, 1 << ax] {
            let q = [side, side | u, side | u | w, side | w].map(|b| id(b, ax));
            ix.extend([q[0], q[1], q[2], q[0], q[2], q[3]]);
        }
    }
    for ax in 0..3 {
        let (a1, a2) = ((ax + 1) % 3, (ax + 2) % 3);
        for k in 0..4 {
            let b = (k & 1) << a1 | (k >> 1) << a2;
            let t = b | 1 << ax;
            ix.extend([id(b, a1), id(t, a1), id(t, a2), id(b, a1), id(t, a2), id(b, a2)]);
        }
    }
    for b in 0..8 {
        ix.extend([id(b, 0), id(b, 1), id(b, 2)]);
    }
    (v, ix)
}
/// A cylinder; `flat` = lying like a coin, else standing like a wheel.
fn wheel(flat: bool) -> (Vec<[f32; 6]>, Vec<u16>) {
    let n = 18u16;
    let mut v = vec![];
    let mut ix = vec![];
    for i in 0..n {
        let (s, c) = (i as f32 / n as f32 * std::f32::consts::TAU).sin_cos();
        for z in [-1.0, 1.0] {
            v.push([c, s, z, c, s, 0.0]);
            v.push([c, s, z, 0.0, 0.0, z]);
        }
    }
    for i in 0..n {
        let (a, b) = (i * 4, (i + 1) % n * 4);
        ix.extend([a, b, b + 2, a, b + 2, a + 2]);
        if i > 0 && i < n - 1 {
            ix.extend([1, a + 1, b + 1, 3, a + 3, b + 3]);
        }
    }
    if flat {
        for p in &mut v {
            *p = [p[0], p[2], p[1], p[3], p[5], p[4]];
        }
    }
    (v, ix)
}
/// 256 x 256 random values: r, the same shifted by one step in the third dimension, and three octaves added up.
unsafe fn noise(gl: &glow::Context) -> Result<Tex, String> {
    const N: usize = 256;
    let h = |x: usize, y: usize| {
        let mut n = ((x % N) as u32).wrapping_mul(0x9E37_79B1) ^ ((y % N) as u32).wrapping_mul(0x85EB_CA77);
        n = (n ^ n >> 15).wrapping_mul(0x2C1B_3C6D);
        n = (n ^ n >> 12).wrapping_mul(0x297A_2D39);
        ((n ^ n >> 15) & 0xffff) as f32 / 65535.0
    };
    // value noise that repeats after `cells` steps
    let soft = |x: f32, y: f32, cells: usize, o: usize| {
        let (ix, iy) = (x as usize, y as usize);
        let s = |t: f32| t * t * (3.0 - 2.0 * t);
        let (fx, fy) = (s(x.fract()), s(y.fract()));
        let at = |a: usize, b: usize| h(a % cells + o, b % cells + o * 3);
        let (a, b) = (at(ix, iy) * (1.0 - fx) + at(ix + 1, iy) * fx, at(ix, iy + 1) * (1.0 - fx) + at(ix + 1, iy + 1) * fx);
        a * (1.0 - fy) + b * fy
    };
    let mut px = Vec::with_capacity(N * N * 4);
    for y in 0..N {
        for x in 0..N {
            let (u, v) = ((x as f32 + 0.5) / 4.0, (y as f32 + 0.5) / 4.0);
            let sum = soft(u, v, 64, 0) * 0.55 + soft(u * 2.0, v * 2.0, 128, 64) * 0.28 + h(x + 91, y + 13) * 0.17;
            px.extend([h(x, y), h(x + 37, y + 17), sum, 1.0].map(|v| (v * 255.0 + 0.5) as u8));
        }
    }
    let tex = gl.create_texture()?;
    gl.bind_texture(glow::TEXTURE_2D, Some(tex));
    gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA8 as i32, N as i32, N as i32, 0, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(Some(&px)));
    gl.generate_mipmap(glow::TEXTURE_2D);
    gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::LINEAR_MIPMAP_LINEAR as i32);
    gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, glow::LINEAR as i32);
    for p in [glow::TEXTURE_WRAP_S, glow::TEXTURE_WRAP_T] {
        gl.tex_parameter_i32(glow::TEXTURE_2D, p, glow::REPEAT as i32);
    }
    Ok(tex)
}
unsafe fn target(gl: &glow::Context, w: i32, h: i32, store: Store, mips: bool) -> Result<Target, String> {
    let (w, h) = (w.max(1), h.max(1));
    let tex = gl.create_texture()?;
    gl.bind_texture(glow::TEXTURE_2D, Some(tex));
    let depth = matches!(store, Store::Depth | Store::Shadow);
    let (i, f, t) = match store {
        Store::Depth | Store::Shadow => (glow::DEPTH_COMPONENT24, glow::DEPTH_COMPONENT, glow::UNSIGNED_INT),
        Store::Light => (glow::R11F_G11F_B10F, glow::RGB, glow::HALF_FLOAT),
        Store::LightAlpha => (glow::RGBA16F, glow::RGBA, glow::HALF_FLOAT),
        Store::Plain => (glow::RGBA8, glow::RGBA, glow::UNSIGNED_BYTE),
    };
    gl.tex_image_2d(glow::TEXTURE_2D, 0, i as i32, w, h, 0, f, t, glow::PixelUnpackData::Slice(None));
    let fil = if store == Store::Depth { glow::NEAREST } else { glow::LINEAR };
    gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, if mips { glow::LINEAR_MIPMAP_LINEAR } else { fil } as i32);
    gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, fil as i32);
    for p in [glow::TEXTURE_WRAP_S, glow::TEXTURE_WRAP_T] {
        gl.tex_parameter_i32(glow::TEXTURE_2D, p, glow::CLAMP_TO_EDGE as i32);
    }
    if store == Store::Shadow {
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_COMPARE_MODE, glow::COMPARE_REF_TO_TEXTURE as i32);
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_COMPARE_FUNC, glow::LEQUAL as i32);
    }
    let fbo = gl.create_framebuffer()?;
    gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
    gl.framebuffer_texture_2d(glow::FRAMEBUFFER, if depth { glow::DEPTH_ATTACHMENT } else { glow::COLOR_ATTACHMENT0 }, glow::TEXTURE_2D, Some(tex), 0);
    if depth {
        gl.draw_buffers(&[glow::NONE]);
        gl.read_buffer(glow::NONE);
    }
    let st = gl.check_framebuffer_status(glow::FRAMEBUFFER);
    if st != glow::FRAMEBUFFER_COMPLETE {
        return Err(format!("framebuffer {st:#x}"));
    }
    Ok(Target { fbo, tex, w, h })
}
unsafe fn sized(gl: &glow::Context, ww: i32, wh: i32, q: &Quality) -> Result<Sized, String> {
    let k = q.scale.min(3840.0 / ww.max(1) as f32).max(q.scale.min(1.0));
    let (w, h) = (((ww as f32 * k) as i32).max(1), ((wh as f32 * k) as i32).max(1));
    let samples = gl.get_parameter_i32(glow::MAX_SAMPLES).min(q.samples);
    let ms = gl.create_framebuffer()?;
    gl.bind_framebuffer(glow::FRAMEBUFFER, Some(ms));
    let ms_rb = [gl.create_renderbuffer()?, gl.create_renderbuffer()?];
    for (r, (f, a)) in ms_rb.into_iter().zip([(glow::R11F_G11F_B10F, glow::COLOR_ATTACHMENT0), (glow::DEPTH_COMPONENT24, glow::DEPTH_ATTACHMENT)]) {
        gl.bind_renderbuffer(glow::RENDERBUFFER, Some(r));
        gl.renderbuffer_storage_multisample(glow::RENDERBUFFER, samples, f, w, h);
        gl.framebuffer_renderbuffer(glow::FRAMEBUFFER, a, glow::RENDERBUFFER, Some(r));
    }
    let refl = if q.reflect > 0 {
        let t = target(gl, w / q.reflect, h / q.reflect, Store::Light, true)?;
        let z = gl.create_renderbuffer()?;
        gl.bind_renderbuffer(glow::RENDERBUFFER, Some(z));
        gl.renderbuffer_storage(glow::RENDERBUFFER, glow::DEPTH_COMPONENT24, t.w, t.h);
        gl.framebuffer_renderbuffer(glow::FRAMEBUFFER, glow::DEPTH_ATTACHMENT, glow::RENDERBUFFER, Some(z));
        Some((t, z))
    } else {
        None
    };
    let pair = |d: i32| -> Result<[Target; 2], String> { Ok([target(gl, ww / d, wh / d, Store::Light, false)?, target(gl, ww / d, wh / d, Store::Light, false)?]) };
    let full = target(gl, w, h, Store::Light, false)?;
    let focus = if q.focus > 0 {
        let z = target(gl, w, h, Store::Depth, false)?;
        gl.delete_framebuffer(z.fbo);
        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(full.fbo));
        gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::DEPTH_ATTACHMENT, glow::TEXTURE_2D, Some(z.tex), 0);
        Some((z.tex, [target(gl, w / 2, h / 2, Store::LightAlpha, false)?, target(gl, w / 2, h / 2, Store::LightAlpha, false)?]))
    } else {
        None
    };
    Ok(Sized { ms, ms_rb, full, focus, refl, b: vec![pair(2)?, pair(4)?, pair(8)?, pair(16)?], frost: pair(8)? })
}
impl Sized {
    unsafe fn free(self, gl: &glow::Context) {
        gl.delete_framebuffer(self.ms);
        for r in self.ms_rb {
            gl.delete_renderbuffer(r);
        }
        if let Some((t, z)) = self.refl {
            t.free(gl);
            gl.delete_renderbuffer(z);
        }
        if let Some((z, t)) = self.focus {
            gl.delete_texture(z);
            t.into_iter().for_each(|t| t.free(gl));
        }
        for t in self.b.into_iter().flatten().chain(self.frost).chain([self.full]) {
            t.free(gl);
        }
    }
}
impl Programs {
    unsafe fn new(gl: &glow::Context, q: i32) -> Result<Self, String> {
        let lib = format!("{}{}", sh::NOISE, sh::LIT);
        Ok(Self {
            lit: program(gl, sh::VS, &format!("{lib}{}", sh::FS), q)?,
            mirror: program(gl, sh::VS, &format!("{lib}{}", sh::FS), 0)?,
            floor: program(gl, sh::FLOOR_VS, &format!("{lib}{}", sh::FLOOR_FS), q)?,
        })
    }
    unsafe fn free(&self, gl: &glow::Context) {
        for p in [self.lit, self.mirror, self.floor] {
            gl.delete_program(p);
        }
    }
}

/// Texture units with a fixed job; unit 0 is for whatever a step works on.
const SHADOW: u32 = 1;
const NOISE: u32 = 2;
const AIR: u32 = 3;
const GROUND: u32 = 4;

impl Renderer {
    /// Fails (never panics) when the graphics card can't do it; the program then keeps its normal look.
    pub fn new(gl: &glow::Context, quality: Quality) -> Result<Self, String> {
        unsafe {
            let before = gl.get_parameter_framebuffer(glow::FRAMEBUFFER_BINDING);
            let r = Self::make(gl, quality);
            gl.bind_framebuffer(glow::FRAMEBUFFER, before);
            r
        }
    }
    unsafe fn make(gl: &glow::Context, quality: Quality) -> Result<Self, String> {
        let v = gl.version();
        if v.is_embedded && v.major == 3 && v.minor < 2 && !gl.supported_extensions().contains("GL_EXT_color_buffer_float") {
            return Err("this graphics card can't draw into light pictures".into());
        }
        let ((cv, ci), (wv, wi), (dv, di)) = (cube(), wheel(false), wheel(true));
        let quad = gl.create_vertex_array()?;
        gl.bind_vertex_array(Some(quad));
        let vb = gl.create_buffer()?;
        gl.bind_buffer(glow::ARRAY_BUFFER, Some(vb));
        gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, bytes(&[[-1.0f32, -1.0, 0.0], [1.0, -1.0, 0.0], [-1.0, 1.0, 0.0], [1.0, 1.0, 0.0]]), glow::STATIC_DRAW);
        gl.enable_vertex_attrib_array(0);
        gl.vertex_attrib_pointer_f32(0, 3, glow::FLOAT, false, 12, 0);
        let screen = |fs: &str| program(gl, sh::FULL_VS, fs, 0);
        Ok(Self {
            hall: Programs::new(gl, quality.level)?,
            blur: screen(sh::BLUR_FS)?,
            last: screen(&format!("{}{}{}", sh::TONE, sh::FOCUS, sh::FINAL_FS))?,
            glass: screen(&format!("{}{}", sh::TONE, sh::GLASS_FS))?,
            copy: screen(sh::COPY_FS)?,
            bright: screen(sh::BRIGHT_FS)?,
            split: screen(&format!("{}{}", sh::FOCUS, sh::SPLIT_FS))?,
            gather: screen(sh::GATHER_FS)?,
            haze: screen(sh::HAZE_FS)?,
            air: screen(&format!("{}{}", sh::NOISE, sh::AIR_FS))?,
            bake: screen(&format!("{}{}", sh::NOISE, sh::GROUND_FS))?,
            cube: mesh(gl, &cv, &ci)?,
            wheel: mesh(gl, &wv, &wi)?,
            disc: mesh(gl, &dv, &di)?,
            quad,
            empty: gl.create_vertex_array()?,
            noise: noise(gl)?,
            air_map: target(gl, 512, 256, Store::LightAlpha, false)?,
            ground: None,
            shadow: target(gl, quality.shadow, quality.shadow, Store::Shadow, false)?,
            sized: None,
            still: None,
            dressed: None,
            fixed: vec![],
            quality,
            area: [0, 0, 1, 1],
            places: RefCell::default(),
            light: [0.0; 3],
        })
    }
    /// Switches to another quality; what is no longer right gets made anew at the next picture.
    pub fn set_quality(&mut self, gl: &glow::Context, q: Quality) -> Result<(), String> {
        unsafe {
            if q == self.quality {
                return Ok(());
            }
            let before = gl.get_parameter_framebuffer(glow::FRAMEBUFFER_BINDING);
            if q.level != self.quality.level {
                let new = Programs::new(gl, q.level)?;
                std::mem::replace(&mut self.hall, new).free(gl);
                self.places.borrow_mut().clear();
            }
            if q.shadow != self.quality.shadow {
                let new = target(gl, q.shadow, q.shadow, Store::Shadow, false)?;
                std::mem::replace(&mut self.shadow, new).free(gl);
            }
            if let Some((_, z)) = self.sized.take() {
                z.free(gl);
            }
            self.forget(gl);
            self.quality = q;
            gl.bind_framebuffer(glow::FRAMEBUFFER, before);
            Ok(())
        }
    }
    unsafe fn forget(&mut self, gl: &glow::Context) {
        if let Some((_, t)) = self.still.take() {
            t.free(gl);
        }
        self.undress(gl);
    }
    unsafe fn undress(&mut self, gl: &glow::Context) {
        if let Some((_, t)) = self.dressed.take() {
            t.free(gl);
        }
    }
    /// Gives everything back to the graphics card. Nothing can be drawn afterwards.
    pub fn free(&mut self, gl: &glow::Context) {
        unsafe {
            if let Some((_, z)) = self.sized.take() {
                z.free(gl);
            }
            self.forget(gl);
            if let Some((_, t)) = self.ground.take() {
                t.free(gl);
            }
            for t in [&self.shadow, &self.air_map] {
                gl.delete_framebuffer(t.fbo);
                gl.delete_texture(t.tex);
            }
            gl.delete_texture(self.noise);
            self.hall.free(gl);
            for p in [self.blur, self.last, self.glass, self.copy, self.bright, self.split, self.gather, self.haze, self.air, self.bake] {
                gl.delete_program(p);
            }
            for m in [&self.cube, &self.wheel, &self.disc] {
                gl.delete_vertex_array(m.vao);
                gl.delete_buffer(m.inst);
            }
            gl.delete_vertex_array(self.quad);
            gl.delete_vertex_array(self.empty);
        }
    }

    // ---- small helpers: values for a shader by name (looked up once), textures, screen-filling steps ----
    unsafe fn at(&self, gl: &glow::Context, p: glow::Program, name: &'static str) -> Option<glow::UniformLocation> {
        self.places.borrow_mut().entry((p, name)).or_insert_with(|| gl.get_uniform_location(p, name)).clone()
    }
    unsafe fn f(&self, gl: &glow::Context, p: glow::Program, name: &'static str, v: &[f32]) {
        let l = self.at(gl, p, name);
        match v.len() {
            1 => gl.uniform_1_f32(l.as_ref(), v[0]),
            2 => gl.uniform_2_f32(l.as_ref(), v[0], v[1]),
            3 => gl.uniform_3_f32(l.as_ref(), v[0], v[1], v[2]),
            4 => gl.uniform_4_f32(l.as_ref(), v[0], v[1], v[2], v[3]),
            _ => gl.uniform_matrix_4_f32_slice(l.as_ref(), false, v),
        }
    }
    unsafe fn i(&self, gl: &glow::Context, p: glow::Program, name: &'static str, v: i32) {
        gl.uniform_1_i32(self.at(gl, p, name).as_ref(), v);
    }
    unsafe fn tex(&self, gl: &glow::Context, p: glow::Program, name: &'static str, unit: u32, t: Tex) {
        gl.active_texture(glow::TEXTURE0 + unit);
        gl.bind_texture(glow::TEXTURE_2D, Some(t));
        gl.active_texture(glow::TEXTURE0);
        self.i(gl, p, name, unit as i32);
    }
    unsafe fn onto(&self, gl: &glow::Context, t: &Target) {
        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(t.fbo));
        gl.viewport(0, 0, t.w, t.h);
    }
    unsafe fn inst(&self, gl: &glow::Context, m: &Mesh, v: &[Inst]) {
        if v.is_empty() {
            return;
        }
        gl.bind_vertex_array(Some(m.vao));
        gl.bind_buffer(glow::ARRAY_BUFFER, Some(m.inst));
        gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, bytes(v), glow::STREAM_DRAW);
        gl.draw_elements_instanced(glow::TRIANGLES, m.count, glow::UNSIGNED_SHORT, 0, v.len() as i32);
    }
    /// All solid things. `again` = the same data was sent just before and is still there.
    unsafe fn all(&self, gl: &glow::Context, s: &Scene, again: bool) {
        for (m, v) in [(&self.cube, &s.cubes), (&self.wheel, &s.wheels), (&self.disc, &s.discs)] {
            if again && !v.is_empty() {
                gl.bind_vertex_array(Some(m.vao));
                gl.draw_elements_instanced(glow::TRIANGLES, m.count, glow::UNSIGNED_SHORT, 0, v.len() as i32);
            } else {
                self.inst(gl, m, v);
            }
        }
    }
    unsafe fn lamps(&self, gl: &glow::Context, p: glow::Program, s: &Scene) {
        let n = s.lamps.len().min(self.quality.lamps).min(16);
        if n > 0 {
            let at: Vec<f32> = s.lamps[..n].iter().flat_map(|l| [l.pos[0], l.pos[1], l.pos[2], 0.0]).collect();
            let col: Vec<f32> = s.lamps[..n].iter().flat_map(|l| l.col).collect();
            gl.uniform_4_f32_slice(self.at(gl, p, "u_lp").as_ref(), &at);
            gl.uniform_3_f32_slice(self.at(gl, p, "u_lc").as_ref(), &col);
        }
        self.i(gl, p, "u_nl", n as i32);
    }
    /// What the shaders of hall, mirror and floor have in common.
    unsafe fn lights(&self, gl: &glow::Context, p: glow::Program, s: &Scene, cam: &Camera, t: f32, sun: &scene::M4) {
        gl.use_program(Some(p));
        self.f(gl, p, "u_eye", &cam.eye());
        self.f(gl, p, "u_time", &[t]);
        self.f(gl, p, "u_calm", &[if s.calm { 1.0 } else { 0.0 }]);
        self.f(gl, p, "u_svp", sun);
        for (name, unit) in [("u_shadow", SHADOW), ("u_noise", NOISE), ("u_air", AIR), ("u_ground", GROUND)] {
            self.i(gl, p, name, unit as i32);
        }
        self.lamps(gl, p, s);
    }
    unsafe fn blur(&self, gl: &glow::Context, from: Tex, to: &Target, d: [f32; 2]) {
        self.onto(gl, to);
        gl.use_program(Some(self.blur));
        self.tex(gl, self.blur, "u_t", 0, from);
        self.f(gl, self.blur, "u_d", &[d[0] / to.w as f32, d[1] / to.h as f32]);
        gl.draw_arrays(glow::TRIANGLES, 0, 3);
    }
    unsafe fn copy(&self, gl: &glow::Context, from: Tex, gain: f32) {
        gl.use_program(Some(self.copy));
        self.tex(gl, self.copy, "u_t", 0, from);
        self.f(gl, self.copy, "u_gain", &[gain]);
        gl.bind_vertex_array(Some(self.empty));
        gl.draw_arrays(glow::TRIANGLES, 0, 3);
    }
    unsafe fn show_still(&self, gl: &glow::Context, screen: Option<glow::Framebuffer>, vp: [i32; 4]) {
        let Some(t) = self.dressed.as_ref().map(|d| &d.1).or(self.still.as_ref().map(|s| &s.1)) else { return };
        gl.bind_framebuffer(glow::FRAMEBUFFER, screen);
        if gl.get_parameter_i32(glow::SAMPLE_BUFFERS) == 0 {
            // a plain block copy, by far the cheapest way without a graphics card
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(t.fbo));
            gl.blit_framebuffer(0, 0, t.w, t.h, vp[0], vp[1], vp[0] + vp[2], vp[1] + vp[3], glow::COLOR_BUFFER_BIT, glow::NEAREST);
            gl.bind_framebuffer(glow::FRAMEBUFFER, screen);
            return;
        }
        gl.viewport(vp[0], vp[1], vp[2], vp[3]);
        gl.disable(glow::BLEND);
        self.copy(gl, t.tex, 1.0);
        gl.enable(glow::BLEND);
    }

    /// Puts panes that have stayed the same for two frames into the kept picture, so that they cost nothing any more.
    unsafe fn dress(&mut self, gl: &glow::Context, panes: &[Pane]) -> Result<(), String> {
        let steady = self.fixed == panes;
        self.fixed = panes.to_vec();
        if !steady || panes.is_empty() {
            self.undress(gl);
        } else if self.dressed.as_ref().map(|d| d.0.as_slice()) != Some(panes) {
            self.undress(gl);
            let Some((_, base)) = &self.still else { return Ok(()) };
            let to = target(gl, base.w, base.h, Store::Plain, false)?;
            self.onto(gl, &to);
            gl.disable(glow::BLEND);
            self.copy(gl, base.tex, 1.0);
            let (size, off) = ([base.w, base.h], [self.area[0] as f32, self.area[1] as f32]);
            self.light[2] = 0.0;
            for p in panes {
                let move_ = |r: [f32; 4]| [r[0] - off[0], r[1] - off[1], r[2] - off[0], r[3] - off[1]];
                self.draw_pane(gl, &Pane { rect: move_(p.rect), bounds: move_(p.bounds), ..p.clone() }, size, [0.0; 2]);
            }
            gl.disable(glow::SCISSOR_TEST);
            self.dressed = Some((panes.to_vec(), to));
        }
        Ok(())
    }
    /// Draws the hall into the bound framebuffer, inside `vp`. With `still`, the picture is kept and only drawn anew when that number (or the size) changes;
    /// `fixed` = the big panes of this frame, which can then be kept in the picture too.
    #[allow(clippy::too_many_arguments)]
    pub fn hall(&mut self, gl: &glow::Context, s: &Scene, cam: &Camera, t: f32, vp: [i32; 4], still: Option<u64>, fixed: &[Pane]) -> Result<(), String> {
        unsafe {
            let screen = gl.get_parameter_framebuffer(glow::FRAMEBUFFER_BINDING);
            let (w, h) = (vp[2].max(1), vp[3].max(1));
            self.area = vp;
            gl.disable(glow::SCISSOR_TEST);
            gl.disable(glow::BLEND);
            gl.disable(glow::CULL_FACE);
            if let (Some(k), Some((old, t))) = (still, &self.still) {
                if *old == k && (t.w, t.h) == (w, h) {
                    let ok = self.dress(gl, fixed);
                    if ok.is_err() {
                        gl.bind_framebuffer(glow::FRAMEBUFFER, screen);
                    }
                    ok?;
                    self.show_still(gl, screen, vp);
                    return Ok(());
                }
            }
            let done = self.picture(gl, s, cam, t, vp, still, screen);
            if done.is_err() {
                gl.bind_framebuffer(glow::FRAMEBUFFER, screen);
            }
            done?;
            if still.is_some() {
                self.show_still(gl, screen, vp);
            }
            Ok(())
        }
    }
    /// The floor is painted once for each floor plan.
    unsafe fn paint_ground(&mut self, gl: &glow::Context, s: &Scene) -> Result<(), String> {
        let n = s.lanes.min(s.segs.len()).min(32);
        let lanes: Vec<f32> = s.segs[..n].iter().flat_map(|l| [l.a[0], l.a[1], l.b[0], l.b[1]]).collect();
        let key = lanes.iter().fold(n as u64 + 1, |h, v| (h ^ v.to_bits() as u64).wrapping_mul(0x100_0000_01b3));
        if self.ground.as_ref().map(|g| g.0) == Some(key) {
            return Ok(());
        }
        if let Some((_, t)) = self.ground.take() {
            t.free(gl);
        }
        let t = target(gl, 2048, 2048, Store::Plain, true)?;
        self.onto(gl, &t);
        gl.use_program(Some(self.bake));
        self.i(gl, self.bake, "u_noise", NOISE as i32);
        if n > 0 {
            gl.uniform_4_f32_slice(self.at(gl, self.bake, "u_sg").as_ref(), &lanes);
        }
        self.i(gl, self.bake, "u_nb", n as i32);
        gl.bind_vertex_array(Some(self.empty));
        gl.draw_arrays(glow::TRIANGLES, 0, 3);
        gl.bind_texture(glow::TEXTURE_2D, Some(t.tex));
        gl.generate_mipmap(glow::TEXTURE_2D);
        self.ground = Some((key, t));
        Ok(())
    }
    /// Light of strips and lamps, and the fog: a map of the hall that all pixels can look things up in.
    unsafe fn paint_air(&self, gl: &glow::Context, s: &Scene, t: f32) {
        let p = self.air;
        self.onto(gl, &self.air_map);
        gl.use_program(Some(p));
        self.i(gl, p, "u_noise", NOISE as i32);
        self.f(gl, p, "u_time", &[t]);
        self.f(gl, p, "u_calm", &[if s.calm { 1.0 } else { 0.0 }]);
        self.lamps(gl, p, s);
        let n = s.segs.len().min(self.quality.segs).min(32);
        if n > 0 {
            gl.uniform_4_f32_slice(self.at(gl, p, "u_sg").as_ref(), &s.segs[..n].iter().flat_map(|l| [l.a[0], l.a[1], l.b[0], l.b[1]]).collect::<Vec<_>>());
            gl.uniform_3_f32_slice(self.at(gl, p, "u_sc").as_ref(), &s.segs[..n].iter().flat_map(|l| l.col).collect::<Vec<_>>());
        }
        self.i(gl, p, "u_ns", n as i32);
        let n = s.wakes.len().min(8);
        if n > 0 {
            gl.uniform_4_f32_slice(self.at(gl, p, "u_cr").as_ref(), &s.wakes[..n].concat());
        }
        self.i(gl, p, "u_nc", n as i32);
        gl.bind_vertex_array(Some(self.empty));
        gl.draw_arrays(glow::TRIANGLES, 0, 3);
    }
    #[allow(clippy::too_many_arguments)]
    unsafe fn picture(&mut self, gl: &glow::Context, s: &Scene, cam: &Camera, t: f32, vp: [i32; 4], still: Option<u64>, screen: Option<glow::Framebuffer>) -> Result<(), String> {
        let (w, h) = (vp[2].max(1), vp[3].max(1));
        let q = self.quality;
        if self.sized.as_ref().map(|x| x.0) != Some((w, h)) {
            if let Some((_, old)) = self.sized.take() {
                old.free(gl);
            }
            self.sized = Some(((w, h), sized(gl, w, h, &q)?));
        }
        self.forget(gl);
        if let Some(k) = still {
            self.still = Some((k, target(gl, w, h, Store::Plain, false)?));
        }
        gl.disable(glow::DEPTH_TEST);
        gl.active_texture(glow::TEXTURE0 + NOISE);
        gl.bind_texture(glow::TEXTURE_2D, Some(self.noise));
        // nothing may be read while it is drawn into
        for unit in [SHADOW, AIR, GROUND, 0] {
            gl.active_texture(glow::TEXTURE0 + unit);
            gl.bind_texture(glow::TEXTURE_2D, None);
        }
        self.paint_ground(gl, s)?;
        self.paint_air(gl, s, t);
        let (Some((_, z)), Some((_, ground))) = (&self.sized, &self.ground) else { return Ok(()) };
        let (hw, hh) = (z.full.w, z.full.h);
        gl.enable(glow::DEPTH_TEST);
        gl.depth_func(glow::LEQUAL);
        gl.depth_mask(true);
        gl.clear_depth_f32(1.0);
        gl.clear_color(0.0009, 0.0011, 0.0013, 1.0);
        let sun = scene::mul(&scene::ortho(15.5, 5.0, 75.0), &scene::look([-14.4, 32.0, 19.2], [0.0, 0.0, 0.0]));
        let m = cam.matrix();
        // shadow
        let lit = self.hall.lit;
        self.lights(gl, lit, s, cam, t, &sun);
        self.onto(gl, &self.shadow);
        gl.clear(glow::DEPTH_BUFFER_BIT);
        self.f(gl, lit, "u_vp", &sun);
        self.f(gl, lit, "u_mirror", &[1.0]);
        self.all(gl, s, false);
        for (unit, t) in [(SHADOW, self.shadow.tex), (AIR, self.air_map.tex), (GROUND, ground.tex)] {
            gl.active_texture(glow::TEXTURE0 + unit);
            gl.bind_texture(glow::TEXTURE_2D, Some(t));
        }
        gl.active_texture(glow::TEXTURE0);
        let glowing = |on: bool| {
            if on {
                gl.enable(glow::BLEND);
                gl.blend_equation(glow::FUNC_ADD);
                gl.blend_func(glow::ONE, glow::ONE);
            } else {
                gl.disable(glow::BLEND);
            }
            gl.depth_mask(!on);
        };
        // the hall as the wet floor mirrors it
        if let Some((r, _)) = &z.refl {
            let p = self.hall.mirror;
            self.lights(gl, p, s, cam, t, &sun);
            self.f(gl, p, "u_vp", &m);
            self.f(gl, p, "u_mirror", &[-1.0]);
            self.onto(gl, r);
            gl.clear(glow::COLOR_BUFFER_BIT | glow::DEPTH_BUFFER_BIT);
            self.all(gl, s, true);
            gl.bind_texture(glow::TEXTURE_2D, Some(r.tex));
            gl.generate_mipmap(glow::TEXTURE_2D);
        }
        // the hall; the floor comes after everything that hides it
        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(z.ms));
        gl.viewport(0, 0, hw, hh);
        gl.clear(glow::COLOR_BUFFER_BIT | glow::DEPTH_BUFFER_BIT);
        gl.use_program(Some(lit));
        self.f(gl, lit, "u_vp", &m);
        self.all(gl, s, true);
        let p = self.hall.floor;
        self.lights(gl, p, s, cam, t, &sun);
        self.f(gl, p, "u_vp", &m);
        self.i(gl, p, "u_refl", 0);
        self.f(gl, p, "u_size", &[hw as f32, hh as f32]);
        gl.bind_vertex_array(Some(self.quad));
        gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
        gl.use_program(Some(lit));
        glowing(true);
        for (v, on) in [(&s.glow, true), (&s.marks, true), (&s.motes, q.motes)] {
            if on {
                self.inst(gl, &self.cube, v);
            }
        }
        glowing(false);
        gl.disable(glow::DEPTH_TEST);
        gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(z.ms));
        gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(z.full.fbo));
        gl.blit_framebuffer(0, 0, hw, hh, 0, 0, hw, hh, glow::COLOR_BUFFER_BIT, glow::NEAREST);
        gl.bind_vertex_array(Some(self.empty));
        // out of focus: what is much nearer or farther than the middle of interest. From far away the whole hall is sharp and nothing is done
        let near = ((29.0 - cam.dist) / 11.0).clamp(0.0, 1.0);
        let k = hh as f32 / 1000.0;
        let lens = [cam.dist, 14.0 * k * near, 11.0 * k, 1.4 * k];
        let focus = z.focus.as_ref().filter(|_| near > 0.02);
        if let Some((depth, [a, b])) = focus {
            gl.blit_framebuffer(0, 0, hw, hh, 0, 0, hw, hh, glow::DEPTH_BUFFER_BIT, glow::NEAREST);
            self.onto(gl, a);
            gl.use_program(Some(self.split));
            self.tex(gl, self.split, "u_t", 0, z.full.tex);
            self.tex(gl, self.split, "u_z", 5, *depth);
            self.f(gl, self.split, "u_f", &lens);
            gl.draw_arrays(glow::TRIANGLES, 0, 3);
            self.onto(gl, b);
            gl.use_program(Some(self.gather));
            self.tex(gl, self.gather, "u_t", 0, a.tex);
            self.f(gl, self.gather, "u_px", &[1.0 / a.w as f32, 1.0 / a.h as f32]);
            self.i(gl, self.gather, "u_n", q.focus);
            gl.draw_arrays(glow::TRIANGLES, 0, 3);
        }
        // glow: bright parts, smaller and smaller, then added up again into the quarter size
        let n = q.bloom.clamp(2, 4);
        self.onto(gl, &z.b[0][0]);
        gl.use_program(Some(self.bright));
        self.tex(gl, self.bright, "u_t", 0, z.full.tex);
        gl.draw_arrays(glow::TRIANGLES, 0, 3);
        for i in 1..n {
            self.blur(gl, z.b[i - 1][0].tex, &z.b[i][1], [1.0, 0.0]);
            self.blur(gl, z.b[i][1].tex, &z.b[i][0], [0.0, 1.0]);
        }
        glowing(true);
        if q.level >= 1 {
            let p = self.haze;
            self.onto(gl, &z.b[n - 1][0]);
            gl.use_program(Some(p));
            self.lamps(gl, p, s);
            self.f(gl, p, "u_eye", &cam.eye());
            self.f(gl, p, "u_ray", &cam.rays());
            gl.draw_arrays(glow::TRIANGLES, 0, 3);
        }
        for i in (2..n).rev() {
            self.onto(gl, &z.b[i - 1][0]);
            self.copy(gl, z.b[i][0].tex, 0.62);
        }
        glowing(false);
        // the blurred hall behind the panes
        self.frost(gl, z);
        match &self.still {
            Some((_, t)) => self.onto(gl, t),
            None => {
                gl.bind_framebuffer(glow::FRAMEBUFFER, screen);
                gl.viewport(vp[0], vp[1], w, h);
            }
        }
        let p = self.last;
        gl.use_program(Some(p));
        self.tex(gl, p, "u_t", 0, z.full.tex);
        self.tex(gl, p, "u_b1", 6, z.b[1][0].tex);
        self.f(gl, p, "u_time", &[if s.calm { 0.0 } else { t }]);
        self.f(gl, p, "u_soften", &[if focus.is_some() { 1.0 } else { 0.0 }]);
        self.i(gl, p, "u_soft", 7);
        self.i(gl, p, "u_z", 5);
        if let Some((depth, [_, b])) = focus {
            self.tex(gl, p, "u_soft", 7, b.tex);
            self.tex(gl, p, "u_z", 5, *depth);
            self.f(gl, p, "u_f", &lens);
        }
        gl.draw_arrays(glow::TRIANGLES, 0, 3);
        gl.enable(glow::BLEND);
        Ok(())
    }
    unsafe fn frost(&self, gl: &glow::Context, z: &Sized) {
        self.blur(gl, z.full.tex, &z.frost[0], [1.0, 0.0]);
        for k in [1.2, 2.5] {
            self.blur(gl, z.frost[0].tex, &z.frost[1], [k, 0.0]);
            self.blur(gl, z.frost[1].tex, &z.frost[0], [0.0, k]);
        }
    }
    pub fn pane(&self, gl: &glow::Context, p: &Pane, size: [i32; 2]) {
        if self.dressed.as_ref().is_some_and(|d| d.0.contains(p)) {
            return;
        }
        unsafe { self.draw_pane(gl, p, size, [self.area[0] as f32, self.area[1] as f32]) }
    }
    /// `size` of the picture it goes into; `off` = where the hall starts in it.
    unsafe fn draw_pane(&self, gl: &glow::Context, p: &Pane, size: [i32; 2], off: [f32; 2]) {
        {
            let Some((_, z)) = &self.sized else { return };
            gl.viewport(0, 0, size[0], size[1]);
            gl.enable(glow::BLEND);
            gl.blend_equation(glow::FUNC_ADD);
            gl.blend_func(glow::ONE, glow::ONE_MINUS_SRC_ALPHA);
            let (m, b) = (26.0, p.bounds);
            gl.enable(glow::SCISSOR_TEST);
            gl.scissor((b[0] - m) as i32, (b[1] - m) as i32, (b[2] - b[0] + 2.0 * m) as i32, (b[3] - b[1] + 2.0 * m) as i32);
            let g = self.glass;
            gl.use_program(Some(g));
            self.tex(gl, g, "u_t", 0, z.frost[0].tex);
            self.f(gl, g, "u_rect", &p.rect);
            self.f(gl, g, "u_size", &[self.area[2] as f32, self.area[3] as f32]);
            self.f(gl, g, "u_off", &off);
            self.f(gl, g, "u_r", &[p.radius]);
            self.f(gl, g, "u_edge", &p.edge);
            self.f(gl, g, "u_light", &self.light);
            self.f(gl, g, "u_glint", &[p.glint]);
            let i = p.inv;
            gl.uniform_matrix_3_f32_slice(self.at(gl, g, "u_inv").as_ref(), false, &[i[0], i[3], i[6], i[1], i[4], i[7], i[2], i[5], i[8]]);
            gl.bind_vertex_array(Some(self.empty));
            gl.draw_arrays(glow::TRIANGLES, 0, 3);
        }
    }
}
/// An off-screen picture to draw into: framebuffer and texture.
pub fn canvas(gl: &glow::Context, size: [i32; 2]) -> Result<(glow::Framebuffer, glow::Texture), String> {
    unsafe {
        let before = gl.get_parameter_framebuffer(glow::FRAMEBUFFER_BINDING);
        let t = target(gl, size[0], size[1], Store::Plain, false);
        gl.bind_framebuffer(glow::FRAMEBUFFER, before);
        t.map(|t| (t.fbo, t.tex))
    }
}
