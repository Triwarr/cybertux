//! Dragging out on Linux: the XDND protocol, also for programs on Wayland (through XWayland).
//!
//! The drag begins inside our window, so that keeps the mouse button. A thread with a
//! connection of its own follows the pointer, and talks to the windows under it.
//!
//! File managers get the "direct save" protocol (XDS): they answer with the folder. Dolphin
//! and the Plasma desktop don't know that, but have the same for Ark: they call us over
//! D-Bus. Everyone else gets a list of files: those are downloaded first, and only then
//! dropped.

use super::{Offer, Outcome, Tell};
use std::ffi::{c_int, c_long, c_uchar, c_uint, c_ulong, CStr, CString};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use x11_dl::xlib::{self, Xlib};

/// Longest time to wait for a program after dropping something on it.
const PATIENCE: Duration = Duration::from_secs(20);
/// And for the download before that.
const FETCHING: Duration = Duration::from_secs(600);

/// A drag that's going on. It ends when the button is released, or this is dropped.
pub struct Drag {
    stop: Arc<AtomicBool>,
    state: Arc<AtomicU8>,
}

const INSIDE: u8 = 0;
const REFUSED: u8 = 1;
const ACCEPTED: u8 = 2;
const OVER: u8 = 3;

impl Drag {
    /// `window`: our own, over which the program itself takes care of the drag.
    pub fn start(window: c_ulong, offer: Offer, tell: Tell) -> Drag {
        let (stop, state) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicU8::new(INSIDE)));
        let (s, t) = (stop.clone(), state.clone());
        std::thread::spawn(move || {
            if let Some(mut x) = Source::new(window, offer, tell) {
                x.run(&s, &t);
            }
            t.store(OVER, Ordering::Relaxed);
        });
        Drag { stop, state }
    }

    /// The pointer is over another program's window: does that take it?
    pub fn outside(&self) -> Option<bool> {
        match self.state.load(Ordering::Relaxed) {
            REFUSED => Some(false),
            ACCEPTED => Some(true),
            _ => None,
        }
    }

    pub fn over(&self) -> bool {
        self.state.load(Ordering::Relaxed) == OVER
    }

    pub fn cancel(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// How this program gets the files.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Way {
    /// Files that are here already.
    Local,
    Direct,
    Ark,
    /// It isn't known: whatever it asks for.
    Any,
}

fn way_for(class: &str) -> Way {
    let c = class.to_lowercase();
    let has = |all: &[&str]| all.iter().any(|n| c.contains(n));
    if has(&["dolphin", "plasmashell", "konqueror", "krusader"]) {
        Way::Ark
    } else if has(&["nemo", "caja", "thunar", "xfdesktop", "spacefm"]) || c == "pcmanfm" {
        Way::Direct
    } else {
        Way::Any
    }
}

struct Atoms {
    aware: c_ulong,
    enter: c_ulong,
    position: c_ulong,
    status: c_ulong,
    leave: c_ulong,
    drop: c_ulong,
    finished: c_ulong,
    selection: c_ulong,
    types: c_ulong,
    copy: c_ulong,
    direct: c_ulong,
    uris: c_ulong,
    text: c_ulong,
    service: c_ulong,
    path: c_ulong,
    targets: c_ulong,
}

/// The window under the pointer that takes part.
struct Target {
    window: c_ulong,
    way: Way,
    accepts: bool,
    /// It hasn't answered the last position yet.
    waiting: Option<Instant>,
}

struct Source {
    x: Xlib,
    d: *mut xlib::Display,
    root: c_ulong,
    /// Our window for this drag.
    me: c_ulong,
    /// The window of the program.
    ours: c_ulong,
    a: Atoms,
    offer: Offer,
    tell: Tell,
    ark: Option<Ark>,
    target: Option<Target>,
}

impl Drop for Source {
    fn drop(&mut self) {
        unsafe {
            (self.x.XDestroyWindow)(self.d, self.me);
            (self.x.XCloseDisplay)(self.d);
            if let Ok(mut m) = MINE.lock() {
                m.retain(|d| *d != self.d as usize);
            }
        }
    }
}

type Handler = unsafe extern "C" fn(*mut xlib::Display, *mut xlib::XErrorEvent) -> c_int;

/// Our connections, and who dealt with errors before.
static MINE: Mutex<Vec<usize>> = Mutex::new(Vec::new());
static BEFORE: OnceLock<Option<Handler>> = OnceLock::new();

/// A window can disappear at any time: that's no error for a drag. Those of other connections
/// go to where they always went.
unsafe extern "C" fn sort_out(d: *mut xlib::Display, e: *mut xlib::XErrorEvent) -> c_int {
    if MINE.lock().is_ok_and(|m| m.contains(&(d as usize))) {
        return 0;
    }
    match BEFORE.get() {
        Some(Some(h)) => unsafe { h(d, e) },
        _ => 0,
    }
}

impl Source {
    fn new(ours: c_ulong, offer: Offer, tell: Tell) -> Option<Source> {
        let x = Xlib::open().ok()?;
        unsafe {
            let d = (x.XOpenDisplay)(std::ptr::null());
            if d.is_null() {
                return None;
            }
            BEFORE.get_or_init(|| (x.XSetErrorHandler)(Some(sort_out)));
            MINE.lock().ok()?.push(d as usize);
            let root = (x.XDefaultRootWindow)(d);
            let me = (x.XCreateSimpleWindow)(d, root, -10, -10, 1, 1, 0, 0, 0);
            let atom = |n: &str| (x.XInternAtom)(d, CString::new(n).unwrap().as_ptr(), 0);
            let a = Atoms {
                aware: atom("XdndAware"),
                enter: atom("XdndEnter"),
                position: atom("XdndPosition"),
                status: atom("XdndStatus"),
                leave: atom("XdndLeave"),
                drop: atom("XdndDrop"),
                finished: atom("XdndFinished"),
                selection: atom("XdndSelection"),
                types: atom("XdndTypeList"),
                copy: atom("XdndActionCopy"),
                direct: atom("XdndDirectSave0"),
                uris: atom("text/uri-list"),
                text: atom("text/plain"),
                service: atom("application/x-kde-ark-dndextract-service"),
                path: atom("application/x-kde-ark-dndextract-path"),
                targets: atom("TARGETS"),
            };
            (x.XSelectInput)(d, me, xlib::PropertyChangeMask);
            (x.XSetSelectionOwner)(d, a.selection, me, xlib::CurrentTime);
            // For direct saving: the name that's suggested.
            let name = super::plain_name(&offer.names.first()?.0);
            (x.XChangeProperty)(d, me, a.direct, a.text, 8, xlib::PropModeReplace, name.as_ptr(), name.len() as c_int);
            let ark = if offer.local.is_empty() { Ark::start(tell.clone()) } else { None };
            Some(Source { x, d, root, me, ours, a, offer, tell, ark, target: None })
        }
    }

    fn run(&mut self, stop: &AtomicBool, state: &AtomicU8) {
        let mut last = (i32::MIN, i32::MIN);
        loop {
            let Some((at, down)) = self.pointer() else { return };
            if stop.load(Ordering::Relaxed) {
                crate::app::dbg_log("drag out: given up");
                self.leave();
                return;
            }
            if !down {
                crate::app::dbg_log(&format!("drag out: let go at {at:?}"));
                break;
            }
            let found = self.under(at);
            let now = found.as_ref().map(|f| f.0);
            if now != self.target.as_ref().map(|t| t.window) {
                self.leave();
                if let Some((w, version)) = found {
                    self.enter(w, version);
                }
                last = (i32::MIN, i32::MIN);
            }
            self.events(false);
            if let Some(t) = &mut self.target {
                // One question at a time; some programs don't answer when nothing changed.
                let free = t.waiting.is_none_or(|s| s.elapsed() > Duration::from_millis(400));
                if free && at != last {
                    last = at;
                    t.waiting = Some(Instant::now());
                    let (w, copy) = (t.window, self.a.copy);
                    self.send(w, self.a.position, [self.me as c_long, 0, ((at.0 as c_long) << 16) | (at.1 as c_long & 0xffff), 0, copy as c_long]);
                }
            }
            let inside = self.inside(at);
            state.store(if inside { INSIDE } else if self.target.as_ref().is_some_and(|t| t.accepts) { ACCEPTED } else { REFUSED }, Ordering::Relaxed);
            std::thread::sleep(Duration::from_millis(12));
        }
        // Let go. An answer may still be under way.
        let t0 = Instant::now();
        while self.target.as_ref().is_some_and(|t| t.waiting.is_some()) && t0.elapsed() < Duration::from_millis(500) {
            self.events(false);
            std::thread::sleep(Duration::from_millis(5));
        }
        match &self.target {
            Some(t) if t.accepts => {
                let w = t.window;
                if t.way == Way::Any && !self.fetch(stop) {
                    self.leave();
                    return;
                }
                let t0 = Instant::now();
                self.send(w, self.a.drop, [self.me as c_long, 0, 0, 0, 0]);
                self.serve(t0);
            }
            _ => self.leave(),
        }
    }

    /// Have the files downloaded, while the other program still waits for the button.
    fn fetch(&mut self, stop: &AtomicBool) -> bool {
        let (tx, rx) = std::sync::mpsc::channel();
        (self.tell)(Outcome::Fetch(tx));
        let t0 = Instant::now();
        while t0.elapsed() < FETCHING && !stop.load(Ordering::Relaxed) {
            match rx.try_recv() {
                Ok(done) => return done,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => return false,
                Err(_) => {}
            }
            self.events(false);
            std::thread::sleep(Duration::from_millis(20));
        }
        false
    }

    /// Answer the program on which things were dropped, until it's done.
    fn serve(&mut self, since: Instant) {
        while !self.events(true) && since.elapsed() < PATIENCE {
            std::thread::sleep(Duration::from_millis(5));
        }
        // Dolphin calls when it has finished with the drop.
        if let Some(a) = &self.ark {
            a.wait(Duration::from_secs(3));
        }
    }

    fn pointer(&self) -> Option<((i32, i32), bool)> {
        unsafe {
            let (mut root, mut child, mut rx, mut ry, mut wx, mut wy, mut mask) = (0, 0, 0, 0, 0, 0, 0 as c_uint);
            let ok = (self.x.XQueryPointer)(self.d, self.root, &mut root, &mut child, &mut rx, &mut ry, &mut wx, &mut wy, &mut mask);
            (ok != 0).then_some(((rx, ry), mask & xlib::Button1Mask != 0))
        }
    }

    /// Over our own window, not covered by another one.
    fn inside(&self, at: (i32, i32)) -> bool {
        let mut w = self.child_at(self.root, at);
        while let Some(c) = w {
            if c == self.ours {
                return true;
            }
            w = self.child_at(c, at);
        }
        false
    }

    fn child_at(&self, w: c_ulong, at: (i32, i32)) -> Option<c_ulong> {
        unsafe {
            let (mut x, mut y, mut child) = (0, 0, 0);
            let ok = (self.x.XTranslateCoordinates)(self.d, self.root, w, at.0, at.1, &mut x, &mut y, &mut child);
            (ok != 0 && child != 0).then_some(child)
        }
    }

    /// The window under the pointer that knows about dragging, and its version.
    fn under(&self, at: (i32, i32)) -> Option<(c_ulong, c_long)> {
        let mut w = self.child_at(self.root, at);
        while let Some(c) = w {
            if c == self.ours {
                return None;
            }
            if let Some(v) = self.numbers(c, self.a.aware).first() {
                return Some((c, (*v as c_long).min(5)));
            }
            w = self.child_at(c, at);
        }
        None
    }

    fn property(&self, w: c_ulong, name: c_ulong) -> Option<(c_int, c_ulong, *mut c_uchar)> {
        unsafe {
            let (mut kind, mut format, mut n, mut rest, mut data) = (0, 0, 0, 0, std::ptr::null_mut());
            let ok = (self.x.XGetWindowProperty)(self.d, w, name, 0, 4096, 0, xlib::AnyPropertyType as c_ulong, &mut kind, &mut format, &mut n, &mut rest, &mut data);
            (ok == 0 && !data.is_null()).then_some((format, n, data))
        }
    }

    fn numbers(&self, w: c_ulong, name: c_ulong) -> Vec<c_ulong> {
        let Some((format, n, data)) = self.property(w, name) else { return vec![] };
        // SAFETY: with format 32, Xlib gives an array of longs.
        let v = if format == 32 { unsafe { std::slice::from_raw_parts(data as *const c_ulong, n as usize) }.to_vec() } else { vec![] };
        unsafe { (self.x.XFree)(data as *mut _) };
        v
    }

    fn bytes(&self, w: c_ulong, name: c_ulong) -> Vec<u8> {
        let Some((format, n, data)) = self.property(w, name) else { return vec![] };
        let v = if format == 8 { unsafe { std::slice::from_raw_parts(data, n as usize) }.to_vec() } else { vec![] };
        unsafe { (self.x.XFree)(data as *mut _) };
        v
    }

    /// The name of the program that a window belongs to.
    fn class(&self, w: c_ulong) -> String {
        unsafe {
            let mut w = w;
            // The name can be on a window around or inside it.
            for _ in 0..6 {
                let mut h: xlib::XClassHint = std::mem::zeroed();
                if (self.x.XGetClassHint)(self.d, w, &mut h) != 0 {
                    let s = if h.res_class.is_null() { String::new() } else { CStr::from_ptr(h.res_class).to_string_lossy().into_owned() };
                    for p in [h.res_class, h.res_name] {
                        if !p.is_null() {
                            (self.x.XFree)(p as *mut _);
                        }
                    }
                    return s;
                }
                let (mut root, mut parent, mut kids, mut n) = (0, 0, std::ptr::null_mut(), 0);
                if (self.x.XQueryTree)(self.d, w, &mut root, &mut parent, &mut kids, &mut n) == 0 {
                    break;
                }
                if !kids.is_null() {
                    (self.x.XFree)(kids as *mut _);
                }
                if parent == 0 || parent == root {
                    break;
                }
                w = parent;
            }
            String::new()
        }
    }

    fn send(&self, to: c_ulong, what: c_ulong, data: [c_long; 5]) {
        unsafe {
            let mut e: xlib::XEvent = std::mem::zeroed();
            e.client_message = xlib::XClientMessageEvent { type_: xlib::ClientMessage, serial: 0, send_event: 1, display: self.d, window: to, message_type: what, format: 32, data: xlib::ClientMessageData::from(data) };
            (self.x.XSendEvent)(self.d, to, 0, 0, &mut e);
            (self.x.XFlush)(self.d);
        }
    }

    fn enter(&mut self, w: c_ulong, version: c_long) {
        let mut way = if self.offer.local.is_empty() { way_for(&self.class(w)) } else { Way::Local };
        if way == Way::Ark && self.ark.is_none() {
            way = Way::Any;
        }
        let a = &self.a;
        let types: Vec<c_ulong> = match way {
            Way::Local => vec![a.uris],
            Way::Direct => vec![a.direct],
            Way::Ark => vec![a.service, a.path],
            Way::Any => vec![a.direct, a.uris],
        };
        unsafe {
            (self.x.XChangeProperty)(self.d, self.me, a.types, xlib::XA_ATOM, 32, xlib::PropModeReplace, types.as_ptr() as *const _, types.len() as c_int);
        }
        let t = |i: usize| types.get(i).copied().unwrap_or(0) as c_long;
        self.send(w, a.enter, [self.me as c_long, version << 24, t(0), t(1), t(2)]);
        crate::app::dbg_log(&format!("drag out: over {:?} ({way:?})", self.class(w)));
        self.target = Some(Target { window: w, way, accepts: false, waiting: None });
    }

    fn leave(&mut self) {
        if let Some(t) = self.target.take() {
            self.send(t.window, self.a.leave, [self.me as c_long, 0, 0, 0, 0]);
        }
    }

    /// Deal with what came in. True: the other side has finished. `dropped`: the button has
    /// been released.
    fn events(&mut self, dropped: bool) -> bool {
        let mut done = false;
        unsafe {
            while (self.x.XPending)(self.d) > 0 {
                let mut e: xlib::XEvent = std::mem::zeroed();
                (self.x.XNextEvent)(self.d, &mut e);
                match e.get_type() {
                    xlib::ClientMessage => {
                        let m = e.client_message;
                        let from = m.data.get_long(0) as c_ulong;
                        if m.message_type == self.a.status {
                            if let Some(t) = self.target.as_mut().filter(|t| t.window == from) {
                                let yes = m.data.get_long(1) & 1 != 0;
                                if yes != t.accepts {
                                    crate::app::dbg_log(&format!("drag out: accepted {yes}"));
                                }
                                t.accepts = yes;
                                t.waiting = None;
                            }
                        } else if m.message_type == self.a.finished {
                            done = true;
                        }
                    }
                    xlib::SelectionRequest => {
                        let r = e.selection_request;
                        self.asked(r, dropped);
                    }
                    _ => {}
                }
            }
        }
        done
    }

    fn asked(&mut self, r: xlib::XSelectionRequestEvent, dropped: bool) {
        let a = &self.a;
        let way = self.target.as_ref().map_or(Way::Any, |t| t.way);
        crate::app::dbg_log(&format!("drag out: asked for {}, dropped {dropped}", self.atom_name(r.target)));
        if r.target == a.targets {
            let v = self.numbers(self.me, a.types);
            let raw: Vec<u8> = v.iter().flat_map(|x| x.to_ne_bytes()).collect();
            return self.answer_as(&r, xlib::XA_ATOM, 32, &raw, v.len());
        }
        if r.target == a.direct {
            // Now the other side has written the whole address there.
            let at = String::from_utf8_lossy(&self.bytes(self.me, a.direct)).into_owned();
            let dir = from_uri(&at).and_then(|p| p.parent().map(Path::to_path_buf)).filter(|d| d.is_dir());
            // Before the drop it's only a question.
            let said = match (dropped, dir) {
                (true, Some(d)) => {
                    (self.tell)(Outcome::Folder(d));
                    "S"
                }
                _ => "E",
            };
            return self.answer(&r, Some((a.direct, said.as_bytes())));
        }
        if let (Some(ark), true) = (&self.ark, r.target == a.service || r.target == a.path) {
            let s = if r.target == a.service { ark.name.clone() } else { ARK_PATH.to_string() };
            return self.answer(&r, Some((r.target, s.as_bytes())));
        }
        if r.target == a.uris && way != Way::Direct {
            // Some programs already ask on the way. For files from a server that's where
            // they're going to be.
            let list = uri_list(&self.offer.files());
            return self.answer(&r, Some((a.uris, list.as_bytes())));
        }
        self.answer(&r, None);
    }

    fn atom_name(&self, a: c_ulong) -> String {
        unsafe {
            let p = (self.x.XGetAtomName)(self.d, a);
            if p.is_null() {
                return a.to_string();
            }
            let s = CStr::from_ptr(p).to_string_lossy().into_owned();
            (self.x.XFree)(p as *mut _);
            s
        }
    }

    fn answer(&self, r: &xlib::XSelectionRequestEvent, data: Option<(c_ulong, &[u8])>) {
        match data {
            Some((kind, d)) => self.answer_as(r, kind, 8, d, d.len()),
            None => self.notify(r, 0),
        }
    }

    fn answer_as(&self, r: &xlib::XSelectionRequestEvent, kind: c_ulong, format: c_int, data: &[u8], n: usize) {
        let to = if r.property == 0 { r.target } else { r.property };
        unsafe {
            (self.x.XChangeProperty)(self.d, r.requestor, to, kind, format, xlib::PropModeReplace, data.as_ptr(), n as c_int);
        }
        self.notify(r, to);
    }

    fn notify(&self, r: &xlib::XSelectionRequestEvent, property: c_ulong) {
        unsafe {
            let mut e: xlib::XEvent = std::mem::zeroed();
            e.selection = xlib::XSelectionEvent { type_: xlib::SelectionNotify, serial: 0, send_event: 1, display: self.d, requestor: r.requestor, selection: r.selection, target: r.target, property, time: r.time };
            (self.x.XSendEvent)(self.d, r.requestor, 0, 0, &mut e);
            (self.x.XFlush)(self.d);
        }
    }
}

// ------------------------------------------------------------------ addresses of files

/// Several files as a list of addresses.
fn uri_list(files: &[PathBuf]) -> String {
    files.iter().map(|f| format!("{}\r\n", to_uri(f))).collect()
}

fn to_uri(p: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    let mut s = String::from("file://");
    for b in p.as_os_str().as_bytes() {
        match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' => s.push(*b as char),
            b => s.push_str(&format!("%{b:02X}")),
        }
    }
    s
}

/// "file://host/a%20b", without a check of the host: it's this computer.
fn from_uri(s: &str) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    let s = s.trim().trim_end_matches('\0');
    let rest = match s.strip_prefix("file://") {
        Some(r) => &r[r.find('/')?..],
        None => s.strip_prefix("file:").filter(|r| r.starts_with('/'))?,
    };
    let b = rest.as_bytes();
    let (mut out, mut i) = (Vec::new(), 0);
    while i < b.len() {
        let hex = (b[i] == b'%').then(|| rest.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok())).flatten();
        out.push(hex.unwrap_or(b[i]));
        i += if hex.is_some() { 3 } else { 1 };
    }
    Some(PathBuf::from(std::ffi::OsString::from_vec(out)))
}

// ------------------------------------------------------------------ Dolphin

const ARK_PATH: &str = "/DndExtract/cybertux";

/// What Ark offers to Dolphin: a call that says into which folder to extract.
struct Ark {
    /// Our name on the bus.
    name: String,
    stop: Arc<AtomicBool>,
    called: Arc<AtomicBool>,
}

impl Ark {
    fn start(tell: Tell) -> Option<Ark> {
        use dbus::blocking::Connection;
        use dbus::channel::MatchingReceiver;
        let (tx, rx) = std::sync::mpsc::channel();
        let (stop, called) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
        let (s, c) = (stop.clone(), called.clone());
        std::thread::spawn(move || {
            let Ok(conn) = Connection::new_session() else { return };
            let c2 = c.clone();
            conn.start_receive(
                dbus::message::MatchRule::new_method_call(),
                Box::new(move |m, conn| {
                    use dbus::channel::Sender;
                    let ours = m.path().is_some_and(|p| &*p == ARK_PATH) && m.member().is_some_and(|n| &*n == "extractSelectedFilesTo");
                    let dir = ours.then(|| m.read1::<String>().ok()).flatten().and_then(|d| from_uri(&d).or_else(|| d.starts_with('/').then(|| PathBuf::from(d))));
                    match dir.filter(|d| d.is_dir()) {
                        Some(d) => {
                            if !c2.swap(true, Ordering::Relaxed) {
                                tell(Outcome::Folder(d));
                            }
                            let _ = conn.send(m.method_return());
                        }
                        None => {
                            if let Some(e) = dbus::channel::default_reply(&m) {
                                let _ = conn.send(e);
                            }
                        }
                    }
                    true
                }),
            );
            let _ = tx.send(conn.unique_name().to_string());
            while !s.load(Ordering::Relaxed) {
                if conn.process(Duration::from_millis(50)).is_err() {
                    break;
                }
            }
        });
        let name = rx.recv_timeout(Duration::from_secs(1)).ok()?;
        Some(Ark { name, stop, called })
    }

    fn wait(&self, limit: Duration) {
        let t0 = Instant::now();
        while !self.called.load(Ordering::Relaxed) && t0.elapsed() < limit {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Ark {
    fn drop(&mut self) {
        // The answer to its last call has to get out.
        let s = self.stop.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(500));
            s.store(true, Ordering::Relaxed);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_of_files() {
        let p = PathBuf::from("/tmp/ä b%/#1.txt");
        assert_eq!(to_uri(&p), "file:///tmp/%C3%A4%20b%25/%231.txt");
        assert_eq!(from_uri(&to_uri(&p)), Some(p.clone()));
        assert_eq!(from_uri("file://my-pc/home/x%20y/z\0"), Some("/home/x y/z".into()));
        assert_eq!(from_uri("http://x/y"), None);
        assert_eq!(uri_list(&[p.clone(), p]).matches("\r\n").count(), 2);
    }

    #[test]
    fn who_gets_what() {
        assert_eq!(way_for("Nemo"), Way::Direct);
        assert_eq!(way_for("Pcmanfm"), Way::Direct);
        assert_eq!(way_for("pcmanfm-qt"), Way::Any);
        assert_eq!(way_for("dolphin"), Way::Ark);
        assert_eq!(way_for("org.gnome.Nautilus"), Way::Any);
    }
}
