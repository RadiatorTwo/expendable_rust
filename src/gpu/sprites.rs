//! The camera-facing sprites (draw_sprite 0x462b10: fire, sparks, explosions) built in Rust:
//! the game's record and lens-flare lists written as it does, the quad itself appended to a TL
//! list behind a marker (as the trails).

use super::ground::{VIEW, VIEW_X};
use super::hook::{self, ALL_ADDITIVE, ALT_RENDERER, BIN_COUNTS, BIN_LISTS, BIN_MAX, RECORD_COUNT, RECORDS};
use super::trails::{self, float_to_int};
use recomp::rt::{Cpu, ESP, call_original};
use recomp::ver::Us;
use std::cell::Cell;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Instant;
use win32::platform::mem;
use win32::platform::mesh::Tl;

const DRAW_SPRITE: Us = Us(0x462b10);
/// The sprite types (0x1c bytes: u, v, u size, v size, scale, flags, page byte) and their count.
const TYPES: Us = Us(0x4b91e0);
const TYPE_COUNT: Us = Us(0x1187f30);
const CAMERA: Us = Us(0x20abc60);
/// Beyond this distance (a double) on any axis, or a z not below it, nothing is drawn.
const FAR: Us = Us(0x489e90);
/// A z at or below this (a double): nothing drawn.
const NEAR: Us = Us(0x489e30);
/// Non-zero: no fading with distance.
const NO_FADE: Us = Us(0x1187f50);
/// The fog table by int z (alpha in the top byte).
const FOG: Us = Us(0x1dfeedc);
/// Its bit 2: the sprite stands on its place (y from -size to 0), else centred.
const MODE: Us = Us(0x11b0670);
const HALF: Us = Us(0x489e78);
const ZERO: Us = Us(0x489e48);
const Z_SCALE: Us = Us(0x489e98);
const UV_SCALE: Us = Us(0x489ea0);
/// The colour caps (bytes): red, green, blue.
const CAPS: [Us; 3] = [Us(0x4b5d34), Us(0x4b5d38), Us(0x1187f48)];
/// Non-zero: the next sprite at z 0.51 (in front); cleared by every sprite drawn.
const ON_TOP: Us = Us(0x11be2c8);
const ON_TOP_Z: u32 = 0x3f02_8f5c;
/// The game's one screen record the sprite is built in (add_quad's layout), and the pointer to
/// it.
const REC: Us = Us(0x11b0680);
const REC_PTR: Us = Us(0x11bdb4c);
/// The screen place (x, y) beside it.
const SCREEN: Us = Us(0x11b0664);
/// The perspective factor by int z (the 1/z table from its middle).
const PROJ_SCALE: Us = Us(0x1febc5c);
const SCALE_MAX: i32 = 0x60000;
/// The rotation's scratch (0x401c00): the corner's x and the angle word.
const ROT_SCRATCH: Us = Us(0x1f6bc1c);
const ROT_ANGLE: Us = Us(0x1f6bc20);
const SINE: Us = Us(0x1f6bc40);
const COSINE: Us = Us(0x212bca0);
/// add_poly's screen edges.
const LEFT: Us = Us(0x548878);
const RIGHT: Us = Us(0x118778c);
const TOP: Us = Us(0x548b14);
const BOTTOM: Us = Us(0x1187d94);
/// add_poly's near z for flag 0x40 (a double).
const NEAR_40: Us = Us(0x489d90);
const ONE: Us = Us(0x489da0);
const RHW_BIAS: Us = Us(0x4b1d2c);
/// add_poly's record store size: at this count it flushes and drops the record.
const RECORD_FULL: u32 = 0x4650;
/// The lens flares: screen bounds, radius around the centre, and two lists (entries x word,
/// y word, dword 1; count, most).
const FLARE_MAX: [Us; 2] = [Us(0x49d7b8), Us(0x49d7bc)];
const FLARE_RADIUS: Us = Us(0x489eac);
const CENTRE: [Us; 2] = [Us(0x20abc6c), Us(0x20abc58)];
const FLARES: [(u32, Us, Us, u32); 2] =
    [(0x1000, Us(0x11bab40), Us(0x11bab34), 3), (0x40000, Us(0x11bd9c0), Us(0x11b0660), 8)];

/// Flags draw_sprite adds to its type's: cull at the edges (0x20), diffuse and specular as
/// given (0x80, 0x4000) and 0x1, 0x100.
const SPRITE_FLAGS: u32 = 0x41a1;
/// Flags whose add_quad / add_poly paths are not built here: the special kinds. (0x80000 only
/// matters with ALL_ADDITIVE, which falls back anyway.)
const OTHER_PATHS: u32 = 0x7800000;
/// add_poly: no diffuse alpha, bin 0x80 + page.
const NO_ALPHA: u32 = 0x20000;

#[derive(Clone, Copy, Debug)]
enum Why {
    Off,
    Version,
    Renderer,
    Stipple,
    X87,
    Far,
    Flags,
    Near,
    Full,
}

const WHY_NAMES: [&str; 9] = ["off", "version", "renderer", "stipple", "x87", "far", "flags", "near", "full"];
const DRAWN: usize = 9;
const CULLED: usize = 10;
static COUNTS: [AtomicU32; 11] = [const { AtomicU32::new(0) }; 11];

fn f32_at(a: u32) -> f32 {
    f32::from_bits(mem().rd32(a))
}

fn f64_at(a: u32) -> f64 {
    let m = mem();
    f64::from_bits(u64::from(m.rd32(a)) | u64::from(m.rd32(a + 4)) << 32)
}

/// What draw_sprite does, worked out before anything is written.
#[derive(Debug, PartialEq)]
#[allow(clippy::large_enum_variant)]
enum Plan {
    /// Out of reach (type, distance): nothing written.
    Nothing,
    /// Too near, too far or faded out after projecting: only ON_TOP cleared.
    Hidden,
    // (not boxed: an allocation a sprite cost more than moving it)
    Drawn(Sprite),
}

#[derive(Debug, PartialEq)]
struct Sprite {
    /// The record from x (+0) to the page byte (+0x84, the last word), as the game leaves it
    /// after add_poly; +0x78..+0x84 the capped colour bytes (4 each).
    rec: [u32; 0x22],
    screen: [f32; 2],
    /// The rotation scratch (corner x, angle) when turned.
    rot: Option<(u32, u16)>,
    /// The two triangles and the marker's flags and page; None: culled by add_poly.
    tris: Option<([Tl; 6], u32, u8)>,
    /// Entries for the lens-flare lists (x, y words) by list.
    flares: [Option<(u16, u16)>; 2],
}

/// The record's words by offset.
const R_X: usize = 0;
const R_Y: usize = 4;
const R_Z: usize = 8;
const R_U: usize = 12;
const R_V: usize = 16;
const R_FLAGS: usize = 20;
const R_DIFFUSE: usize = 21;
const R_SPECULAR: usize = 25;
const R_74: usize = 29;
const R_CAPS: usize = 30;
const R_PAGE: usize = 33;

fn plan(c: &Cpu) -> Result<Plan, Why> {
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
    let esp = c.r[ESP];
    let pos = m.rd32(esp + 4);
    let angle = m.rd16(esp + 8);
    let mut alpha = m.rd8(esp + 0xc);
    let kind = m.rd32(esp + 0x10) as i32;
    if kind >= m.rd32(TYPE_COUNT.at()) as i32 {
        return Ok(Plan::Nothing);
    }
    if kind < 0 {
        return Err(Why::Flags);
    }
    let p: [f32; 3] = [0, 4, 8].map(|o| f32_at(pos + o));
    let far = f64_at(FAR.at());
    let cam = CAMERA.at();
    for (k, x) in p.iter().enumerate() {
        if (f64::from(*x) - f64::from(f32_at(cam + 4 * k as u32))).abs() > far {
            return Ok(Plan::Nothing);
        }
    }
    let t = TYPES.at() + 0x1c * kind as u32;
    let flags = m.rd32(t + 0x14) | SPRITE_FLAGS;
    if flags & OTHER_PATHS != 0 {
        return Err(Why::Flags);
    }
    let [sx, sy, z] = trails::project(p, &trails::view());
    let iz = float_to_int(f64::from(z));
    let z = f64::from(z);
    // the fading below only matters for a z in reach
    if !(z > f64_at(NEAR.at())) || !(z < far) {
        return Ok(Plan::Hidden);
    }
    if !(0..=SCALE_MAX).contains(&iz) {
        return Err(Why::Far);
    }
    if iz > 0x1b58 && m.rd32(NO_FADE.at()) == 0 && m.rd32(t + 0x14) & 0x20000 == 0 {
        let fog = (m.rd32(FOG.at() + 4 * iz as u32) >> 24) as i32;
        alpha = (fog + i32::from(alpha) - 0xff).max(0) as u8;
    }
    if alpha == 0 {
        return Ok(Plan::Hidden);
    }
    // the corners around the place, by the type's size and scale
    let [tu, tv, w, h, s] = [0, 4, 8, 0xc, 0x10].map(|o| f32_at(t + o));
    let (s, w, h) = (f64::from(s), f64::from(w), f64::from(h));
    let half = f64_at(HALF.at());
    let zero = f32_at(ZERO.at());
    let mut corners = if m.rd8(MODE.at()) & 2 != 0 {
        let a = (s * w * half) as f32;
        let b = (h * s) as f32;
        [(-a, -b), (a, -b), (a, zero), (-a, zero)]
    } else {
        let (a, b) = ((s * w * half) as f32, (h * s * half) as f32);
        [(-a, -b), (a, -b), (a, b), (-a, b)]
    };
    let mut rot = None;
    let x2 = corners[2].0;
    if angle != 0 {
        let (sin, cos) = (f64::from(f32_at(SINE.at() + 4 * u32::from(angle))), f64::from(f32_at(COSINE.at() + 4 * u32::from(angle))));
        for (x, y) in &mut corners {
            let (x0, y0) = (f64::from(*x), f64::from(*y));
            *x = (cos * x0 - sin * y0) as f32;
            *y = (cos * y0 + sin * x0) as f32;
        }
        // turned in the order 0, 1, 3, 2: the scratch keeps corner 2's x from before
        rot = Some((x2.to_bits(), angle));
    }
    // the record as draw_sprite builds it
    let r = f64::from(f32_at(PROJ_SCALE.at() + 4 * iz as u32));
    let (sx64, sy64) = (f64::from(sx), f64::from(sy));
    let mut rec = [0u32; 0x22];
    for (k, (x, y)) in corners.iter().enumerate() {
        rec[R_X + k] = ((sx64 + f64::from((r * f64::from(*x)) as f32)) as f32).to_bits();
        let ry = r * f64::from(*y);
        // the last y is added unrounded
        let ry = if k == 3 { ry } else { f64::from(ry as f32) };
        rec[R_Y + k] = ((sy64 + ry) as f32).to_bits();
    }
    let zf = if m.rd32(ON_TOP.at()) != 0 {
        ON_TOP_Z
    } else {
        ((f64::from(iz) * f64::from(f32_at(Z_SCALE.at()))) as f32).to_bits()
    };
    rec[R_Z..R_Z + 4].fill(zf);
    let uv = f64_at(UV_SCALE.at());
    let u1 = ((w * uv + f64::from(tu)) as f32).to_bits();
    let v1 = ((h * uv + f64::from(tv)) as f32).to_bits();
    rec[R_U..R_U + 4].copy_from_slice(&[tu.to_bits(), u1, u1, tu.to_bits()]);
    rec[R_V..R_V + 4].copy_from_slice(&[tv.to_bits(), tv.to_bits(), v1, v1]);
    rec[R_FLAGS] = flags;
    let cap = CAPS.map(|a| alpha.min(m.rd8(a.at())));
    let diffuse = u32::from(cap[0]) << 16 | u32::from(cap[1]) << 8 | u32::from(cap[2]);
    rec[R_DIFFUSE..R_DIFFUSE + 4].fill(diffuse);
    // the specular words are the record's from before (draw_sprite leaves them)
    for k in 0..4 {
        rec[R_SPECULAR + k] = m.rd32(REC.at() + 4 * (R_SPECULAR + k) as u32);
    }
    rec[R_74] = u32::from(alpha & 0xfe) << 23;
    for (k, b) in cap.iter().enumerate() {
        rec[R_CAPS + k] = u32::from_ne_bytes([*b; 4]);
    }
    let page = m.rd8(t + 0x18);
    // add_quad: a z not above 0 takes the near split
    if zf as i32 <= 0 {
        return Err(Why::Near);
    }
    if m.rd32(RECORD_COUNT.at()) >= RECORD_FULL {
        return Err(Why::Full);
    }
    let tris = add_poly(&mut rec, page);
    rec[R_PAGE] = u32::from(page & 0x1f);
    let screen = [sx, sy];
    let flares = flares(flags, screen);
    Ok(Plan::Drawn(Sprite { rec, screen, rot, tris, flares }))
}

/// add_poly 0x459a20 for the sprite's flags (0x20 always, maybe 0x40, 0x800, 0x10000): the
/// two triangles and the marker's flags and page, None when culled; the record changed as
/// add_poly changes it.
fn add_poly(rec: &mut [u32; 0x22], page: u8) -> Option<([Tl; 6], u32, u8)> {
    let flags = rec[R_FLAGS];
    let f = |i: usize| f32::from_bits(rec[i]);
    let beyond = |i: usize, test: &dyn Fn(f32) -> bool| (0..4).all(|k| test(f(i + k)));
    let (l, r, t, b) = (f32_at(LEFT.at()), f32_at(RIGHT.at()), f32_at(TOP.at()), f32_at(BOTTOM.at()));
    // fcomp: an unordered x counts as below
    if beyond(R_X, &|x| !(x >= l)) || beyond(R_X, &|x| x > r) || beyond(R_Y, &|y| !(y >= t)) || beyond(R_Y, &|y| y > b) {
        return None;
    }
    if flags & 0x40 != 0 {
        let near = f64_at(NEAR_40.at());
        if beyond(R_Z, &|z| !(f64::from(z) >= near)) {
            return None;
        }
    }
    let one = f64_at(ONE.at());
    let far: [bool; 4] = std::array::from_fn(|k| f64::from(f(R_Z + k)) >= one);
    for (k, far) in far.into_iter().enumerate() {
        if far {
            rec[R_Z + k] = 0x3f7f_be77;
        }
    }
    let f = |i: usize| f32::from_bits(rec[i]);
    let bias = f64::from(f32_at(RHW_BIAS.at()));
    let view_x = (mem().rd32(VIEW.at()) != 2).then(|| f32_at(VIEW_X.at()));
    let additive = flags & 0x10000 != 0;
    let q: [Tl; 4] = std::array::from_fn(|k| {
        let x = f(R_X + k);
        let x = view_x.map_or(x, |v| (f64::from(x) + f64::from(v)) as f32);
        let z = f(R_Z + k);
        let rhw = (one / (bias + f64::from(z))) as f32;
        let d = rec[R_DIFFUSE + k] | 0xff00_0000;
        let (d, s) = if additive { ((d & 0x00ff_ffff) | 0x7f00_0000, 0) } else { (d, rec[R_SPECULAR + k] & 0xff00_0000) };
        let d = if flags & NO_ALPHA != 0 { d & 0x00ff_ffff } else { d };
        [x.to_bits(), rec[R_Y + k], z.to_bits(), rhw.to_bits(), d, s, rec[R_U + k], rec[R_V + k]]
    });
    if additive || flags & NO_ALPHA != 0 {
        rec[R_SPECULAR..R_SPECULAR + 4].fill(0xff00_0000);
    }
    Some(([q[0], q[1], q[2], q[0], q[2], q[3]], flags, page & 0x1f))
}

/// The lens-flare entries the sprite at `screen` adds (by its flags), as add_quad's caller.
fn flares(flags: u32, screen: [f32; 2]) -> [Option<(u16, u16)>; 2] {
    let m = mem();
    let zero = f32_at(ZERO.at());
    let max = FLARE_MAX.map(|a| f32_at(a.at()));
    let [x, y] = screen;
    let inside = x >= zero && x < max[0] && y >= zero && y < max[1];
    FLARES.map(|(bit, _, count, most)| {
        if flags & bit == 0 || !inside || m.rd32(count.at()) as i32 >= most as i32 {
            return None;
        }
        let dx = f64::from(f32_at(CENTRE[0].at())) - f64::from(x);
        let dy = f64::from(f32_at(CENTRE[1].at())) - f64::from(y);
        let dist = (dx * f64::from(dx as f32) + dy * dy).sqrt();
        if !(dist < f64::from(f32_at(FLARE_RADIUS.at()))) {
            return None;
        }
        Some((float_to_int(f64::from(x)) as u16, float_to_int(f64::from(y)) as u16))
    })
}

/// Writes what draw_sprite leaves in the game's memory and appends its triangles.
fn apply(c: &mut Cpu, s: &Sprite, back: [f32; 3]) {
    let m = mem();
    let rec = REC.at();
    for (k, w) in s.rec[..R_PAGE].iter().enumerate() {
        m.wr32(rec + 4 * k as u32, *w);
    }
    m.wr8(rec + 0x84, s.rec[R_PAGE] as u8);
    m.wr32(REC_PTR.at(), rec);
    m.wr32(SCREEN.at(), s.screen[0].to_bits());
    m.wr32(SCREEN.at() + 4, s.screen[1].to_bits());
    if let Some((x, a)) = s.rot {
        m.wr32(ROT_SCRATCH.at(), x);
        m.wr16(ROT_ANGLE.at(), a);
    }
    if let Some((t, flags, page)) = &s.tris {
        trails::append(c, t, *flags, *page, &[back]);
    }
    for ((_, list, count, _), e) in FLARES.iter().zip(&s.flares) {
        if let Some((x, y)) = e {
            let n = m.rd32(count.at());
            let at = list.at() + 8 * n;
            m.wr16(at, *x);
            m.wr16(at + 2, *y);
            m.wr32(at + 4, 1);
            m.wr32(count.at(), n + 1);
        }
    }
    m.wr32(ON_TOP.at(), 0);
}

thread_local! {
    static PLACES: std::cell::RefCell<trails::Places> = std::cell::RefCell::new(Default::default());
}

/// For a picture that is recorded (`d3d::recording`, to be drawn again in between): from where
/// the sprite is to where it was a logic frame before, 0 when that is not known. A sprite is
/// found again by its caller and the address of its place (measured at the savestate: nearly
/// all that move; places on the stack are the caller's own sums).
fn back(c: &Cpu) -> [f32; 3] {
    if !win32::platform::d3d::recording() {
        return [0.0; 3];
    }
    let m = mem();
    let esp = c.r[ESP];
    let (ret, p) = (m.rd32(esp), m.rd32(esp + 4));
    if p.wrapping_sub(esp.wrapping_sub(0x1_0000)) < 0x11_0000 {
        return [0.0; 3];
    }
    let pos = [0, 4, 8].map(|o| f32_at(p + o));
    PLACES.with_borrow_mut(|s| s.back([ret, p, 0, 0, 0, 0], pos))
}

/// draw_sprite 0x462b10 (cdecl: place, angle word, alpha byte, type; plain ret).
pub fn draw_sprite(c: &mut Cpu) {
    static CHECK: OnceLock<bool> = OnceLock::new();
    let counted = match plan(c) {
        Err(why) => {
            call_original(c, DRAW_SPRITE.at());
            why as usize
        }
        Ok(p) if *CHECK.get_or_init(|| recomp::config::arg_on("CHECK_SPRITES")) => check(c, &p),
        Ok(p) => {
            let saved = c.r;
            let counted = match &p {
                Plan::Nothing => CULLED,
                Plan::Hidden => {
                    mem().wr32(ON_TOP.at(), 0);
                    CULLED
                }
                Plan::Drawn(s) => {
                    let back = back(c);
                    apply(c, s, back);
                    if s.tris.is_some() { DRAWN } else { CULLED }
                }
            };
            for r in [3, 5, 6, 7] {
                c.r[r] = saved[r];
            }
            c.r[ESP] = saved[ESP] + 4;
            counted
        }
    };
    COUNTS[counted].fetch_add(1, Ordering::Relaxed);
}

/// `--check-sprites` totals: matches, mismatches, flushed in between (not compared).
static CHECKED: [AtomicU32; 3] = [const { AtomicU32::new(0) }; 3];

thread_local! {
    static CHECK_SAID: Cell<Option<Instant>> = const { Cell::new(None) };
}

/// Runs the original and compares what it wrote with the plan.
fn check(c: &mut Cpu, p: &Plan) -> usize {
    let m = mem();
    let before = m.rd32(RECORD_COUNT.at());
    let tris = match p {
        Plan::Drawn(s) => s.tris.as_ref(),
        _ => None,
    };
    let bin = tris.map(|(_, f, pg)| hook::bin_of(*f, *pg));
    let bin_count = |b: u32| m.rd16(BIN_COUNTS.at() + 2 * b);
    let in_bin = bin.map(bin_count);
    let flare_counts = FLARES.map(|(_, _, n, _)| m.rd32(n.at()));
    let on_top = m.rd32(ON_TOP.at());
    call_original(c, DRAW_SPRITE.at());
    let after = m.rd32(RECORD_COUNT.at());
    let mut bad: Vec<String> = Vec::new();
    let mut flushed = false;
    match p {
        Plan::Nothing => {
            if after != before || m.rd32(ON_TOP.at()) != on_top {
                bad.push("nothing planned, something written".into());
            }
        }
        Plan::Hidden => {
            if after != before || m.rd32(ON_TOP.at()) != 0 {
                bad.push("hidden planned, record or on-top differ".into());
            }
        }
        Plan::Drawn(s) => {
            let rec = REC.at();
            let theirs: [u32; R_PAGE] = std::array::from_fn(|k| m.rd32(rec + 4 * k as u32));
            if theirs[..] != s.rec[..R_PAGE] || u32::from(m.rd8(rec + 0x84)) != s.rec[R_PAGE] {
                bad.push(format!("record\n  rust {:08x?}\n  game {:08x?} page {}", &s.rec, theirs, m.rd8(rec + 0x84)));
            }
            let screen = [m.rd32(SCREEN.at()), m.rd32(SCREEN.at() + 4)];
            if screen != s.screen.map(f32::to_bits) {
                bad.push("screen place".into());
            }
            if let Some((x, a)) = s.rot
                && (m.rd32(ROT_SCRATCH.at()), m.rd16(ROT_ANGLE.at())) != (x, a)
            {
                bad.push("rotation scratch".into());
            }
            for (k, ((_, list, count, _), e)) in FLARES.iter().zip(&s.flares).enumerate() {
                let n = m.rd32(count.at());
                let want = flare_counts[k] + u32::from(e.is_some());
                if n != want {
                    bad.push(format!("flare list {k}: count {n}, planned {want}"));
                } else if let Some((x, y)) = e {
                    let at = list.at() + 8 * (n - 1);
                    if (m.rd16(at), m.rd16(at + 2), m.rd32(at + 4)) != (*x, *y, 1) {
                        bad.push(format!("flare list {k} entry"));
                    }
                }
            }
            match &s.tris {
                None if after != before => bad.push("culled planned, a record added".into()),
                None => {}
                Some(_) if after != before + 1 => flushed = true,
                Some((t, flags, page)) => {
                    let r = RECORDS.at() + 0x8c * before;
                    let ours = [t[0], t[1], t[2], t[5]];
                    let theirs: [Tl; 4] =
                        std::array::from_fn(|n| std::array::from_fn(|w| m.rd32(r + 0x20 * n as u32 + 4 * w as u32)));
                    let head = (m.rd32(r + 0x80), m.rd16(r + 0x84), m.rd16(r + 0x86));
                    let b = bin.unwrap_or(0);
                    let listed = m.rd32(BIN_LISTS.at() + 4 * (b * BIN_MAX + u32::from(in_bin.unwrap_or(0)))) == r;
                    if ours != theirs {
                        bad.push(format!("quad\n  rust {ours:08x?}\n  game {theirs:08x?}"));
                    }
                    if head != (*flags, 4, u16::from(*page)) || !listed || bin_count(b) != in_bin.unwrap_or(0) + 1 {
                        bad.push(format!("head {head:x?} planned ({flags:x}, 4, {page}), listed {listed}"));
                    }
                }
            }
        }
    }
    let k = if flushed {
        2
    } else if bad.is_empty() {
        0
    } else {
        static SHOWN: AtomicU32 = AtomicU32::new(0);
        if SHOWN.fetch_add(1, Ordering::Relaxed) < 5 {
            eprintln!("check sprites: mismatch: {}", bad.join("; "));
        }
        1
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
        eprintln!("check sprites: matches {}, mismatches {}, flushed between {}", n[0], n[1], n[2]);
    }
    DRAWN
}

/// `--sample`: the counts since the last line.
pub(super) fn sample_line() -> String {
    let n = COUNTS.each_ref().map(|a| a.swap(0, Ordering::Relaxed));
    let fell: Vec<String> =
        WHY_NAMES.iter().zip(n).filter(|(_, k)| *k > 0).map(|(w, k)| format!("{w} {k}")).collect();
    format!(
        "gpu sprites: drawn {}, culled {}, fallback: {}{}",
        n[DRAWN],
        n[CULLED],
        if fell.is_empty() { "none".into() } else { fell.join(", ") },
        PLACES.with_borrow_mut(trails::Places::sample_part)
    )
}
