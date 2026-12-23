//! The missiles' smoke trails (trail_segment 0x44c600) built in Rust.

use super::ground::{VIEW, VIEW_X};
use super::hook::{self, ALL_ADDITIVE, ALT_RENDERER, BIN_COUNTS, BIN_LISTS, BIN_MAX, RECORD_COUNT, RECORDS};
use recomp::rt::{Cpu, EAX, ECX, EDX, ESP, call_original};
use recomp::ver::Us;
use std::cell::{Cell, RefCell};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Instant;
use win32::platform::mem;
use win32::platform::mesh::{self, Tl};

/// The camera's place (3 floats) as drawing uses it.
const CAMERA: Us = Us(0x20abc60);
/// The camera's angle words (0x10000 a full turn) as project reads them.
const CAMERA_ANGLES: Us = Us(0x212bc80);
/// The screen centre x and y.
const CENTRE_X: Us = Us(0x20abc6c);
const CENTRE_Y: Us = Us(0x20abc58);
/// project's tables by angle word: sine and cosine (floats).
const SINE: Us = Us(0x1f6bc40);
const COSINE: Us = Us(0x212bca0);
/// project's perspective table by z index (floats).
const RECIP: Us = Us(0x1fabc60);
/// The two floats project leaves behind (turned x, camera-relative y).
const SCRATCH: [Us; 2] = [Us(0x1f6bc1c), Us(0x1f6bc24)];
/// The z index range of the perspective table (int z + 0xffff, clamped).
const RECIP_MIN: i32 = 0xd11f;
const RECIP_MAX: i32 = 0x12edf;

/// What project reads of the camera.
#[derive(Clone, Copy, Debug)]
pub(super) struct View {
    pub cam: [f32; 3],
    pub angles: [u16; 3],
    pub centre: [f32; 2],
}

fn f32_at(a: u32) -> f32 {
    f32::from_bits(mem().rd32(a))
}

pub(super) fn view() -> View {
    let m = mem();
    let cam = CAMERA.at();
    let ang = CAMERA_ANGLES.at();
    View {
        cam: [0, 4, 8].map(|o| f32_at(cam + o)),
        angles: [0, 2, 4].map(|o| m.rd16(ang + o)),
        centre: [f32_at(CENTRE_X.at()), f32_at(CENTRE_Y.at())],
    }
}

/// fistp at the x87's rounding (to nearest even); out of range the integer indefinite.
pub(super) fn float_to_int(x: f64) -> i32 {
    // cvtsd2si: one instruction at the default rounding (to nearest even), out of range or NaN
    // 0x80000000 as fistp; `round_ties_even` is a library call without SSE4.1
    #[cfg(target_arch = "x86_64")]
    unsafe {
        core::arch::x86_64::_mm_cvtsd_si32(core::arch::x86_64::_mm_set_sd(x))
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        let r = x.round_ties_even();
        if r >= -2147483648.0 && r < 2147483648.0 { r as i32 } else { i32::MIN }
    }
}

/// project 0x401f20 as the x87 computes it (53 bits, to nearest): f64 arithmetic in its order,
/// rounded to f32 wherever it stores a dword. `sin`, `cos` the tables by angle word, `recip`
/// the perspective table by index. Returns (screen x, y, z) and the two scratch floats.
pub(super) fn project_with(
    p: [f32; 3],
    v: &View,
    sin: impl Fn(u16) -> f32,
    cos: impl Fn(u16) -> f32,
    recip: impl Fn(u32) -> f32,
) -> ([f32; 3], [f32; 2]) {
    let [a, b, c] = v.angles;
    let (sa, ca) = (f64::from(sin(a)), f64::from(cos(a)));
    let (sb, cb) = (f64::from(sin(b)), f64::from(cos(b)));
    let (sc, cc) = (f64::from(sin(c)), f64::from(cos(c)));
    let dx = f64::from((f64::from(p[0]) - f64::from(v.cam[0])) as f32);
    let dy = f64::from((f64::from(p[1]) - f64::from(v.cam[1])) as f32);
    let dz = f64::from(p[2]) - f64::from(v.cam[2]);
    let z1 = dz * cb - sb * dx;
    let x1 = dz * sb + cb * dx;
    let y2 = ca * dy - z1 * sa;
    let (z1f, x1f, y2f) = (z1 as f32, x1 as f32, y2 as f32);
    let z2 = (f64::from(z1f) * ca + dy * sa) as f32;
    let xo = (f64::from(x1f) * cc - y2 * sc) as f32;
    let yo = (f64::from(y2f) * cc + x1 * sc) as f32;
    let index = float_to_int(f64::from(z2)).wrapping_add(0xffff).clamp(RECIP_MIN, RECIP_MAX);
    let r = f64::from(recip(index as u32));
    let sx = (f64::from(xo) * r + f64::from(v.centre[0])) as f32;
    let sy = (f64::from(yo) * r + f64::from(v.centre[1])) as f32;
    ([sx, sy, z2], [x1f, dy as f32])
}

/// project 0x401f20 on the game's tables; leaves its two scratch floats as it does.
pub(super) fn project(p: [f32; 3], v: &View) -> [f32; 3] {
    let (sine, cosine, recip) = (SINE.at(), COSINE.at(), RECIP.at());
    let (out, scratch) = project_with(
        p,
        v,
        |a| f32_at(sine + 4 * u32::from(a)),
        |a| f32_at(cosine + 4 * u32::from(a)),
        |i| f32_at(recip + 4 * i),
    );
    for (s, x) in SCRATCH.iter().zip(scratch) {
        mem().wr32(s.at(), x.to_bits());
    }
    out
}

/// add_poly's z for a corner not nearer than 1.0 (0.999).
const FAR_Z: u32 = 0x3f7f_be77;

const TRAIL_SEGMENT: Us = Us(0x44c600);
/// The sprite types (0x1c bytes each).
const TYPES: Us = Us(0x4b91e0);
const K1: Us = Us(0x216d964);
const K2: Us = Us(0x216d95c);
const Z_SCALES: [Us; 4] = [Us(0x216d958), Us(0x216d954), Us(0x216d950), Us(0x216d94c)];
const RHW_BIAS: Us = Us(0x4b1d2c);
const ONE: Us = Us(0x489da0);
/// The perspective factor by int z (the 1/z table from its middle).
const PROJ_SCALE: Us = Us(0x1febc5c);
/// b's int z beyond this would read past the image's data: the game's code then.
const SCALE_MAX: i32 = 0x60000;
/// The bands' flags: diffuse colour, specular, additive (0x10000), Z writes off (0x800).
pub(super) const FLAGS: u32 = 0x14880;

/// Why a segment went to the game's own code.
#[derive(Clone, Copy, Debug)]
enum Why {
    Off,
    Version,
    Renderer,
    Stipple,
    X87,
    Near,
    Far,
}

const WHY_NAMES: [&str; 7] = ["off", "version", "renderer", "stipple", "x87", "near", "far"];
const DRAWN: usize = 7;
static COUNTS: [AtomicU32; 8] = [const { AtomicU32::new(0) }; 8];

fn args(c: &Cpu) -> Args {
    let m = mem();
    let esp = c.r[ESP];
    let p3 = |p: u32| [0, 4, 8].map(|o| f32::from_bits(m.rd32(p + o)));
    Args {
        a: p3(c.r[EAX]),
        b: p3(c.r[EDX]),
        colour_a: c.r[ECX],
        colour_b: m.rd32(esp + 0x10),
        width: m.rd32(esp + 0x14) as i32,
        kind: m.rd32(esp + 0x18),
        v_a: c.st(0),
        v_b: f32::from_bits(m.rd32(esp + 0x20)),
    }
}

fn consts() -> Consts {
    let m = mem();
    let one = f64::from_bits(u64::from(m.rd32(ONE.at())) | u64::from(m.rd32(ONE.at() + 4)) << 32);
    let k2 = f64::from_bits(u64::from(m.rd32(K2.at())) | u64::from(m.rd32(K2.at() + 4)) << 32);
    Consts { k1: f32_at(K1.at()), k2, z: Z_SCALES.map(|a| f32_at(a.at())), bias: f32_at(RHW_BIAS.at()), one }
}

/// The segment's two bands, or why the game's code must draw it (nothing written).
fn read(c: &Cpu) -> Result<([[Tl; 6]; 2], u8), Why> {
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
    if c.fcw & 0xf00 != 0x200 {
        return Err(Why::X87);
    }
    let a = args(c);
    let v = view();
    let (pa, pb) = (project(a.a, &v), project(a.b, &v));
    let zb = float_to_int(f64::from(pb[2]));
    if !(1..=SCALE_MAX).contains(&zb) {
        return Err(if zb <= 0 { Why::Near } else { Why::Far });
    }
    let scale = f32_at(PROJ_SCALE.at().wrapping_add(4 * zb as u32));
    let entry = TYPES.at() + 0x1c * a.kind;
    let e = TypeEntry { t: [0, 4, 8, 12].map(|o| f32_at(entry + o)), page: m.rd8(entry + 0x18) };
    let view_x = (m.rd32(VIEW.at()) != 2).then(|| f32_at(VIEW_X.at()));
    let b = bands(&a, &e, &consts(), pa, pb, scale, view_x).ok_or(Why::Near)?;
    Ok((b, e.page & 0x1f))
}

/// The hook on trail_segment 0x44c600 (cdecl, plain ret; pops the ST(0) it gets).
pub fn trail_segment(c: &mut Cpu) {
    static CHECK: OnceLock<bool> = OnceLock::new();
    let counted = match read(c) {
        Err(why) => {
            call_original(c, TRAIL_SEGMENT.at());
            why as usize
        }
        Ok((b, page)) if *CHECK.get_or_init(|| recomp::config::arg_on("CHECK_TRAILS")) => check(c, &b, page),
        Ok((b, page)) => {
            let saved = c.r;
            let backs = backs(c);
            for t in &b {
                append(c, t, FLAGS, page, &backs);
            }
            // ebx, ebp, esi, edi as the original keeps them; its return address popped and
            // its ST(0) argument too (the caller pops the stack arguments)
            for r in [3, 5, 6, 7] {
                c.r[r] = saved[r];
            }
            c.r[ESP] = saved[ESP] + 4;
            c.fpop();
            DRAWN
        }
    };
    COUNTS[counted].fetch_add(1, Ordering::Relaxed);
}

/// Where things were drawn in the logic frame whose picture is being recorded and in the
/// frame before, by a key that names the thing (its caller, an address or the caller's
/// registers): a place, and whether the key came more than once in the frame.
#[derive(Default)]
pub(super) struct Places {
    frame: u64,
    follows: bool,
    now: PlaceMap,
    before: PlaceMap,
    /// asked and found since `sample_part`
    asked: u32,
    found: u32,
}

type PlaceMap = std::collections::HashMap<[u32; 6], ([f32; 3], bool), std::hash::BuildHasherDefault<crate::frames::AddrHash>>;

impl Places {
    /// The thing `key` is at `pos` now: from there to where it was a logic frame before, 0
    /// when that is not known (new, the key twice in a frame: which is which is not known,
    /// or further than `frames::REACH`: another thing under its key).
    pub(super) fn back(&mut self, key: [u32; 6], pos: [f32; 3]) -> [f32; 3] {
        let frame = crate::frames::frame_number();
        if self.frame != frame {
            self.follows = frame == self.frame + 1;
            self.frame = frame;
            std::mem::swap(&mut self.now, &mut self.before);
            self.now.clear();
        }
        self.asked += 1;
        match self.now.entry(key) {
            std::collections::hash_map::Entry::Occupied(mut e) => {
                e.get_mut().1 = true;
                [0.0; 3]
            }
            std::collections::hash_map::Entry::Vacant(e) => {
                e.insert((pos, false));
                match self.before.get(&key) {
                    Some((old, false)) if self.follows => {
                        let d = [0, 1, 2].map(|k| old[k] - pos[k]);
                        if d.iter().all(|x| x.abs() < crate::frames::REACH) {
                            self.found += 1;
                            d
                        } else {
                            [0.0; 3]
                        }
                    }
                    _ => [0.0; 3],
                }
            }
        }
    }
}

impl Places {
    /// `--sample`: how many were found again of those asked for since the last line (nothing
    /// when none was asked for: no picture recorded).
    pub(super) fn sample_part(&mut self) -> String {
        let (asked, found) = (std::mem::take(&mut self.asked), std::mem::take(&mut self.found));
        if asked == 0 { String::new() } else { format!(", found again for in between: {found} of {asked}") }
    }
}

/// draw_fading_trails 0x44c260, up to trail_segment.
const FADING_TRAILS: (Us, Us) = (Us(0x44c260), Us(0x44c600));

thread_local! {
    static ENDS: RefCell<Places> = RefCell::new(Places::default());
}

/// For a picture that is recorded (`d3d::recording`, to be drawn again in between): from where
/// the segment's ends are to where they were a logic frame before, per vertex of a band
/// (corners 0, 1 at a, 2, 3 at b). An end is found again by the caller (one call a segment in
/// both trail drawers) and the registers of the caller that name the trail; seen at the
/// savestate: a trail left behind drifts as a whole, a few units a frame.
fn backs(c: &Cpu) -> [[f32; 3]; 6] {
    if !win32::platform::d3d::recording() {
        return [[0.0; 3]; 6];
    }
    let s = args(c);
    let ret = mem().rd32(c.r[ESP]);
    // which registers name the trail (the others change from frame to frame), tried at the
    // savestate: esi in draw_fading_trails (97..100 % of the ends found again), ebp and edi in
    // draw_objects_a (92 %)
    let fading = (FADING_TRAILS.0.at()..FADING_TRAILS.1.at()).contains(&ret);
    let key = |end: u32| if fading { [ret, end, c.r[6], 0, 0, 0] } else { [ret, end, c.r[5], c.r[7], 0, 0] };
    let (a, b) = ENDS.with_borrow_mut(|e| (e.back(key(0), s.a), e.back(key(1), s.b)));
    [a, a, b, a, b, b]
}

/// A TL list behind a marker: (flush, picture, the marker's flags, list id, the bin's count
/// after the last append).
type Listed = (u32, u32, u32, u32, u16);

thread_local! {
    /// By bin: the list appended to last (trails and sprites share them).
    static LISTS: RefCell<[Option<Listed>; hook::BINS as usize]> =
        const { RefCell::new([None; hook::BINS as usize]) };
}

/// The list to append to: the bin's, while its marker is still the bin's last record in this
/// flush and picture (anything else entering the bin in between would be drawn before it) and
/// carries the same flags.
fn reuse(entry: Option<Listed>, now: (u32, u32), flags: u32, bin_count: u16) -> Option<u32> {
    entry.filter(|&(f, p, fl, _, n)| (f, p) == now && fl == flags && n == bin_count).map(|e| e.3)
}

/// Triangles into their bin's list; a new list and marker (with `flags`) when it cannot be
/// reused.
///
/// `backs`: from where they are in the world to where they were a logic frame before, one for
/// all or one a vertex (`mesh::append_tl_from`).
pub(super) fn append(c: &mut Cpu, t: &[Tl], flags: u32, page: u8, backs: &[[f32; 3]]) {
    let bin = hook::bin_of(flags, page);
    let count = || mem().rd16(BIN_COUNTS.at() + 2 * bin);
    let now = || (mesh::flush_count(), mesh::picture_count());
    let id = LISTS.with_borrow(|l| reuse(l[bin as usize], now(), flags, count())).unwrap_or_else(|| {
        let id = mesh::register_tl();
        hook::insert(c, id, flags, page);
        id
    });
    mesh::append_tl_from(id, t, backs);
    // after `insert`, which may have flushed first
    let (flush, picture) = now();
    LISTS.with_borrow_mut(|l| l[bin as usize] = Some((flush, picture, flags, id, count())));
}

/// `--check-trails` totals: matches, mismatches, flushed in between (not compared).
static CHECKED: [AtomicU32; 3] = [const { AtomicU32::new(0) }; 3];

thread_local! {
    static CHECK_SAID: Cell<Option<Instant>> = const { Cell::new(None) };
}

/// Runs the original and compares the two records it added (and their place in the bin) with
/// `b`.
fn check(c: &mut Cpu, b: &[[Tl; 6]; 2], page: u8) -> usize {
    let m = mem();
    let before = m.rd32(RECORD_COUNT.at());
    let bin = hook::bin_of(FLAGS, page);
    let bin_count = || m.rd16(BIN_COUNTS.at() + 2 * bin);
    let in_bin = bin_count();
    call_original(c, TRAIL_SEGMENT.at());
    let after = m.rd32(RECORD_COUNT.at());
    let k = if after != before + 2 {
        2
    } else {
        let mut ok = bin_count() == in_bin + 2;
        for (i, t) in b.iter().enumerate() {
            let rec = RECORDS.at() + 0x8c * (before + i as u32);
            let ours = [t[0], t[1], t[2], t[5]];
            let theirs: [Tl; 4] =
                std::array::from_fn(|n| std::array::from_fn(|w| m.rd32(rec + 0x20 * n as u32 + 4 * w as u32)));
            let head_ok =
                m.rd32(rec + 0x80) == FLAGS && m.rd16(rec + 0x84) == 4 && m.rd16(rec + 0x86) == u16::from(page);
            let listed = m.rd32(BIN_LISTS.at() + 4 * (bin * BIN_MAX + u32::from(in_bin) + i as u32)) == rec;
            if ours != theirs || !head_ok || !listed {
                ok = false;
                static SHOWN: AtomicU32 = AtomicU32::new(0);
                if SHOWN.fetch_add(1, Ordering::Relaxed) < 5 {
                    eprintln!("check trails: band {i} mismatch (head ok {head_ok}, listed {listed}, page {page})");
                    for (o, t) in ours.iter().zip(&theirs) {
                        eprintln!("  rust {:08x?}\n  game {:08x?}", o, t);
                    }
                }
            }
        }
        if ok { 0 } else { 1 }
    };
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
        eprintln!("check trails: matches {}, mismatches {}, flushed between {}", n[0], n[1], n[2]);
    }
    DRAWN
}

/// `--sample`: the counts since the last line.
pub(super) fn sample_line() -> String {
    let n = COUNTS.each_ref().map(|a| a.swap(0, Ordering::Relaxed));
    let fell: Vec<String> =
        WHY_NAMES.iter().zip(n).filter(|(_, k)| *k > 0).map(|(w, k)| format!("{w} {k}")).collect();
    format!(
        "gpu trails: drawn {}, fallback: {}{}",
        n[DRAWN],
        if fell.is_empty() { "none".into() } else { fell.join(", ") },
        ENDS.with_borrow_mut(Places::sample_part)
    )
}

/// trail_segment's arguments: eax point a, edx point b (3 floats each), ecx colour at a,
/// ST(0) v at a (popped), stack: colour at b, width (an int), sprite type, v at b (a float).
#[derive(Clone, Copy, Debug)]
pub(super) struct Args {
    pub a: [f32; 3],
    pub b: [f32; 3],
    pub colour_a: u32,
    pub colour_b: u32,
    pub width: i32,
    pub kind: u32,
    pub v_a: f64,
    pub v_b: f32,
}

/// A sprite type's entry (table 0x4b91e0, 0x1c bytes): the floats at +0, +4, +8, +0xc (u start,
/// v start, u size, v size) and the page byte at +0x18.
#[derive(Clone, Copy, Debug)]
pub(super) struct TypeEntry {
    pub t: [f32; 4],
    pub page: u8,
}

/// trail_segment's and add_poly's constants: K1 (0x216d964), K2 (double 0x216d95c), the four z
/// scales (0x216d958, 0x216d954, 0x216d950, 0x216d94c), the rhw bias (0x4b1d2c) and 1.0 (the
/// double 0x489da0).
#[derive(Clone, Copy, Debug)]
pub(super) struct Consts {
    pub k1: f32,
    pub k2: f64,
    pub z: [f32; 4],
    pub bias: f32,
    pub one: f64,
}

/// The two bands of a segment as add_poly puts them into its bin for flags 0x14880 (two
/// triangles each: corners 0, 1, 2 and 0, 2, 3), from the projected ends `pa`, `pb` and `scale`
/// (the perspective table at b's int z). None: a corner's z is not above 0 (add_quad's near
/// split path, the game's).
pub(super) fn bands(
    a: &Args,
    e: &TypeEntry,
    k: &Consts,
    pa: [f32; 3],
    pb: [f32; 3],
    scale: f32,
    view_x: Option<f32>,
) -> Option<[[Tl; 6]; 2]> {
    let [t0, t4, t8, t12] = e.t.map(f64::from);
    let u1 = (t0 + f64::from(k.k1) * t8) as f32;
    let u = [e.t[0], u1, u1, e.t[0]];
    let kt = k.k2 * t12;
    let base = kt + t4;
    let va = (base - a.v_a * kt) as f32;
    let vb = (base - f64::from(a.v_b) * kt) as f32;
    let v = [va, va, vb, vb];
    let colour = [a.colour_a, a.colour_a, a.colour_b, a.colour_b];
    let (za, zb) = (f64::from(float_to_int(f64::from(pa[2]))), f64::from(float_to_int(f64::from(pb[2]))));
    let s = f64::from(scale) * f64::from(a.width);
    let (xa, ya, xb, yb) = (f64::from(pa[0]), f64::from(pa[1]), f64::from(pb[0]), f64::from(pb[1]));
    let f = |x: f64| x as f32;
    let band = |x: [f32; 4], y: [f32; 4], z: [f32; 2]| -> Option<[Tl; 6]> {
        let z = [z[0], z[0], z[1], z[1]];
        if z.iter().any(|z| z.to_bits() as i32 <= 0) {
            return None;
        }
        // z and rhw per end (corners 0, 1 at a, 2, 3 at b): two divisions, not four
        let end = |z: f32| {
            let sz = if f64::from(z) >= k.one { FAR_Z } else { z.to_bits() };
            (sz, (k.one / (f64::from(k.bias) + f64::from(f32::from_bits(sz)))) as f32)
        };
        let ends = [end(z[0]), end(z[2])];
        let corner = |i: usize| -> Tl {
            let sx = view_x.map_or(x[i], |off| (f64::from(x[i]) + f64::from(off)) as f32);
            let (sz, rhw) = ends[i / 2];
            [
                sx.to_bits(),
                y[i].to_bits(),
                sz,
                rhw.to_bits(),
                (colour[i] & 0x00ff_ffff) | 0x7f00_0000,
                0,
                u[i].to_bits(),
                v[i].to_bits(),
            ]
        };
        let q = [0, 1, 2, 3].map(corner);
        Some([q[0], q[1], q[2], q[0], q[2], q[3]])
    };
    let one = band(
        [pa[0], pa[0], pb[0], pb[0]],
        [f(ya - s), f(ya + s), f(yb + s), f(yb - s)],
        [f(za * f64::from(k.z[0])), f(zb * f64::from(k.z[1]))],
    )?;
    let two = band(
        [f(xa - s), f(xa + s), f(xb + s), f(xb - s)],
        [pa[1], pa[1], pb[1], pb[1]],
        [f(za * f64::from(k.z[2])), f(zb * f64::from(k.z[3]))],
    )?;
    Some([one, two])
}

#[cfg(test)]
mod tests {
    use super::*;

    const K: Consts = Consts { k1: 1.0, k2: 1.0, z: [1.0; 4], bias: 0.0, one: 1.0 };
    const ENTRY: TypeEntry = TypeEntry { t: [0.25, 0.5, 0.125, 0.25], page: 3 };

    fn args() -> Args {
        Args { a: [0.0; 3], b: [0.0; 3], colour_a: 0x0011_2233, colour_b: 0x0044_5566, width: 10, kind: 0, v_a: 0.2, v_b: 0.3 }
    }

    /// The four corners of a band (the record's order) from its two triangles.
    fn four(t: &[Tl; 6]) -> [Tl; 4] {
        assert_eq!((t[3], t[4]), (t[0], t[2]));
        [t[0], t[1], t[2], t[5]]
    }

    fn xy(t: &[Tl; 6]) -> [(f32, f32); 4] {
        four(t).map(|w| (f32::from_bits(w[0]), f32::from_bits(w[1])))
    }

    const PA: [f32; 3] = [100.0, 100.0, 50.0];
    const PB: [f32; 3] = [200.0, 100.0, 60.0];

    #[test]
    fn band_one_widens_y() {
        let b = bands(&args(), &ENTRY, &K, PA, PB, 0.5, None).unwrap();
        assert_eq!(xy(&b[0]), [(100.0, 95.0), (100.0, 105.0), (200.0, 105.0), (200.0, 95.0)]);
    }

    #[test]
    fn band_two_widens_x() {
        let b = bands(&args(), &ENTRY, &K, PA, PB, 0.5, None).unwrap();
        assert_eq!(xy(&b[1]), [(95.0, 100.0), (105.0, 100.0), (205.0, 100.0), (195.0, 100.0)]);
    }

    #[test]
    fn uv_from_type_entry() {
        let b = bands(&args(), &ENTRY, &K, PA, PB, 0.5, None).unwrap();
        let va = (0.75f64 - 0.2 * 0.25) as f32;
        let vb = (0.75f64 - f64::from(0.3f32) * 0.25) as f32;
        let uv = four(&b[0]).map(|w| (f32::from_bits(w[6]), f32::from_bits(w[7])));
        assert_eq!(uv, [(0.25, va), (0.375, va), (0.375, vb), (0.25, vb)]);
    }

    #[test]
    fn colours_alpha_7f_specular_0_far_z() {
        let b = bands(&args(), &ENTRY, &K, PA, PB, 0.5, None).unwrap();
        let c = four(&b[1]);
        assert_eq!(c.map(|w| w[4]), [0x7f11_2233, 0x7f11_2233, 0x7f44_5566, 0x7f44_5566]);
        assert_eq!(c.map(|w| w[5]), [0; 4]);
        // z 50 and 60 are beyond 1.0: add_poly's 0.999
        assert_eq!(c.map(|w| w[2]), [FAR_Z; 4]);
    }

    #[test]
    fn no_cull_off_screen() {
        let far_left = [-5000.0, 100.0, 50.0];
        assert!(bands(&args(), &ENTRY, &K, far_left, [-4000.0, 100.0, 60.0], 0.5, None).is_some());
    }

    #[test]
    fn near_when_z_not_positive() {
        assert!(bands(&args(), &ENTRY, &K, [100.0, 100.0, 0.0], PB, 0.5, None).is_none());
    }

    #[test]
    fn view_x_shifts_x() {
        let b = bands(&args(), &ENTRY, &K, PA, PB, 0.5, Some(80.0)).unwrap();
        assert_eq!(xy(&b[0])[0], (180.0, 95.0));
    }

    #[test]
    #[ignore]
    fn bench_bands() {
        let t = std::time::Instant::now();
        let mut sum = 0u32;
        for i in 0..1_000_000u32 {
            let pa = [100.0 + (i & 255) as f32, 100.0, 50.0 + (i & 127) as f32];
            let b = bands(&args(), &ENTRY, &K, std::hint::black_box(pa), PB, 0.5, Some(80.0)).unwrap();
            sum = sum.wrapping_add(b[1][4][0]);
        }
        let v = View { cam: [1.0, 2.0, 3.0], angles: [100, 2000, 30000], centre: [320.0, 240.0] };
        let t2 = std::time::Instant::now();
        for i in 0..1_000_000u32 {
            let (o, _) = project_with(std::hint::black_box([11.0 + i as f32, 22.0, 103.0]), &v, |a| a as f32 * 1e-5, |a| 1.0 - a as f32 * 1e-6, |i| 1.0 / i as f32);
            sum = sum.wrapping_add(o[0].to_bits());
        }
        eprintln!("bands {} ns, project {} ns ({sum})", (t2 - t).as_nanos() / 1_000_000, t2.elapsed().as_nanos() / 1_000_000);
    }

    #[test]
    fn float_to_int_as_fistp() {
        assert_eq!([2.5, 3.5, -2.5, -0.4, 7.0].map(float_to_int), [2, 4, -2, 0, 7]);
        assert_eq!([1e10, -1e10, f64::NAN].map(float_to_int), [i32::MIN; 3]);
    }

    #[test]
    fn new_list_when_bin_moved() {
        let entry = Some((4, 9, FLAGS, 17, 30));
        assert_eq!(reuse(entry, (4, 9), FLAGS, 30), Some(17));
        assert_eq!(reuse(entry, (4, 9), FLAGS, 31), None, "something else entered the bin");
        assert_eq!(reuse(entry, (4, 10), FLAGS, 30), None, "another picture");
        assert_eq!(reuse(entry, (5, 9), FLAGS, 30), None, "flushed since");
        assert_eq!(reuse(entry, (4, 9), 0x141a1, 30), None, "other flags");
        assert_eq!(reuse(None, (4, 9), FLAGS, 30), None);
    }

    #[test]
    fn project_turns_nothing_at_zero_angles() {
        let v = View { cam: [1.0, 2.0, 3.0], angles: [0; 3], centre: [320.0, 240.0] };
        // the tables at angle 0: sine 0, cosine 1; the 1/z table a constant 2.0
        let (out, _) = project_with([11.0, 22.0, 103.0], &v, |_| 0.0, |_| 1.0, |_| 2.0);
        assert_eq!(out, [320.0 + 10.0 * 2.0, 240.0 + 20.0 * 2.0, 100.0]);
    }
}
