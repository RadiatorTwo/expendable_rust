//! The plain ground quad (handler 0 of ground_quads, 0x410070) built in Rust: its four corners
//! made into the TL vertices add_poly (0x459a20) would put into its 4-corner record, as two
//! triangles of a list drawn behind one marker per bin and flush (`mesh::register_tl`). Every
//! case the hook does not know (the setting off, another game version, another renderer, the
//! stipple mode, a corner at or behind the eye, an x87 control word other than 53 bits to
//! nearest) runs the game's own handler. `--check-ground` runs the original and compares.

use super::hook::{self, ALL_ADDITIVE, ALT_RENDERER, BIN_COUNTS, RECORD_COUNT, RECORDS};
use recomp::rt::{Cpu, ESP, call_original};
use recomp::ver::Us;
use std::cell::{Cell, RefCell};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Instant;
use win32::platform::mem;
use win32::platform::mesh::{self, Tl};

const PLAIN_QUAD: Us = Us(0x410070);
/// The four corners' ground records (pointers): (c, r+1), (c+1, r+1), (c+1, r), (c, r).
const CORNERS: Us = Us(0x1d46950);
/// The cell's tile byte (page = tile >> 4).
const TILE: Us = Us(0x1dbeed0);
/// The screen edges add_poly culls against (floats, set by set_display, widened by wide.rs).
const LEFT: Us = Us(0x548878);
const RIGHT: Us = Us(0x118778c);
const TOP: Us = Us(0x548b14);
const BOTTOM: Us = Us(0x1187d94);
/// The view (2: no x offset) and the x offset added to sx otherwise.
pub(super) const VIEW: Us = Us(0x548874);
pub(super) const VIEW_X: Us = Us(0x7c30d4);
/// rhw = 1 / (sz + this); the value `build` uses (0.018).
const RHW_BIAS: Us = Us(0x4b1d2c);
const RHW_BIAS_BITS: u32 = 0x3c93_74bc;
/// The handler's flags: fog alpha only, diffuse alpha 0xff, screen-edge cull.
const FLAGS: u32 = 0x40a1;
/// add_poly's z for a corner not nearer than 1.0 (0.999).
const FAR_Z: u32 = 0x3f7f_be77;

/// A corner as the ground record gives it: screen x, y, z, colour and fog.
#[derive(Clone, Copy, Debug)]
pub struct Corner {
    pub sx: f32,
    pub sy: f32,
    pub sz: f32,
    pub diffuse: u32,
    pub specular: u32,
}

/// The screen edges a quad is culled against.
#[derive(Clone, Copy, Debug)]
pub struct Edges {
    pub left: f32,
    pub right: f32,
    pub top: f32,
    pub bottom: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Quad {
    /// add_poly drops it (all corners beyond one edge).
    Culled,
    /// A corner's z at or behind the eye (as an i32, <= 0): add_quad's split path, the game's.
    Near,
    /// Triangles (0, 1, 2) and (0, 2, 3) of the record's four corners.
    Tris([Tl; 6]),
}

/// The quad as add_quad and add_poly make it for flags 0x40a1: `tile` gives the uv cell,
/// `flips` (bits 0..2) mirror u, mirror v and turn it, `view_x` the x offset (None for view 2).
pub fn build(c: [Corner; 4], tile: u8, flips: u8, e: &Edges, view_x: Option<f32>) -> Quad {
    if c.iter().any(|k| k.sz.to_bits() as i32 <= 0) {
        return Quad::Near;
    }
    // x87 fcomp: a NaN is beyond the left and top edges, not the right and bottom ones
    if c.iter().all(|k| !(k.sx >= e.left))
        || c.iter().all(|k| k.sx > e.right)
        || c.iter().all(|k| !(k.sy >= e.top))
        || c.iter().all(|k| k.sy > e.bottom)
    {
        return Quad::Culled;
    }
    let cell = |n: u8| f32::from(n & 3) * 0.25;
    let (u0, v0) = (cell(tile), cell(tile >> 2));
    let (lo, hi) = (|b: f32| b - -0.001_953_125, |b: f32| b - -0.248_046_875);
    let mut u = [lo(u0), hi(u0), hi(u0), lo(u0)];
    let mut v = [lo(v0), lo(v0), hi(v0), hi(v0)];
    if flips & 1 != 0 {
        u = [hi(u0), lo(u0), lo(u0), hi(u0)];
    }
    if flips & 2 != 0 {
        v = [hi(v0), hi(v0), lo(v0), lo(v0)];
    }
    if flips & 4 != 0 {
        u.rotate_left(1);
        v.rotate_left(1);
    }
    let bias = f64::from(f32::from_bits(RHW_BIAS_BITS));
    let corner = |i: usize| -> Tl {
        let k = c[i];
        let sx = match view_x {
            Some(off) if i == 0 => (f64::from(k.sx) + f64::from(off)) as f32,
            Some(off) => (f64::from(off) + f64::from(k.sx)) as f32,
            None => k.sx,
        };
        let sz = if k.sz < 1.0 { k.sz.to_bits() } else { FAR_Z };
        let rhw = (1.0 / (bias + f64::from(f32::from_bits(sz)))) as f32;
        [
            sx.to_bits(),
            k.sy.to_bits(),
            sz,
            rhw.to_bits(),
            k.diffuse | 0xff00_0000,
            k.specular & 0xff00_0000,
            u[i].to_bits(),
            v[i].to_bits(),
        ]
    };
    let q = [0, 1, 2, 3].map(corner);
    Quad::Tris([q[0], q[1], q[2], q[0], q[2], q[3]])
}

/// Why a quad went to the game's own code.
#[derive(Clone, Copy)]
enum Why {
    Off,
    Version,
    Renderer,
    Stipple,
    X87,
    Bias,
    Near,
}

const WHY_NAMES: [&str; 7] = ["off", "version", "renderer", "stipple", "x87", "bias", "near"];
const DRAWN: usize = 7;
const CULLED: usize = 8;
static COUNTS: [AtomicU32; 9] = [const { AtomicU32::new(0) }; 9];

thread_local! {
    /// By bin: the TL list quads are added to and the (flush, picture) it belongs to.
    static LISTS: RefCell<[Option<(u32, u32, u32)>; 32]> = const { RefCell::new([None; 32]) };
}

/// The hook on 0x410070 (no arguments, cdecl).
pub fn plain_quad(c: &mut Cpu) {
    static CHECK: OnceLock<bool> = OnceLock::new();
    let counted = match read(c) {
        Err(why) => {
            call_original(c, PLAIN_QUAD.at());
            why as usize
        }
        Ok((q, _)) if *CHECK.get_or_init(|| recomp::config::arg_on("CHECK_GROUND")) => check(c, q),
        Ok((Quad::Tris(t), page)) => {
            let saved = c.r;
            draw(c, &t, page);
            // eax, ecx, edx: what `insert` left (ground_quads reloads what it needs)
            for r in [3, 5, 6, 7] {
                c.r[r] = saved[r];
            }
            c.r[ESP] = saved[ESP] + 4;
            DRAWN
        }
        Ok(_) => {
            c.r[ESP] += 4;
            CULLED
        }
    };
    COUNTS[counted].fetch_add(1, Ordering::Relaxed);
    hook::report();
}

/// The quad from the game's data, or why the game's code must make it (nothing written).
fn read(c: &Cpu) -> Result<(Quad, u8), Why> {
    if !hook::on() {
        return Err(Why::Off);
    }
    if !hook::formats_hold() {
        return Err(Why::Version);
    }
    let m = mem();
    if m.rd32(ALT_RENDERER.at()) != 0 {
        return Err(Why::Renderer);
    }
    if m.rd32(ALL_ADDITIVE.at()) != 0 {
        return Err(Why::Stipple);
    }
    // 53 bits, to nearest: the f64 arithmetic of `build` is then the x87's
    if c.fcw & 0xf00 != 0x200 {
        return Err(Why::X87);
    }
    if m.rd32(RHW_BIAS.at()) != RHW_BIAS_BITS {
        return Err(Why::Bias);
    }
    let f = |a: u32| f32::from_bits(m.rd32(a));
    let record = |i: u32| m.rd32(CORNERS.at() + 4 * i);
    let corners = [0, 1, 2, 3].map(|i| {
        let r = record(i);
        Corner { sx: f(r + 0x18), sy: f(r + 0x1c), sz: f(r + 0x20), diffuse: m.rd32(r + 0x30), specular: m.rd32(r + 0x44) }
    });
    let edges = Edges { left: f(LEFT.at()), right: f(RIGHT.at()), top: f(TOP.at()), bottom: f(BOTTOM.at()) };
    let view_x = (m.rd32(VIEW.at()) != 2).then(|| f(VIEW_X.at()));
    let tile = m.rd8(TILE.at());
    let flips = m.rd8(record(3) + 0x63) & 7;
    match build(corners, tile, flips, &edges, view_x) {
        Quad::Near => Err(Why::Near),
        q => Ok((q, (tile >> 4) & 0x1f)),
    }
}

/// The triangles into this bin's list for the current flush and picture; a new list and its
/// marker when there is none yet.
fn draw(c: &mut Cpu, t: &[Tl; 6], page: u8) {
    let bin = hook::bin_of(FLAGS, page) as usize;
    let now = || (mesh::flush_count(), mesh::picture_count());
    let (flush, picture) = now();
    let known = LISTS.with_borrow(|l| l[bin].filter(|&(f, p, _)| (f, p) == (flush, picture)).map(|e| e.2));
    let id = known.unwrap_or_else(|| {
        let id = mesh::register_tl();
        hook::insert(c, id, FLAGS, page);
        // after `insert`, which may have flushed first
        let (flush, picture) = now();
        LISTS.with_borrow_mut(|l| l[bin] = Some((flush, picture, id)));
        id
    });
    mesh::append_tl(id, t);
}

/// `--sample`: the counts since the last line.
pub(super) fn sample_line() -> String {
    let n = COUNTS.each_ref().map(|a| a.swap(0, Ordering::Relaxed));
    let fell: Vec<String> =
        WHY_NAMES.iter().zip(n).filter(|(_, k)| *k > 0).map(|(w, k)| format!("{w} {k}")).collect();
    format!(
        "gpu ground: drawn {}, culled {}, fallback: {}",
        n[DRAWN],
        n[CULLED],
        if fell.is_empty() { "none".into() } else { fell.join(", ") }
    )
}

/// `--check-ground` totals: matches, mismatches, culled by both, flushed in between (not compared).
static CHECKED: [AtomicU32; 4] = [const { AtomicU32::new(0) }; 4];

thread_local! {
    static CHECK_SAID: Cell<Option<Instant>> = const { Cell::new(None) };
}

/// Runs the original and compares the record it added with `q` (the original's picture stays).
fn check(c: &mut Cpu, q: Quad) -> usize {
    let m = mem();
    let before = m.rd32(RECORD_COUNT.at());
    let page = (m.rd8(TILE.at()) >> 4) & 0x1f;
    let bin = hook::bin_of(FLAGS, page);
    let bin_count = || m.rd16(BIN_COUNTS.at() + 2 * bin);
    let in_bin = bin_count();
    call_original(c, PLAIN_QUAD.at());
    let after = m.rd32(RECORD_COUNT.at());
    let (k, counted, why) = match q {
        Quad::Culled if after == before => (2, CULLED, ""),
        Quad::Culled => (1, CULLED, "the original added a record"),
        // the original dropped what Rust draws (a flush in between leaves 0 or 1, from far more)
        Quad::Tris(_) if after == before => (1, DRAWN, "the original added no record"),
        Quad::Tris(_) if after != before + 1 => (3, DRAWN, ""),
        Quad::Tris(t) => {
            let rec = RECORDS.at() + 0x8c * before;
            let ours = [t[0], t[1], t[2], t[5]];
            let theirs: [Tl; 4] = std::array::from_fn(|i| std::array::from_fn(|w| m.rd32(rec + 0x20 * i as u32 + 4 * w as u32)));
            let head_ok = m.rd32(rec + 0x80) == FLAGS
                && m.rd16(rec + 0x84) == 4
                && m.rd16(rec + 0x86) == u16::from(page)
                && bin_count() == in_bin + 1;
            if ours == theirs && head_ok {
                (0, DRAWN, "")
            } else {
                static SHOWN: AtomicU32 = AtomicU32::new(0);
                if SHOWN.fetch_add(1, Ordering::Relaxed) < 5 {
                    eprintln!("check ground: mismatch (head ok {head_ok}, page {page})");
                    for (o, t) in ours.iter().zip(&theirs) {
                        eprintln!("  rust {:08x?}\n  game {:08x?}", o, t);
                    }
                }
                (1, DRAWN, "")
            }
        }
        Quad::Near => unreachable!("Near falls back before"),
    };
    if !why.is_empty() && CHECKED[1].load(Ordering::Relaxed) < 5 {
        eprintln!("check ground: mismatch: {why}");
    }
    CHECKED[k].fetch_add(1, Ordering::Relaxed);
    let due = CHECK_SAID.with(|s| {
        let due = s.get().is_none_or(|t| t.elapsed().as_secs() >= 2);
        if due {
            s.set(Some(Instant::now()));
        }
        due
    });
    if due {
        let n = CHECKED.each_ref().map(|a| a.load(Ordering::Relaxed));
        eprintln!("check ground: matches {}, mismatches {}, culled agree {}, flushed between {}", n[0], n[1], n[2], n[3]);
    }
    counted
}

#[cfg(test)]
mod tests {
    use super::*;

    const EDGES: Edges = Edges { left: 0.0, right: 640.0, top: 0.0, bottom: 480.0 };

    fn corners(xy: [(f32, f32); 4]) -> [Corner; 4] {
        xy.map(|(sx, sy)| Corner { sx, sy, sz: 0.5, diffuse: 0x0012_3456, specular: 0x7f65_4321 })
    }

    const SQUARE: [(f32, f32); 4] = [(10.0, 20.0), (30.0, 20.0), (30.0, 40.0), (10.0, 40.0)];

    /// The record's four corners from the six vertices, checking the fan split.
    fn four(q: Quad) -> [Tl; 4] {
        let Quad::Tris(t) = q else { panic!("not drawn: {q:?}") };
        assert_eq!((t[3], t[4]), (t[0], t[2]));
        [t[0], t[1], t[2], t[5]]
    }

    fn uv(q: Quad) -> [(f32, f32); 4] {
        four(q).map(|w| (f32::from_bits(w[6]), f32::from_bits(w[7])))
    }

    #[test]
    fn uv_of_tile_and_flips() {
        let (lo, hi) = (0.25 + 1.0 / 512.0, 0.25 + 127.0 / 512.0);
        let at = |flips| uv(build(corners(SQUARE), 0x25, flips, &EDGES, None));
        assert_eq!(at(0), [(lo, lo), (hi, lo), (hi, hi), (lo, hi)]);
        assert_eq!(at(1), [(hi, lo), (lo, lo), (lo, hi), (hi, hi)]);
        assert_eq!(at(2), [(lo, hi), (hi, hi), (hi, lo), (lo, lo)]);
        assert_eq!(at(4), [(hi, lo), (hi, hi), (lo, hi), (lo, lo)]);
        // another cell: u from bits 0..1, v from bits 2..3
        let (u0, v0) = (0.75, 0.5);
        assert_eq!(uv(build(corners(SQUARE), 0x0b, 0, &EDGES, None))[0], (u0 + 1.0 / 512.0, v0 + 1.0 / 512.0));
    }

    #[test]
    fn words_as_bin_tri() {
        let mut c = corners(SQUARE);
        c[1].sz = 1.0;
        c[2].sz = f32::from_bits(0x7fc0_0000);
        let w = four(build(c, 0, 0, &EDGES, Some(-160.0)));
        assert_eq!(w[0][0], (10.0f32 - 160.0).to_bits());
        assert_eq!(w[2][0], (30.0f32 - 160.0).to_bits());
        assert_eq!(w[0][1], 20.0f32.to_bits());
        assert_eq!(w[0][2], 0.5f32.to_bits());
        assert_eq!(w[0][3], ((1.0 / (f64::from(0.018f32) + 0.5)) as f32).to_bits());
        // z not nearer than 1.0 (a NaN too) is 0.999
        assert_eq!((w[1][2], w[2][2]), (FAR_Z, FAR_Z));
        let far = (1.0 / (f64::from(0.018f32) + f64::from(f32::from_bits(FAR_Z)))) as f32;
        assert_eq!(w[1][3], far.to_bits());
        assert_eq!((w[0][4], w[0][5]), (0xff12_3456, 0x7f00_0000));
        // view 2: no offset; -0.0 + 0.0 is +0.0 with one
        assert_eq!(four(build(c, 0, 0, &EDGES, None))[0][0], 10.0f32.to_bits());
        let mut z = corners(SQUARE);
        z[0].sx = -0.0;
        assert_eq!(four(build(z, 0, 0, &EDGES, Some(0.0)))[0][0], 0);
    }

    #[test]
    fn all_beyond_left_is_culled() {
        let moved = |dx: f32, dy: f32| SQUARE.map(|(x, y)| (x + dx, y + dy));
        let at = |xy| build(corners(xy), 0, 0, &EDGES, None);
        assert_eq!(at(moved(-31.0, 0.0)), Quad::Culled);
        assert_eq!(at(moved(631.0, 0.0)), Quad::Culled);
        assert_eq!(at(moved(0.0, -41.0)), Quad::Culled);
        assert_eq!(at(moved(0.0, 461.0)), Quad::Culled);
        // on the edge is not beyond (strict); one corner inside draws it
        assert!(matches!(at(moved(-30.0, 0.0)), Quad::Tris(_)));
        assert!(matches!(at(moved(610.0, 0.0)), Quad::Tris(_)));
        let mut one = moved(-100.0, 0.0);
        one[1].0 = 5.0;
        assert!(matches!(at(one), Quad::Tris(_)));
        // NaN: beyond left and top, not right and bottom
        let nan = SQUARE.map(|_| (f32::NAN, 10.0));
        assert_eq!(at(nan), Quad::Culled);
        let nan_y = SQUARE.map(|_| (700.0, f32::NAN));
        assert_eq!(at(nan_y), Quad::Culled);
        let mut c = corners(SQUARE.map(|_| (10.0, 10.0)));
        c.iter_mut().for_each(|k| k.sy = f32::NAN);
        assert_eq!(build(c, 0, 0, &EDGES, None), Quad::Culled);
    }

    #[test]
    fn near_corner_falls_back() {
        let with = |z: u32| {
            let mut c = corners(SQUARE);
            c[2].sz = f32::from_bits(z);
            build(c, 0, 0, &EDGES, None)
        };
        assert_eq!(with(0), Quad::Near);
        assert_eq!(with(0x8000_0000), Quad::Near);
        assert_eq!(with((-1.0f32).to_bits()), Quad::Near);
        assert_eq!(with(0xffc0_0000), Quad::Near);
        // the smallest positive z (a denormal) is add_poly's
        assert!(matches!(with(1), Quad::Tris(_)));
        // near wins over culled: add_quad decides first
        let mut c = corners(SQUARE.map(|(x, y)| (x - 1000.0, y)));
        c[0].sz = 0.0;
        assert_eq!(build(c, 0, 0, &EDGES, None), Quad::Near);
    }
}
