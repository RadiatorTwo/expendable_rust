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
//! that step: 15 ms (66.7 frames a second), 30 ms with FrameScaling (33.3) or 45 ms in the
//! demo (22.2), on a steady grid. Everywhere else GetTickCount gives the real time.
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
use win32::platform::{Import, input_clock, mem};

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
/// The option FrameScaling: not 0, the wait is 32 ms (dword).
const FRAME_SCALING: Us = Us(0x538af4);
/// Not 0: the wait is at least 30 ms (byte).
const WAIT_30: Us = Us(0x5485cc);
/// 2: the game skips the wait and takes the time passed as it is (byte; network play?).
const NO_WAIT: Us = Us(0x538ad0);

/// Draws the 3D scene and the HUD of a view (2: the whole screen): Clear, BeginScene, ...
const DRAW_VIEW: Us = Us(0x4219d0);
/// EndScene.
const END_SCENE: Us = Us(0x4573b0);
/// Flip of the primary surface.
const FLIP: Us = Us(0x40a370);

/// The game's data (.data and .data1), put back after each picture.
static STATICS: Statics = Statics {
    range: (0x48d000, 0x216e000),
    left: &[],
};

/// The camera: its place (3 floats) and its angles (3 words, 0x10000 a full turn), given to
/// `set_camera` (0x401620) by `draw_view`.
const CAM_POS: Us = Us(0x1f29550);
const CAM_ANGLES: Us = Us(0x1f296a0);

/// Draws a model: eax its place (3 floats), edx its angles (3 words), ecx the model, a float
/// in ST(0); stack arguments too.
const DRAW_MODEL: Us = Us(0x44d6a0);
/// Draws a model as `DRAW_MODEL` (another kind).
const DRAW_MODEL_2: Us = Us(0x44e270);

/// A place moved further than this in a logic frame jumped (an object new in its slot, a
/// respawn): not interpolated.
const JUMP: f32 = 1500.0;

/// One clock for each step the game can take.
static CLOCK_15: LogicClock = LogicClock::from_ms(15);
static CLOCK_30: LogicClock = LogicClock::from_ms(30);
static CLOCK_45: LogicClock = LogicClock::from_ms(45);
static PACER: LazyLock<Pacer> = LazyLock::new(Pacer::default);

/// Logic frames counted (the camera's history goes by it).
static FRAME: AtomicU64 = AtomicU64::new(0);
/// A picture in between is drawn.
static PICTURE: AtomicBool = AtomicBool::new(false);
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

/// The places and angles of the models the logic frame's own picture drew, by the address of
/// their place, and that picture's number (`DRAWN`).
static MODELS: Mutex<Option<std::collections::HashMap<u32, (u64, Cam)>>> = Mutex::new(None);
/// The logic frame's own pictures counted.
static DRAWN: AtomicU64 = AtomicU64::new(0);

/// The step (ms) of the frame under way, 0 before the first.
static STEP: AtomicU32 = AtomicU32::new(0);
/// When the last frame started.
static LAST: Mutex<Option<Instant>> = Mutex::new(None);

fn clock(step: u32) -> &'static LogicClock {
    match step {
        45 => &CLOCK_45,
        30 => &CLOCK_30,
        _ => &CLOCK_15,
    }
}

/// The step (ms) the game's wait comes to: the longest wait it does, rounded down to 15 ms.
fn step_ms() -> u32 {
    let m = mem();
    if m.rd32(DEMO_MODE.at()) != 0 {
        45
    } else if m.rd8(WAIT_30.at()) != 0 || m.rd32(FRAME_SCALING.at()) != 0 {
        30
    } else {
        15
    }
}

/// `Game::before_flip`: each picture waits for its turn (vsync, the most pictures a second).
pub fn before_flip() {
    without_turn(|| frame_limit::pace(&PACER, Duration::ZERO));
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
    let step = step_ms();
    let now = Instant::now();
    let gone = LAST
        .lock()
        .unwrap()
        .replace(now)
        .is_none_or(|t| now - t >= Duration::from_secs(1));
    let clock = clock(step);
    let changed = STEP.swap(step, Ordering::Relaxed) != step;
    if gone || changed {
        // a new level, back from a menu, or another step: the clock starts anew
        clock.reset();
    }
    // the logic frame just run: its camera (the loop draws before its logic, so this is what
    // the pictures until the next frame move towards)
    let n = FRAME.fetch_add(1, Ordering::Relaxed) + 1;
    {
        let mut h = CAM.lock().unwrap();
        *h = Some(Hist::note(h.as_ref(), n, Cam::read()));
    }
    let period = frame_limit::period(Duration::ZERO);
    clock.frame(|| picture(c), &PACER, period);
    input_clock::logic_frame(clock.frame_time());
}

/// A picture of the newest logic frame: the frame's drawing again, the game's data put back
/// after it.
fn picture(c: &mut Cpu) {
    let regs = tween::save(c);
    let saved = STATICS.save();
    hold_turn(true);
    PICTURE.store(true, Ordering::Relaxed);
    with_camera(|| {
        guest_call(c, DRAW_VIEW.at(), &[2]);
    });
    PICTURE.store(false, Ordering::Relaxed);
    guest_call(c, END_SCENE.at(), &[]);
    guest_call(c, FLIP.at(), &[]);
    hold_turn(false);
    STATICS.restore(saved);
    tween::restore(c, &regs);
}

/// A hook on `draw_view`: the logic frame's own picture. The loop draws before its logic,
/// right after the frame was due: the newest frame as it is.
pub fn draw_view(c: &mut Cpu) {
    if !PICTURE.load(Ordering::Relaxed) {
        DRAWN.fetch_add(1, Ordering::Relaxed);
    }
    with_camera(|| recomp::rt::call_original(c, DRAW_VIEW.at()));
}

/// In a picture in between: `draw` with the camera between the last two logic frames (one
/// frame late), put back after.
fn with_camera(draw: impl FnOnce()) {
    if !PICTURE.load(Ordering::Relaxed) {
        return draw();
    }
    let cam = Cam::read();
    let h = *CAM.lock().unwrap();
    let alpha = clock(STEP.load(Ordering::Relaxed)).alpha(PACER.next_shown());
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
    let esp = c.r[ESP];
    // places on the stack are made while drawing: not an object's
    let on_stack = |x: u32| x.wrapping_sub(esp.wrapping_sub(0x1_0000)) < 0x11_0000;
    if p == 0 || on_stack(p) || a == 0 || on_stack(a) {
        return recomp::rt::call_original(c, f.at());
    }
    let read = || {
        let m = mem();
        Cam {
            pos: std::array::from_fn(|k| f32::from_bits(m.rd32(p + 4 * k as u32))),
            angles: std::array::from_fn(|k| m.rd16(a + 2 * k as u32)),
        }
    };
    let write = |v: &Cam| {
        let m = mem();
        for k in 0..3 {
            m.wr32(p + 4 * k as u32, v.pos[k].to_bits());
            m.wr16(a + 2 * k as u32, v.angles[k]);
        }
    };
    let now = read();
    let drawn = DRAWN.load(Ordering::Relaxed);
    if !PICTURE.load(Ordering::Relaxed) {
        let mut m = MODELS.lock().unwrap();
        let m = m.get_or_insert_with(Default::default);
        if m.len() > 4096 {
            m.retain(|_, (d, _)| *d == drawn);
        }
        m.insert(p, (drawn, now));
        return recomp::rt::call_original(c, f.at());
    }
    let before = MODELS
        .lock()
        .unwrap()
        .as_ref()
        .and_then(|m| m.get(&p).copied())
        .filter(|(d, _)| *d == drawn)
        .map(|(_, v)| v);
    let alpha = clock(STEP.load(Ordering::Relaxed)).alpha(PACER.next_shown());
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
    recomp::rt::call_original(c, f.at());
    if shown.is_some() {
        write(&now);
    }
}
