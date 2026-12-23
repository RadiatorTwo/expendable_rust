//! Widescreen (Hor+), the game's side: the renderer (`d3d.rs`) draws the 3D wider than the
//! game's 640 columns in a wide window, at the same scale (the projection 0x1febc5c,
//! centre 0x20abc6c / 0x20abc58, is left alone). What the game leaves out because it would be
//! beside the screen is made wider here.
//!
//! - `collect_visible` (0x4322b0) takes the bodies within 10400 units of the camera in x and z
//!   (the double at 0x489ae8): wider by the picture's ratio while it runs. The same constant
//!   is read elsewhere (0x4324d5, 0x432b74), so only for this call.
//! - The ground (0x40f990 makes the grid, 0x416680 draws its quads) leaves out a quad whose
//!   four corners are all left of column 0 or all right of 640: those tests are taken out
//!   (`code_patches`, the water surface's too), the rows' tests stay. Which cells the grid has: 0x40f460 turns a box
//!   in front of the camera (8 corners written to 0x533f90, x +-1800 near, +-7077 far) into
//!   rows of cells; its corners are wider in x by the picture's ratio (a hook on 0x4013d0,
//!   which it calls right after writing them). The grid is cut to the room its vertices
//!   have (64 by 64, `ground_cells`), keeping
//!   every cell of the original's grid (cutting the far rows cut off the fog).
//! - `draw_model` leaves out a model whose sphere is beside x -250..890 on the screen or
//!   farther than 12000 from the camera in x or z (0x44450c, bounds at 0x216d28c..):
//!   wider while a view is drawn (`model_bounds`).
//! - Every polygon handed to the renderer (0x459a20, also the clipping in 0x457f10,
//!   0x458710, 0x458db0) is left out when all its corners are left of the screen's left edge
//!   (0x548878) or right of its right edge (0x118778c), set once with the display mode
//!   (0x45e2b0): wider while a view is drawn (`screen_edges`). This one cut what lay beside
//!   the 4:3 picture: the walls, signs and everything else ended there.

use std::sync::atomic::{AtomicBool, Ordering};
use recomp::rt::{Cpu, ESP, call_original};
use recomp::ver::Us;
use win32::platform::{d3d, mem};

const COLLECT_VISIBLE: Us = Us(0x4322b0);
/// 10400.0: half the side of the square around the camera whose bodies are drawn
const VISIBLE_HALF: Us = Us(0x489ae8);

fn wr_f64(a: u32, v: f64) {
    let b = v.to_bits();
    mem().wr32(a, b as u32);
    mem().wr32(a + 4, (b >> 32) as u32);
}

fn rd_f64(a: u32) -> f64 {
    f64::from_bits(mem().rd32(a) as u64 | (mem().rd32(a + 4) as u64) << 32)
}

const VIEW_BOX_CALL: Us = Us(0x4013d0);
/// the return address of its call in 0x40f460, after the box's corners are written
const VIEW_BOX_RET: Us = Us(0x40f574);
/// the box's 8 corners (x, y, z floats)
const VIEW_BOX: Us = Us(0x533f90);

/// The box wider still: at its ratio alone, walls near the top corners were missing.
const BOX_MARGIN: f64 = 1.3;

/// A hook on 0x4013d0: called from 0x40f460, the ground's box wider in x first.
pub fn view_box(c: &mut Cpu) {
    let k = d3d::wide();
    let m = mem();
    if k > 1.0 && !NARROW.load(Ordering::Relaxed) && m.rd32(c.r[ESP]) == VIEW_BOX_RET.at() {
        for i in 0..8 {
            let a = VIEW_BOX.at() + 12 * i;
            m.wr32(a, (f32::from_bits(m.rd32(a)) * (k * BOX_MARGIN) as f32).to_bits());
        }
    }
    call_original(c, VIEW_BOX_CALL.at());
}

/// The ground's quads beside the 4:3 picture are drawn (0x416680): its jumps past a quad
/// left (`jl` at 0x41688f) or right (`je` at 0x4168d3) of the screen made no-ops, and the
/// same for the water surface's quads (`jl` at 0x416a30, `je` at 0x416a71).
pub fn code_patches() -> Vec<(u32, &'static [u8], &'static [u8])> {
    const NOP6: &[u8] = &[0x66, 0x0f, 0x1f, 0x44, 0x00, 0x00];
    // the water's jumps go to the end of the function, which lies elsewhere in GOG 1999-07
    let (water_left, water_right): (&[u8], &[u8]) = if recomp::ver::name() == crate::GOG_1999_07 {
        (&[0x0f, 0x8c, 0x34, 0x06, 0x00, 0x00], &[0x0f, 0x84, 0xf3, 0x05, 0x00, 0x00])
    } else {
        (&[0x0f, 0x8c, 0x71, 0x0f, 0x00, 0x00], &[0x0f, 0x84, 0x30, 0x0f, 0x00, 0x00])
    };
    vec![
        (Us(0x41688f).at(), &[0x0f, 0x8c, 0x4c, 0x01, 0x00, 0x00], NOP6),
        (Us(0x4168d3).at(), &[0x0f, 0x84, 0x08, 0x01, 0x00, 0x00], NOP6),
        (Us(0x416a30).at(), water_left, NOP6),
        (Us(0x416a71).at(), water_right, NOP6),
    ]
}

/// The bodies (`draw_bodies`): table, entries, the number in use; a body's place x at +0, z
/// at +8, in use when +0x34 is not 0. The camera's x and z.
const BODIES: Us = Us(0x1b8ce40);
const BODY_SIZE: u32 = 0xb0;
const BODIES_USED: Us = Us(0x1bc3be8);
const CAMERA_X: Us = Us(0x20abc60);
const CAMERA_Z: Us = Us(0x20abc68);
/// The visible list (0x1bc2320) has room for 296 bodies (0x1bc27c0 follows it); the list of
/// 0x1c0c6e4 bodies feeds tables of about 320 (0x1c0c1a0): three times the square overran them.
const VISIBLE_ROOM: usize = 280;
/// The square wider than the picture's ratio alone.
const VISIBLE_MARGIN: f64 = 2.0;

/// `draw_model`'s test of a model's sphere (0x44450c): left out when it lies beside x -250
/// or 890 on the screen (floats), or farther than 12000 from the camera in x or z (doubles).
const MODEL_LEFT: Us = Us(0x216d290);
const MODEL_RIGHT: Us = Us(0x216d28c);
const MODEL_FAR_X: Us = Us(0x216d2b0);
const MODEL_FAR_Z: Us = Us(0x216d2a0);

/// The models' bounds for a picture `k` times as wide as 4:3 (1 or less: the original's).
fn model_bounds(k: f64) {
    let m = mem();
    let k = k.max(1.0);
    let beside = 320.0 * (k - 1.0);
    let far = if k > 1.0 { 12000.0 * k * VISIBLE_MARGIN } else { 12000.0 };
    m.wr32(MODEL_LEFT.at(), ((-250.0 - beside) as f32).to_bits());
    m.wr32(MODEL_RIGHT.at(), ((890.0 + beside) as f32).to_bits());
    wr_f64(MODEL_FAR_X.at(), far);
    wr_f64(MODEL_FAR_Z.at(), far);
}

/// The bodies `collect_visible` would list with the square at `half`: (in the square, in the
/// square or flagged 0x40 at +0x10).
fn bodies_within(half: f64) -> (usize, usize) {
    let m = mem();
    let f = |a: u32| f32::from_bits(m.rd32(a)) as f64;
    let (cx, cz) = (f(CAMERA_X.at()), f(CAMERA_Z.at()));
    let n = m.rd32(BODIES_USED.at()).min(1024);
    let (mut near, mut all) = (0, 0);
    for b in (0..n).map(|i| BODIES.at() + i * BODY_SIZE) {
        if m.rd32(b + 0x34) == 0 {
            continue;
        }
        let inside = (f(b) - cx).abs() < half && (f(b + 8) - cz).abs() < half;
        near += inside as usize;
        all += (inside || m.rd32(b + 0x10) & 0x40 != 0) as usize;
    }
    (near, all)
}

/// A hook on `collect_visible`: the square wider by the picture's ratio (and a margin), as
/// far as its lists have room. Only in pictures in between: the loop's own picture is not
/// shown in a level, and its lists are read by the logic afterwards (0x435250 from
/// 0x43ffb4), which must not change with the window.
pub fn collect_visible(c: &mut Cpu) {
    let k = d3d::wide();
    // at the view's start, before its models are drawn
    model_bounds(k);
    if k <= 1.0 || !crate::frames::in_between() {
        return call_original(c, COLLECT_VISIBLE.at());
    }
    let a = VISIBLE_HALF.at();
    let old = rd_f64(a);
    let mut half = old * k * VISIBLE_MARGIN;
    while half > old && {
        let (near, all) = bodies_within(half);
        near > VISIBLE_ROOM || all > VISIBLE_ROOM
    } {
        half = (half * 0.9).max(old);
    }
    wr_f64(a, half);
    call_original(c, COLLECT_VISIBLE.at());
    wr_f64(a, old);
}

const GROUND_CELLS: Us = Us(0x40f460);
/// the grid's rows (first, last) and its first column; per row its first and last column
const ROW_FIRST: Us = Us(0x1d28380);
const ROW_LAST: Us = Us(0x1d28384);
const COL_FIRST: Us = Us(0x1d28388);
const ROW_COL_FIRST: Us = Us(0x1d28b94);
const ROW_COL_LAST: Us = Us(0x1d28f98);
/// The grid's vertices (0x1d469a0, 0x68 bytes each) are kept by column and row from the
/// grid's first (index column * 64 + row, 0x414ca0): 64 by 64 (0x1dae9a0 follows them).
const ROOM: i32 = 64;

/// `view_box` leaves the box as it is (the original's grid is asked for first).
static NARROW: AtomicBool = AtomicBool::new(false);

/// A hook on 0x40f460 (the ground's cells): when wide, the wider grid cut to what the grid's
/// vertices have room for, keeping every row and column the original's grid has.
pub fn ground_cells(c: &mut Cpu) {
    if d3d::wide() <= 1.0 {
        return call_original(c, GROUND_CELLS.at());
    }
    let m = mem();
    let rd = |a: u32| m.rd32(a) as i32;
    // the original's grid first; its `ret` takes the return address, which stays on the
    // stack for the second call
    let sp = c.r[ESP];
    NARROW.store(true, Ordering::Relaxed);
    call_original(c, GROUND_CELLS.at());
    NARROW.store(false, Ordering::Relaxed);
    c.r[ESP] = sp;
    let rows = (rd(ROW_FIRST.at()), rd(ROW_LAST.at()));
    let cols = (rows.0..=rows.1).fold((i32::MAX, i32::MIN), |(a, b), r| {
        let (f, l) = (rd(ROW_COL_FIRST.at() + 4 * r as u32), rd(ROW_COL_LAST.at() + 4 * r as u32));
        if f > l { (a, b) } else { (a.min(f), b.max(l)) }
    });
    call_original(c, GROUND_CELLS.at());
    let (r0, r1) = within(rows, (rd(ROW_FIRST.at()), rd(ROW_LAST.at())));
    m.wr32(ROW_FIRST.at(), r0 as u32);
    m.wr32(ROW_LAST.at(), r1 as u32);
    let mut wide = (i32::MAX, i32::MIN);
    for r in r0..=r1 {
        let (f, l) = (rd(ROW_COL_FIRST.at() + 4 * r as u32), rd(ROW_COL_LAST.at() + 4 * r as u32));
        if f <= l {
            wide = (wide.0.min(f), wide.1.max(l));
        }
    }
    if wide.0 > wide.1 {
        return;
    }
    let (c0, c1) = within(if cols.0 <= cols.1 { cols } else { wide }, wide);
    m.wr32(COL_FIRST.at(), c0 as u32);
    for r in r0..=r1 {
        let (fa, la) = (ROW_COL_FIRST.at() + 4 * r as u32, ROW_COL_LAST.at() + 4 * r as u32);
        let (f, l) = (rd(fa).max(c0), rd(la).min(c1));
        // a row with nothing left: first past last
        let (f, l) = if f > l { (c0 + 1, c0) } else { (f, l) };
        m.wr32(fa, f as u32);
        m.wr32(la, l as u32);
    }
}

/// `wide` cut to `ROOM`, keeping `keep` (within it) and adding to both sides in turn.
fn within(keep: (i32, i32), wide: (i32, i32)) -> (i32, i32) {
    if wide.1 - wide.0 + 1 <= ROOM {
        return wide;
    }
    let (mut a, mut b) = (keep.0.max(wide.0), keep.1.min(wide.1));
    if b - a + 1 > ROOM {
        return (a, a + ROOM - 1);
    }
    while b - a + 1 < ROOM {
        if a > wide.0 {
            a -= 1;
        }
        if b - a + 1 < ROOM && b < wide.1 {
            b += 1;
        }
    }
    (a, b)
}

/// The renderer's screen edges in x (floats), set with the display mode (0x45e2b0).
const SCREEN_LEFT: Us = Us(0x548878);
const SCREEN_RIGHT: Us = Us(0x118778c);
/// The same in y.
const SCREEN_TOP: Us = Us(0x548b14);
const SCREEN_BOTTOM: Us = Us(0x1187d94);

/// `draw` (a view) with the renderer's screen edges wider by the picture's ratio, put back
/// after it (the 2D and the menus keep the game's).
///
/// `frames::edge_margin`: all four edges further out by that, for a picture that is drawn
/// again from a camera a little elsewhere (what lies just outside is then seen).
pub fn screen_edges(draw: impl FnOnce()) {
    let k = d3d::wide();
    let margin = crate::frames::edge_margin();
    if k <= 1.0 && margin == 0.0 {
        return draw();
    }
    let m = mem();
    let edges = [SCREEN_LEFT, SCREEN_RIGHT, SCREEN_TOP, SCREEN_BOTTOM].map(|a| a.at());
    let old = edges.map(|a| m.rd32(a));
    let [left, right, top, bottom] = old.map(f32::from_bits);
    let beside = (right - left) * (k.max(1.0) as f32 - 1.0) / 2.0;
    let new = [left - beside - margin, right + beside + margin, top - margin, bottom + margin];
    for (a, v) in edges.iter().zip(new) {
        m.wr32(*a, v.to_bits());
    }
    draw();
    for (a, v) in edges.iter().zip(old) {
        m.wr32(*a, v);
    }
}
