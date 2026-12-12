//! Gamepads, and the settings menu's page Gamepad.
//!
//! The game asks `key_down` (0x40ad00) whether a control code is held: below 0x100 a
//! DirectInput key, 0x100... the first DirectInput joystick, 0x138... the second. Each player's
//! ten controls (forward, backpedal, turn left, turn right, fire weapon, strafe, fire grenade,
//! switch weapon, sidestep left, sidestep right) are codes in a table (player 1 at 0x49d768,
//! player 2 at 0x49d790, ten dwords each, `config.txt` Player_n_...). By default player 1 has
//! keys and player 2 the first joystick.
//!
//! Here pad 1 plays player 1 and pad 2 player 2, whatever the table holds; keys still work.
//! The game's own joystick reads give nothing (else one pad would play both players). The
//! buttons are bound on the page Gamepad (`PadMap`, a dword per action: bit n our button n);
//! the sticks and the D-pad depend on the steering (`PadSteering`):
//!
//! - Original: tank controls, the left stick runs forward and back and sidesteps, the right
//!   stick and the D-pad turn.
//! - Modern: the hero runs where the left stick points (seen from the camera) and turns that
//!   way; strafe held keeps the facing.
//! - Twin stick: the left stick moves, the right stick aims.
//! - Twin stick turning: the left stick moves, the right stick turns (faster the further).
//!
//! The two modern ones work on the players' structs before the game's player update
//! (`update_players`, 0x41ea20): the facing (a word, 0x10000 a full turn) is set, forward or
//! backpedal pressed, and while the update moves the player (`move_by`, 0x402240: x by
//! sin(yaw) times the speed, z by cos) the facing is the direction to run in for that call only.
//!
//! Outside a level pad 1 drives the menus as keys (`menu_keys`).

use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};
use recomp::rt::{Cpu, EAX, ESP, call_original};
use recomp::ver::Us;
use win32::platform::dinput::{self, Pad, player_pad};
use win32::platform::options::{Bound, Row};
use win32::platform::{advapi32, arg, mem};

/// Whether a control code is held (cdecl, the code; 0 or 1).
const KEY_DOWN: Us = Us(0x40ad00);
/// The players' control codes, ten dwords each.
const CONTROLS: [Us; 2] = [Us(0x49d768), Us(0x49d790)];
/// Mouse buttons 1-4 as the game last read them (dwords, nonzero held); control codes
/// 0x126..=0x129.
const MOUSE_BUTTONS: Us = Us(0x1b33658);
const MOUSE_CODES: std::ops::RangeInclusive<u32> = 0x126..=0x129;
/// The players' logic, once a logic frame.
const UPDATE_PLAYERS: Us = Us(0x41ea20);
/// Moves a place along angles: (place: 3 floats, angles: 3 words, speed: float).
const MOVE_BY: Us = Us(0x402240);
/// The players: count, structs (0x20e bytes each).
const PLAYER_COUNT: Us = Us(0x4a0158);
const PLAYERS: Us = Us(0x1c70aa0);
const PLAYER_SIZE: u32 = 0x20e;
/// In a player: the facing (word), the turn speed (dword), the ten control bytes (left,
/// right, forward, backpedal, fire 1...6).
const YAW: u32 = 0x32;
const TURN: u32 = 0xc4;
const KEYS: u32 = 0x1fe;
/// The camera's angles (3 words, the facing second).
const CAM_ANGLES: Us = Us(0x1f296a0);
/// The logic's time step (ms).
const FRAME_MS: Us = Us(0x1c70a84);
/// The demo plays itself.
const DEMO_MODE: Us = Us(0x49d834);

/// How far a stick goes before it counts.
const STICK: f32 = 0.4;
/// How fast the hero turns towards the stick: a full turn in this many ms.
const FULL_TURN_MS: u32 = 300;

/// Twin stick turning: the right stick's dead zone, a full turn at full tilt in this many ms.
const TURN_DEAD: f32 = 0.2;
const STICK_TURN_MS: f32 = 1000.0;

/// Our pad buttons (`dinput::CONTROLS`).
const RT: u32 = 0;
const LT: u32 = 1;
const B: u32 = 2;
const A: u32 = 3;
const X: u32 = 4;
const Y: u32 = 5;
const LB: u32 = 6;
const RB: u32 = 7;
const UP: u32 = 1 << 11;
const DOWN: u32 = 1 << 12;
const LEFT: u32 = 1 << 13;
const RIGHT: u32 = 1 << 14;

/// The actions bound to buttons (index in a player's controls), names, default buttons.
const ACTIONS: [(usize, &str, &[u32]); 6] = [
    (4, "Fire weapon", &[A, RT]),
    (5, "Strafe", &[X, LT]),
    (6, "Fire grenade", &[B]),
    (7, "Switch weapon", &[Y]),
    (8, "Sidestep left", &[LB]),
    (9, "Sidestep right", &[RB]),
];

// ---- settings ----------------------------------------------------------------------------

/// The steering's names (`PadSteering`).
const STEERING: [&str; 4] = ["Original", "Modern", "Twin stick", "Twin stick turning"];
const ORIGINAL: u32 = 0;
const MODERN: u32 = 1;
const TWIN: u32 = 2;
const TWIN_TURNING: u32 = 3;

/// The steering, u32::MAX before it was read.
static STEER: AtomicU32 = AtomicU32::new(u32::MAX);

fn steering() -> u32 {
    let s = STEER.load(Ordering::Relaxed);
    if s != u32::MAX {
        return s;
    }
    let s = advapi32::value("", "PadSteering")
        .and_then(|(_, d)| Some(u32::from_le_bytes(d.get(..4)?.try_into().ok()?)))
        .filter(|&s| s <= TWIN_TURNING)
        .unwrap_or(ORIGINAL);
    STEER.store(s, Ordering::Relaxed);
    s
}

fn set_steering(s: usize) {
    STEER.store(s as u32, Ordering::Relaxed);
    advapi32::set_value("", "PadSteering", 4, &(s as u32).to_le_bytes());
}

/// The buttons of each action (`ACTIONS`), read once.
static MAP: Mutex<Option<[u32; 6]>> = Mutex::new(None);

fn with_map<R>(f: impl FnOnce(&mut [u32; 6]) -> R) -> R {
    let mut m = MAP.lock().unwrap();
    let map = m.get_or_insert_with(|| match advapi32::value("", "PadMap") {
        Some((_, d)) if d.len() == 24 => {
            std::array::from_fn(|k| u32::from_le_bytes(d[4 * k..4 * k + 4].try_into().unwrap()))
        }
        _ => ACTIONS.map(|(_, _, bs)| bs.iter().fold(0, |m, b| m | 1 << b)),
    });
    f(map)
}

fn save(map: &[u32; 6]) {
    let data: Vec<u8> = map.iter().flat_map(|v| v.to_le_bytes()).collect();
    advapi32::set_value("", "PadMap", 3, &data);
}

fn text(k: usize) -> String {
    let mask = with_map(|m| m[k]);
    let names: Vec<&str> = (0..11)
        .filter(|b| mask >> b & 1 != 0)
        .map(|b| dinput::CONTROLS[b])
        .collect();
    if names.is_empty() {
        "-".into()
    } else {
        names.join(", ")
    }
}

/// A button pressed for action k: added to it and taken off the others; pressed again, it
/// comes off. The D-pad and Start are not bound (they steer and pause).
fn bind(k: usize, b: Bound) {
    let Bound::Pad(button @ 0..11) = b else {
        return;
    };
    with_map(|m| {
        let bit = 1 << button;
        if m[k] & bit != 0 {
            m[k] &= !bit;
        } else {
            m.iter_mut().for_each(|v| *v &= !bit);
            m[k] |= bit;
        }
        save(m);
    });
}

fn clear(k: usize) {
    with_map(|m| {
        m[k] = 0;
        save(m);
    });
}

/// The page Gamepad: the steering, then the buttons.
pub fn rows() -> Vec<Row> {
    let mut rows = vec![Row::choice(
        "Steering",
        "Original: tank controls   Modern: run where the left stick points   Twin stick: left stick moves, right stick aims   Twin stick turning: left stick moves, right stick turns",
        || (STEERING.map(String::from).to_vec(), steering() as usize),
        set_steering,
    )];
    for (k, &(_, name, _)) in ACTIONS.iter().enumerate() {
        rows.push(Row::bind(
            name,
            "A / Enter: bind a button   X / Delete: none   Sticks and D-pad: move and turn",
            move || text(k),
            move |b| bind(k, b),
            move || clear(k),
        ));
    }
    rows
}

// ---- the game asks for a control -----------------------------------------------------------

/// Whether the pad holds the player's control k (the table's order).
fn held(p: &Pad, k: u32) -> bool {
    let b = p.buttons();
    if let Some(a) = ACTIONS.iter().position(|a| a.0 == k as usize) {
        if with_map(|m| m[a]) & b != 0 {
            return true;
        }
    }
    // the sticks and the D-pad: only tank controls here (the modern ones in `prepare`)
    if steering() != ORIGINAL {
        return false;
    }
    let [lx, ly, rx, _] = p.stick;
    match k {
        0 => b & UP != 0 || ly < -STICK,
        1 => b & DOWN != 0 || ly > STICK,
        2 => b & LEFT != 0 || rx < -STICK,
        3 => b & RIGHT != 0 || rx > STICK,
        8 => lx < -STICK,
        9 => lx > STICK,
        _ => false,
    }
}

/// Whether a player's pad holds the control the game asks for.
fn pad_holds(code: u32) -> bool {
    let m = mem();
    (0..2u32).any(|player| {
        let Some(p) = player_pad(player) else {
            return false;
        };
        let table = CONTROLS[player as usize].at();
        (0..10).any(|k| m.rd32(table + 4 * k) == code && held(&p, k))
    })
}

pub fn key_down(c: &mut Cpu) {
    let code = arg(c, 0);
    let pad = pad_holds(code);
    if code < 0x100 {
        call_original(c, KEY_DOWN.at());
        if pad {
            c.r[EAX] = 1;
        }
    } else {
        // the mouse's buttons as the game reads them; the game's own joysticks only through
        // the players' pads
        let mouse = MOUSE_CODES.contains(&code)
            && mem().rd32(MOUSE_BUTTONS.at() + 4 * (code - 0x126)) != 0;
        c.r[EAX] = (pad || mouse) as u32;        c.r[ESP] += 4;
    }
}

// ---- modern steering ---------------------------------------------------------------------

/// Per player: the facing to move along while the update moves it (None: its own).
static MOVE_YAW: Mutex<[Option<u16>; 2]> = Mutex::new([None; 2]);

/// Per player at the last update: None the stick did not run it, else whether forward
/// (true) or backpedalling.
static AHEAD: Mutex<[Option<bool>; 2]> = Mutex::new([None; 2]);

/// In a player: the speed (float), forward up to 30, backpedalling down to -24, 2 a frame.
const SPEED: u32 = 0x40;
const FORWARD_MAX: f32 = 30.0;
const BACK_MAX: f32 = 24.0;
/// Around a right angle between the way and the facing: no change of forward and backpedal
/// before the way is this much beyond it (else they flicker).
const HYSTERESIS: u16 = 0x800;

/// A stick's direction as a facing (seen from the camera), None inside its dead zone.
fn stick_yaw(x: f32, y: f32) -> Option<u16> {
    if x.hypot(y) < STICK {
        return None;
    }
    let cam = mem().rd16(CAM_ANGLES.at() + 2);
    let a = x.atan2(-y) / std::f32::consts::TAU * 65536.0;
    Some(cam.wrapping_add(a as i32 as u16))
}

/// `from` turned towards `to` by at most `step`.
fn turn_towards(from: u16, to: u16, step: u16) -> u16 {
    let d = to.wrapping_sub(from) as i16;
    if d.unsigned_abs() <= step {
        to
    } else if d > 0 {
        from.wrapping_add(step)
    } else {
        from.wrapping_sub(step)
    }
}

/// Before the players' update: the modern steering into each player that has a pad.
fn prepare() {
    let steer = steering();
    let m = mem();
    let mut moves = MOVE_YAW.lock().unwrap();
    *moves = [None; 2];
    if steer == ORIGINAL || m.rd32(DEMO_MODE.at()) != 0 {
        return;
    }
    let ms = m.rd32(FRAME_MS.at()).clamp(1, 500);
    let step = (65536 * ms / FULL_TURN_MS).min(0x8000) as u16;
    let count = m.rd32(PLAYER_COUNT.at()).min(2);
    for player in 0..count {
        let Some(p) = player_pad(player) else {
            continue;
        };
        let base = PLAYERS.at() + player * PLAYER_SIZE;
        let b = p.buttons();
        let [lx, ly, rx, ry] = p.stick;
        // the D-pad as a stick
        let dx = (b & RIGHT != 0) as i32 as f32 - (b & LEFT != 0) as i32 as f32;
        let dy = (b & DOWN != 0) as i32 as f32 - (b & UP != 0) as i32 as f32;
        let go = stick_yaw(lx, ly).or_else(|| stick_yaw(dx, dy));
        let yaw_now = m.rd16(base + YAW);
        let aim = if steer == TWIN {
            stick_yaw(rx, ry)
        } else if steer == TWIN_TURNING {
            // turning as fast as the stick is pushed sideways
            let t = ((rx.abs() - TURN_DEAD) / (1.0 - TURN_DEAD)).max(0.0);
            let turn = (rx.signum() * t * 65536.0 * ms as f32 / STICK_TURN_MS) as i32;
            (turn != 0).then(|| yaw_now.wrapping_add(turn as u16))
        } else if steer == MODERN && b & with_map(|m| m[1]) == 0 {
            // modern: facing where it runs, unless strafe is held
            go
        } else {
            None
        };
        let keys = base + KEYS;
        let last = AHEAD.lock().unwrap()[player as usize];
        if go.is_none() {
            AHEAD.lock().unwrap()[player as usize] = None;
        }
        if go.is_none() && last.is_some() {
            // the stick let go: stop running
            m.wr8(keys + 2, 0);
            m.wr8(keys + 3, 0);
        }
        if go.is_none() && aim.is_none() {
            continue;
        }
        // no turning of the game's own (strafe would make the turns sidesteps)
        for k in [0, 1, 5] {
            m.wr8(keys + k, 0);
        }
        m.wr32(base + TURN, 0);
        if steer >= TWIN {
            // the sidesteps' buttons do nothing here: the left stick moves sideways
            m.wr8(keys + 8, 0);
            m.wr8(keys + 9, 0);
        }
        let mut yaw = yaw_now;
        if let Some(aim) = aim {
            yaw = turn_towards(yaw, aim, step);
            m.wr16(base + YAW, yaw);
        }
        if let Some(go) = go {
            // forward when the way lies ahead, else backpedal (the legs as they should be)
            let off = (go.wrapping_sub(yaw) as i16).unsigned_abs();
            let ahead = match last {
                Some(true) => off <= 0x4000 + HYSTERESIS,
                Some(false) => off < 0x4000 - HYSTERESIS,
                None => off <= 0x4000,
            };
            if last == Some(!ahead) {
                // the speed kept, its sign turned with the facing it moves along (the game
                // would brake through 0 first: the hero stopped)
                let v = -f32::from_bits(m.rd32(base + SPEED));
                m.wr32(base + SPEED, v.clamp(-BACK_MAX, FORWARD_MAX).to_bits());
            }
            AHEAD.lock().unwrap()[player as usize] = Some(ahead);
            m.wr8(keys + 2, ahead as u8);
            m.wr8(keys + 3, !ahead as u8);
            moves[player as usize] = Some(if ahead { go } else { go.wrapping_add(0x8000) });
        }
    }
}

pub fn update_players(c: &mut Cpu) {
    prepare();
    call_original(c, UPDATE_PLAYERS.at());
    *MOVE_YAW.lock().unwrap() = [None; 2];
}

/// A player moved by its update: along the way the stick points, its facing kept.
pub fn move_by(c: &mut Cpu) {
    let (place, angles) = (arg(c, 0), arg(c, 1));
    let player = place.wrapping_sub(PLAYERS.at()) / PLAYER_SIZE;
    let way = (player < 2 && place == PLAYERS.at() + player * PLAYER_SIZE && angles == place + YAW - 2)
        .then(|| MOVE_YAW.lock().unwrap()[player as usize])
        .flatten();
    let Some(way) = way else {
        call_original(c, MOVE_BY.at());
        return;
    };
    let m = mem();
    // backpedalling as fast as running
    let speed_at = c.r[ESP] + 12;
    let v = f32::from_bits(m.rd32(speed_at));
    if v < 0.0 {
        m.wr32(speed_at, (v * FORWARD_MAX / BACK_MAX).to_bits());
    }
    let yaw = m.rd16(angles + 2);
    m.wr16(angles + 2, way);
    call_original(c, MOVE_BY.at());
    m.wr16(angles + 2, yaw);
}

/// Pad 1 as keys outside a level (the menus know arrows, Enter and Escape); nothing in a level.
pub fn menu_keys() -> &'static [(u32, &'static str)] {
    if crate::frames::in_level() {
        &[]
    } else {
        &[(11, "Up"), (12, "Down"), (13, "Left"), (14, "Right"), (3, "Enter"), (2, "Escape")]
    }
}
