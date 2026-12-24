//! The living part of the hall: robots, camera, pointing. Knows time and [`HallInput`], nothing else.
use crate::app::warehouse::scene::*;
use std::collections::{HashMap, HashSet};

/// What the user did in the hall. `folder: None` = the open folder itself.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    OpenFolder(Side, String),
    PickFile {
        side: Side,
        folder: Option<String>,
        name: String,
    },
    ShowTransfer(u64),
    /** let go over a rack; `what` = the box or row that was dragged, `None` if the drag came from elsewhere */
    DropOn {
        side: Side,
        folder: Option<String>,
        what: Option<Dragged>,
    },
    /** the frames were too slow for 3 seconds; the view has already gone down to this level (only while `detail_auto` is on) */
    TooSlow(crate::app::warehouse::detail::Detail),
}
#[derive(Clone, Debug, PartialEq)]
pub struct Dragged {
    pub side: Side,
    pub folder: Option<String>,
    pub name: String,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Phase {
    ToShelf,
    Take,
    Carry,
    Put,
    Home,
}
struct Bot {
    job: Job,
    phase: Phase,
    /** progress of the phase; while loading it only runs when the picker stands ready */
    t: f32,
    waited: f32,
    shown: f32,
    /// distance along the way, speed, turning speed
    l: f32,
    v: f32,
    w: f32,
    /// lean while speeding up and braking; how far the springs give, and how fast
    pitch: f32,
    sag: f32,
    sag_v: f32,
    path: Path,
    way: Path,
    from: Slot,
    to: Slot,
    dock: usize,
    pos: [f32; 2],
    yaw: f32,
    off: f32,
    roll: f32,
    glow: f32,
    ring: f32,
    col: [f32; 3],
    line: f32,
}
#[derive(Clone, Copy)]
struct View {
    at: [f32; 3],
    yaw: f32,
    pitch: f32,
    dist: f32,
    shift: [f32; 2],
}
struct Rig {
    from: View,
    to: View,
    home: View,
    t: f32,
    focus: Option<(Side, Option<String>)>,
    at_home: bool,
}

/// A picker in motion: column, height, reach with their speeds, and whom it serves.
#[derive(Clone)]
struct Picker {
    at: Station,
    x: f32,
    y: f32,
    reach: f32,
    v: [f32; 3],
    col: [f32; 3],
    glow: f32,
    user: Option<u64>,
    /// jaws 0 open .. 1 closed, half width between them, flash of the lock
    grip: f32,
    width: f32,
    flash: f32,
}
/// Who holds the box.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Holder {
    Shelf,
    Fork,
    Deck,
}
struct Grip {
    load: Load,
    y: f32,
    reach: f32,
    jaws: f32,
    holder: Holder,
}

pub struct Hall {
    bots: Vec<Bot>,
    pickers: Vec<Option<Picker>>,
    places: HashMap<Key, f32>,
    placed: Vec<Placed>,
    plan: Option<Plan>,
    last: Option<f64>,
    now: f64,
    rig: Option<Rig>,
    frame: ([f32; 2], [f32; 4]),
    marked: HashSet<String>,
    mark: f32,
    mark_on: bool,
    /// slow sway: phase, its present speed (0..1), seconds since the user last moved the camera
    sway: f32,
    sway_go: f32,
    rest: f32,
    pub hover: Option<Thing>,
    /** jump instead of glide, no sway, no pulses */
    pub less_motion: bool,
    /** no sway, but everything else */
    pub no_sway: bool,
    /** the level without a live hall: the camera stays, robots wait in their bays, transfers are only points on their route */
    pub still: bool,
}
impl Default for Hall {
    fn default() -> Self {
        Self {
            bots: vec![],
            pickers: vec![],
            places: HashMap::new(),
            placed: vec![],
            plan: None,
            last: None,
            now: 0.0,
            rig: None,
            frame: ([1.0; 2], [0.0, 0.0, 1.0, 1.0]),
            marked: HashSet::new(),
            mark: 0.0,
            mark_on: false,
            sway: 0.0,
            sway_go: 0.0,
            rest: 99.0,
            hover: None,
            less_motion: false,
            no_sway: false,
            still: false,
        }
    }
}

/// Robots in the hall at once; further transfers wait for a free one.
pub const ROBOTS_MAX: usize = 6;
const FLIGHT: f32 = 0.6;
/// Time a picker needs for one box, once it stands in front of it.
const HANDLE: f32 = 2.0;
/// Speed (units a second) and acceleration of the vehicles, turning speed and acceleration.
const SPEED: f32 = 9.5;
const PUSH: f32 = 14.0;
const TURN: f32 = 4.2;
const TURN_PUSH: f32 = 17.0;
const SWAY: f32 = 0.122; // 7 degrees
const SWAY_ROUND: f32 = 27.0;
const SWAY_REST: f32 = 4.0;
fn ease(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}
fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}
fn lerp3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [0, 1, 2].map(|i| lerp(a[i], b[i], t))
}
fn turned(a: f32, b: f32) -> f32 {
    let mut d = (b - a) % std::f32::consts::TAU;
    if d > std::f32::consts::PI {
        d -= std::f32::consts::TAU
    }
    if d < -std::f32::consts::PI {
        d += std::f32::consts::TAU
    }
    d
}
fn follow(rate: f32, dt: f32) -> f32 {
    1.0 - (-rate * dt).exp()
}
/// The way a motor drives a slide: even acceleration, constant speed, even braking.
fn ramp(t: f32) -> f32 {
    let (t, r) = (t.clamp(0.0, 1.0), 0.28);
    if t < r {
        t * t / (2.0 * r * (1.0 - r))
    } else if t > 1.0 - r {
        1.0 - (1.0 - t).powi(2) / (2.0 * r * (1.0 - r))
    } else {
        (t - r / 2.0) / (1.0 - r)
    }
}
/// The same for an axis whose goal may change: never faster than `fast`, never harder than `push`, stops exactly at `to`.
fn servo(p: &mut f32, v: &mut f32, to: f32, fast: f32, push: f32, dt: f32) {
    let miss = to - *p;
    let want = miss.signum() * (2.0 * push * miss.abs()).sqrt().min(fast);
    *v += (want - *v).clamp(-2.0 * push * dt, push * dt.max(0.0) * if want.abs() < v.abs() { 2.0 } else { 1.0 });
    let step = *v * dt;
    if miss.abs() < 0.0015 || (step.signum() == miss.signum() && step.abs() >= miss.abs()) {
        *p = to;
        *v = 0.0;
    } else {
        *p += step;
    }
}

impl Bot {
    /// Drives along its way up to `goal` (distance): speeds up and brakes evenly, stops at corners and turns on the spot.
    /// Never goes back. `reverse` = out of the bay backwards. True when it is there.
    fn drive(&mut self, goal: f32, reverse: bool, dt: f32) -> bool {
        let p = if matches!(self.phase, Phase::ToShelf | Phase::Home) { &self.way } else { &self.path };
        let n = p.at.len();
        if n < 2 {
            return true;
        }
        let i = p.at.partition_point(|a| *a <= self.l + 1e-3).clamp(1, n - 1);
        let next = if i < n - 1 { p.at[i].min(goal) } else { goal };
        let (a, b) = (p.pts[i - 1], p.pts[i]);
        let mut head = (-(b[1] - a[1])).atan2(b[0] - a[0]);
        if reverse && i == 1 {
            head += std::f32::consts::PI;
        }
        if goal - self.l < 1e-4 {
            self.v = 0.0;
            return true;
        }
        if !self.face(head, dt) {
            self.v = 0.0;
            return false;
        }
        let left = next - self.l;
        if left > 0.0 {
            self.v = (self.v + PUSH * dt).min(SPEED).min((2.0 * PUSH * left).sqrt());
            self.l += (self.v * dt).min(left);
            if next - self.l < 0.0015 {
                self.l = next;
            }
        }
        goal - self.l < 1e-4
    }
    /// Turns on the spot; true once it looks that way.
    fn face(&mut self, head: f32, dt: f32) -> bool {
        let miss = turned(self.yaw, head);
        if miss.abs() < 0.004 {
            self.yaw = head;
            self.w = 0.0;
            return true;
        }
        let want = miss.signum() * (2.0 * TURN_PUSH * miss.abs()).sqrt().min(TURN);
        self.w += (want - self.w).clamp(-2.0 * TURN_PUSH * dt, 2.0 * TURN_PUSH * dt);
        let step = self.w * dt;
        if step.abs() >= miss.abs() {
            self.yaw = head;
            self.w = 0.0;
            return true;
        }
        self.yaw += step;
        false
    }
    /// +1 when it drives away from this computer, -1 the other way.
    fn dir(&self) -> f32 {
        if self.job.to_server {
            1.0
        } else {
            -1.0
        }
    }
    /// The place it is loaded or unloaded at, if that is what it does or what comes next.
    fn stop(&self) -> Option<&Slot> {
        match self.phase {
            Phase::ToShelf | Phase::Take => Some(&self.from),
            Phase::Carry | Phase::Put => Some(&self.to),
            Phase::Home => None,
        }
    }
    fn riding(&self) -> Load {
        let (s, c) = self.yaw.sin_cos();
        let half = self.from.half.map(|v| v * DECK_SCALE);
        let back = self.dir() < 0.0;
        Load {
            pos: [self.pos[0] - DECK_BACK * c, DECK_Y + half[1] + self.sag - DECK_BACK * self.pitch, self.pos[1] + DECK_BACK * s],
            half,
            yaw: self.yaw - if back { std::f32::consts::PI } else { 0.0 },
            seed: self.from.seed,
            tilt: if back { -self.pitch } else { self.pitch },
        }
    }
    /// Box and fork while loading: `u` 0 = box on the shelf, 1 = box on the deck. Putting away runs the same thing backwards.
    fn grip(&self, u: f32, at: &Station) -> Grip {
        let shelf = if self.phase == Phase::Put { &self.to } else { &self.from };
        let part = |a: f32, b: f32| ramp((u - a) / (b - a));
        let toward = (at.lane - at.z).signum();
        let deck_z = at.lane + self.off;
        // extend, close the jaws; out of the shelf, down (or up) in the gap, over the deck, down on it; open, retract
        let up = if at.table { 0.72 } else { 0.05 };
        let gap = at.z + toward * 0.03;
        let over = if self.off > 0.3 { 1.75 } else { DECK_Y + 0.06 };
        let floor = shelf.pos[1] - shelf.half[1];
        let (lift, out, down, across, set) = if at.table {
            (part(0.21, 0.38), part(0.36, 0.58), part(0.60, 0.82), part(0.52, 0.77), part(0.81, 0.87))
        } else {
            (part(0.21, 0.29), part(0.28, 0.50), part(0.44, 0.68), part(0.59, 0.80), part(0.79, 0.86))
        };
        let foot = lerp(lerp(lerp(floor, floor + up, lift), over, down), DECK_Y, set);
        let z = lerp(lerp(shelf.pos[2], gap, out), deck_z, across);
        let half = shelf.half.map(|v| v * lerp(1.0, DECK_SCALE, across));
        let holder = if u < 0.21 {
            Holder::Shelf
        } else if u < 0.88 {
            Holder::Fork
        } else {
            Holder::Deck
        };
        let reach = match holder {
            Holder::Shelf => (shelf.pos[2] - at.z) * part(0.0, 0.16),
            Holder::Fork => z - at.z,
            Holder::Deck => (deck_z - at.z) * (1.0 - part(0.91, 1.0)),
        };
        let jaws = part(0.16, 0.21) - part(0.88, 0.91);
        let load = Load { pos: [shelf.pos[0], foot + half[1], z], half, yaw: shelf.yaw * (1.0 - across), seed: shelf.seed, tilt: 0.0 };
        Grip { load, y: foot, reach, jaws, holder }
    }
    fn reroute(&mut self, plan: &Plan, i: &HallInput, taken: &[Key]) {
        let (a, b) = if self.job.to_server { (Side::Here, Side::Server) } else { (Side::Server, Side::Here) };
        let used = |side: Side, folder: &Option<String>| -> Vec<usize> { taken.iter().filter(|k| k.0 == side && k.1 == *folder).map(|k| k.2).collect() };
        self.from = plan.slot(a, i.place(a), self.job.from.as_deref(), &self.job.name, &[]);
        self.to = plan.slot(b, i.place(b), self.job.to.as_deref(), &self.job.name, &used(b, &self.job.to));
        // the box keeps its size and look when it stands on the other side
        let stop = |s: &Slot| (s.pos[0] + DECK_BACK * self.dir(), s.lane);
        let (f, t) = (stop(&self.from), stop(&self.to));
        self.path = plan.route(f, t);
        self.way = if self.phase == Phase::Home { plan.from_dock(self.dock, t).reversed() } else { plan.from_dock(self.dock, f) };
        if self.phase == Phase::Carry {
            self.l = self.shown * self.path.len();
        }
    }
    /// Back to its bay over the lines, from wherever it stands.
    fn go_home(&mut self, plan: &Plan) {
        self.way = plan.from_dock(self.dock, (self.pos[0], plan.nearest(self.pos[1]))).reversed();
        self.phase = Phase::Home;
        self.t = 0.0;
        self.l = 0.0;
        self.v = 0.0;
    }
}
impl Rig {
    fn view(&self) -> View {
        let (a, b, t) = (&self.from, &self.to, ease(self.t));
        if self.t >= 1.0 {
            return *b;
        }
        View {
            at: lerp3(a.at, b.at, t),
            yaw: lerp(a.yaw, b.yaw, t),
            pitch: lerp(a.pitch, b.pitch, t),
            dist: lerp(a.dist.ln(), b.dist.ln(), t).exp(),
            shift: [lerp(a.shift[0], b.shift[0], t), lerp(a.shift[1], b.shift[1], t)],
        }
    }
    fn fly(&mut self, to: View, focus: Option<(Side, Option<String>)>, at_home: bool) {
        self.from = self.view();
        self.to = to;
        self.t = 0.0;
        self.focus = focus;
        self.at_home = at_home;
    }
    fn set(&mut self, v: View) {
        self.from = v;
        self.to = v;
        self.t = 1.0;
        self.at_home = false;
    }
}

impl Hall {
    /// Moves everything on to `now` (seconds, any start). Call once per frame, before `scene`.
    /// `free` = the part of the view that no panel covers (left, top, right, bottom).
    pub fn step(&mut self, input: &HallInput, now: f64, size: [f32; 2], free: [f32; 4]) {
        let plan = Plan::new(input);
        let first = self.last.is_none();
        let mut dt = (now - self.last.unwrap_or(now)).clamp(0.0, 1.0) as f32;
        self.last = Some(now);
        self.now = now;
        let frame = dt;
        let new_plan = self.plan.as_ref() != Some(&plan);
        if new_plan {
            self.plan = Some(plan.clone());
            self.placed.clear();
            self.places.clear();
            for n in 0..self.bots.len() {
                let taken = self.taken(n);
                self.bots[n].reroute(&plan, input, &taken);
            }
            self.pickers = plan
                .stations()
                .into_iter()
                .map(|s| s.map(|at| Picker { at, x: at.home, y: 0.5, reach: 0.0, v: [0.0; 3], col: ICE, glow: 0.0, user: None, grip: 0.0, width: 0.24, flash: 0.0 }))
                .collect();
        }
        for n in 0..self.bots.len() {
            let taken = self.taken(n);
            let b = &mut self.bots[n];
            match input.jobs.iter().find(|j| j.id == b.job.id) {
                Some(j) => {
                    let moved = j.from != b.job.from || j.to != b.job.to;
                    b.job = j.clone();
                    if moved {
                        b.reroute(&plan, input, &taken);
                    }
                }
                None if b.job.done > 0.999 || b.job.state == State::Arrived => {
                    b.job.done = 1.0;
                    b.job.state = State::Arrived;
                }
                None => {
                    if b.phase != Phase::Home && b.phase != Phase::Put {
                        b.go_home(&plan)
                    }
                }
            }
        }
        for j in &input.jobs {
            if self.bots.len() >= ROBOTS_MAX {
                break;
            }
            if self.bots.iter().any(|b| b.job.id == j.id) || j.state == State::Arrived {
                continue;
            }
            // the nearest free bay, on the side where the box stands
            let dock = (0..DOCKS.len()).filter(|d| !self.bots.iter().any(|b| b.dock == *d)).min_by_key(|d| ((DOCKS[*d] > 0.0) == j.to_server, *d)).unwrap_or(j.id as usize % DOCKS.len());
            let none = || Path::new(vec![[0.0; 2]; 2]);
            let blank = plan.slot(Side::Here, &input.here, None, &j.name, &[]);
            let taken = self.taken(usize::MAX);
            let mut b = Bot {
                job: j.clone(),
                phase: Phase::ToShelf,
                t: 0.0,
                waited: 0.0,
                shown: 0.0,
                l: 0.0,
                v: 0.0,
                w: 0.0,
                pitch: 0.0,
                sag: 0.0,
                sag_v: 0.0,
                path: none(),
                way: none(),
                from: blank.clone(),
                to: blank,
                dock,
                pos: [DOCKS[dock], plan.dock_z()],
                yaw: -std::f32::consts::FRAC_PI_2,
                off: 0.0,
                roll: 0.0,
                glow: 0.0,
                ring: 0.0,
                col: ICE,
                line: 0.0,
            };
            b.reroute(&plan, input, &taken);
            if first || self.less_motion || self.still {
                b.phase = Phase::Carry;
                b.shown = j.done;
                b.l = b.shown * b.path.len();
                let (p, d) = b.path.pos(b.shown);
                b.pos = p;
                b.yaw = (-d[1]).atan2(d[0]);
            }
            self.bots.push(b);
        }
        while dt > 0.0 {
            let d = dt.min(1.0 / 30.0);
            dt -= d;
            self.tick(d, &plan);
        }
        self.bots.retain(|b| !(b.phase == Phase::Home && b.t >= 1.0));
        self.shelves(input, frame);
        // the resting view: the whole hall between the panels
        if self.rig.is_none() || new_plan || self.frame != (size, free) {
            self.frame = (size, free);
            let c = Camera { at: [0.0; 3], yaw: 0.16, pitch: 0.75, dist: 30.0, shift: [0.0; 2], free, size }.fit(&plan.outline(), SWAY);
            let home = View { at: c.at, yaw: c.yaw, pitch: c.pitch, dist: c.dist, shift: c.shift };
            let rig = self.rig.get_or_insert(Rig { from: home, to: home, home, t: 1.0, focus: None, at_home: true });
            rig.home = home;
            if rig.at_home {
                rig.to = home;
            }
        }
        let rig = self.rig.as_mut().unwrap();
        if let Some((s, f)) = &rig.focus {
            if plan.centre(*s, input.place(*s), f.as_deref()).is_none() {
                let h = rig.home;
                rig.fly(h, None, true);
            }
        }
    }
    /// Places that other robots or fresh boxes already have.
    fn taken(&self, but: usize) -> Vec<Key> {
        self.bots.iter().enumerate().filter(|(i, b)| *i != but && b.phase != Phase::Home).map(|(_, b)| b.to.key.clone()).chain(self.placed.iter().map(|p| p.slot.key.clone())).collect()
    }
    /// Which boxes are away from their shelf. A box is in one place only: on the shelf, on the fork or on the robot.
    fn shelves(&mut self, input: &HallInput, dt: f32) {
        let files = |k: &Key| -> &[File] {
            let p = input.place(k.0);
            match &k.1 {
                None => &p.files,
                Some(f) => p.folders.iter().find(|r| r.name == *f).map_or(&[], |r| &r.files),
            }
        };
        for v in self.places.values_mut() {
            *v += (1.12 - *v) * follow(4.0, dt);
        }
        self.places.retain(|_, v| *v < 1.0);
        for p in &mut self.placed {
            p.age += dt;
        }
        self.placed.retain(|p| !files(&p.slot.key).iter().any(|f| f.name == p.file.name));
        while self.placed.len() > 60 {
            self.placed.remove(0);
        }
        for p in &self.placed {
            self.places.insert(p.slot.key.clone(), 0.0);
        }
        for b in &self.bots {
            let here = |s: &Slot| files(&s.key).get(s.key.2).is_some_and(|f| f.name == b.job.name);
            let away = match b.phase {
                Phase::Take => self.held(b).is_some_and(|g| g.holder != Holder::Shelf),
                Phase::Carry | Phase::Put => true,
                _ => false,
            };
            if away {
                self.places.insert(b.from.key.clone(), 0.0);
            }
            // the new place is empty until the box is in it, also when the server already lists the unfinished file
            if b.phase != Phase::Home && (here(&b.to) || b.phase == Phase::Put) {
                self.places.insert(b.to.key.clone(), 0.0);
            }
        }
    }
    fn held(&self, b: &Bot) -> Option<Grip> {
        let p = self.pickers.get(b.stop()?.station)?.as_ref()?;
        match b.phase {
            Phase::Take => Some(b.grip(b.t, &p.at)),
            Phase::Put => Some(b.grip(1.0 - b.t, &p.at)),
            _ => None,
        }
    }
    /// Moves the pickers and lets the robots' loading go on where one stands ready.
    fn pick_up(&mut self, dt: f32) {
        let (calm, secs) = (self.less_motion || self.still, if self.less_motion || self.still { 0.12 } else { HANDLE });
        for (n, p) in self.pickers.iter_mut().enumerate() {
            let Some(p) = p else { continue };
            let mine = |b: &Bot| b.stop().is_some_and(|s| s.station == n);
            // whoever is being served stays; then who waits here; then who is on the way, so that the mast is there first
            let rank = |b: &Bot| match b.phase {
                _ if !mine(b) => None,
                Phase::Take | Phase::Put if b.t > 0.0 => Some(0),
                Phase::Take | Phase::Put => Some(if b.off < 0.05 { 1 } else { 2 }),
                Phase::ToShelf => Some(3),
                Phase::Carry if b.shown > 0.72 && matches!(b.job.state, State::Moving | State::Arrived) => Some(4),
                _ => None,
            };
            let user = self.bots.iter().enumerate().filter_map(|(i, b)| rank(b).map(|r| (r, i))).min();
            p.user = user.map(|u| self.bots[u.1].job.id);
            let (mut goal, mut ready) = ([p.at.home, 0.5, 0.0], None);
            if let Some((r, i)) = user {
                let b = &self.bots[i];
                let s = b.stop().unwrap();
                goal = [s.pos[0], if matches!(b.phase, Phase::ToShelf | Phase::Take) { s.pos[1] - s.half[1] } else { DECK_Y }, 0.0];
                if r <= 2 {
                    ready = Some(i);
                }
            }
            if calm {
                [p.x, p.y, p.reach] = goal;
                p.v = [0.0; 3];
            }
            let there = (p.x - goal[0]).abs() < 0.012 && (p.y - goal[1]).abs() < 0.012 && p.reach.abs() < 0.012;
            let mut serving = false;
            if let Some(i) = ready {
                let b = &mut self.bots[i];
                b.waited += dt;
                let straight = turned(b.yaw, if b.dir() > 0.0 { 0.0 } else { std::f32::consts::PI }).abs() < 0.04;
                // beside another robot that doesn't move on, it reaches over after a while
                if calm || b.t > 0.0 || (there && straight && (b.off < 0.05 || b.waited > 2.5)) {
                    serving = true;
                    b.t = (b.t + dt / secs).min(1.0);
                    let g = b.grip(if b.phase == Phase::Take { b.t } else { 1.0 - b.t }, &p.at);
                    p.x = goal[0];
                    p.y = g.y;
                    p.reach = g.reach;
                    p.v = [0.0; 3];
                    // the lock flashes when the jaws have closed
                    if g.jaws > 0.99 && p.grip <= 0.99 {
                        p.flash = 1.0;
                    }
                    p.grip = g.jaws;
                    p.width = g.load.half[0];
                }
            }
            if !serving && !calm {
                p.grip = (p.grip - dt * 8.0).max(0.0);
                servo(&mut p.reach, &mut p.v[2], 0.0, 3.0, 14.0, dt);
                if p.reach.abs() < 0.08 {
                    servo(&mut p.x, &mut p.v[0], goal[0], 5.2, 11.0, dt);
                    servo(&mut p.y, &mut p.v[1], goal[1], 2.6, 9.0, dt);
                }
            }
            let (col, glow) = user.filter(|u| u.0 <= 2).map_or((ICE, if user.is_some() { 0.35 } else { 0.0 }), |u| (self.bots[u.1].col, 1.0));
            for k in 0..3 {
                p.col[k] += (col[k] - p.col[k]) * follow(7.0, dt);
            }
            p.glow += (glow - p.glow) * follow(5.0, dt);
            p.flash *= 1.0 - follow(9.0, dt);
        }
    }
    fn tick(&mut self, dt: f32, plan: &Plan) {
        let calm = self.less_motion || self.still;
        self.pick_up(dt);
        let mut fresh = vec![];
        for i in 0..self.bots.len() {
            // side by side when two share a line
            let me = self.bots[i].pos;
            let mut want = 0.0f32;
            for o in &self.bots[..i] {
                if o.phase != Phase::Home && (o.pos[0] - me[0]).abs() < 2.3 && (o.pos[1] - o.off - me[1] + self.bots[i].off).abs() < 0.9 && o.off < 0.6 {
                    want = 1.28;
                }
            }
            let b = &mut self.bots[i];
            let old = b.pos;
            if !(matches!(b.phase, Phase::Take | Phase::Put) && b.t > 0.0) {
                b.off += (want - b.off) * follow(2.5, dt);
            }
            let col = match b.job.state {
                State::Moving => ICE,
                State::Stopped => ORANGE,
                State::Asking => AMBER,
                State::Arrived => {
                    if b.phase == Phase::Put || (b.phase == Phase::Home && b.t < 0.75) {
                        GREEN
                    } else {
                        ICE
                    }
                }
            };
            for k in 0..3 {
                b.col[k] += (col[k] - b.col[k]) * follow(7.0, dt);
            }
            let (glow, ring) = match (b.phase, b.job.state) {
                (Phase::Put, _) => (4.2, 1.0),
                (Phase::Home, State::Arrived) => (4.2 * (1.0 - b.t * 1.3).max(0.0), 0.0),
                (_, State::Stopped | State::Asking) => (6.0, 1.0),
                _ => (0.8, 0.0),
            };
            b.glow += (glow - b.glow) * follow(5.0, dt);
            b.ring += (ring - b.ring) * follow(5.0, dt);
            let line = if matches!(b.phase, Phase::Take | Phase::Carry) { 1.0 } else { 0.0 };
            b.line += (line - b.line) * follow(3.5, dt);
            let speed = b.v;
            match b.phase {
                Phase::ToShelf | Phase::Home => {
                    let (home, len) = (b.phase == Phase::Home, b.way.len());
                    let there = if calm {
                        b.l = len;
                        true
                    } else {
                        b.drive(len, !home, dt)
                    };
                    b.pos = b.way.pos(b.l / len.max(1e-3)).0;
                    b.t = if there { 1.0 } else { (b.l / len.max(1e-3)).min(0.999) };
                    if there && !home {
                        b.phase = Phase::Take;
                        b.t = 0.0;
                        b.waited = 0.0;
                        b.l = 0.0;
                    }
                }
                Phase::Take | Phase::Put => {
                    b.pos = b.path.pos(if b.phase == Phase::Take { 0.0 } else { 1.0 }).0;
                    let head = if b.dir() > 0.0 { 0.0 } else { std::f32::consts::PI };
                    if calm {
                        b.yaw = head;
                    } else {
                        b.face(head, dt);
                    }
                    if b.t >= 1.0 {
                        if b.phase == Phase::Take {
                            b.phase = Phase::Carry;
                            b.t = 0.0;
                            b.l = 0.0;
                        } else {
                            fresh.push(Placed { slot: b.to.clone(), file: File { name: b.job.name.clone(), kind: b.job.kind }, age: 0.0 });
                            b.go_home(plan);
                        }
                    }
                }
                Phase::Carry => {
                    // stands where the transfer really is; what it missed while loading or turning it catches up; never back
                    let len = b.path.len();
                    let goal = if b.job.state == State::Arrived { len } else { b.job.done.clamp(0.0, 1.0) * len };
                    if calm {
                        b.l = b.l.max(goal);
                        let d = b.path.pos(b.l / len.max(1e-3)).1;
                        b.yaw = (-d[1]).atan2(d[0]);
                    } else if goal > b.l {
                        b.drive(goal, false, dt);
                    } else {
                        b.v = 0.0;
                    }
                    b.shown = b.shown.max(b.l / len.max(1e-3)).min(1.0);
                    b.pos = b.path.pos(b.shown).0;
                    if b.job.state == State::Arrived && len - b.l < 1e-3 {
                        b.phase = Phase::Put;
                        b.t = 0.0;
                        b.waited = 0.0;
                        b.shown = 1.0;
                    }
                }
            }
            // springs: lean back when it speeds up, forward when it brakes; sink a little under the load
            let push = if calm { 0.0 } else { ((b.v - speed) / dt.max(1e-3)).clamp(-PUSH, PUSH) };
            b.pitch += (push * 0.0013 - b.pitch) * follow(11.0, dt);
            let loaded = b.phase == Phase::Carry || (b.phase == Phase::Take && b.t > 0.86) || (b.phase == Phase::Put && b.t < 0.14);
            let rest = if loaded { -0.014 } else { 0.0 };
            b.sag_v += ((rest - b.sag) * 420.0 - b.sag_v * 26.0) * dt;
            b.sag += b.sag_v * dt;
            b.pos[1] += b.off;
            b.roll -= ((b.pos[0] - old[0]).powi(2) + (b.pos[1] - old[1]).powi(2)).sqrt() / 0.19;
        }
        for p in fresh {
            self.placed.retain(|q| q.slot.key != p.slot.key);
            self.placed.push(p);
        }
        self.mark += ((self.mark_on as u8 as f32) - self.mark) * follow(9.0, dt);
        if self.mark < 0.01 {
            self.mark = 0.0;
        }
        if let Some(r) = &mut self.rig {
            r.t = if calm { 1.0 } else { (r.t + dt / FLIGHT).min(1.0) };
        }
        // the sway only ever slows down or speeds up, so the picture never jumps
        self.rest += dt;
        let (go, rate) = if calm || self.no_sway || self.hover.is_some() {
            (0.0, 9.0)
        } else if self.rest < SWAY_REST {
            (0.0, 14.0)
        } else {
            (1.0, 0.9)
        };
        self.sway_go += (go - self.sway_go) * follow(rate, dt);
        self.sway = (self.sway + dt * self.sway_go * std::f32::consts::TAU / SWAY_ROUND) % std::f32::consts::TAU;
    }
    /// The picture of this moment.
    pub fn scene(&self, input: &HallInput) -> Scene {
        let plan = self.plan.as_ref().expect("step first");
        let breathe = if self.less_motion { 1.0 } else { 0.86 + 0.14 * (self.now * 3.0).sin() as f32 };
        let bots: &[Bot] = if self.still { &[] } else { &self.bots };
        let mut poses: Vec<Pose> = bots
            .iter()
            .map(|b| {
                let load = match b.phase {
                    Phase::ToShelf | Phase::Home => None,
                    Phase::Carry => Some(b.riding()),
                    Phase::Take | Phase::Put => self.held(b).and_then(|g| match g.holder {
                        Holder::Shelf if b.phase == Phase::Take => None,
                        Holder::Deck => Some(b.riding()),
                        _ => Some(g.load),
                    }),
                };
                let hot = matches!(b.job.state, State::Stopped | State::Asking);
                let on = self.hover == Some(Thing::Robot(b.job.id));
                Pose {
                    id: Some(b.job.id),
                    pos: b.pos,
                    yaw: b.yaw,
                    pitch: b.pitch,
                    sag: b.sag,
                    core: if hot { 1.5 * breathe } else { 1.15 + b.glow * 0.12 },
                    busy: if self.less_motion || hot { 0.0 } else { 1.0 },
                    clamp: match b.phase {
                        Phase::Carry => 1.0,
                        Phase::Take => ramp((b.t - 0.90) / 0.08),
                        Phase::Put => 1.0 - ramp(b.t / 0.08),
                        _ => 0.0,
                    },
                    kind: b.job.kind,
                    col: b.col,
                    power: b.glow * if hot { breathe } else { 1.0 },
                    ring: if hot { b.ring } else { 0.0 },
                    load,
                    roll: b.roll,
                    hi: if on { 0.35 } else { 0.0 },
                }
            })
            .collect();
        for (d, x) in DOCKS.iter().enumerate() {
            if !bots.iter().any(|b| b.dock == d) {
                let (pos, yaw) = ([*x, plan.dock_z()], -std::f32::consts::FRAC_PI_2);
                let slow = if self.less_motion { 0.5 } else { 0.5 + 0.5 * (self.now * 0.9 + d as f64 * 1.7).sin() as f32 };
                poses.push(Pose {
                    id: None,
                    pos,
                    yaw,
                    pitch: 0.0,
                    sag: 0.0,
                    core: 0.18 + 0.22 * slow,
                    busy: 0.0,
                    clamp: 0.0,
                    kind: Kind::Document,
                    col: ICE,
                    power: 0.0,
                    ring: 0.0,
                    load: None,
                    roll: 0.0,
                    hi: 0.0,
                });
            }
        }
        let mut lit: Vec<Lit> = bots
            .iter()
            .map(|b| Lit {
                path: &b.path,
                col: b.col,
                power: b.line,
                pulse: if b.job.state == State::Moving && !self.less_motion { 1.0 } else { 0.0 },
                at: (b.phase == Phase::Carry).then_some(b.shown),
            })
            .collect();
        lit.sort_by_key(|l| (l.col[0] > 0.8) as u8);
        let arms: Vec<Arm> = self
            .pickers
            .iter()
            .flatten()
            .map(|p| {
                if self.still {
                    Arm { at: p.at, x: p.at.home, y: 0.5, reach: 0.0, width: 0.24, grip: 0.0, flash: 0.0, col: ICE, glow: 0.0 }
                } else {
                    Arm { at: p.at, x: p.x, y: p.y, reach: p.reach, width: p.width, grip: p.grip, flash: p.flash, col: p.col, glow: p.glow }
                }
            })
            .collect();
        let hover = if self.still { None } else { self.hover.clone() };
        let mut s = Scene::build(
            input,
            plan,
            &lit,
            &poses,
            &arms,
            &Marks { hover, files: self.marked.clone(), amount: self.mark, places: if self.still { HashMap::new() } else { self.places.clone() }, placed: self.placed.clone() },
            (self.now % 3600.0) as f32,
            self.less_motion || self.still,
        );
        if self.still {
            for b in &self.bots {
                let p = b.path.pos(b.shown).0;
                s.robots.push((b.job.id, [p[0], 0.1, p[1]]));
                s.hits.push(Hit { min: [p[0] - 0.6, 0.0, p[1] - 0.6], max: [p[0] + 0.6, 0.6, p[1] + 0.6], thing: Thing::Robot(b.job.id) });
            }
        }
        s
    }
    fn cam(&self, v: View) -> Camera {
        Camera { at: v.at, yaw: v.yaw + SWAY * self.sway.sin(), pitch: v.pitch, dist: v.dist, shift: v.shift, free: self.frame.1, size: self.frame.0 }
    }
    /// True once the cartridge is really there: the vehicle stands at the shelf, not only the last byte has arrived.
    pub fn delivered(&self, id: u64) -> bool {
        self.bots.iter().any(|b| b.job.id == id && matches!(b.phase, Phase::Put | Phase::Home))
    }
    /// The transfer a vehicle is busy with; also when the program has already taken it off its list.
    pub fn job(&self, id: u64) -> Option<&Job> {
        self.bots.iter().find(|b| b.job.id == id).map(|b| &b.job)
    }
    pub fn camera(&self) -> Camera {
        let r = self.rig.as_ref().expect("step first");
        if self.still {
            Camera { yaw: r.home.yaw, ..self.cam(r.home) }
        } else {
            self.cam(r.view())
        }
    }
    /// The routes in use, for the level without a live hall: way, state, real share.
    pub fn beams(&self) -> impl Iterator<Item = (&Path, State, f32)> {
        self.bots.iter().filter(|b| b.phase != Phase::Home).map(|b| (&b.path, b.job.state, b.shown))
    }
    /// Changes whenever the kept picture of the still level has to be drawn anew.
    pub fn still_key(&self, input: &HallInput) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        for p in [&input.here, &input.server] {
            for r in p.folders.iter().take(RACKS_MAX) {
                r.name.hash(&mut h);
                for f in r.files.iter().take(RACK_FITS) {
                    f.name.hash(&mut h);
                    f.kind.hash(&mut h);
                }
            }
            for f in p.files.iter().take(TABLE_FITS) {
                f.name.hash(&mut h);
                f.kind.hash(&mut h);
            }
            0xffu8.hash(&mut h);
        }
        for p in &self.placed {
            p.slot.key.hash(&mut h);
            p.file.name.hash(&mut h);
        }
        let mut m: Vec<_> = self.marked.iter().filter(|_| self.mark > 0.0).collect();
        m.sort();
        m.hash(&mut h);
        ((self.mark * 4.0) as u8).hash(&mut h);
        for v in self.frame.0.iter().chain(&self.frame.1) {
            v.to_bits().hash(&mut h);
        }
        h.finish()
    }
    /// True while something quick is going on; otherwise (only the slow sway, or nothing) fewer frames do.
    pub fn busy(&self) -> bool {
        !self.bots.is_empty()
            || !self.places.is_empty() && self.places.len() > self.placed.len()
            || self.pickers.iter().flatten().any(|p| (p.x - p.at.home).abs() > 0.01)
            || self.rig.as_ref().is_some_and(|r| r.t < 1.0)
            || (self.mark > 0.0 && self.mark < 0.98)
    }
    /// Lights up these files (by name) and dims the rest; an empty list ends it.
    pub fn highlight(&mut self, names: impl IntoIterator<Item = String>) {
        let n: HashSet<_> = names.into_iter().collect();
        self.mark_on = !n.is_empty();
        if self.mark_on {
            self.marked = n;
        }
    }

    // ---- camera ----
    pub fn fly_to(&mut self, input: &HallInput, side: Side, folder: Option<&str>) {
        let (Some(plan), Some(rig)) = (&self.plan, &mut self.rig) else { return };
        if self.still {
            return;
        }
        let Some(at) = plan.centre(side, input.place(side), folder) else { return };
        self.rest = 0.0;
        rig.fly(View { at, yaw: 0.10 * side.sign(), pitch: if folder.is_some() { 0.62 } else { 0.72 }, dist: 12.0, shift: [0.0, 0.0] }, Some((side, folder.map(Into::into))), false);
    }
    /// The whole hall again.
    pub fn fly_home(&mut self) {
        self.rest = 0.0;
        if let Some(r) = &mut self.rig {
            let h = r.home;
            r.fly(h, None, true);
        }
    }
    pub fn focus(&self) -> Option<(Side, Option<&str>)> {
        self.rig.as_ref()?.focus.as_ref().map(|f| (f.0, f.1.as_deref()))
    }
    fn keep(&self, mut v: View) -> View {
        let (h, z) = (self.rig.as_ref().unwrap().home, self.plan.as_ref().map_or(9.0, |p| -p.back()));
        v.dist = v.dist.clamp(5.5, h.dist * 1.15);
        v.at[0] = v.at[0].clamp(-9.0, 9.0);
        v.at[2] = v.at[2].clamp(-z, z);
        v
    }
    /// `steps` > 0 = closer; what lies under `px` stays there. Going out ends in the whole hall.
    pub fn zoom(&mut self, steps: f32, px: [f32; 2]) {
        let Some(r) = &self.rig else { return };
        let (v, h) = (r.view(), r.home);
        let mut n = self.keep(View { dist: v.dist * (-steps).exp(), ..v });
        let k = n.dist / v.dist;
        if k < 1.0 {
            n.shift = v.shift.map(|s| s * k);
        }
        if let (Some(a), Some(b)) = (self.cam(v).floor(px), self.cam(n).floor(px)) {
            n.at[0] += a[0] - b[0];
            n.at[2] += a[1] - b[1];
        }
        if k > 1.0 {
            let q = ((n.dist / h.dist - 0.55) / 0.45).clamp(0.0, 1.0);
            let q = q * q;
            n.at = lerp3(n.at, h.at, q);
            n.shift = [0, 1].map(|i| lerp(n.shift[i], h.shift[i], q));
        }
        n = self.keep(n);
        self.touch(n);
    }
    /// Pulls the floor along with the pointer.
    pub fn pan(&mut self, from: [f32; 2], to: [f32; 2]) {
        let Some(r) = &self.rig else { return };
        let v = r.view();
        let c = self.cam(v);
        if let (Some(a), Some(b)) = (c.floor(from), c.floor(to)) {
            let n = self.keep(View { at: [v.at[0] + a[0] - b[0], v.at[1], v.at[2] + a[1] - b[1]], ..v });
            self.touch(n);
        }
    }
    pub fn turn(&mut self, dx: f32, dy: f32) {
        let Some(r) = &self.rig else { return };
        let v = r.view();
        self.touch(View { yaw: (v.yaw - dx * 0.005).clamp(-1.1, 1.1), pitch: (v.pitch + dy * 0.004).clamp(0.30, 1.30), ..v });
    }
    fn touch(&mut self, v: View) {
        if self.still {
            return;
        }
        self.rest = 0.0;
        self.sway_go = 0.0;
        if let Some(r) = &mut self.rig {
            r.set(v);
        }
    }

    // ---- pointing ----
    /// What lies under this point of the view.
    pub fn pick(&self, scene: &Scene, px: [f32; 2]) -> Option<Thing> {
        let cam = self.camera();
        let (e, d) = (cam.eye(), cam.ray(px));
        let hit = |h: &Hit| {
            let (mut a, mut b) = (0.0f32, f32::MAX);
            for i in 0..3 {
                let (p, q) = ((h.min[i] - e[i]) / d[i], (h.max[i] - e[i]) / d[i]);
                a = a.max(p.min(q));
                b = b.min(p.max(q));
            }
            (a <= b).then_some(a)
        };
        let (mut rack, mut solid): (Option<(f32, &Thing)>, Option<(f32, &Thing)>) = (None, None);
        for h in &scene.hits {
            if let Some(t) = hit(h) {
                let best = if matches!(h.thing, Thing::Rack(..)) { &mut rack } else { &mut solid };
                if best.is_none_or(|b| t < b.0) {
                    *best = Some((t, &h.thing));
                }
            }
        }
        match (rack, solid) {
            (Some((tr, r)), Some((ts, s))) => {
                let own = matches!((r, s), (Thing::Rack(a, f), Thing::Box { side, folder, .. }) if a == side && f == folder);
                Some(if own || ts < tr { s } else { r }.clone())
            }
            (a, b) => a.or(b).map(|x| x.1.clone()),
        }
    }
    /// A click on a thing: starts the flight and says what it means. Works at any time, also during a flight.
    pub fn click(&mut self, input: &HallInput, thing: &Thing) -> Option<Event> {
        match thing {
            Thing::Robot(id) => Some(Event::ShowTransfer(*id)),
            Thing::Box { side, folder, name } if self.focus() == Some((*side, folder.as_deref())) || folder.is_none() => {
                Some(Event::PickFile { side: *side, folder: folder.clone(), name: name.clone() })
            }
            Thing::Rack(side, folder) | Thing::Box { side, folder, .. } => {
                self.fly_to(input, *side, folder.as_deref());
                folder.clone().map(|f| Event::OpenFolder(*side, f))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn input(done: f32, state: State) -> HallInput {
        let f = |n: &str| File { name: n.into(), kind: Kind::Picture };
        let place = |name: &str, n: usize| Place {
            name: name.into(),
            folders: (0..n).map(|i| Rack { name: format!("{name}{i}"), files: (0..20).map(|k| f(&format!("{name}{i}-{k}"))).collect() }).collect(),
            files: vec![f("a.jpg")],
        };
        HallInput {
            here: place("h", 6),
            server: place("s", 8),
            jobs: vec![Job { id: 5, name: "a.jpg".into(), kind: Kind::Picture, done, to_server: true, state, from: None, to: Some("s2".into()), note: String::new() }],
        }
    }
    const SIZES: [([f32; 2], [f32; 4]); 3] = [([1280.0, 800.0], [284.0, 66.0, 996.0, 634.0]), ([1600.0, 1000.0], [304.0, 66.0, 1290.0, 834.0]), ([1920.0, 1080.0], [304.0, 66.0, 1610.0, 914.0])];
    fn start(i: &HallInput) -> Hall {
        let mut h = Hall::default();
        h.step(i, 0.0, SIZES[1].0, SIZES[1].1);
        h
    }
    fn on(h: &mut Hall, i: &HallInput, t: f64) {
        h.step(i, t, SIZES[1].0, SIZES[1].1);
    }
    #[test]
    fn hall_stays_between_the_panels_while_it_sways() {
        for (size, free) in SIZES {
            let i = input(0.5, State::Moving);
            let mut h = Hall::default();
            let (mut lo, mut hi) = (9.0f32, -9.0f32);
            for k in 0..60 {
                h.step(&i, k as f64, size, free);
                let c = h.camera();
                lo = lo.min(c.yaw);
                hi = hi.max(c.yaw);
                for p in Plan::new(&i).outline() {
                    let q = c.project(p);
                    assert!(q[0] > free[0] && q[0] < free[2] && q[1] > free[1] && q[1] < free[3], "{size:?} {q:?}");
                }
            }
            assert!((hi - lo) > 0.23, "{lo} {hi}");
        }
    }
    #[test]
    fn pointing_finds_racks_and_robots() {
        let i = input(0.4, State::Moving);
        let h = start(&i);
        let s = h.scene(&i);
        let r = s.robots[0].1;
        assert_eq!(h.pick(&s, h.camera().project([r[0], 1.0, r[2]])), Some(Thing::Robot(5)));
        for (side, n) in [(Side::Here, 6), (Side::Server, 8)] {
            for k in 0..n {
                let name = format!("{}{k}", if side == Side::Here { "h" } else { "s" });
                let c = Plan::new(&i).centre(side, i.place(side), Some(&name)).unwrap();
                let t = h.pick(&s, h.camera().project([c[0], 2.2, c[2] + 0.5]));
                assert!(matches!(&t, Some(Thing::Rack(a, Some(f)) | Thing::Box { side: a, folder: Some(f), .. }) if *a == side && *f == name), "{name}: {t:?}");
            }
        }
    }
    #[test]
    fn robot_never_goes_backwards_and_ends_in_its_bay() {
        let mut i = input(0.0, State::Moving);
        let job = i.jobs.pop().unwrap();
        let mut h = start(&i);
        let (mut seen, mut last) = (vec![], 0.0);
        for k in 1..1400 {
            let t = k as f64 / 30.0;
            let done = ((t / 20.0) as f32).min(1.0);
            i.jobs = if t > 21.0 { vec![] } else { vec![Job { done, state: if done >= 1.0 { State::Arrived } else { State::Moving }, ..job.clone() }] };
            on(&mut h, &i, t);
            if let Some(b) = h.bots.first() {
                let (p, s) = (b.phase, b.shown);
                assert!(s >= last);
                last = s;
                if p == Phase::Carry && (10.0..19.0).contains(&t) {
                    assert!((s - done).abs() < 0.08, "{t}: {s} {done}");
                }
                if seen.last() != Some(&p) {
                    seen.push(p);
                }
            }
        }
        assert_eq!(seen, [Phase::ToShelf, Phase::Take, Phase::Carry, Phase::Put, Phase::Home]);
        assert!(h.bots.is_empty());
        assert_eq!(h.placed.len(), 1);
    }
    /// How often a file's box stands in a folder.
    fn boxes(s: &Scene, side: Side, folder: Option<&str>, name: &str) -> usize {
        s.hits.iter().filter(|x| matches!(&x.thing, Thing::Box { side: a, folder: f, name: n } if *a == side && f.as_deref() == folder && n == name)).count()
    }
    #[test]
    fn the_box_is_always_in_exactly_one_place() {
        for (to_server, from, to, name) in [(true, None, Some("s2"), "a.jpg"), (true, Some("h3"), Some("s7"), "h3-6"), (false, Some("s0"), None, "s0-14"), (true, Some("h0"), None, "h0-2")] {
            let mut i = input(0.0, State::Moving);
            let job = Job { name: name.into(), to_server, from: from.map(Into::into), to: to.map(Into::into), ..i.jobs.pop().unwrap() };
            let mut h = start(&i);
            let mut last: Option<[f32; 3]> = None;
            let mut holders = vec![];
            let (a, b) = if to_server { (Side::Here, Side::Server) } else { (Side::Server, Side::Here) };
            for k in 1..2400 {
                let t = k as f64 / 60.0;
                let done = ((t / 8.0) as f32).min(1.0);
                i.jobs = if t > 9.0 { vec![] } else { vec![Job { done, state: if done >= 1.0 { State::Arrived } else { State::Moving }, ..job.clone() }] };
                on(&mut h, &i, t);
                let Some(bot) = h.bots.first() else {
                    if t > 9.0 {
                        break;
                    } else {
                        continue;
                    }
                };
                let s = h.scene(&i);
                let ride = h.held(bot);
                let carried = match bot.phase {
                    Phase::Carry => Some(bot.riding().pos),
                    Phase::Take | Phase::Put => {
                        ride.as_ref().filter(|g| bot.phase == Phase::Put || g.holder != Holder::Shelf).map(|g| if g.holder == Holder::Deck { bot.riding().pos } else { g.load.pos })
                    }
                    _ => None,
                };
                let (at_from, at_to) = (boxes(&s, a, from, name), boxes(&s, b, to, name));
                match bot.phase {
                    Phase::ToShelf => assert_eq!((at_from, at_to), (1, 0)),
                    Phase::Carry | Phase::Put => assert_eq!((at_from, at_to, carried.is_some()), (0, 0, true), "{t} {:?}", bot.phase),
                    Phase::Take => assert_eq!(at_from + carried.is_some() as usize, 1, "{t}"),
                    Phase::Home => assert_eq!(at_to, 1),
                }
                // no jumps, and the fork is right under the box while it holds it
                if let Some(c) = carried {
                    if let Some(l) = last {
                        let d = scene_len(c, l);
                        assert!(d < 0.35, "{t} {:?} {d} {l:?} {c:?}", bot.phase);
                    }
                }
                last = carried;
                if let Some(g) = &ride {
                    if holders.last() != Some(&g.holder) {
                        holders.push(g.holder);
                    }
                    let p = h.pickers[bot.stop().unwrap().station].as_ref().unwrap();
                    if g.holder == Holder::Fork {
                        assert!((p.x - g.load.pos[0]).abs() < 1e-3 && (p.at.z + p.reach - g.load.pos[2]).abs() < 1e-3 && (p.y - (g.load.pos[1] - g.load.half[1])).abs() < 1e-3);
                    }
                }
            }
            use Holder::*;
            assert_eq!(holders, [Shelf, Fork, Deck, Fork, Shelf], "{name}");
            assert_eq!(h.placed.len(), 1);
        }
    }
    fn scene_len(a: [f32; 3], b: [f32; 3]) -> f32 {
        let d = sub(a, b);
        dot(d, d).sqrt()
    }
    #[test]
    fn a_picker_serves_one_robot_after_the_other() {
        let mut i = input(0.0, State::Moving);
        let job = i.jobs.pop().unwrap();
        let mut h = start(&i);
        let (mut both, mut fastest) = (0, 0.0f32);
        let mut last: Vec<Option<(f32, f32)>> = vec![None; 10];
        i.jobs = (0..3).map(|n| Job { id: 10 + n, name: format!("h2-{}", n * 6), from: Some("h2".into()), to: None, done: 0.3, ..job.clone() }).collect();
        for k in 1..2400 {
            let t = k as f64 / 60.0;
            if t > 12.0 {
                for j in &mut i.jobs {
                    j.done = 1.0;
                    j.state = State::Arrived;
                }
            }
            on(&mut h, &i, t);
            for n in 0..h.pickers.len() {
                both = both.max(h.bots.iter().filter(|b| matches!(b.phase, Phase::Take | Phase::Put) && b.t > 0.0 && b.stop().unwrap().station == n).count());
            }
            for (n, p) in h.pickers.iter().enumerate() {
                if let Some(p) = p {
                    if let Some((x, y)) = last[n] {
                        fastest = fastest.max((p.x - x).abs()).max((p.y - y).abs());
                    }
                    last[n] = Some((p.x, p.y));
                }
            }
        }
        assert_eq!(both, 1);
        assert!(fastest < 0.12, "{fastest}");
        assert_eq!(h.placed.len(), 3);
        let keys: HashSet<_> = h.placed.iter().map(|p| p.slot.key.clone()).collect();
        assert_eq!(keys.len(), 3);
        assert!(h.pickers.iter().flatten().all(|p| (p.x - p.at.home).abs() < 0.02 && p.reach == 0.0));
    }
    #[test]
    fn clicks_work_during_the_flight() {
        let i = input(0.4, State::Moving);
        let mut h = start(&i);
        assert_eq!(h.click(&i, &Thing::Rack(Side::Server, Some("s1".into()))), Some(Event::OpenFolder(Side::Server, "s1".into())));
        on(&mut h, &i, 0.2);
        assert_eq!(h.click(&i, &Thing::Rack(Side::Here, Some("h2".into()))), Some(Event::OpenFolder(Side::Here, "h2".into())));
        on(&mut h, &i, 1.0);
        assert_eq!(h.focus(), Some((Side::Here, Some("h2"))));
        let q = h.camera().project(Plan::new(&i).centre(Side::Here, &i.here, Some("h2")).unwrap());
        let f = SIZES[1].1;
        assert!((q[0] - (f[0] + f[2]) / 2.0).abs() < 2.0);
    }
    #[test]
    fn wheel_and_drag_keep_the_point_and_the_limits() {
        let i = input(0.4, State::Moving);
        let mut h = start(&i);
        let px = [600.0, 420.0];
        let a = h.camera().floor(px).unwrap();
        h.zoom(0.7, px);
        let b = h.camera().floor(px).unwrap();
        assert!((a[0] - b[0]).abs() + (a[1] - b[1]).abs() < 0.05, "{a:?} {b:?}");
        h.pan([600.0, 420.0], [660.0, 440.0]);
        let c = h.camera().floor([660.0, 440.0]).unwrap();
        assert!((b[0] - c[0]).abs() + (b[1] - c[1]).abs() < 0.2, "{b:?} {c:?}");
        for _ in 0..200 {
            h.pan([300.0, 300.0], [900.0, 700.0]);
        }
        assert!(h.camera().at[0].abs() <= 9.0);
        for _ in 0..40 {
            h.zoom(-0.3, px);
        }
        let c = h.camera();
        assert!(c.at[0].abs() < 0.5 && c.dist < 80.0, "{c:?}");
    }
    #[test]
    fn sway_waits_for_the_user_and_for_pointing() {
        let i = input(0.4, State::Moving);
        let mut h = start(&i);
        let mut t = 0.0;
        let mut run = |h: &mut Hall, s: f64| {
            let e = t + s;
            while t < e {
                t += 1.0 / 30.0;
                on(h, &i, t);
            }
        };
        run(&mut h, 3.0);
        h.turn(40.0, 0.0);
        let y = h.camera().yaw;
        run(&mut h, 3.8);
        assert!((h.camera().yaw - y).abs() < 1e-4);
        let mut last = h.camera().yaw;
        let mut step = 0.0f32;
        for _ in 0..240 {
            run(&mut h, 1.0 / 31.0);
            step = step.max((h.camera().yaw - last).abs());
            last = h.camera().yaw;
        }
        assert!((last - y).abs() > 0.01 && step < 0.004, "{step}");
        h.hover = Some(Thing::Robot(5));
        run(&mut h, 1.0);
        let y = h.camera().yaw;
        run(&mut h, 5.0);
        assert!((h.camera().yaw - y).abs() < 1e-3);
    }
}
