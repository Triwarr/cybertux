//! How much the hall shows, from one picture with moving light beams to everything the graphics card can do.
use crate::app::warehouse::hall::Hall;
use crate::app::warehouse::render::Renderer;
use crate::app::warehouse::scene::{File, HallInput, Job, Kind, Place, Rack, State};
use eframe::glow::{self, HasContext as _};
use std::time::{Duration, Instant};

/// The five steps of the slider, from left to right.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Hash, Default)]
pub enum Detail {
    Still,
    Light,
    #[default]
    Smooth,
    High,
    Ultra,
}

impl Detail {
    pub const ALL: [Detail; 5] = [Detail::Still, Detail::Light, Detail::Smooth, Detail::High, Detail::Ultra];
    pub fn lower(self) -> Option<Detail> {
        (self as usize).checked_sub(1).map(|i| Self::ALL[i])
    }
    pub fn quality(self) -> Quality {
        let q = |scale, samples, reflect, shadow, level, bloom, lamps, segs, focus| Quality { scale, samples, reflect, shadow, level, bloom, lamps, segs, focus, motes: level > 0 };
        match self {
            Detail::Still => q(1.0, 4, 2, 2048, 2, 3, 12, 32, 0),
            Detail::Light => q(0.5, 4, 0, 1024, 0, 2, 6, 14, 0),
            Detail::Smooth => q(1.0, 2, 0, 1024, 1, 3, 10, 32, 0),
            Detail::High => q(1.0, 2, 3, 1536, 2, 3, 8, 32, 14),
            Detail::Ultra => q(1.5, 4, 1, 4096, 3, 4, 16, 32, 30),
        }
    }
}

/// What a step means for the drawing.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Quality {
    /// size of the hall picture compared with the window
    pub scale: f32,
    /// samples per pixel for smooth edges
    pub samples: i32,
    /// floor reflection: 0 = none, 1 = full size, 2 = half size
    pub reflect: i32,
    pub shadow: i32,
    /// shader variant, 0..3
    pub level: i32,
    /// steps of the glow
    pub bloom: usize,
    pub lamps: usize,
    pub segs: usize,
    /// samples of the focus blur, 0 = everything sharp
    pub focus: i32,
    /// dust in the air
    pub motes: bool,
}

/// True for drawing done by the processor instead of a graphics card.
pub fn is_software(renderer: &str) -> bool {
    let r = renderer.to_ascii_lowercase();
    ["llvmpipe", "softpipe", "swiftshader", "swrast", "microsoft basic render", "gdi generic", "software rasterizer"].iter().any(|n| r.contains(n))
}

/// Milliseconds one frame may take so that a step counts as smooth: 60 (30 for `Light`) frames a second with 40 % to spare.
fn budget(d: Detail) -> f32 {
    let frame = if d == Detail::Light { 1000.0 / 30.0 } else { 1000.0 / 60.0 };
    frame * 0.6
}

/// Goes up step by step until one is too slow. `time` gives the milliseconds per frame, or none when it failed.
fn climb(mut time: impl FnMut(Detail) -> Option<f32>) -> Detail {
    let mut best = Detail::Still;
    for d in &Detail::ALL[1..] {
        match time(*d) {
            Some(ms) if ms <= budget(*d) => best = *d,
            _ => break,
        }
    }
    best
}

/// Draws a full hall off screen for about a second and gives the highest step that stays smooth.
/// `size` = the window in pixels. Needs the OpenGL context to be current (creation of the app, or a paint callback).
pub fn measure(gl: &glow::Context, size: [i32; 2]) -> Detail {
    if is_software(&unsafe { gl.get_parameter_string(glow::RENDERER) }) {
        return Detail::Still;
    }
    measure_any(gl, size, Duration::from_millis(1000))
}

fn measure_any(gl: &glow::Context, size: [i32; 2], limit: Duration) -> Detail {
    let started = Instant::now();
    let size = size.map(|v| v.clamp(320, 7680));
    let Ok(mut r) = Renderer::new(gl, Detail::Light.quality()) else { return Detail::Still };
    let before = unsafe { gl.get_parameter_framebuffer(glow::FRAMEBUFFER_BINDING) };
    let mut done = Detail::Still;
    if let Ok(screen) = crate::app::warehouse::render::canvas(gl, size) {
        let input = busy_hall();
        let mut hall = Hall::default();
        let (w, h) = (size[0] as f32, size[1] as f32);
        hall.step(&input, 0.0, [w, h], [w * 0.19, h * 0.07, w * 0.81, h * 0.83]);
        let (scene, cam) = (hall.scene(&input), hall.camera());
        done = climb(|d| {
            r.set_quality(gl, d.quality()).ok()?;
            let mut frame = |t: f32| -> Option<f32> {
                let at = Instant::now();
                unsafe { gl.bind_framebuffer(glow::FRAMEBUFFER, Some(screen.0)) };
                r.hall(gl, &scene, &cam, t, [0, 0, size[0], size[1]], None, &[]).ok()?;
                // reading one pixel makes sure the card has really finished
                let mut px = [0u8; 4];
                unsafe {
                    gl.bind_framebuffer(glow::FRAMEBUFFER, Some(screen.0));
                    gl.read_pixels(0, 0, 1, 1, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelPackData::Slice(Some(&mut px)));
                    gl.finish();
                }
                Some(at.elapsed().as_secs_f32() * 1000.0)
            };
            // the first pictures also build the shaders, they don't count
            frame(0.0)?;
            let warm = frame(0.1)?;
            if warm > budget(d) * 4.0 || started.elapsed() > limit {
                return None;
            }
            let (from, mut times) = (Instant::now(), vec![]);
            while times.len() < 5 || (times.len() < 40 && from.elapsed() < limit / 6) {
                times.push(frame(times.len() as f32 * 0.016)?);
                if started.elapsed() > limit * 2 {
                    return None;
                }
            }
            times.sort_by(f32::total_cmp);
            // not the average but a slow one: what counts is that it never stutters
            Some(times[times.len() * 4 / 5])
        });
        unsafe {
            gl.delete_framebuffer(screen.0);
            gl.delete_texture(screen.1);
        }
    }
    r.free(gl);
    unsafe { gl.bind_framebuffer(glow::FRAMEBUFFER, before) };
    done
}

/// The fullest hall there can be: all racks full, all robots busy.
fn busy_hall() -> HallInput {
    let place = |n: &str| Place {
        name: n.into(),
        folders: (0..crate::app::warehouse::scene::RACKS_MAX)
            .map(|i| Rack { name: format!("{n}{i}"), files: (0..crate::app::warehouse::scene::RACK_FITS).map(|k| File { name: format!("{n}{i}-{k}"), kind: Kind::ALL[(i + k) % 7] }).collect() })
            .collect(),
        files: (0..crate::app::warehouse::scene::TABLE_FITS).map(|k| File { name: format!("{n}-{k}"), kind: Kind::ALL[k % 7] }).collect(),
    };
    let state = |i: u64| if i == 2 { State::Stopped } else { State::Moving };
    let job = |i: u64| Job {
        id: i,
        name: i.to_string(),
        kind: Kind::Video,
        done: 0.12 + i as f32 * 0.13,
        to_server: i % 2 == 0,
        state: state(i),
        from: Some(format!("{}{i}", if i % 2 == 0 { "a" } else { "b" })),
        to: Some(format!("{}{}", if i % 2 == 0 { "b" } else { "a" }, 7 - i)),
        note: String::new(),
    };
    HallInput { here: place("a"), server: place("b"), jobs: (0..crate::app::warehouse::hall::ROBOTS_MAX as u64).map(job).collect() }
}

/// Notices when the frames stay too slow.
#[derive(Default)]
pub struct Watchdog {
    slow: f32,
    last: Option<f64>,
}
impl Watchdog {
    pub fn reset(&mut self) {
        *self = Self::default();
    }
    /// `wanted` = seconds after which this frame was asked for, or none when it doesn't count. True once the frames were too slow for 3 seconds.
    pub fn frame(&mut self, now: f64, wanted: Option<f32>) -> bool {
        let dt = self.last.map(|l| (now - l) as f32);
        self.last = Some(now);
        let (Some(dt), Some(wanted)) = (dt, wanted) else {
            self.slow = 0.0;
            return false;
        };
        if dt > wanted.max(1.0 / 60.0) * 1.6 {
            // one long pause may be the program doing something else, so it doesn't count in full
            self.slow += dt.min(1.2);
        } else {
            self.slow = (self.slow - dt * 2.0).max(0.0);
        }
        self.slow >= 3.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn climbs_until_it_gets_slow() {
        let t = |v: [f32; 4]| climb(|d| Some(v[d as usize - 1]));
        assert_eq!(t([2.0, 4.0, 6.0, 9.9]), Detail::Ultra);
        assert_eq!(t([2.0, 4.0, 6.0, 12.0]), Detail::High);
        assert_eq!(t([15.0, 11.0, 1.0, 1.0]), Detail::Light);
        assert_eq!(t([25.0, 1.0, 1.0, 1.0]), Detail::Still);
        assert_eq!(climb(|_| None), Detail::Still);
    }
    #[test]
    fn knows_software_drawing() {
        assert!(is_software("llvmpipe (LLVM 17.0.6, 256 bits)") && is_software("Microsoft Basic Render Driver") && is_software("GDI Generic"));
        assert!(!is_software("Mesa Intel(R) UHD Graphics 620") && !is_software("NVIDIA GeForce RTX 3060"));
    }
    #[test]
    fn watchdog_waits_three_slow_seconds() {
        let mut w = Watchdog::default();
        let run = |w: &mut Watchdog, dt: f64, secs: f64, t0: f64| (0..(secs / dt) as usize).any(|i| w.frame(t0 + i as f64 * dt, Some(1.0 / 60.0)));
        assert!(!run(&mut w, 0.016, 10.0, 0.0));
        assert!(!run(&mut w, 0.05, 2.5, 10.0));
        assert!(!run(&mut w, 0.016, 5.0, 12.5));
        assert!(run(&mut w, 0.05, 3.5, 17.5));
        w.reset();
        assert!(!w.frame(0.0, Some(0.016)) && !w.frame(60.0, Some(0.016)));
        assert!((1..5).any(|i| w.frame(60.0 + i as f64 * 2.5, Some(0.016))), "even when every frame takes seconds");
    }
}

/// Draws every step with real OpenGL and OpenGL ES contexts, without a window. Skipped where there is no EGL.
#[cfg(all(test, target_os = "linux"))]
mod drawing {
    use super::*;
    use std::ffi::{c_char, c_void, CString};
    type P = *mut c_void;

    fn context(es: bool) -> Option<glow::Context> {
        unsafe {
            let lib: &'static libloading::Library = Box::leak(Box::new(libloading::Library::new("libEGL.so.1").ok()?));
            let get: libloading::Symbol<unsafe extern "C" fn(*const c_char) -> P> = lib.get(b"eglGetProcAddress").ok()?;
            let find = move |n: &str| get(CString::new(n).unwrap().as_ptr());
            let display: unsafe extern "C" fn(u32, P, *const isize) -> P = std::mem::transmute(find("eglGetPlatformDisplay"));
            let init: unsafe extern "C" fn(P, P, P) -> u32 = std::mem::transmute(find("eglInitialize"));
            let api: unsafe extern "C" fn(u32) -> u32 = std::mem::transmute(find("eglBindAPI"));
            let choose: unsafe extern "C" fn(P, *const i32, *mut P, i32, *mut i32) -> u32 = std::mem::transmute(find("eglChooseConfig"));
            let create: unsafe extern "C" fn(P, P, P, *const i32) -> P = std::mem::transmute(find("eglCreateContext"));
            let current: unsafe extern "C" fn(P, P, P, P) -> u32 = std::mem::transmute(find("eglMakeCurrent"));
            // 0x31DD = Mesa without a window system
            let d = display(0x31DD, std::ptr::null_mut(), std::ptr::null());
            if d.is_null() || init(d, std::ptr::null_mut(), std::ptr::null_mut()) == 0 {
                return None;
            }
            api(if es { 0x30A0 } else { 0x30A2 });
            let (mut config, mut n) = (std::ptr::null_mut(), 0);
            choose(d, [0x3033, 0, 0x3040, if es { 0x40 } else { 0x8 }, 0x3038].as_ptr(), &mut config, 1, &mut n);
            let wanted = if es { [0x3098, 3, 0x30FB, 0, 0x3038] } else { [0x3098, 3, 0x30FB, 3, 0x3038] };
            let c = create(d, config, std::ptr::null_mut(), wanted.as_ptr());
            if c.is_null() || current(d, std::ptr::null_mut(), std::ptr::null_mut(), c) == 0 {
                return None;
            }
            Some(glow::Context::from_loader_function(|n| find(n) as *const _))
        }
    }
    fn all_steps(es: bool) {
        let Some(gl) = context(es) else {
            assert!(std::env::var_os("CYBERTUX_NEED_GL").is_none(), "there is no OpenGL (ES: {es}) to test with");
            eprintln!("no context, skipped");
            return;
        };
        let gl = &gl;
        assert_eq!(gl.version().is_embedded, es, "{:?}", gl.version());
        let size = [480, 300];
        let input = busy_hall();
        let mut hall = Hall::default();
        hall.step(&input, 0.0, [480.0, 300.0], [90.0, 20.0, 390.0, 250.0]);
        let screen = crate::app::warehouse::render::canvas(gl, size).unwrap();
        let mut r = Renderer::new(gl, Detail::Ultra.quality()).unwrap();
        for d in Detail::ALL {
            r.set_quality(gl, d.quality()).unwrap();
            hall.still = d == Detail::Still;
            let (scene, cam) = (hall.scene(&input), hall.camera());
            let mut px = vec![0u8; 480 * 300 * 4];
            unsafe {
                gl.bind_framebuffer(glow::FRAMEBUFFER, Some(screen.0));
                // twice: the second one of the still step comes from the kept picture
                for _ in 0..2 {
                    gl.clear_color(1.0, 0.0, 1.0, 1.0);
                    gl.clear(glow::COLOR_BUFFER_BIT);
                    r.hall(gl, &scene, &cam, 1.0, [0, 0, 480, 300], hall.still.then_some(7), &[]).unwrap();
                }
                let inv = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0];
                r.pane(gl, &crate::app::warehouse::render::Pane { rect: [10.0, 20.0, 80.0, 200.0], radius: 8.0, edge: [0.0; 4], inv, bounds: [10.0, 20.0, 80.0, 200.0], glint: 0.0 }, size);
                gl.disable(glow::SCISSOR_TEST);
                assert_eq!(gl.get_parameter_framebuffer(glow::FRAMEBUFFER_BINDING), Some(screen.0));
                gl.read_pixels(0, 0, 480, 300, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelPackData::Slice(Some(&mut px)));
                assert_eq!(gl.get_error(), glow::NO_ERROR, "{d:?}");
            }
            let bright = px.chunks(4).filter(|p| p[2] > 110).count();
            let dark = px.chunks(4).filter(|p| p[0] < 40 && p[1] < 45 && p[2] < 60).count();
            assert!(bright > 400 && dark > 30_000, "{d:?}: {bright} bright, {dark} dark");
            assert!(!px.chunks(4).any(|p| p[..3] == [255, 0, 255]), "{d:?} left holes");
        }
        // the climb itself runs on this slow machine too; the answer only has to be a step
        let t = Instant::now();
        let got = measure_any(gl, [640, 400], Duration::from_millis(1000));
        eprintln!("{} es={es}: {got:?} in {:?}", unsafe { gl.get_parameter_string(glow::RENDERER) }, t.elapsed());
        assert_eq!(measure(gl, size), Detail::Still, "drawn by the processor here");
        assert_eq!(unsafe { gl.get_error() }, glow::NO_ERROR);
        r.free(gl);
    }
    #[test]
    fn desktop_gl_draws_all_steps() {
        all_steps(false);
    }
    #[test]
    fn gles_draws_all_steps() {
        all_steps(true);
    }
}
