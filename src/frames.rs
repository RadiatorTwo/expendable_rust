//! The level's logic at a fixed rate (recomp_kit GUIDE 8b, step 1).
//!
//! `game_loop` (0x421eb0) waits for the frame at its end (0x422c91..0x422dd9): it reads
//! GetTickCount until enough time has passed since `frame_start` (15 ms, 32 with the option
//! FrameScaling, 30 with `wait_30`, 50 in the demo) and takes the time passed, rounded down to
//! a multiple of 15 ms, as the logic's time step `frame_ms`. The rest carries over. So the
//! logic runs in whole 15 ms steps, but how many each frame depends on the computer.
//!
//! Here GetTickCount answers differently when that wait calls it: the first call of a frame
//! waits on a `LogicClock` until the frame is due, and every call of the wait gets
//! `frame_start` plus the step the game would choose plus 14 ms. The game then takes exactly
//! that step: 15 ms (66.7 frames a second), 30 ms with `wait_30` (33.3) or 45 ms in the demo
//! (22.2), on a steady grid. Everywhere else GetTickCount gives the real time.
//!
//! FrameScaling is kept off: it only makes the game run its 70 Hz ticks two at a time
//! (0x4235f3: ticks = frame_ms * 70 / 1000, at least 2 with it), so the game runs equally fast
//! either way, and with single 15 ms steps the pictures in between follow each tick and the
//! input reaches the game sooner.
//!
//! Pictures in between (GUIDE 8b, step 4): while the next logic frame is not yet due, the
//! frame's drawing runs again (`draw_view`, `end_scene`, `flip`), with the game's static data
//! put back after it (`STATICS`). For now each picture shows the newest logic frame;
//! interpolation between the last two comes next (step 3).

use recomp::rt::{Cpu, EAX, EDX, ESP};
use win32::platform::tween::{self, Hist, Statics};
use win32::platform::{frame_limit, guest_call, hold_turn, without_turn};
use recomp::ver::Us;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};
use win32::platform::kernel32::guest_ms;
use win32::platform::tween::{LogicClock, Pacer};
use win32::platform::{Import, d3d, input_clock, mem};
use win32::platform::options::Row;
use win32::platform::setting::Setting;

/// Our GetTickCount, given to the game by `Game::import`.
pub static GET_TICK_COUNT: Import = ("GetTickCount", 0, get_tick_count);

/// Return address of the wait's first GetTickCount call in a frame.
const WAIT_FIRST: Us = Us(0x422c93);
/// Return addresses of the wait's other GetTickCount calls (its loops).
const WAIT_MORE: [Us; 5] = [
    Us(0x422cea),
    Us(0x422d24),
    Us(0x422d3b),
    Us(0x422d5b),
    Us(0x422d72),
];

/// GetTickCount at the start of the frame, moved on by each step (dword).
const FRAME_START: Us = Us(0x1c2df44);
/// 0 playing, 2 the demo: the wait is 50 ms (dword).
const DEMO_MODE: Us = Us(0x49d834);
/// The option FrameScaling: not 0, the wait is 32 ms and the logic takes two ticks a frame
/// (dword). Kept 0 in a level.
const FRAME_SCALING: Us = Us(0x538af4);
/// A level from start to end (logic, drawing, the frame wait).
const GAME_LOOP: Us = Us(0x421eb0);
/// Not 0: the logic stands (the level's end waiting for a key, ...), the wait is at least
/// 30 ms and the picture is shown by another flip (0x40a3e0) (byte).
const WAIT_30: Us = Us(0x5485cc);
/// 2: the game skips the wait and takes the time passed as it is (byte; network play?).
const NO_WAIT: Us = Us(0x538ad0);

/// Draws the 3D scene and the HUD of a view (2: the whole screen): Clear, BeginScene, ...
const DRAW_VIEW: Us = Us(0x4219d0);
/// EndScene.
const END_SCENE: Us = Us(0x4573b0);
/// Flip of the primary surface.
const FLIP: Us = Us(0x40a370);
/// Where `game_loop` calls `FLIP` (its return address).
const LOOP_FLIP_RET: Us = Us(0x423b71);
/// `FLIP` toggles it (byte) once the picture is shown.
const FLIP_TOGGLE: Us = Us(0x533a28);

/// Drawing's own data: the vertex buffers and the ground grid (`draw_ground` 0x40f990; its
/// pointers and the rows' starts lie before it, at 0x1d46940). Each drawing writes it anew
/// before reading it, and nothing else touches it (`--check-redraw`, `redraw.rs`): the
/// pictures in between leave it as they drew it.
pub const DRAWING_OWN: [(Us, Us); 2] = [
    (Us(0x55c000), Us(0x5a0000)),
    (Us(0x1d469a0), Us(0x1d81000)),
];

/// The game's data (.data and .data1), put back after each picture, except `DRAWING_OWN`.
static STATICS: LazyLock<Statics> = LazyLock::new(|| Statics {
    range: (Us(0x48d000).at(), Us(0x216e000).at()),
    left: &[],
    skip: DRAWING_OWN.iter().map(|(a, b)| (a.at(), b.at())).collect::<Vec<_>>().leak(),
});

/// The camera: its place (3 floats) and its angles (3 words, 0x10000 a full turn), given to
/// `set_camera` (0x401620) by `draw_view`.
const CAM_POS: Us = Us(0x1f29550);
const CAM_ANGLES: Us = Us(0x1f296a0);

/// Draws a model: eax its place (3 floats), edx its angles (3 words), ecx the model, a float
/// in ST(0); stack arguments too.
const DRAW_MODEL: Us = Us(0x44d6a0);
/// Draws a model as `DRAW_MODEL` (another kind).
const DRAW_MODEL_2: Us = Us(0x44e270);

/// A table of things with a place (3 floats) and angles (3 words) that drawing places
/// models from: mixed for a whole picture (parts at offsets turned by their thing's angles
/// follow, the game computes them while drawing).
struct Table {
    base: Us,
    stride: u32,
    /// entries, or where the count is (a dword)
    count: Count,
    pos: u32,
    angles: u32,
}

enum Count {
    Fixed(u32),
    At(Us),
}

impl Table {
    fn len(&self) -> u32 {
        match self.count {
            Count::Fixed(n) => n,
            Count::At(a) => mem().rd32(a.at()).min(16),
        }
    }

    fn entry(&self, k: u32) -> (u32, u32) {
        let e = self.base.at() + k * self.stride;
        (e + self.pos, e + self.angles)
    }

    fn holds(&self, p: u32) -> bool {
        p.wrapping_sub(self.base.at()) < self.len() * self.stride
    }
}

const TABLES: [Table; 4] = [
    // the bodies: what `draw_view` collects as visible (0x4322b0) and 0x42f100 draws
    Table {
        base: Us(0x1b8ce40),
        stride: 0xb0,
        count: Count::Fixed(1024),
        pos: 0,
        angles: 0x18,
    },
    // the players (drawn by 0x41b7f0)
    Table {
        base: Us(0x1c70aa0),
        stride: 0x20e,
        count: Count::At(Us(0x4a0158)),
        pos: 0,
        angles: 0x30,
    },
    // the projectiles (drawn by 0x46c530 as a model, a sprite for the glow and a light on
    // the ground that takes the place by value: mixed in the table so that all three agree)
    Table {
        base: Us(0x1188be0),
        stride: 0x118,
        count: Count::Fixed(256),
        pos: 0,
        angles: 0x78,
    },
    // things drawn by 0x455f60: a model, sprites and a light on the ground from copies of
    // the place
    Table {
        base: Us(0x11e2380),
        stride: 0x48,
        count: Count::Fixed(256),
        pos: 0,
        angles: 0x28,
    },
];

/// Floats of things that move but are not drawn as models from a place (debris, lists
/// of points; found with cheat `scan`): each listed float of each entry that moved between
/// the last two logic frames (without a jump) is mixed for a picture.
struct Floats {
    base: Us,
    stride: u32,
    count: u32,
    /// the floats' offsets in an entry
    at: &'static [u32],
}

impl Floats {
    fn end(&self) -> u32 {
        self.base.at() + self.count * self.stride
    }

    fn holds(&self, p: u32) -> bool {
        (self.base.at()..self.end()).contains(&p)
    }
}

const FLOATS: [Floats; 3] = [
    // debris: 512 triangles of 0xb3 bytes (drawn by 0x443610 through 0x4022a0, word +0xb1
    // not 0: used): corners x at +0, +4, +8, y at +0x10.., z at +0x20.. (turned in the
    // logic), the centre at +0x95, +0x99, +0x9d
    Floats {
        base: Us(0x125fdc0),
        stride: 0xb3,
        count: 512,
        at: &[0, 4, 8, 0x10, 0x14, 0x18, 0x20, 0x24, 0x28, 0x95, 0x99, 0x9d],
    },
    // lists of 3 floats (code 0x403000.., 0x442000..0x447000): not yet known
    Floats {
        base: Us(0x12763c0),
        stride: 4,
        count: 0x310,
        at: &[0],
    },
    Floats {
        base: Us(0x1281fa0),
        stride: 4,
        count: 0x418,
        at: &[0],
    },
];

fn in_floats(p: u32) -> bool {
    FLOATS.iter().any(|f| f.holds(p))
}

/// A place moved further than this in a logic frame jumped (an object new in its slot, a
/// respawn): not interpolated.
const JUMP: f32 = 1500.0;

/// One clock for each step the game can take.
static CLOCK_15: LogicClock = LogicClock::from_ms(15);
static CLOCK_30: LogicClock = LogicClock::from_ms(30);
static CLOCK_45: LogicClock = LogicClock::from_ms(45);
/// Slow motion (cheat `slow`): each step takes `SLOW` times as long, the pictures in between
/// stay as many a second. What is mixed glides, what is not jumps a few times a second.
const SLOW: u32 = 10;
static CLOCK_15_SLOW: LogicClock = LogicClock::from_ms(15 * SLOW);
static CLOCK_30_SLOW: LogicClock = LogicClock::from_ms(30 * SLOW);
static CLOCK_45_SLOW: LogicClock = LogicClock::from_ms(45 * SLOW);
static SLOW_ON: AtomicBool = AtomicBool::new(false);
/// `SLOW_ON` as the last frame saw it (a change starts the clock anew).
static SLOW_SEEN: AtomicBool = AtomicBool::new(false);

/// Cheat `slow` (Shift+F5): slow motion on or off.
#[cfg(feature = "cheats")]
pub fn toggle_slow(_c: &mut Cpu) {
    SLOW_ON.fetch_xor(true, Ordering::Relaxed);
}
static PACER: LazyLock<Pacer> = LazyLock::new(Pacer::default);

/// Logic frames counted (the camera's history goes by it).
static FRAME: AtomicU64 = AtomicU64::new(0);
/// A picture in between is drawn.
static PICTURE: AtomicBool = AtomicBool::new(false);

/// A picture in between runs (the game's data is put back after it): what only it changes
/// cannot reach the logic.
pub fn in_between() -> bool {
    PICTURE.load(Ordering::Relaxed)
}
/// The camera at the last two logic frames.
static CAM: Mutex<Option<Hist<Cam>>> = Mutex::new(None);

#[derive(Clone, Copy, Debug, PartialEq)]
struct Cam {
    pos: [f32; 3],
    angles: [u16; 3],
}

impl Cam {
    fn read() -> Cam {
        let m = mem();
        let (p, a) = (CAM_POS.at(), CAM_ANGLES.at());
        Cam {
            pos: std::array::from_fn(|k| f32::from_bits(m.rd32(p + 4 * k as u32))),
            angles: std::array::from_fn(|k| m.rd16(a + 2 * k as u32)),
        }
    }

    fn write(&self) {
        let m = mem();
        let (p, a) = (CAM_POS.at(), CAM_ANGLES.at());
        for k in 0..3 {
            m.wr32(p + 4 * k as u32, self.pos[k].to_bits());
            m.wr16(a + 2 * k as u32, self.angles[k]);
        }
    }

    /// `self` (the last frame's) to `b` (the newest) by `alpha` / 256.
    fn mix(&self, b: &Cam, alpha: u32) -> Cam {
        let t = alpha as f32 / 256.0;
        Cam {
            pos: std::array::from_fn(|k| self.pos[k] + (b.pos[k] - self.pos[k]) * t),
            angles: std::array::from_fn(|k| {
                tween::lerp_angle(self.angles[k] as u32, b.angles[k] as u32, alpha, 16) as u16
            }),
        }
    }
}

/// The tables' entries at the last two logic frames (noted at the wait's start: the newest
/// frame): the frame's number, then per table the previous and the newest.
static TABLE_HIST: Mutex<(u64, Vec<(Vec<Cam>, Vec<Cam>)>)> = Mutex::new((0, Vec::new()));

/// The places and angles of the models the logic frame's own picture drew, by the address of
/// their place, and that picture's number (`DRAWN`).
/// `FLOATS` at the newest logic frame (frame number, copies) and the floats that moved
/// into it: (address, before, now).
static REGION_HIST: Mutex<(u64, Vec<Vec<u8>>, Vec<(u32, f32, f32)>)> =
    Mutex::new((0, Vec::new(), Vec::new()));
/// Keyed by place and angles (0: none): a projectile is drawn as a model and as a sprite
/// (its glow) from the same place, the sprite without angles.
static MODELS: Mutex<Option<Models>> = Mutex::new(None);
type Models = std::collections::HashMap<(u32, u32), (u64, Cam), std::hash::BuildHasherDefault<AddrHash>>;

/// The hash of `MODELS`' keys (two addresses). std's SipHash, asked for every sprite and model,
/// cost more than the rest of the lookup.
#[derive(Default)]
pub struct AddrHash(u64);

impl std::hash::Hasher for AddrHash {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.write_u32(u32::from(b));
        }
    }

    fn write_u32(&mut self, x: u32) {
        self.0 = (self.0.rotate_left(5) ^ u64::from(x)).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
}
/// The logic frame's own pictures counted.
static DRAWN: AtomicU64 = AtomicU64::new(0);

/// The step (ms) of the frame under way, 0 before the first.
static STEP: AtomicU32 = AtomicU32::new(0);
/// The last wait was in plain play (`plain`): its pictures in between were drawn.
static PLAIN: AtomicBool = AtomicBool::new(false);
/// Pictures in between drawn in the last wait. None on a computer too slow for the logic's
/// rate: then the loop's own picture is shown (`flip`), else the screen would stand still.
static WAIT_PICTURES: AtomicU32 = AtomicU32::new(0);

/// Plain play: the logic runs, and the loop's picture is the scene that `picture` draws.
/// Otherwise (`WAIT_30`) the loop shows another picture by another flip: no pictures in
/// between, the loop's own shown (it stayed black at a level's end until a key).
fn plain() -> bool {
    let m = mem();
    m.rd8(WAIT_30.at()) == 0 && m.rd8(NO_WAIT.at()) != 2
}

/// When the last frame started.
static LAST: Mutex<Option<Instant>> = Mutex::new(None);

/// `game_loop` was entered and its first frame has not come yet.
static NEW_LEVEL: AtomicBool = AtomicBool::new(false);

/// A savestate was loaded: the earlier frames' history no longer fits (a frame number skipped,
/// so nothing follows on), and the clock starts anew.
pub fn forget() {
    FRAME.fetch_add(1, Ordering::Relaxed);
    *LAST.lock().unwrap() = None;
}

/// Hook on `game_loop`: a level starts (`input_clock::start` at its first frame).
pub fn game_loop(c: &mut Cpu) {
    NEW_LEVEL.store(true, Ordering::Relaxed);
    crate::gpu::hook::forget();
    recomp::rt::call_original(c, GAME_LOOP.at());
}

fn clock(step: u32) -> &'static LogicClock {
    match (step, SLOW_ON.load(Ordering::Relaxed)) {
        (45, false) => &CLOCK_45,
        (30, false) => &CLOCK_30,
        (_, false) => &CLOCK_15,
        (45, true) => &CLOCK_45_SLOW,
        (30, true) => &CLOCK_30_SLOW,
        (_, true) => &CLOCK_15_SLOW,
    }
}

/// The step (ms) the game's wait comes to: the longest wait it does, rounded down to 15 ms.
fn step_ms() -> u32 {
    let m = mem();
    if m.rd32(DEMO_MODE.at()) != 0 {
        45
    } else if m.rd8(WAIT_30.at()) != 0 {
        30
    } else {
        15
    }
}

/// `Game::before_flip`: each picture waits for its turn (vsync, the most pictures a second).
pub fn before_flip() {
    if let Some(t) = DRAWING.lock().unwrap().take() {
        // an average over some 16 pictures; one slow picture (the first after loading) counts
        // as a logic frame at most
        let step = Duration::from_millis(STEP.load(Ordering::Relaxed).max(1) as u64);
        let ns = t.elapsed().min(step).as_nanos() as u64;
        let avg = PICTURE_NS.load(Ordering::Relaxed);
        let avg = if avg == 0 { ns } else { avg - avg / 16 + ns / 16 };
        PICTURE_NS.store(avg, Ordering::Relaxed);
    }
    if in_level() {
        without_turn(|| frame_limit::pace(&PACER, shortest()));
    } else {
        // the menus count pictures (their moving parts went at ~690 pictures a second): the
        // refresh of the game's day
        without_turn(|| frame_limit::pace_fixed(&PACER, MENU_PERIOD));
    }
}

/// The time between two pictures outside a level: 60 a second, the refresh the game's
/// DirectDraw flip waited for.
const MENU_PERIOD: Duration = Duration::from_nanos(1_000_000_000 / 60);

/// The picture's alpha (`LogicClock::alpha`), set once at its start so that camera and
/// things are mixed alike; `NO_ALPHA` outside a picture.
static ALPHA: AtomicU32 = AtomicU32::new(NO_ALPHA);
const NO_ALPHA: u32 = u32::MAX;

fn picture_alpha() -> Option<u32> {
    Some(ALPHA.load(Ordering::Relaxed)).filter(|&a| a != NO_ALPHA)
}

/// When a picture drawn now will be shown (its drawing time counted).
fn shown_at() -> Instant {
    PACER.next_shown_after(Duration::from_nanos(PICTURE_NS.load(Ordering::Relaxed)))
}

/// When the picture being drawn was started.
static DRAWING: Mutex<Option<Instant>> = Mutex::new(None);
/// How long a picture in between takes to draw (ns, an average).
static PICTURE_NS: AtomicU64 = AtomicU64::new(0);

/// The shortest time between two pictures: what the pictures reliably manage (GUIDE 8b, 14).
/// Paced faster than they are drawn, a picture is shown a refresh later than its turn now
/// and then, and the turn is what it shows the game at (480 Hz, pictures of 4.2 ms: shown
/// 0 to 2.7 ms after the time they showed).
fn shortest() -> Duration {
    if !in_level() {
        return Duration::ZERO;
    }
    Duration::from_nanos(PICTURE_NS.load(Ordering::Relaxed) * 5 / 4)
}

fn get_tick_count(c: &mut Cpu) -> u32 {
    let m = mem();
    let ret = m.rd32(c.r[ESP]);
    let first = ret == WAIT_FIRST.at();
    if !first && !WAIT_MORE.iter().any(|a| ret == a.at()) || m.rd8(NO_WAIT.at()) == 2 {
        return guest_ms();
    }
    if first {
        frame(c);
    }
    let step = STEP.load(Ordering::Relaxed);
    // rounded down to 15 ms this is `step`, and it passes every wait for it
    m.rd32(FRAME_START.at()).wrapping_add(step + 14)
}

/// The start of a logic frame: pictures while it is not yet due, then wait until it is.
fn frame(c: &mut Cpu) {
    win32::platform::cheats::run_pending(c);
    #[cfg(feature = "cheats")]
    crate::scan::frame();
    let m = mem();
    m.wr32(FRAME_SCALING.at(), 0);
    let step = step_ms();
    let now = Instant::now();
    let gone = LAST
        .lock()
        .unwrap()
        .replace(now)
        .is_none_or(|t| now - t >= Duration::from_secs(1));
    let clock = clock(step);
    let slow = SLOW_ON.load(Ordering::Relaxed);
    let new_step = STEP.swap(step, Ordering::Relaxed) != step;
    let new_slow = SLOW_SEEN.swap(slow, Ordering::Relaxed) != slow;
    let changed = new_step || new_slow;
    let new_level = NEW_LEVEL.swap(false, Ordering::Relaxed);
    if gone || changed || new_level {
        // a new level, back from a menu, or another step: the clock starts anew
        clock.reset();
    }
    if new_level && m.rd32(DEMO_MODE.at()) == 0 {
        // a recording's start: the whole game saved, or loaded in a replay
        input_clock::start(c);
    }
    // the logic frame just run: its camera (the loop draws before its logic, so this is what
    // the pictures until the next frame move towards)
    let n = FRAME.fetch_add(1, Ordering::Relaxed) + 1;
    {
        let mut h = CAM.lock().unwrap();
        *h = Some(Hist::note(h.as_ref(), n, Cam::read()));
    }
    {
        let mut h = TABLE_HIST.lock().unwrap();
        let follows = h.0 + 1 == n;
        h.1.resize_with(TABLES.len(), Default::default);
        for (t, (prev, cur)) in TABLES.iter().zip(h.1.iter_mut()) {
            let now = (0..t.len()).map(|k| t.entry(k)).map(|(p, a)| read_at(p, a)).collect();
            let last = std::mem::replace(cur, now);
            *prev = if follows { last } else { Vec::new() };
        }
        h.0 = n;
    }
    note_regions(n);
    let period = frame_limit::period(shortest());
    let plain = plain();
    PLAIN.store(plain, Ordering::Relaxed);
    WAIT_PICTURES.store(0, Ordering::Relaxed);
    SKIP_OWN.store(false, Ordering::Relaxed);
    // (only with the models on the GPU and a camera we can read: else nothing moves in between)
    let replay = plain && replay_on() && crate::gpu::hook::view().is_some();
    let mut rec = if replay { own_picture(c) } else { None };
    if let (Some(rec), Some((f, before))) = (&mut rec, BEFORE.lock().unwrap().as_ref()) {
        if f + 1 == n {
            rec.follow(before, REACH);
        }
    }
    // the camera it was drawn from, and the frame's before
    let views = rec.as_ref().and_then(|_| crate::gpu::hook::view()).map(|v| {
        let mut h = VIEW.lock().unwrap();
        let hist = Hist::note(h.as_ref(), n, v);
        *h = Some(hist);
        hist
    });
    clock.frame(
        || {
            if let Some(rec) = &rec {
                *DRAWING.lock().unwrap() = Some(Instant::now());
                let alpha = clock.alpha(shown_at());
                // seen from between the last two frames' cameras (one frame late, as `picture`)
                let t = alpha.map_or(1.0, |a| a as f32 / 256.0);
                let seen = views.map(|h| match (h.prev, alpha) {
                    (Some(prev), Some(alpha))
                        if (0..3).all(|k| (h.cur.cam_pos[k] - prev.cam_pos[k]).abs() < JUMP) =>
                    {
                        (h.cur, prev.mix(&h.cur, alpha as f32 / 256.0))
                    }
                    _ => (h.cur, h.cur),
                });
                if d3d::replay(rec, seen.as_ref().map(|(from, to)| (from, to)), t) {
                    d3d::show_replay();
                    WAIT_PICTURES.fetch_add(1, Ordering::Relaxed);
                }
            } else if plain {
                picture(c);
                WAIT_PICTURES.fetch_add(1, Ordering::Relaxed);
            }
        },
        &PACER,
        period,
        // (every picture is drawn, then shown: `picture`, `d3d::show_replay`)
        false,
    );
    *BEFORE.lock().unwrap() = rec.map(|r| (n, r));
    // the game's step, also in slow motion
    input_clock::logic_frame(Duration::from_millis(step as u64));
}

/// The player's setting "Smooth motion" (F10, the launcher; `--replay` or `--replay off` for
/// tests; PLAN.md point 2, on by default): the pictures in between are the
/// frame's own picture drawn again by GL alone (`d3d::replay`), without the game's code. Read
/// at every frame: switching it takes effect at the next one.
static REPLAY: Setting = Setting::new("SmoothMotion", "REPLAY", true);

fn replay_on() -> bool {
    REPLAY.get()
}

/// Its row in the settings menu (F10).
pub fn replay_row() -> Row {
    Row::on_off(
        "Smooth motion",
        "Extra pictures between the game's steps: a much higher frame rate (needs GPU models). Off: a few things move more evenly",
        replay_on,
        |v| REPLAY.set(v),
    )
}

/// The camera of the frame's own picture, at the last two frames (`--replay`).
static VIEW: Mutex<Option<Hist<win32::platform::mesh::View>>> = Mutex::new(None);

/// The last frame's number and recorded picture: where the objects were (`Recording::follow`).
static BEFORE: Mutex<Option<(u64, d3d::Recording)>> = Mutex::new(None);
/// What an object moves in a logic frame at most to be drawn in between (as `JUMP` for what
/// is found by its address; here it is found by its place, so less far).
pub const REACH: f32 = 150.0;

/// How far (the game's pixels) beyond the screen's edges a view is drawn (`wide::screen_edges`):
/// with `--replay` the pictures in between see the frame's picture from where the camera was
/// up to a frame before, a little beside it.
pub fn edge_margin() -> f32 {
    static M: std::sync::OnceLock<f32> = std::sync::OnceLock::new();
    if !replay_on() {
        return 0.0;
    }
    *M.get_or_init(|| recomp::config::arg("REPLAY_MARGIN").and_then(|v| v.parse().ok()).unwrap_or(32.0))
}

/// The logic frame's number (one more each frame, two after a savestate load: what was before
/// does not follow on).
pub fn frame_number() -> u64 {
    FRAME.load(Ordering::Relaxed)
}

/// The loop's own `draw_view` of this frame was already run (`own_picture`): not again.
static SKIP_OWN: AtomicBool = AtomicBool::new(false);

/// The frame's own picture, drawn now (at the wait's start, where the loop draws it after the
/// wait) and recorded; what it leaves in the game's data stays, as after the loop's own.
fn own_picture(c: &mut Cpu) -> Option<d3d::Recording> {
    let regs = tween::save(c);
    d3d::record_start();
    guest_call(c, DRAW_VIEW.at(), &[2]);
    guest_call(c, END_SCENE.at(), &[]);
    let rec = d3d::record_end();
    tween::restore(c, &regs);
    SKIP_OWN.store(true, Ordering::Relaxed);
    rec
}

/// A picture of the newest logic frame: the frame's drawing again, the game's data put back
/// after it.
fn picture(c: &mut Cpu) {
    crate::redraw::open();
    *DRAWING.lock().unwrap() = Some(Instant::now());
    let alpha = clock(STEP.load(Ordering::Relaxed)).alpha(shown_at());
    ALPHA.store(alpha.unwrap_or(NO_ALPHA), Ordering::Relaxed);
    let regs = tween::save(c);
    let saved = STATICS.save();
    hold_turn(true);
    mix_tables();
    mix_regions();
    PICTURE.store(true, Ordering::Relaxed);
    with_camera(|| {
        guest_call(c, DRAW_VIEW.at(), &[2]);
    });
    guest_call(c, END_SCENE.at(), &[]);
    guest_call(c, FLIP.at(), &[]);
    PICTURE.store(false, Ordering::Relaxed);
    ALPHA.store(NO_ALPHA, Ordering::Relaxed);
    hold_turn(false);
    STATICS.restore(saved);
    tween::restore(c, &regs);
    crate::redraw::close();
}

/// A place (3 floats at `p`) and angles (3 words at `a`).
fn read_at(p: u32, a: u32) -> Cam {
    let m = mem();
    Cam {
        pos: std::array::from_fn(|k| f32::from_bits(m.rd32(p + 4 * k as u32))),
        angles: std::array::from_fn(|k| m.rd16(a + 2 * k as u32)),
    }
}

fn write_at(p: u32, a: u32, v: &Cam) {
    let m = mem();
    for k in 0..3 {
        m.wr32(p + 4 * k as u32, v.pos[k].to_bits());
        m.wr16(a + 2 * k as u32, v.angles[k]);
    }
}

/// For a picture in between: every entry of `TABLES` that moved between the last two logic
/// frames (without a jump) put between them. The game's data is put back after the picture.
fn mix_tables() {
    let Some(alpha) = picture_alpha() else {
        return;
    };
    let h = TABLE_HIST.lock().unwrap();
    if h.0 != FRAME.load(Ordering::Relaxed) {
        return;
    }
    for (t, (prev, cur)) in TABLES.iter().zip(&h.1) {
        for (k, (prev, cur)) in prev.iter().zip(cur).enumerate() {
            let (p, a) = t.entry(k as u32);
            if prev == cur || read_at(p, a) != *cur {
                continue;
            }
            if (0..3).all(|i| (cur.pos[i] - prev.pos[i]).abs() < JUMP) {
                write_at(p, a, &prev.mix(cur, alpha));
            }
        }
    }
}

/// A plausible place or size: finite, not huge, not an integer or pointer read as a float.
fn plausible(x: f32) -> bool {
    x.is_finite() && x.abs() < 1e6 && x.abs() > 1e-3
}

/// At a logic frame: `FLOATS` copied, the floats that moved since the last frame noted.
fn note_regions(n: u64) {
    let m = mem();
    let mut h = REGION_HIST.lock().unwrap();
    let follows = h.0 + 1 == n;
    let mut moved = Vec::new();
    let mut copies = Vec::with_capacity(FLOATS.len());
    for (k, f) in FLOATS.iter().enumerate() {
        let a = f.base.at();
        let now = m.slice(a, (f.end() - a) as usize).to_vec();
        if let Some(before) = h.1.get(k).filter(|_| follows) {
            for e in (0..now.len()).step_by(f.stride as usize) {
                for &o in f.at {
                    let at = e + o as usize;
                    if at + 4 > now.len() {
                        continue;
                    }
                    let w = |c: &[u8]| u32::from_le_bytes(c[at..at + 4].try_into().unwrap());
                    let (x, y) = (w(before), w(&now));
                    if x == y {
                        continue;
                    }
                    let (x, y) = (f32::from_bits(x), f32::from_bits(y));
                    if plausible(x) && plausible(y) && (y - x).abs() < JUMP {
                        moved.push((a + at as u32, x, y));
                    }
                }
            }
        }
        copies.push(now);
    }
    *h = (n, copies, moved);
}

/// For a picture in between: the floats of `FLOATS` that moved put between the last two
/// logic frames (the game's data is put back after the picture).
fn mix_regions() {
    let Some(alpha) = picture_alpha() else {
        return;
    };
    let h = REGION_HIST.lock().unwrap();
    if h.0 != FRAME.load(Ordering::Relaxed) {
        return;
    }
    let m = mem();
    let t = alpha as f32 / 256.0;
    for &(p, before, now) in &h.2 {
        if m.rd32(p) == now.to_bits() {
            m.wr32(p, (before + (now - before) * t).to_bits());
        }
    }
}

/// A hook on `flip`. The loop draws its own picture before its logic and shows it after: a
/// vsync slot or so after it was drawn, with nothing newer to put in (the logic that runs
/// in between is the next frame's). Shown, it fell behind the pictures in between on each
/// side (steps of 8.7, 2.9, 14.2 instead of 8.7 each): in a level it is not shown, every
/// picture comes from the wait (`picture`), where the newest frame is there to mix towards.
pub fn flip(c: &mut Cpu) {
    let m = mem();
    let from_loop = m.rd32(c.r[ESP]) == LOOP_FLIP_RET.at();
    let shown_by_us = PLAIN.load(Ordering::Relaxed) && plain() && WAIT_PICTURES.load(Ordering::Relaxed) > 0;
    if !from_loop || PICTURE.load(Ordering::Relaxed) || !in_level() || !shown_by_us {
        return recomp::rt::call_original(c, FLIP.at());
    }
    // as the game's flip after a picture shown
    let t = FLIP_TOGGLE.at();
    m.wr8(t, m.rd8(t) ^ 1);
    c.r[recomp::rt::EAX] = 0;
    c.r[ESP] += 4;
}

/// The level's loop runs: its last logic frame less than 250 ms ago.
pub fn in_level() -> bool {
    LAST.lock()
        .unwrap()
        .is_some_and(|t| t.elapsed() < Duration::from_millis(250))
}

/// A hook on `draw_view`: the logic frame's own picture. The loop draws before its logic,
/// right after the frame was due: the newest frame as it is.
pub fn draw_view(c: &mut Cpu) {
    d3d::wide_view();
    if !PICTURE.load(Ordering::Relaxed) && SKIP_OWN.swap(false, Ordering::Relaxed) {
        // drawn at the wait's start (plain ret, the caller takes its argument)
        c.r[ESP] += 4;
        return;
    }
    if !PICTURE.load(Ordering::Relaxed) {
        DRAWN.fetch_add(1, Ordering::Relaxed);
    }
    if !PICTURE.load(Ordering::Relaxed) && in_level() {
        // timed as the pictures in between: with none drawn, this picture alone keeps the
        // average current (else a slow one stood for good, and the waits drew none again)
        *DRAWING.lock().unwrap() = Some(Instant::now());
        return crate::redraw::draw_view(c, |c| {
            crate::wide::screen_edges(|| recomp::rt::call_original(c, DRAW_VIEW.at()))
        });
    }
    crate::wide::screen_edges(|| with_camera(|| recomp::rt::call_original(c, DRAW_VIEW.at())));
}

/// In a picture in between: `draw` with the camera between the last two logic frames (one
/// frame late), put back after.
fn with_camera(draw: impl FnOnce()) {
    if !PICTURE.load(Ordering::Relaxed) {
        return draw();
    }
    let cam = Cam::read();
    let h = *CAM.lock().unwrap();
    let alpha = picture_alpha();
    // only while the camera is still the newest frame's (not already in between)
    let shown = match (h, alpha) {
        (Some(Hist { cur, prev: Some(prev), .. }), Some(alpha)) if cur == cam => {
            Some(prev.mix(&cur, alpha))
        }
        _ => None,
    };
    if let Some(s) = shown {
        s.write();
    }
    draw();
    if shown.is_some() {
        cam.write();
    }
}

/// Hooks on the model drawers: in the logic frame's own picture each model's place and angles
/// are noted; in a picture in between, a model noted there is drawn between that and where it
/// is now (the newest logic frame), and put back after.
pub fn draw_model(c: &mut Cpu) {
    model(c, DRAW_MODEL);
}

pub fn draw_model_2(c: &mut Cpu) {
    model(c, DRAW_MODEL_2);
}

fn model(c: &mut Cpu, f: Us) {
    let (p, a) = (c.r[EAX], c.r[EDX]);
    by_address(c, f, p, Some(a));
}

/// Draws a sprite (smoke, sparks, explosions): its place (3 floats) the first stack argument.
const DRAW_SPRITE: Us = Us(0x462b10);

pub fn draw_sprite(c: &mut Cpu) {
    let p = mem().rd32(c.r[ESP] + 4);
    by_address(c, DRAW_SPRITE, p, None);
}

/// Runs `f`: the models and sprites through the GPU hooks (which run the original for what they
/// do not draw), the rest as the game's own.
fn run(c: &mut Cpu, f: Us) {
    if f == DRAW_MODEL || f == DRAW_MODEL_2 {
        crate::gpu::hook::draw(c, f)
    } else if f == DRAW_SPRITE {
        crate::gpu::sprites::draw_sprite(c)
    } else {
        recomp::rt::call_original(c, f.at())
    }
}

/// Draws with `f` something placed at `p` (3 floats) and turned by `a` (3 words, if any),
/// in a picture in between at a place (and angles) between the last two logic frames: what
/// the logic frame's own picture drew from that address and what is there now.
fn by_address(c: &mut Cpu, f: Us, p: u32, a: Option<u32>) {
    let esp = c.r[ESP];
    // places on the stack are made while drawing: not an object's
    let on_stack = |x: u32| x.wrapping_sub(esp.wrapping_sub(0x1_0000)) < 0x11_0000;
    // the tables' entries are mixed for the whole picture (`mix_tables`, `mix_regions`)
    if p == 0
        || on_stack(p)
        || a.is_some_and(|a| a == 0 || on_stack(a))
        || TABLES.iter().any(|t| t.holds(p))
        || in_floats(p)
    {
        return run(c, f);
    }
    let read = || {
        let m = mem();
        Cam {
            pos: std::array::from_fn(|k| f32::from_bits(m.rd32(p + 4 * k as u32))),
            angles: a.map_or([0; 3], |a| std::array::from_fn(|k| m.rd16(a + 2 * k as u32))),
        }
    };
    let write = |v: &Cam| {
        let m = mem();
        for k in 0..3 {
            m.wr32(p + 4 * k as u32, v.pos[k].to_bits());
            if let Some(a) = a {
                m.wr16(a + 2 * k as u32, v.angles[k]);
            }
        }
    };
    let now = read();
    let key = (p, a.unwrap_or(0));
    let drawn = DRAWN.load(Ordering::Relaxed);
    if !PICTURE.load(Ordering::Relaxed) {
        let mut m = MODELS.lock().unwrap();
        let m = m.get_or_insert_with(Default::default);
        if m.len() > 4096 {
            m.retain(|_, (d, _)| *d == drawn);
        }
        m.insert(key, (drawn, now));
        return run(c, f);
    }
    let before = MODELS
        .lock()
        .unwrap()
        .as_ref()
        .and_then(|m| m.get(&key).copied())
        .filter(|(d, _)| *d == drawn)
        .map(|(_, v)| v);
    let alpha = picture_alpha();
    let shown = match (before, alpha) {
        (Some(b), Some(alpha))
            if b != now && (0..3).all(|k| (now.pos[k] - b.pos[k]).abs() < JUMP) =>
        {
            Some(b.mix(&now, alpha))
        }
        _ => None,
    };
    if let Some(s) = shown {
        write(&s);
    }
    run(c, f);
    if shown.is_some() {
        write(&now);
    }
}
