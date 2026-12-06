//! The videos (Smacker, 320 wide) without black lines. The player (0x465dc0) writes each
//! frame into the locked back buffer twice as wide and, when twice its height fits on the
//! screen, only into every other row (a row step of twice the pitch): every second row
//! stayed black. Before the frame is unlocked (0x40a680, called at 0x4664dd) the rows
//! between are filled, each the mean of the rows above and below it.

use recomp::rt::{Cpu, EBP, ESP, call_original};
use recomp::ver::Us;
use win32::platform::mem;

const PLAY: Us = Us(0x465dc0);
/// the keys held, a byte for each virtual key (its code while down: WM_KEYDOWN sets it,
/// WM_KEYUP clears it), and the last key that went down (word)
const KEYS: Us = Us(0x1299940);
const LAST_KEY: Us = Us(0x1299884);
const UNLOCK: Us = Us(0x40a680);
/// the return address of the player's call of `UNLOCK`
const UNLOCK_RET: Us = Us(0x4664e2);
/// the first byte of the frame in the locked surface (moved there by the player)
const FRAME_AT: Us = Us(0x1b33644);
/// the locked surface's pitch in bytes
const PITCH: Us = Us(0x12998dc);
/// the frame's rows in the video
const ROWS: Us = Us(0x11b05ac);
/// the screen's bits per pixel (16 or 32)
const BPP: Us = Us(0x49d750);

/// A video played: the key that ended it counts as used. Before, it was still down for the
/// menu after it: Escape (a pad's Start) that ended the intro opened "I want to quit" at once,
/// and the next press (Enter, A) ended the game.
pub fn play(c: &mut Cpu) {
    call_original(c, PLAY.at());
    let m = mem();
    m.slice(KEYS.at(), 256).fill(0);
    m.wr16(LAST_KEY.at(), 0);
}

pub fn unlock(c: &mut Cpu) {
    let m = mem();
    if m.rd32(c.r[ESP]) == UNLOCK_RET.at() {
        // the player's frame: [ebp+8] its row step, [ebp+10h] not 0 when twice as wide
        let ebp = c.r[EBP];
        let pitch = m.rd32(PITCH.at());
        let rows = m.rd32(ROWS.at());
        if pitch != 0 && rows > 1 && m.rd32(ebp + 8) == 2 * pitch {
            let bytes = match m.rd32(BPP.at()) {
                16 => 2,
                32 => 4,
                _ => 0,
            };
            let wide = if m.rd32(ebp + 0x10) != 0 { 2 } else { 1 };
            fill_rows(m.rd32(FRAME_AT.at()), pitch, rows, 320 * bytes * wide, bytes);
        }
    }
    call_original(c, UNLOCK.at());
}

/// Between the `rows` rows `width` bytes wide that start at `at`, `2 * pitch` apart, each
/// row between becomes the mean of its neighbours; the last one a copy of the row above.
fn fill_rows(at: u32, pitch: u32, rows: u32, width: u32, bytes: u32) {
    if bytes == 0 {
        return;
    }
    // two pixels at a time in a dword: the mean without carries between their channels
    // (16 bits are RGB555, the format our DirectDraw gives)
    let half = if bytes == 2 { 0x7bde_7bde } else { 0xfefe_fefe };
    let m = mem();
    for r in 0..rows {
        let above = at + 2 * r * pitch;
        let row = above + pitch;
        for x in (0..width).step_by(4) {
            let a = m.rd32(above + x);
            let v = if r + 1 < rows {
                let b = m.rd32(above + 2 * pitch + x);
                // rounded down and up in turn (rounded down alone the rows were darker)
                if (x / 4 + r) & 1 == 0 {
                    (a & b) + (((a ^ b) & half) >> 1)
                } else {
                    (a | b) - (((a ^ b) & half) >> 1)
                }
            } else {
                a
            };
            m.wr32(row + x, v);
        }
    }
}
