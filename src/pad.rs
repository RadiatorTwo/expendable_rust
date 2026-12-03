//! Gamepads. The game asks `key_down` (0x40ad00) whether a control code is held: below 0x100 a
//! DirectInput key, 0x100... the first DirectInput joystick, 0x138... the second. Each player's
//! ten controls (forward, backpedal, turn left, turn right, fire weapon, strafe, fire grenade,
//! switch weapon, sidestep left, sidestep right) are codes in a table (player 1 at 0x49d768,
//! player 2 at 0x49d790, ten dwords each, `config.txt` Player_n_...). By default player 1 has
//! keys and player 2 the first joystick.
//!
//! Here pad 1 plays player 1 and pad 2 player 2, each with a fixed layout, whatever the
//! table holds; keys still work. The game's own joystick reads give nothing (else one pad
//! would play both players). Outside a level pad 1 drives the menus as keys (`menu_keys`).

use recomp::rt::{Cpu, EAX, ESP, call_original};
use recomp::ver::Us;
use win32::platform::dinput::{Pad, player_pad};
use win32::platform::{arg, mem};

/// Whether a control code is held (cdecl, the code; 0 or 1).
const KEY_DOWN: Us = Us(0x40ad00);
/// The players' control codes, ten dwords each.
const CONTROLS: [Us; 2] = [Us(0x49d768), Us(0x49d790)];

/// How far a stick goes before it counts as the D-pad.
const STICK: f32 = 0.4;

/// Our pad buttons (`dinput::CONTROLS`).
const RT: u32 = 1 << 0;
const LT: u32 = 1 << 1;
const B: u32 = 1 << 2;
const A: u32 = 1 << 3;
const X: u32 = 1 << 4;
const Y: u32 = 1 << 5;
const LB: u32 = 1 << 6;
const RB: u32 = 1 << 7;
const UP: u32 = 1 << 11;
const DOWN: u32 = 1 << 12;
const LEFT: u32 = 1 << 13;
const RIGHT: u32 = 1 << 14;

/// Whether the pad holds the player's control k (the table's order).
fn held(p: &Pad, k: u32) -> bool {
    let b = p.buttons();
    let [lx, ly, rx, _] = p.stick;
    match k {
        0 => b & UP != 0 || ly < -STICK,
        1 => b & DOWN != 0 || ly > STICK,
        2 => b & LEFT != 0 || lx < -STICK,
        3 => b & RIGHT != 0 || lx > STICK,
        4 => b & (A | RT) != 0,
        5 => b & (X | LT) != 0,
        6 => b & B != 0,
        7 => b & Y != 0,
        8 => b & LB != 0 || rx < -STICK,
        9 => b & RB != 0 || rx > STICK,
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
        // the game's own joysticks: only through the players' pads
        c.r[EAX] = pad as u32;
        c.r[ESP] += 4;
    }
}

/// Pad 1 as keys outside a level (the menus know arrows, Enter and Escape); nothing in a level.
pub fn menu_keys() -> &'static [(u32, &'static str)] {
    if crate::frames::in_level() {
        &[]
    } else {
        &[(11, "Up"), (12, "Down"), (13, "Left"), (14, "Right"), (3, "Enter"), (2, "Escape")]
    }
}
