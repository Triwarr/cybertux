//! What stands where in the hall. Pure data: no OpenGL, no egui, nothing invented.
//! The program fills a [`HallInput`]; [`crate::app::warehouse::hall::Hall`] adds the motion; [`Scene`] is what gets drawn.

#[derive(Clone, Copy, PartialEq, Eq, Debug, PartialOrd, Ord, Hash)]
pub enum Side {
    Here,
    Server,
}
impl Side {
    pub fn sign(self) -> f32 {
        if self == Side::Here {
            -1.0
        } else {
            1.0
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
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
    pub const ALL: [Kind; 7] = [Kind::Picture, Kind::Document, Kind::Code, Kind::Sound, Kind::Video, Kind::Archive, Kind::Other];
    pub fn name(self) -> &'static str {
        match self {
            Kind::Picture => "Pictures",
            Kind::Document => "Documents",
            Kind::Code => "Code",
            Kind::Sound => "Sound",
            Kind::Video => "Video",
            Kind::Archive => "Archives",
            Kind::Other => "Other",
        }
    }
    pub fn index(self) -> usize {
        self as usize
    }
    /// By file ending; for programs without a list of their own.
    pub fn of(name: &str) -> Kind {
        let e = name.rsplit_once('.').map(|x| x.1.to_ascii_lowercase()).unwrap_or_default();
        match e.as_str() {
            "jpg" | "jpeg" | "png" | "gif" | "webp" | "avif" | "svg" | "bmp" | "tif" | "tiff" | "heic" | "ico" | "psd" | "raw" | "cr2" | "nef" => Kind::Picture,
            "pdf" | "txt" | "md" | "doc" | "docx" | "odt" | "rtf" | "xls" | "xlsx" | "ods" | "csv" | "ppt" | "pptx" | "odp" | "epub" => Kind::Document,
            "html" | "htm" | "css" | "js" | "ts" | "json" | "xml" | "php" | "py" | "rs" | "c" | "h" | "cpp" | "java" | "go" | "rb" | "sh" | "sql" | "toml" | "yml" | "yaml" => Kind::Code,
            "mp3" | "wav" | "flac" | "ogg" | "opus" | "m4a" | "aac" | "mid" => Kind::Sound,
            "mp4" | "mkv" | "mov" | "avi" | "webm" | "m4v" | "mpg" | "mpeg" => Kind::Video,
            "zip" | "tar" | "gz" | "tgz" | "xz" | "bz2" | "zst" | "7z" | "rar" | "iso" => Kind::Archive,
            _ => Kind::Other,
        }
    }
    /// Colour of the box on the rack (linear light).
    fn paint(self) -> [f32; 3] {
        match self {
            Kind::Picture => [0.300, 0.308, 0.316],
            Kind::Document => [0.165, 0.170, 0.176],
            Kind::Code => [0.112, 0.126, 0.130],
            Kind::Sound => [0.082, 0.087, 0.098],
            Kind::Video => [0.046, 0.049, 0.056],
            Kind::Archive => [0.205, 0.200, 0.186],
            Kind::Other => [0.108, 0.108, 0.106],
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    Moving,
    Stopped,
    Asking,
    Arrived,
}

/// One file = one box.
#[derive(Clone, Debug)]
pub struct File {
    pub name: String,
    pub kind: Kind,
}
/// One folder = one rack.
#[derive(Clone, Debug)]
pub struct Rack {
    pub name: String,
    pub files: Vec<File>,
}
/// Everything in the folder that is open on one side.
#[derive(Clone, Debug, Default)]
pub struct Place {
    pub name: String,
    pub folders: Vec<Rack>,
    /** files lying in the open folder itself */
    pub files: Vec<File>,
}
/// One running transfer = one robot. `done` is the real share of the bytes, 0..1.
/// `from` / `to`: folder name, or `None` for the open folder itself. `note` is shown when stopped or asking.
#[derive(Clone, Debug)]
pub struct Job {
    pub id: u64,
    pub name: String,
    pub kind: Kind,
    pub done: f32,
    pub to_server: bool,
    pub state: State,
    pub from: Option<String>,
    pub to: Option<String>,
    pub note: String,
}
/// All the hall knows. Hand over a fresh one whenever something changed (or every frame).
#[derive(Clone, Debug, Default)]
pub struct HallInput {
    pub here: Place,
    pub server: Place,
    pub jobs: Vec<Job>,
}
impl HallInput {
    pub fn place(&self, s: Side) -> &Place {
        if s == Side::Here {
            &self.here
        } else {
            &self.server
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Inst {
    pub pos: [f32; 3],
    pub yaw: f32,
    pub half: [f32; 3],
    pub radius: f32,
    pub col: [f32; 3],
    pub emit: f32,
    pub kind: f32,
    pub seed: f32,
    /** lanes: where along the route this piece lies; cartridges: the kind; hulls: how much narrower the top is; wheels: angle */
    pub along: f32,
    /** > 0 lit up, < 0 dimmed; lanes: strength of the light pulses; cores: how fast the light runs */
    pub hi: f32,
    /** turn around its own z axis, before `yaw` */
    pub tilt: f32,
    /** rust, scratches and dust, 0..1 */
    pub wear: f32,
    pub pad: [f32; 2],
}
/// Shapes the shader knows.
pub mod shape {
    pub const PLAIN: f32 = 0.0;
    pub const BOX: f32 = 1.0;
    pub const DECK: f32 = 2.0;
    pub const LIGHT: f32 = 3.0;
    pub const CURTAIN: f32 = 4.0;
    pub const CORE: f32 = 5.0;
    pub const WALL: f32 = 6.0;
    pub const LANE: f32 = 7.0;
    pub const SCAN: f32 = 8.0;
    pub const HULL: f32 = 9.0;
    pub const WHEEL: f32 = 10.0;
    pub const MARK: f32 = 11.0;
    pub const SCREEN: f32 = 12.0;
    pub const SHAFT: f32 = 13.0;
    pub const MOTE: f32 = 14.0;
    pub const BUMPER: f32 = 15.0;
    pub const THREAD: f32 = 16.0;
}

pub struct Lamp {
    pub pos: [f32; 3],
    pub col: [f32; 3],
}
pub struct Seg {
    pub a: [f32; 2],
    pub b: [f32; 2],
    pub col: [f32; 3],
}
pub struct Tag {
    pub side: Side,
    /** `None` = the open folder's own table */
    pub folder: Option<String>,
    pub at: [f32; 3],
    pub text: String,
    pub many: bool,
}
/// Something that can be pointed at.
#[derive(Clone, Debug, PartialEq)]
pub enum Thing {
    Rack(Side, Option<String>),
    Box { side: Side, folder: Option<String>, name: String },
    Robot(u64),
}
pub struct Hit {
    pub min: [f32; 3],
    pub max: [f32; 3],
    pub thing: Thing,
}
#[derive(Default)]
pub struct Scene {
    pub cubes: Vec<Inst>,
    pub wheels: Vec<Inst>,
    /// cylinders lying flat
    pub discs: Vec<Inst>,
    pub glow: Vec<Inst>,
    /// laser marks on the floor
    pub marks: Vec<Inst>,
    /// dust in the air
    pub motes: Vec<Inst>,
    pub lamps: Vec<Lamp>,
    pub segs: Vec<Seg>,
    pub tags: Vec<Tag>,
    pub robots: Vec<(u64, [f32; 3])>,
    later: Vec<Lamp>,
    heads: Vec<Lamp>,
    /// how many of `segs` are the resting lanes
    pub lanes: usize,
    /// vehicles in the fog: place and direction
    pub wakes: Vec<[f32; 4]>,
    pub calm: bool,
    pub hits: Vec<Hit>,
}

pub const ICE: [f32; 3] = [0.34, 0.70, 1.0];
pub const ORANGE: [f32; 3] = [1.0, 0.23, 0.035];
pub const AMBER: [f32; 3] = [1.0, 0.60, 0.06];
pub const GREEN: [f32; 3] = [0.10, 1.0, 0.42];

pub const RACK_W: f32 = 3.1;
const RACK_D: f32 = 0.56;
const RACK_H: f32 = 2.4;
const LEVELS: [f32; 3] = [0.16, 0.94, 1.72];
const PER_LEVEL: usize = 5;
pub const RACK_FITS: usize = PER_LEVEL * 3;
/// Files that fit on the table of the open folder.
pub const TABLE_FITS: usize = PER_LEVEL * 2;
/// Folders per side that get a rack.
pub const RACKS_MAX: usize = 8;
const ROW_STEP: f32 = 5.3;
const LANE_OFF: f32 = 1.9;
const INNER: f32 = 2.95;
const CORRIDOR: f32 = 1.95;
const TABLE_OFF: f32 = 1.85;
/// The mast of a picker stands this far beside the box it handles.
const MAST_SIDE: f32 = 0.40;
/// How much bigger a box looks on the open deck than between the others on the shelf.
pub const DECK_SCALE: f32 = 1.12;
pub const DOCKS: [f32; 4] = [-3.75, 3.75, -5.35, 5.35];

fn rnd(n: u32) -> f32 {
    let mut x = n.wrapping_mul(0x9E37_79B9) ^ 0x5bd1;
    x ^= x >> 15;
    x = x.wrapping_mul(0x85EB_CA6B);
    x ^= x >> 13;
    (x & 0xffff) as f32 / 65535.0
}
fn seed(s: &str) -> u32 {
    s.bytes().fold(2166136261u32, |h, b| (h ^ b as u32).wrapping_mul(16777619))
}

/// The floor plan: rows, lanes, places. Depends only on how many folders there are.
#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    rows: Vec<f32>,
    lanes: Vec<f32>,
    here: usize,
    server: usize,
}
impl Plan {
    pub fn new(i: &HallInput) -> Plan {
        let (h, s) = (i.here.folders.len().min(RACKS_MAX), i.server.folders.len().min(RACKS_MAX));
        let n = h.max(s).div_ceil(2).clamp(2, RACKS_MAX / 2);
        let len = (n - 1) as f32 * ROW_STEP + LANE_OFF + TABLE_OFF + 1.0;
        let rows: Vec<f32> = (0..n).map(|k| -len / 2.0 + k as f32 * ROW_STEP).collect();
        Plan { lanes: rows.iter().map(|r| r + LANE_OFF).collect(), rows, here: h, server: s }
    }
    pub fn front(&self) -> f32 {
        *self.lanes.last().unwrap()
    }
    pub fn back(&self) -> f32 {
        self.rows[0]
    }
    /// The lane nearest to a depth.
    pub fn nearest(&self, z: f32) -> usize {
        (0..self.lanes.len()).min_by(|a, b| (self.lanes[*a] - z).abs().total_cmp(&(self.lanes[*b] - z).abs())).unwrap()
    }
    fn table_z(&self) -> f32 {
        self.front() + TABLE_OFF
    }
    pub fn dock_z(&self) -> f32 {
        self.front() + 2.0
    }
    fn col_x(side: Side, col: usize) -> f32 {
        let c = if side == Side::Here { 1 - col } else { col };
        side.sign() * (INNER + RACK_W / 2.0 + c as f32 * (RACK_W + 0.12))
    }
    fn table_x(side: Side) -> f32 {
        side.sign() * (INNER + RACK_W * 1.5 + 0.12)
    }
    /// Centre of rack `i` on the floor and its lane. The front rows are filled first, so there is no gap near the viewer.
    fn rack(&self, side: Side, i: usize) -> ([f32; 2], usize) {
        let n = if side == Side::Here { self.here } else { self.server };
        let row = self.rows.len() - n.div_ceil(2) + i / 2;
        ([Self::col_x(side, i % 2), self.rows[row]], row)
    }
    fn find(&self, p: &Place, folder: Option<&str>) -> Option<usize> {
        p.folders.iter().take(RACKS_MAX).position(|r| Some(r.name.as_str()) == folder)
    }
    /// Middle of a rack (or of the table), for the camera.
    pub fn centre(&self, side: Side, p: &Place, folder: Option<&str>) -> Option<[f32; 3]> {
        match (folder, self.find(p, folder)) {
            (None, _) => Some([Self::table_x(side), 0.6, self.table_z()]),
            (_, Some(i)) => {
                let c = self.rack(side, i).0;
                Some([c[0], 1.25, c[1]])
            }
            _ => None,
        }
    }
    /// Where a file's box stands. Files the folder doesn't list yet get the first place that is neither used nor in `taken`.
    pub fn slot(&self, side: Side, p: &Place, folder: Option<&str>, file: &str, taken: &[usize]) -> Slot {
        let (files, fits, c, lane, station) = match self.find(p, folder) {
            Some(i) => {
                let (c, lane) = self.rack(side, i);
                (&p.folders[i].files, RACK_FITS, c, lane, self.station(side, lane))
            }
            None => (&p.files, TABLE_FITS, [Self::table_x(side), self.table_z()], self.lanes.len() - 1, self.station(side, self.rows.len())),
        };
        let k = files.iter().take(fits).position(|f| f.name == file).unwrap_or_else(|| (files.len()..fits).find(|k| !taken.contains(k)).unwrap_or(fits - 1));
        let table = fits == TABLE_FITS;
        let (pos, half, yaw, seed) = carton(if table { table_slot(c, k) } else { rack_slot(c, k) }, file);
        Slot { key: (side, if table { None } else { folder.map(Into::into) }, k), pos, half, yaw, seed, lane, station }
    }
    fn station(&self, side: Side, row: usize) -> usize {
        row * 2 + (side == Side::Server) as usize
    }
    /// The pickers: one per side and row of racks, and one for each table. `None` where no rack stands.
    pub fn stations(&self) -> Vec<Option<Station>> {
        let n = self.rows.len();
        (0..(n + 1) * 2)
            .map(|i| {
                let (side, row) = (if i % 2 == 0 { Side::Here } else { Side::Server }, i / 2);
                let half = RACK_W / 2.0;
                if row == n {
                    let (x, z) = (Self::table_x(side), self.table_z());
                    return Some(Station { x: [x - half, x + half], z: self.front() + 0.80, lane: self.front(), top: 1.62, home: x + side.sign() * (half - 0.1), table: true, side }.check(z));
                }
                let xs: Vec<f32> = (0..if side == Side::Here { self.here } else { self.server }).map(|k| self.rack(side, k)).filter(|r| r.1 == row).map(|r| r.0[0]).collect();
                let (lo, hi) = (xs.iter().copied().fold(f32::MAX, f32::min) - half, xs.iter().copied().fold(f32::MIN, f32::max) + half);
                (!xs.is_empty()).then(|| Station {
                    x: [lo, hi],
                    z: self.rows[row] + RACK_D + 0.37,
                    lane: self.lanes[row],
                    top: RACK_H + 0.02,
                    home: if side == Side::Here { lo + 0.1 } else { hi - 0.1 },
                    table: false,
                    side,
                })
            })
            .collect()
    }
    /// Way over the lines from one spot to another; both lie on a lane.
    pub fn route(&self, from: (f32, usize), to: (f32, usize)) -> Path {
        let (a, b) = ([from.0, self.lanes[from.1]], [to.0, self.lanes[to.1]]);
        if from.1 == to.1 {
            return Path::new(vec![a, b]);
        }
        let c = to.0.signum() * CORRIDOR;
        Path::new(vec![a, [c, a[1]], [c, b[1]], b])
    }
    pub fn from_dock(&self, dock: usize, to: (f32, usize)) -> Path {
        let (x, f) = (DOCKS[dock], self.front());
        let mut p = vec![[x, self.dock_z()], [x, f]];
        if to.1 != self.lanes.len() - 1 {
            let c = to.0.signum() * CORRIDOR;
            p.push([c, f]);
            p.push([c, self.lanes[to.1]]);
        }
        p.push([to.0, self.lanes[to.1]]);
        Path::new(p)
    }
    /// Points that must stay visible when the whole hall is shown.
    pub fn outline(&self) -> Vec<[f32; 3]> {
        let mut v = vec![];
        let w = RACK_W / 2.0 + 0.05;
        for (side, n) in [(Side::Here, self.here), (Side::Server, self.server)] {
            for i in 0..n {
                let (c, _) = self.rack(side, i);
                for sx in [-w, w] {
                    v.push([c[0] + sx, RACK_H + 0.75, c[1]]);
                    v.push([c[0] + sx, 0.0, c[1] + RACK_D]);
                }
            }
            for sx in [-w, w] {
                v.push([Self::table_x(side) + sx, 0.0, self.table_z() + 1.5]);
            }
        }
        for d in DOCKS {
            v.push([d, 0.0, self.dock_z() + 1.25]);
        }
        for z in [self.lanes[0], self.front()] {
            v.push([0.0, 2.3, z]);
        }
        v
    }
}
fn slot_x(k: usize) -> f32 {
    let step = (RACK_W - 0.2) / PER_LEVEL as f32;
    -RACK_W / 2.0 + 0.1 + step * ((k % PER_LEVEL) as f32 + 0.5)
}
/// Middle of the shelf under slot `k`.
fn rack_slot(c: [f32; 2], k: usize) -> [f32; 3] {
    [c[0] + slot_x(k), LEVELS[k / PER_LEVEL], c[1] + 0.16]
}
fn table_slot(c: [f32; 2], k: usize) -> [f32; 3] {
    [c[0] + slot_x(k), 0.44, c[1] + if k < PER_LEVEL { 0.42 } else { -0.38 }]
}
/// Middle, half size, slight turn and look of a file's box; always the same for the same name.
fn carton(slot: [f32; 3], name: &str) -> ([f32; 3], [f32; 3], f32, f32) {
    let s = seed(name);
    let half = [0.226 + rnd(s) * 0.018, 0.255 + rnd(s ^ 1) * 0.022, 0.29 + rnd(s ^ 2) * 0.03];
    ([slot[0] + (rnd(s ^ 3) - 0.5) * 0.03, slot[1] + half[1], slot[2] + (rnd(s ^ 5) - 0.5) * 0.06], half, (rnd(s ^ 4) - 0.5) * 0.05, rnd(s ^ 6))
}
/// A place on a rack or table: side, folder, number.
pub type Key = (Side, Option<String>, usize);
/// A place with the box that belongs there.
#[derive(Clone, Debug)]
pub struct Slot {
    pub key: Key,
    pub pos: [f32; 3],
    pub half: [f32; 3],
    pub yaw: f32,
    pub seed: f32,
    pub lane: usize,
    pub station: usize,
}
/// Where a picker works: its rail from `x[0]` to `x[1]` at depth `z`, the lane beside it, the height of its mast, where it rests.
#[derive(Clone, Copy, Debug)]
pub struct Station {
    pub x: [f32; 2],
    pub z: f32,
    pub lane: f32,
    pub top: f32,
    pub home: f32,
    pub table: bool,
    pub side: Side,
}
impl Station {
    fn check(self, table_z: f32) -> Self {
        debug_assert!(self.z < table_z);
        self
    }
}

/// A way over the floor, straight from corner to corner; the vehicles turn on the spot.
#[derive(Clone, Debug)]
pub struct Path {
    pub pts: Vec<[f32; 2]>,
    /// distance from the start, for each point
    pub at: Vec<f32>,
}
impl Path {
    pub fn new(mut pts: Vec<[f32; 2]>) -> Path {
        let d = |a: [f32; 2], b: [f32; 2]| ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt();
        pts.dedup_by(|a, b| d(*a, *b) < 1e-3);
        let mut at = vec![0.0];
        for w in pts.windows(2) {
            at.push(at.last().unwrap() + d(w[0], w[1]));
        }
        Path { pts, at }
    }
    pub fn reversed(&self) -> Path {
        Path::new(self.pts.iter().rev().copied().collect())
    }
    pub fn len(&self) -> f32 {
        *self.at.last().unwrap()
    }
    /// Position and direction at `s` (0..1).
    pub fn pos(&self, s: f32) -> ([f32; 2], [f32; 2]) {
        if self.pts.len() < 2 {
            return (self.pts[0], [1.0, 0.0]);
        }
        let l = s.clamp(0.0, 1.0) * self.len();
        let i = self.at.partition_point(|a| *a <= l).clamp(1, self.pts.len() - 1);
        let (a, b) = (self.pts[i - 1], self.pts[i]);
        let n = self.at[i] - self.at[i - 1];
        let t = (l - self.at[i - 1]) / n;
        ([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t], [(b[0] - a[0]) / n, (b[1] - a[1]) / n])
    }
}

/// A box on its way: middle, half size, turn, look.
#[derive(Clone, Copy, Debug)]
pub struct Load {
    pub pos: [f32; 3],
    pub half: [f32; 3],
    pub yaw: f32,
    pub seed: f32,
    pub tilt: f32,
}
/// How one robot looks at this moment (made by `Hall`).
pub struct Pose {
    /// none = parked
    pub id: Option<u64>,
    pub pos: [f32; 2],
    pub yaw: f32,
    /// nose up or down when it speeds up or brakes, and how far the springs give
    pub pitch: f32,
    pub sag: f32,
    pub kind: Kind,
    pub col: [f32; 3],
    /// light it throws on its surroundings
    pub power: f32,
    /// brightness of the energy core, how fast the light in it runs, 0..1
    pub core: f32,
    pub busy: f32,
    /// mark on the floor around a halted vehicle
    pub ring: f32,
    pub load: Option<Load>,
    /// clamps on the deck: 0 open, 1 closed
    pub clamp: f32,
    pub roll: f32,
    pub hi: f32,
}
/// How one picker stands: column it serves, height and reach of its fork, colour and strength of its light.
#[derive(Clone, Copy, Debug)]
pub struct Arm {
    pub at: Station,
    pub x: f32,
    pub y: f32,
    pub reach: f32,
    /// half width of the cartridge, jaws 0 open .. 1 closed, flash of the lock
    pub width: f32,
    pub grip: f32,
    pub flash: f32,
    pub col: [f32; 3],
    pub glow: f32,
}
/// A box that was just put away and that the folder's list doesn't know yet.
#[derive(Clone, Debug)]
pub struct Placed {
    pub slot: Slot,
    pub file: File,
    /// seconds since it was put there
    pub age: f32,
}
/// A lit route: path, colour, brightness, how strong its light pulses are.
pub struct Lit<'a> {
    pub path: &'a Path,
    pub col: [f32; 3],
    pub power: f32,
    pub pulse: f32,
    /// where the vehicle is (0..1), while it is on its way
    pub at: Option<f32>,
}
/// Which boxes and racks are lit up. `amount` 0..1 fades the whole effect.
#[derive(Default)]
pub struct Marks {
    pub hover: Option<Thing>,
    pub files: std::collections::HashSet<String>,
    pub amount: f32,
    /** places whose box is away (0) or coming back (up to 1) */
    pub places: std::collections::HashMap<Key, f32>,
    pub placed: Vec<Placed>,
}

pub const DECK_Y: f32 = 0.53;
/// The middle of the loading deck lies this far behind the middle of the robot.
pub const DECK_BACK: f32 = 0.42;

/// Slow, irregular dips of a worn-out tube, 0.3..1; never faster than about once a second.
fn tired(time: f32, seed: f32) -> f32 {
    let t = time + seed * 17.0;
    let gate = ((t * 0.31).sin() * (t * 0.173 + seed).sin()).max(0.0);
    let dip = (0.5 + 0.5 * (t * 4.1 + (t * 1.3).sin() * 2.0).sin()).powi(3);
    1.0 - 0.7 * gate * dip
}

const BLANK: Inst = Inst { pos: [0.0; 3], yaw: 0.0, half: [0.0; 3], radius: 0.0, col: [0.0; 3], emit: 0.0, kind: 0.0, seed: 0.0, along: 0.0, hi: 0.0, tilt: 0.0, wear: 0.0, pad: [0.0; 2] };
const STEEL: [f32; 3] = [0.050, 0.053, 0.056];
const BRIGHT: [f32; 3] = [0.185, 0.191, 0.197];
const ANODISED: [f32; 3] = [0.062, 0.066, 0.072];
const BLACK: [f32; 3] = [0.014, 0.015, 0.016];
const PALE: [f32; 3] = [0.62, 0.72, 0.74];

impl Scene {
    fn put(&mut self, pos: [f32; 3], half: [f32; 3], radius: f32, col: [f32; 3], kind: f32, wear: f32, hi: f32) {
        self.cubes.push(Inst { pos, half, radius, col, kind, wear, hi, ..BLANK });
    }
    fn lamp(&mut self, pos: [f32; 3], half: [f32; 3], col: [f32; 3], emit: f32) {
        self.cubes.push(Inst { pos, half, radius: half[0].min(half[1]).min(half[2]) * 0.4, col, emit, kind: shape::LIGHT, ..BLANK });
    }
    fn lane(&mut self, a: [f32; 2], b: [f32; 2], y: f32, col: [f32; 3], w: f32, emit: f32, along: f32, pulse: f32) {
        let (dx, dz) = (b[0] - a[0], b[1] - a[1]);
        let len = (dx * dx + dz * dz).sqrt();
        let pos = [(a[0] + b[0]) / 2.0, y, (a[1] + b[1]) / 2.0];
        self.cubes.push(Inst { pos, yaw: (-dz).atan2(dx), half: [len / 2.0 + w * 0.3, 0.012, w], radius: 0.003, col, emit, kind: shape::LANE, along: along + len / 2.0, hi: pulse, ..BLANK });
    }
    /// A straight rod from `a` to `b`.
    fn rod(&mut self, a: [f32; 3], b: [f32; 3], r: f32, col: [f32; 3], wear: f32) {
        let d = sub(b, a);
        let len = dot(d, d).sqrt().max(1e-4);
        let mid = [0, 1, 2].map(|i| (a[i] + b[i]) / 2.0);
        self.cubes.push(Inst { pos: mid, yaw: (-d[2]).atan2(d[0]), tilt: (d[1] / len).asin(), half: [len / 2.0 + r * 0.4, r, r], radius: r * 0.6, col, wear, ..BLANK });
    }
    /// A cable that hangs through between two points.
    fn cable(&mut self, a: [f32; 3], b: [f32; 3], sag: f32, r: f32, n: usize) {
        let at = |k: usize| {
            let t = k as f32 / n as f32;
            let mut p = [0, 1, 2].map(|i| a[i] + (b[i] - a[i]) * t);
            p[1] -= sag * 4.0 * t * (1.0 - t);
            p[1] = p[1].max(r);
            p
        };
        for k in 0..n {
            self.rod(at(k), at(k + 1), r, BLACK, 0.35);
        }
    }
    fn carton(&mut self, k: usize, slot: [f32; 3], f: &File, m: &Marks, side: Side, folder: Option<&str>, base: f32, wear: f32) {
        let size = if m.places.is_empty() { 1.0 } else { m.places.get(&(side, folder.map(Into::into), k)).copied().unwrap_or(1.0) };
        if size < 0.02 {
            return;
        }
        let (mut pos, half, yaw, seed) = carton(slot, &f.name);
        let half = half.map(|v| v * size);
        pos[1] = slot[1] + half[1];
        let [w, h, d] = half;
        let hover = matches!(&m.hover, Some(Thing::Box { side: a, folder: b, name }) if *a == side && b.as_deref() == folder && *name == f.name);
        let hi = match (hover, m.amount > 0.0) {
            (true, _) => 1.0,
            (_, true) if m.files.contains(&f.name) => m.amount,
            (_, true) => -m.amount,
            _ => base,
        };
        self.cubes.push(Inst { pos, yaw, half, radius: 0.018, col: f.kind.paint(), kind: shape::BOX, seed, along: f.kind.index() as f32, hi, wear, ..BLANK });
        self.hits.push(Hit { min: [pos[0] - w, pos[1] - h, pos[2] - d], max: [pos[0] + w, pos[1] + h, pos[2] + d], thing: Thing::Box { side, folder: folder.map(Into::into), name: f.name.clone() } });
    }
    /// An open server cabinet, one per folder.
    fn rack(&mut self, c: [f32; 2], r: &Rack, side: Side, m: &Marks, time: f32) {
        let (x, z) = (c[0], c[1]);
        let on = matches!(&m.hover, Some(Thing::Rack(s, Some(n)) | Thing::Box { side: s, folder: Some(n), .. }) if *s == side && *n == r.name);
        let hi = if on { 0.30 } else { 0.0 };
        let (hw, hd, s) = (RACK_W / 2.0, RACK_D, seed(&r.name));
        for sx in [-1.0, 1.0] {
            for sz in [-1.0, 1.0] {
                self.put([x + sx * hw, RACK_H / 2.0, z + sz * hd], [0.045, RACK_H / 2.0, 0.045], 0.008, STEEL, shape::PLAIN, 0.9, hi);
            }
            // side sheet, set back a little, and its stiffeners
            self.put([x + sx * (hw - 0.01), RACK_H / 2.0 + 0.06, z - 0.04], [0.010, RACK_H / 2.0 - 0.14, hd - 0.10], 0.003, [0.026, 0.028, 0.030], shape::PLAIN, 1.0, hi * 0.5);
        }
        self.put([x, RACK_H / 2.0 + 0.05, z - hd + 0.01], [hw, RACK_H / 2.0 - 0.10, 0.008], 0.003, [0.011, 0.012, 0.013], shape::PLAIN, 0.8, 0.0);
        for &y in &LEVELS {
            self.put([x, y - 0.045, z], [hw, 0.02, hd], 0.004, [0.020, 0.021, 0.022], shape::PLAIN, 0.8, 0.0);
            self.put([x, y - 0.05, z + hd], [hw, 0.045, 0.020], 0.006, [0.058, 0.061, 0.064], shape::PLAIN, 1.0, hi);
            if on {
                self.lamp([x, y - 0.05, z + hd + 0.024], [hw - 0.1, 0.008, 0.004], ICE, 2.6);
            }
        }
        // hood with the control unit: a row of small lamps, not all of them alive
        self.put([x, RACK_H - 0.02, z - 0.02], [hw + 0.03, 0.055, hd + 0.02], 0.010, [0.034, 0.036, 0.038], shape::PLAIN, 1.0, hi);
        self.put([x, RACK_H - 0.02, z + hd + 0.012], [hw - 0.12, 0.034, 0.014], 0.006, BLACK, shape::PLAIN, 0.3, 0.0);
        for k in 0..7u32 {
            let v = rnd(s ^ (k * 31 + 7));
            if v > 0.42 {
                let col = if v > 0.93 {
                    AMBER
                } else if v > 0.80 {
                    GREEN
                } else {
                    ICE
                };
                self.lamp([x - hw + 0.26 + k as f32 * 0.075, RACK_H - 0.02, z + hd + 0.028], [0.013, 0.008, 0.004], col, 1.5 * tired(time, v * 9.0));
            }
        }
        // cables lying on top
        for k in 0..2u32 {
            let (a, b) = (rnd(s ^ (k + 90)), rnd(s ^ (k + 95)));
            self.cable([x - hw - 0.1, RACK_H + 0.06, z - 0.42 + a * 0.5], [x + hw + 0.1, RACK_H + 0.06, z - 0.42 + b * 0.5], 0.0, 0.020 + a * 0.012, 3);
        }
        for (k, f) in r.files.iter().take(RACK_FITS).enumerate() {
            self.carton(k, rack_slot(c, k), f, m, side, Some(&r.name), hi * 0.4, 0.75);
        }
        self.hits.push(Hit { min: [x - hw, 0.0, z - hd], max: [x + hw, RACK_H, z + hd], thing: Thing::Rack(side, Some(r.name.clone())) });
        self.tags.push(Tag { side, folder: Some(r.name.clone()), at: [x, RACK_H + 0.10, z], text: r.name.clone(), many: r.files.len() > RACK_FITS });
    }
    /// The transfer bench: the files of the open folder itself.
    fn table(&mut self, c: [f32; 2], p: &Place, side: Side, m: &Marks) {
        let (x, z) = (c[0], c[1]);
        let hw = RACK_W / 2.0;
        let on = matches!(&m.hover, Some(Thing::Rack(s, None) | Thing::Box { side: s, folder: None, .. }) if *s == side);
        let hi = if on { 0.30 } else { 0.0 };
        self.put([x, 0.39, z], [hw, 0.045, 0.84], 0.010, [0.040, 0.042, 0.044], shape::PLAIN, 1.0, hi);
        for sx in [-1.0, 1.0] {
            for sz in [-1.0, 1.0] {
                self.put([x + sx * (hw - 0.1), 0.18, z + sz * 0.7], [0.05, 0.18, 0.05], 0.008, STEEL, shape::PLAIN, 1.0, hi);
            }
            self.rod([x + sx * (hw - 0.1), 0.06, z - 0.7], [x + sx * (hw - 0.1), 0.33, z + 0.7], 0.018, STEEL, 1.0);
        }
        if on {
            self.lamp([x, 0.39, z + 0.846], [hw - 0.08, 0.008, 0.004], ICE, 2.6);
        }
        for (k, f) in p.files.iter().take(TABLE_FITS).enumerate() {
            self.carton(k, table_slot(c, k), f, m, side, None, hi * 0.4, 0.75);
        }
        self.hits.push(Hit { min: [x - hw, 0.0, z - 0.85], max: [x + hw, 0.5, z + 0.85], thing: Thing::Rack(side, None) });
        self.tags.push(Tag { side, folder: None, at: [x, 0.0, z + 1.25], text: p.name.clone(), many: p.files.len() > TABLE_FITS || p.folders.len() > RACKS_MAX });
    }
    /// The picker of a row, built like the robot of a tape library: mast on two guide rails, carriage on a ball screw,
    /// telescopic slide with a two-jaw gripper, cable chain, end stops, servo motors.
    fn picker(&mut self, a: &Arm) {
        let t = a.at;
        let out = t.side.sign();
        let x = a.x + out * MAST_SIDE;
        let (mid, span) = ((t.x[0] + t.x[1]) / 2.0, (t.x[1] - t.x[0]) / 2.0 + 0.16);
        let lit = 0.35 + 1.5 * a.glow + 5.0 * a.flash;
        // guide rails, end stops, brackets at the top
        let mut heights = vec![0.030];
        if !t.table {
            heights.push(t.top + 0.03);
        }
        for &y in &heights {
            for dz in [-0.050, 0.050] {
                self.put([mid, y, t.z + dz], [span, 0.016, 0.014], 0.004, BRIGHT, shape::PLAIN, 0.7, 0.0);
            }
            for sx in [-1.0, 1.0] {
                self.put([mid + sx * span, y + 0.01, t.z], [0.022, 0.040, 0.085], 0.006, STEEL, shape::PLAIN, 1.0, 0.0);
                self.put([mid + sx * (span - 0.035), y + 0.015, t.z], [0.016, 0.020, 0.024], 0.008, BLACK, shape::PLAIN, 0.2, 0.0);
            }
        }
        if !t.table {
            for bx in t.x {
                self.put([bx, t.top + 0.01, t.z - 0.20], [0.022, 0.014, 0.20], 0.004, STEEL, shape::PLAIN, 1.0, 0.0);
            }
        }
        // foot with the travel motor, mast, ball screw, head motor
        self.put([x, 0.085, t.z], [0.135, 0.040, 0.085], 0.010, ANODISED, shape::HULL, 0.5, 0.0);
        self.wheels.push(Inst { pos: [x + out * 0.10, 0.165, t.z], half: [0.050, 0.050, 0.075], col: [0.05, 0.053, 0.056], wear: 0.5, ..BLANK });
        self.put([x, t.top / 2.0 + 0.05, t.z - 0.012], [0.040, t.top / 2.0 - 0.02, 0.030], 0.006, STEEL, shape::PLAIN, 0.7, 0.0);
        self.put([x + out * 0.052, t.top / 2.0 + 0.05, t.z + 0.020], [0.011, t.top / 2.0 - 0.04, 0.011], 0.004, BRIGHT, shape::THREAD, 0.2, 0.0);
        self.put([x, t.top + 0.075, t.z], [0.065, 0.040, 0.060], 0.010, ANODISED, shape::PLAIN, 0.5, 0.0);
        self.discs.push(Inst { pos: [x + out * 0.052, t.top + 0.155, t.z + 0.010], half: [0.040, 0.055, 0.040], col: [0.05, 0.053, 0.056], wear: 0.6, ..BLANK });
        self.lamp([x, t.top + 0.075, t.z + 0.062], [0.018, 0.007, 0.003], a.col, lit * 1.4);
        // cable chain: from the middle of the rail to the mast, with one bend that rolls along
        let bend = (mid + x) / 2.0 + out * 0.42;
        for (from, y) in [(mid, 0.030), (x, 0.112)] {
            self.put([(from + bend) / 2.0, y, t.z - 0.115], [(from - bend).abs() / 2.0, 0.017, 0.026], 0.004, BLACK, shape::THREAD, 0.4, 0.0);
        }
        self.wheels.push(Inst { pos: [bend, 0.071, t.z - 0.115], half: [0.058, 0.058, 0.026], col: BLACK, wear: 0.4, ..BLANK });
        // carriage and cross beam to the column it serves
        self.put([x, a.y - 0.02, t.z + 0.008], [0.075, 0.090, 0.062], 0.010, ANODISED, shape::HULL, 0.4, 0.0);
        self.lamp([x, a.y + 0.030, t.z + 0.072], [0.030, 0.007, 0.003], a.col, lit);
        self.put([a.x + out * 0.13, a.y - 0.052, t.z], [0.29, 0.020, 0.050], 0.006, BRIGHT, shape::PLAIN, 0.5, 0.0);
        // telescopic slide: two stages, then the plate with the jaws
        let z = t.z + a.reach;
        for dx in [-0.075, 0.075] {
            self.put([a.x + dx, a.y - 0.030, t.z + a.reach * 0.25], [0.013, 0.008, 0.20 + a.reach.abs() * 0.25], 0.003, STEEL, shape::PLAIN, 0.4, 0.0);
            self.put([a.x + dx * 0.55, a.y - 0.024, t.z + a.reach * 0.62], [0.012, 0.007, 0.16 + a.reach.abs() * 0.38], 0.003, BRIGHT, shape::PLAIN, 0.3, 0.0);
        }
        self.put([a.x, a.y - 0.012, z], [0.150, 0.008, 0.24], 0.003, BRIGHT, shape::PLAIN, 0.4, 0.0);
        let gap = a.width + 0.010 + 0.022 * (1.0 - a.grip);
        for sx in [-1.0, 1.0] {
            self.put([a.x + sx * gap, a.y + 0.055, z], [0.007, 0.060, 0.15], 0.003, BRIGHT, shape::PLAIN, 0.3, 0.0);
            self.lamp([a.x + sx * (gap + 0.006), a.y + 0.100, z], [0.003, 0.005, 0.07], a.col, lit);
        }
        if a.flash > 0.05 {
            self.lamps.push(Lamp { pos: [a.x, a.y + 0.1, z + 0.1], col: a.col.map(|v| v * a.flash * 1.6) });
        }
    }
    /// The vehicle: two driven wheels in the middle, four castors, safety scanners on opposite corners, a deck on a lift column.
    fn robot(&mut self, r: &Pose, time: f32) {
        let (s, c) = r.yaw.sin_cos();
        let flat = |dx: f32, dz: f32| [r.pos[0] + dx * c + dz * s, r.pos[1] - dx * s + dz * c];
        let hi = r.hi;
        // what rests on the springs leans and sinks a little, the wheels don't
        let mk = |dx: f32, y: f32, dz: f32, half: [f32; 3], radius: f32, col: [f32; 3], kind: f32, wear: f32| {
            let p = flat(dx, dz);
            Inst { pos: [p[0], y + r.sag + dx * r.pitch, p[1]], yaw: r.yaw, tilt: r.pitch, half, radius, col, kind, wear, hi, ..BLANK }
        };
        let glow = |dx: f32, y: f32, dz: f32, half: [f32; 3], col: [f32; 3], emit: f32| Inst { emit, hi: 0.0, ..mk(dx, y, dz, half, 0.002, col, shape::LIGHT, 0.0) };
        let id = r.id.unwrap_or(3) as f32 * 0.37 % 1.0 + 0.1;
        let q = &mut self.cubes;
        q.push(mk(0.0, 0.200, 0.0, [0.90, 0.075, 0.45], 0.010, BLACK, shape::PLAIN, 0.5));
        q.push(Inst { seed: id, along: 0.86, ..mk(0.0, 0.345, 0.0, [0.985, 0.100, 0.575], 0.012, ANODISED, shape::HULL, 0.55) });
        for sx in [-1.0, 1.0] {
            q.push(Inst { seed: id, ..mk(sx * 0.990, 0.215, 0.0, [0.040, 0.060, 0.47], 0.020, BLACK, shape::BUMPER, 0.55) });
        }
        // gear covers over the driven wheels, with cooling fins
        for sz in [-1.0, 1.0] {
            q.push(Inst { along: 0.8, ..mk(0.0, 0.425, sz * 0.575, [0.225, 0.042, 0.085], 0.008, STEEL, shape::HULL, 0.5) });
            for k in 0..5 {
                q.push(mk(-0.14 + k as f32 * 0.07, 0.474, sz * 0.575, [0.009, 0.020, 0.055], 0.002, STEEL, shape::PLAIN, 0.3));
            }
            q.push(glow(0.44, 0.330, sz * 0.578, [0.13, 0.005, 0.003], r.col, r.core * 1.3));
            q.push(glow(-0.44, 0.330, sz * 0.578, [0.13, 0.005, 0.003], r.col, r.core * 1.3));
        }
        // heat sink at the nose, connector at the tail
        for k in 0..9 {
            q.push(mk(0.845, 0.462, -0.28 + k as f32 * 0.07, [0.070, 0.024, 0.008], 0.002, [0.062, 0.065, 0.068], shape::PLAIN, 0.35));
        }
        q.push(mk(-0.925, 0.455, 0.0, [0.045, 0.028, 0.16], 0.008, BLACK, shape::PLAIN, 0.4));
        for k in -1..=1 {
            q.push(mk(-0.970, 0.455, k as f32 * 0.09, [0.012, 0.012, 0.022], 0.004, [0.34, 0.22, 0.09], shape::PLAIN, 0.0));
        }
        // loading deck, its guides, the clamps that hold the cartridge
        q.push(Inst { seed: id, ..mk(-DECK_BACK, 0.507, 0.0, [0.46, 0.022, 0.47], 0.006, [0.070, 0.073, 0.077], shape::DECK, 0.45) });
        for sx in [-1.0, 1.0] {
            for sz in [-1.0, 1.0] {
                q.push(mk(-DECK_BACK + sx * 0.43, 0.545, sz * 0.44, [0.020, 0.036, 0.020], 0.005, BRIGHT, shape::PLAIN, 0.4));
            }
            let w = r.load.map_or(0.27, |l| l.half[0]) + 0.018 + 0.075 * (1.0 - r.clamp);
            q.push(mk(-DECK_BACK + sx * w, 0.575, 0.0, [0.014, 0.050, 0.17], 0.004, BRIGHT, shape::PLAIN, 0.35));
            q.push(mk(-DECK_BACK + sx * (w + 0.040), 0.540, 0.0, [0.036, 0.014, 0.05], 0.004, STEEL, shape::PLAIN, 0.35));
        }
        // status light on a short post
        q.push(glow(0.74, 0.535, -0.42, [0.017, 0.045, 0.017], r.col, 0.5 + r.core * 1.9));
        q.push(mk(0.74, 0.470, -0.42, [0.024, 0.024, 0.024], 0.006, BLACK, shape::PLAIN, 0.2));
        if let Some(l) = r.load {
            q.push(Inst {
                pos: l.pos,
                yaw: l.yaw,
                half: l.half,
                radius: 0.020,
                col: r.kind.paint(),
                kind: shape::BOX,
                seed: l.seed,
                along: r.kind.index() as f32,
                hi: hi.max(0.06),
                wear: 0.45,
                tilt: l.tilt,
                ..BLANK
            });
        }
        // lift column, energy core
        let d = &mut self.discs;
        d.push(mk(-DECK_BACK, 0.462, 0.0, [0.20, 0.035, 0.20], 0.0, [0.10, 0.105, 0.11], shape::PLAIN, 0.2));
        d.push(mk(0.40, 0.452, 0.0, [0.285, 0.022, 0.285], 0.0, [0.050, 0.053, 0.056], shape::PLAIN, 0.4));
        d.push(Inst { emit: r.core, hi: r.busy, ..mk(0.40, 0.4755, 0.0, [0.245, 0.002, 0.245], 0.0, r.col, shape::CORE, 0.0) });
        // safety scanners on two opposite corners
        for k in [-1.0, 1.0] {
            d.push(mk(k * 0.89, 0.475, k * 0.47, [0.080, 0.018, 0.080], 0.0, [0.055, 0.050, 0.020], shape::PLAIN, 0.4));
            d.push(Inst { emit: 0.30 + r.core * 0.45, seed: id + k, ..mk(k * 0.89, 0.437, k * 0.47, [0.072, 0.022, 0.072], 0.0, r.col, shape::SCAN, 0.0) });
        }
        // wheels stand on the floor
        let w = &mut self.wheels;
        for sz in [-1.0, 1.0] {
            let p = flat(0.0, sz * 0.565);
            w.push(Inst { pos: [p[0], 0.205, p[1]], yaw: r.yaw, half: [0.205, 0.205, 0.062], col: r.col, emit: 0.25 + r.core * 0.7, kind: shape::WHEEL, along: r.roll, seed: 0.2, wear: 0.3, ..BLANK });
            let p = flat(0.0, sz * 0.40);
            w.push(Inst { pos: [p[0], 0.205, p[1]], yaw: r.yaw, half: [0.11, 0.11, 0.12], col: STEEL, wear: 0.5, ..BLANK });
            for sx in [-1.0, 1.0] {
                let p = flat(sx * 0.72, sz * 0.47);
                w.push(Inst { pos: [p[0], 0.095, p[1]], yaw: r.yaw, half: [0.095, 0.095, 0.040], col: r.col, kind: shape::WHEEL, along: r.roll * 2.16, seed: 0.6, wear: 0.4, ..BLANK });
            }
        }
        if r.power > 0.01 {
            self.lamps.push(Lamp { pos: [r.pos[0], 0.62, r.pos[1] + 0.15], col: r.col.map(|v| v * r.power) });
        }
        let mark = |at: [f32; 2], size: f32, m: f32, col: [f32; 3], a: f32| Inst {
            pos: [at[0], 0.034, at[1]],
            yaw: r.yaw,
            half: [size, 0.002, size],
            col,
            emit: a,
            kind: shape::MARK,
            seed: m,
            along: id * 9.0,
            ..BLANK
        };
        if r.ring > 0.02 {
            self.marks.push(mark(r.pos, 1.45, 2.0, r.col, r.ring * 1.3));
        }
        if let Some(id) = r.id {
            // the plane the front scanner sweeps, seen where the fog catches it
            self.marks.push(mark(flat(0.89, 0.47), 2.3, 1.0, r.col, 0.30 + 0.25 * r.ring));
            let p = flat(1.75, 0.0);
            self.heads.push(Lamp { pos: [p[0], 0.45, p[1]], col: [0.20, 0.25, 0.28] });
            self.robots.push((id, [r.pos[0], 1.35, r.pos[1]]));
            self.hits.push(Hit { min: [r.pos[0] - 0.95, 0.0, r.pos[1] - 0.75], max: [r.pos[0] + 0.95, 1.2, r.pos[1] + 0.75], thing: Thing::Robot(id) });
        } else {
            // charging: contacts at the back of the bay, very rarely a spark
            let p = flat(-1.06, 0.0);
            self.put([p[0], 0.22, p[1]], [0.24, 0.20, 0.045], 0.010, STEEL, shape::PLAIN, 1.0, 0.0);
            let spark = ((time * 0.21 + id * 7.0).sin() * (time * 0.137 + id).sin()).powi(24);
            self.lamp([p[0], 0.40, p[1] + 0.047], [0.030, 0.008, 0.003], ICE, 0.5 + 5.0 * spark);
        }
        self.wakes.push([r.pos[0], r.pos[1], c, -s]);
    }
    /// What the years have left of the hall. Nothing here means anything; it only stands around the racks.
    fn ruin(&mut self, plan: &Plan, time: f32) {
        let back = plan.rows[0] - 4.4;
        let wall = [0.030, 0.0305, 0.030];
        self.put([0.0, 3.6, back], [40.0, 3.6, 0.3], 0.01, wall, shape::WALL, 0.0, 0.0);
        for i in -5..=5 {
            self.put([i as f32 * 4.6 + 0.9, 3.6, back + 0.38], [0.16, 3.6, 0.16], 0.02, wall, shape::WALL, 0.0, 0.0);
        }
        // cable trays: along the wall with a section that has come down, and one along each outer side
        let (y, z) = (3.55, back + 1.25);
        for i in -5..5 {
            let (a, b) = (i as f32 * 2.6, (i + 1) as f32 * 2.6 - 0.06);
            let (ya, yb) = if i == 1 { (y, y - 1.25) } else { (y + rnd(i as u32 ^ 5) * 0.08, y - rnd(i as u32 ^ 9) * 0.10) };
            for dz in [-0.20, 0.20] {
                self.rod([a, ya, z + dz], [b, yb, z + dz], 0.022, STEEL, 1.0);
            }
            for k in 0..4 {
                let t = (k as f32 + 0.5) / 4.0;
                let (px, py) = (a + (b - a) * t, ya + (yb - ya) * t);
                self.rod([px, py - 0.01, z - 0.20], [px, py - 0.01, z + 0.20], 0.012, STEEL, 1.0);
            }
            for k in 0..3u32 {
                let r = rnd((i + 20) as u32 * 7 + k);
                self.cable([a - 0.1, ya + 0.05, z - 0.13 + r * 0.26], [b + 0.1, yb + 0.05, z - 0.13 + rnd((i + 21) as u32 * 7 + k) * 0.26], 0.10 + r * 0.22, 0.020 + r * 0.012, 4);
            }
            // loose ends
            for k in 0..2u32 {
                let r = rnd((i + 40) as u32 * 13 + k);
                if r > 0.35 {
                    let px = a + r * 2.2;
                    self.cable([px, y - 0.05, z + 0.15], [px + (r - 0.6) * 0.8, y - 0.7 - r * 1.7, z + 0.45], 0.12, 0.014 + r * 0.010, 5);
                }
            }
        }
        let e = INNER + 2.0 * RACK_W + 0.75;
        for side in [-1.0f32, 1.0] {
            // ducts along the outer sides with cables that go down to the racks
            let x = side * e;
            for (k, &row) in plan.rows.iter().enumerate() {
                let r = rnd(k as u32 * 11 + (side > 0.0) as u32 * 5 + 3);
                self.cable([side * (INNER + 2.0 * RACK_W + 0.2), RACK_H + 0.05, row - 0.2], [x + side * 0.15, 0.03, row + 0.5 + r], 0.10, 0.026, 6);
                self.cable([side * (INNER + 2.0 * RACK_W + 0.2), RACK_H + 0.05, row - 0.3], [x, 0.03, row - 0.6 - r * 0.5], -0.12, 0.018, 6);
                self.cable([x + side * 0.15, 0.03, row + 0.5 + r], [x + side * (r - 0.3) * 0.7, 0.03, row + ROW_STEP * 0.8], 0.0, 0.026, 3);
            }
        }
        // tubes on the wall: one steady, one tired, one dead
        for (i, (x, k)) in [(-9.6f32, 0.75f32), (6.9, 1.0), (13.4, 0.0)].into_iter().enumerate() {
            let on = k * tired(time, i as f32 + 1.0);
            self.put([x, 4.55, back + 0.62], [0.95, 0.05, 0.10], 0.02, STEEL, shape::PLAIN, 1.0, 0.0);
            self.lamp([x, 4.47, back + 0.66], [0.88, 0.028, 0.028], PALE, 0.03 + 2.6 * on);
            if on > 0.0 {
                self.later.push(Lamp { pos: [x, 4.2, back + 1.3], col: PALE.map(|v| v * 2.6 * on) });
            }
        }
        // a ceiling panel has come down; pale light falls through the hole
        let (px, pz) = if plan.here <= 2 * (plan.rows.len() - 1) { (-6.1, plan.rows[0] + 0.1) } else { (-8.2, back + 1.9) };
        for (dx, dz, yaw, tilt, y) in [(0.0, 0.0, 0.35, 0.42, 0.50), (0.9, 0.7, -0.5, 0.10, 0.12), (-1.2, 0.5, 1.2, 0.06, 0.07)] {
            self.cubes.push(Inst { pos: [px + dx, y, pz + dz], yaw, tilt, half: [1.05, 0.030, 0.62], radius: 0.006, col: [0.060, 0.060, 0.057], wear: 1.0, ..BLANK });
        }
        for k in 0..5u32 {
            let (a, b) = (rnd(k * 3 + 1), rnd(k * 3 + 2));
            self.rod([px - 1.4 + a * 2.8, 0.04, pz - 0.8 + b * 2.0], [px - 1.0 + b * 2.4, 0.05 + a * 0.7, pz + 0.9 - a * 1.6], 0.018, STEEL, 1.0);
        }
        for k in 0..34u32 {
            let (a, b, c) = (rnd(k * 5 + 11), rnd(k * 5 + 12), rnd(k * 5 + 13));
            let far = k > 20;
            let at = if far { [(a - 0.5) * 24.0, back + 0.9 + b * 1.6] } else { [px + (a - 0.5) * 4.2, pz + (b - 0.4) * 2.6] };
            let r = 0.025 + c * c * 0.10;
            self.cubes.push(Inst { pos: [at[0], r * 0.6, at[1]], yaw: a * 6.0, tilt: (b - 0.5) * 0.9, half: [r * 1.3, r * 0.6, r], radius: r * 0.15, col: [0.050, 0.050, 0.047], wear: 1.0, ..BLANK });
        }
        for (yaw, w) in [(0.15f32, 1.25f32), (-0.55, 1.05), (0.80, 1.05)] {
            self.glow.push(Inst { pos: [px + 0.2, 3.6, pz + 0.1], yaw, half: [w, 3.6, 0.002], col: [0.60, 0.68, 0.70], emit: 0.060, kind: shape::SHAFT, ..BLANK });
        }
        self.later.push(Lamp { pos: [px + 0.2, 2.6, pz + 0.3], col: [2.3, 2.6, 2.7] });
        // two terminals by the threshold; one still waits for input
        for (k, x) in [-2.05f32, 2.05].into_iter().enumerate() {
            let z = plan.dock_z() + 0.75;
            self.put([x, 0.42, z], [0.10, 0.42, 0.08], 0.012, STEEL, shape::PLAIN, 1.0, 0.0);
            self.put([x, 0.03, z], [0.24, 0.03, 0.20], 0.010, STEEL, shape::PLAIN, 1.0, 0.0);
            self.put([x, 0.99, z - 0.06], [0.33, 0.24, 0.12], 0.020, [0.040, 0.040, 0.038], shape::PLAIN, 0.8, 0.0);
            self.cubes.push(Inst {
                pos: [x, 0.99, z + 0.062],
                half: [0.28, 0.19, 0.006],
                radius: 0.004,
                col: [0.55, 0.85, 0.80],
                emit: if k == 0 { 1.0 } else { 0.35 },
                kind: shape::SCREEN,
                seed: 2.0 + k as f32,
                ..BLANK
            });
        }
        // dust in the air: thick where the light falls in, thin elsewhere
        for k in 0..230u32 {
            let (a, b, c, d) = (rnd(k * 7 + 1), rnd(k * 7 + 2), rnd(k * 7 + 3), rnd(k * 7 + 4));
            let shaft = k < 90;
            let pos = if shaft { [px + 0.2 + (a - 0.5) * 2.0, 0.2 + b * 5.0, pz + (c - 0.5) * 2.0] } else { [(a - 0.5) * 21.0, 0.25 + b * 2.4, -9.0 + c * 19.0] };
            let r = 0.006 + d * 0.009;
            self.motes.push(Inst { pos, half: [r; 3], col: [1.0; 3], emit: if shaft { 0.9 } else { 1.3 }, kind: shape::MOTE, seed: d, ..BLANK });
        }
    }

    /// `time` in seconds, 0 and `calm` for a hall in which nothing flickers.
    #[allow(clippy::too_many_arguments)]
    pub fn build(input: &HallInput, plan: &Plan, lit: &[Lit], robots: &[Pose], arms: &[Arm], marks: &Marks, time: f32, calm: bool) -> Scene {
        let time = if calm { 0.0 } else { time };
        let mut s = Scene { calm, ..Default::default() };
        // roughly from front to back, so that hidden pixels cost little
        for side in [Side::Here, Side::Server] {
            let p = input.place(side);
            for (i, r) in p.folders.iter().take(RACKS_MAX).enumerate().rev() {
                s.rack(plan.rack(side, i).0, r, side, marks, time);
            }
            s.table([Plan::table_x(side), plan.table_z()], p, side, marks);
        }
        for p in &marks.placed {
            // fresh from the journey: clean, and lit for a few seconds
            let (side, folder, k) = &p.slot.key;
            let fresh = (-p.age * 0.55).exp();
            s.carton(usize::MAX - k, [p.slot.pos[0], p.slot.pos[1] - p.slot.half[1], p.slot.pos[2]], &p.file, marks, *side, folder.as_deref(), fresh * 0.8, 0.3 * (1.0 - fresh));
        }
        // light strips in the floor; most of them have grown dim
        let e = INNER + 2.0 * RACK_W + 0.1;
        let dim = ICE.map(|v| v * 0.07);
        for &z in &plan.lanes {
            s.lane([-e, z], [e, z], 0.014, ICE, 0.020, 0.34, 0.0, 0.0);
            s.segs.push(Seg { a: [-e, z], b: [e, z], col: dim });
        }
        for x in [-CORRIDOR, CORRIDOR] {
            let (a, b) = ([x, plan.lanes[0]], [x, plan.front()]);
            s.lane(a, b, 0.014, ICE, 0.020, 0.34, 0.0, 0.0);
            s.segs.push(Seg { a, b, col: dim });
        }
        s.lanes = s.segs.len();
        for x in DOCKS {
            let z = plan.dock_z();
            for sx in [-1.0, 1.0] {
                s.lane([x + sx * 0.74, z - 0.95], [x + sx * 0.74, z + 1.15], 0.012, ICE, 0.012, 0.30, 0.0, 0.0);
            }
        }
        // the threshold between the two sides: a scanner frame over every lane
        for &z in &plan.lanes {
            let (hw, h) = (1.15, 2.1);
            for sz in [-1.0, 1.0] {
                s.put([0.0, h / 2.0, z + sz * hw], [0.12, h / 2.0, 0.065], 0.012, STEEL, shape::PLAIN, 1.0, 0.0);
                s.put([0.0, 0.10, z + sz * hw], [0.19, 0.10, 0.11], 0.012, STEEL, shape::PLAIN, 1.0, 0.0);
                s.lamp([0.0, h / 2.0, z + sz * (hw - 0.072)], [0.012, h / 2.0 - 0.10, 0.006], ICE, 1.35);
                s.lamp([0.123, h * 0.55, z + sz * hw], [0.003, 0.30, 0.010], ICE, 0.9);
            }
            s.put([0.0, h + 0.045, z], [0.14, 0.075, hw + 0.08], 0.015, STEEL, shape::PLAIN, 1.0, 0.0);
            s.lamp([0.0, h - 0.036, z], [0.012, 0.006, hw - 0.12], ICE, 1.35);
            s.glow.push(Inst { pos: [0.0, h / 2.0, z], half: [0.004, h / 2.0, hw - 0.1], col: [0.20, 0.50, 1.0], emit: 0.10, kind: shape::CURTAIN, ..BLANK });
        }
        for (n, l) in lit.iter().enumerate() {
            if l.power < 0.01 {
                continue;
            }
            let y = 0.020 + n as f32 * 0.0016;
            for (i, w) in l.path.pts.windows(2).enumerate() {
                s.lane(w[0], w[1], y, l.col, 0.026, 1.75 * l.power, l.path.at[i], l.pulse);
                s.segs.push(Seg { a: w[0], b: w[1], col: l.col.map(|v| v * 0.55 * l.power) });
            }
            if let Some(at) = l.at {
                // where it will stop, and the way that is left: a tick every half metre, a longer one every two
                let (end, _) = l.path.pos(1.0);
                s.marks.push(Inst { pos: [end[0], 0.030, end[1]], half: [1.25, 0.002, 1.25], col: l.col, emit: 0.50 * l.power, kind: shape::MARK, ..BLANK });
                let (from, len) = (at * l.path.len(), l.path.len());
                for k in 1..=9 {
                    let d = ((from + 1.5) * 2.0).floor() / 2.0 + k as f32 * 0.5;
                    if d > len - 1.2 {
                        break;
                    }
                    let (p, dir) = l.path.pos(d / len);
                    let long = (d * 2.0).round() as i32 % 4 == 0;
                    let half = if long { 0.10 } else { 0.05 };
                    for sx in [-1.0, 1.0] {
                        let o = [p[0] - dir[1] * 0.26 * sx, p[1] + dir[0] * 0.26 * sx];
                        let f = l.power * (1.0 - k as f32 / 10.0);
                        s.cubes.push(Inst { pos: [o[0], 0.018, o[1]], yaw: (-dir[1]).atan2(dir[0]), half: [0.006, 0.004, half], col: l.col, emit: 0.9 * f, kind: shape::LIGHT, ..BLANK });
                    }
                }
            }
        }
        for r in robots {
            s.robot(r, time);
        }
        for a in arms {
            s.picker(a);
        }
        s.ruin(plan, time);
        // the most important lamps first: a lower level leaves out the last ones
        let (later, heads) = (std::mem::take(&mut s.later), std::mem::take(&mut s.heads));
        s.lamps.extend(later);
        s.lamps.extend(heads);
        s
    }
}

// ---- camera and the little bit of matrix work it needs (column-major) ----
pub type M4 = [f32; 16];
pub fn mul(a: &M4, b: &M4) -> M4 {
    let mut o = [0.0; 16];
    for c in 0..4 {
        for r in 0..4 {
            o[c * 4 + r] = (0..4).map(|k| a[k * 4 + r] * b[c * 4 + k]).sum();
        }
    }
    o
}
pub fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
pub fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
pub fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
pub fn norm(a: [f32; 3]) -> [f32; 3] {
    let l = dot(a, a).sqrt();
    a.map(|v| v / l)
}
pub fn look(eye: [f32; 3], at: [f32; 3]) -> M4 {
    let f = norm(sub(at, eye));
    let s = norm(cross(f, [0.0, 1.0, 0.0]));
    let u = cross(s, f);
    [s[0], u[0], -f[0], 0.0, s[1], u[1], -f[1], 0.0, s[2], u[2], -f[2], 0.0, -dot(s, eye), -dot(u, eye), dot(f, eye), 1.0]
}
pub fn persp(fov: f32, asp: f32, n: f32, f: f32) -> M4 {
    let t = 1.0 / (fov / 2.0).tan();
    [t / asp, 0.0, 0.0, 0.0, 0.0, t, 0.0, 0.0, 0.0, 0.0, (f + n) / (n - f), -1.0, 0.0, 0.0, 2.0 * f * n / (n - f), 0.0]
}
pub fn ortho(h: f32, n: f32, f: f32) -> M4 {
    [1.0 / h, 0.0, 0.0, 0.0, 0.0, 1.0 / h, 0.0, 0.0, 0.0, 0.0, -2.0 / (f - n), 0.0, 0.0, 0.0, -(f + n) / (f - n), 1.0]
}

/// Looks at `at`. The hall is framed inside `free` (left, top, right, bottom) of a view of `size` (same unit, points).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    pub at: [f32; 3],
    pub yaw: f32,
    pub pitch: f32,
    pub dist: f32,
    pub shift: [f32; 2],
    pub free: [f32; 4],
    pub size: [f32; 2],
}
const FOV: f32 = 0.52;
impl Camera {
    pub fn eye(&self) -> [f32; 3] {
        let c = self.pitch.cos() * self.dist;
        [self.at[0] + c * self.yaw.sin(), self.at[1] + self.pitch.sin() * self.dist, self.at[2] + c * self.yaw.cos()]
    }
    fn aspect(&self) -> f32 {
        ((self.free[2] - self.free[0]) / (self.free[3] - self.free[1])).clamp(0.3, 4.0)
    }
    fn inner(&self) -> M4 {
        mul(&persp(FOV, self.aspect(), 1.0, 160.0), &look(self.eye(), self.at))
    }
    /// Middle and half size of the free part, in window coordinates -1..1.
    fn window(&self) -> [f32; 4] {
        let ([x0, y0, x1, y1], [w, h]) = (self.free, self.size);
        [(x0 + x1) / w - 1.0, 1.0 - (y0 + y1) / h, (x1 - x0) / w, (y1 - y0) / h]
    }
    pub fn matrix(&self) -> M4 {
        let mut m = self.inner();
        let [cx, cy, hx, hy] = self.window();
        for c in 0..4 {
            let w = m[c * 4 + 3];
            m[c * 4] = hx * m[c * 4] + (cx + hx * self.shift[0]) * w;
            m[c * 4 + 1] = hy * m[c * 4 + 1] + (cy + hy * self.shift[1]) * w;
        }
        m
    }
    /// Point in the hall -> point in the view (y down).
    pub fn project(&self, p: [f32; 3]) -> [f32; 2] {
        let m = self.matrix();
        let q = |r: usize| m[r] * p[0] + m[4 + r] * p[1] + m[8 + r] * p[2] + m[12 + r];
        [(q(0) / q(3) * 0.5 + 0.5) * self.size[0], (0.5 - q(1) / q(3) * 0.5) * self.size[1]]
    }
    /// Point in the view -> direction of the ray that starts at the eye.
    pub fn ray(&self, px: [f32; 2]) -> [f32; 3] {
        let [cx, cy, hx, hy] = self.window();
        let t = (FOV / 2.0).tan();
        let x = ((px[0] / self.size[0] * 2.0 - 1.0 - cx) / hx - self.shift[0]) * t * self.aspect();
        let y = ((1.0 - px[1] / self.size[1] * 2.0 - cy) / hy - self.shift[1]) * t;
        let f = norm(sub(self.at, self.eye()));
        let s = norm(cross(f, [0.0, 1.0, 0.0]));
        let u = cross(s, f);
        norm([0, 1, 2].map(|i| f[i] + s[i] * x + u[i] * y))
    }
    /// The floor point under a point in the view, if there is one.
    pub fn floor(&self, px: [f32; 2]) -> Option<[f32; 2]> {
        let (e, d) = (self.eye(), self.ray(px));
        (d[1] < -0.04).then(|| [e[0] - d[0] * e[1] / d[1], e[2] - d[2] * e[1] / d[1]])
    }
    /// Moves back and centres until all points lie inside the free part, also when turned by up to `sway` to either side.
    pub fn fit(mut self, pts: &[[f32; 3]], sway: f32) -> Camera {
        let ext = |c: &Camera| {
            let mut e = [9.0f32, 9.0, -9.0, -9.0];
            for k in [-1.0, 0.0, 1.0] {
                let m = Camera { yaw: c.yaw + k * sway, ..*c }.inner();
                for p in pts {
                    let q = |r: usize| m[r] * p[0] + m[4 + r] * p[1] + m[8 + r] * p[2] + m[12 + r];
                    let w = q(3).max(0.1);
                    for a in 0..2 {
                        e[a] = e[a].min(q(a) / w);
                        e[a + 2] = e[a + 2].max(q(a) / w);
                    }
                }
            }
            e
        };
        let (mut lo, mut hi) = (12.0, 150.0);
        for _ in 0..18 {
            self.dist = (lo + hi) / 2.0;
            let e = ext(&self);
            if (e[2] - e[0]).max(e[3] - e[1]) > 1.94 {
                lo = self.dist
            } else {
                hi = self.dist
            }
        }
        self.dist = hi;
        let e = ext(&self);
        self.shift = [-(e[0] + e[2]) / 2.0, -(e[1] + e[3]) / 2.0];
        self
    }
}
impl Camera {
    /// Direction of the ray through a point of the view (-1..1, y up): first column * x + second * y + third.
    pub fn rays(&self) -> M4 {
        let [cx, cy, hx, hy] = self.window();
        let t = (FOV / 2.0).tan();
        let f = norm(sub(self.at, self.eye()));
        let s = norm(cross(f, [0.0, 1.0, 0.0]));
        let u = cross(s, f);
        let (kx, ky) = (t * self.aspect(), t);
        let mut m = [0.0; 16];
        for i in 0..3 {
            m[i] = s[i] * kx / hx;
            m[4 + i] = u[i] * ky / hy;
            m[8 + i] = f[i] + s[i] * (-cx / hx - self.shift[0]) * kx + u[i] * (-cy / hy - self.shift[1]) * ky;
        }
        m
    }
}
