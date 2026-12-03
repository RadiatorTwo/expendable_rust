//! Widescreen HUD: the game draws its HUD (0x4193f0) for a 640 wide screen, which the renderer
//! puts in the middle of a wide picture. While the HUD is drawn, what lies near the left or
//! right side of the 640 columns (face, score, credits) is moved out to the picture's edges;
//! what lies in the middle third (time, weapons) stays.
//!
//! The HUD draws through two functions whose first argument is x in the 640 columns (a float):
//! 0x464280 text (x, y, string, ..., flags) and 0x464030 pictures (x, y, picture, colour, ...).

use std::sync::atomic::{AtomicBool, Ordering};
use recomp::rt::{Cpu, ESP, call_original};
use recomp::ver::Us;
use win32::platform::{d3d, mem};

/// Draws the HUD of a view.
const DRAW_HUD: Us = Us(0x4193f0);
/// Draws a text.
const DRAW_TEXT: Us = Us(0x464280);
/// Draws a picture.
const DRAW_PICTURE: Us = Us(0x464030);

/// The HUD is being drawn.
static IN_HUD: AtomicBool = AtomicBool::new(false);

pub fn draw_hud(c: &mut Cpu) {
    IN_HUD.store(true, Ordering::Relaxed);
    call_original(c, DRAW_HUD.at());
    IN_HUD.store(false, Ordering::Relaxed);
}

pub fn draw_text(c: &mut Cpu) {
    to_edge(c);
    call_original(c, DRAW_TEXT.at());
}

pub fn draw_picture(c: &mut Cpu) {
    to_edge(c);
    call_original(c, DRAW_PICTURE.at());
}

/// In the HUD of a wide picture: the first argument (x) moved to the picture's edge if it lies
/// in the left or right third of the 640 columns.
fn to_edge(c: &Cpu) {
    let k = d3d::wide();
    if !IN_HUD.load(Ordering::Relaxed) || k <= 1.0 {
        return;
    }
    let a = c.r[ESP] + 4;
    let x = f32::from_bits(mem().rd32(a));
    // the game's columns beside the 640 on each side
    let side = (320.0 * (k - 1.0)) as f32;
    let moved = if x < 640.0 / 3.0 {
        x - side
    } else if x > 640.0 * 2.0 / 3.0 {
        x + side
    } else {
        return;
    };
    mem().wr32(a, moved.to_bits());
}
