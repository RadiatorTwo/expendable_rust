//! Environment bump mapping, the effect the Matrox G400 version (GOG 1999-07) draws, for every
//! game version (setting "Matrox bump mapping", `d3d::ENV_BUMP`; not the game's own option
//! BumpMapping, the ground's tracks, `ground_quad_bump` 0x412200).
//!
//! Which faces: those whose record carries flag 0x10000000. The face handler of opcode 1
//! (0x4458b0) sets it for objects drawn with the second UV set ([0x548520]); every version
//! has it. The triangle binner (0x458db0) puts such a face with a page below 0x20 into bin
//! 0x148 + page when bump mapping is on; the G400 version has that on and draws those bins
//! (its 0x457330), the others leave it off and draw the faces plainly. Here the binner marks
//! the face it stored (`d3d::ENV_BUMP_MARK`), and the Direct3D layer adds the stages.
//!
//! How (the G400 version's bin setup 0x457330 and 0x457970): the page's texture with a bump
//! map (heights from `envbumps\<its file>`, or the texture's own grey without that file); an
//! env map laid over the 640 x 480 screen, read at (x + light x * s, y + light y * s), the
//! light two springs stepped once a logic tick (0x458270); pages 0..15 add `pcx\emap3.pcx`
//! (offsets turned by 3.2, s 0.5), pages 16..31 multiply `pcx\emap2.pcx` four times (4.0,
//! s 2.5), the water (page 0x1e, drawn with the frame `pcx\px00NN.pcx` of slot 0x20 +
//! frame) adds `pcx\emap.pcx` (0.8 w + 2.3, w a third spring; s 0.2). Versions without the
//! env maps get look-alikes (`made_map`).
//!
//! The water's surface comes from ground_quads (0x416680) as quads, by the cell's kind (the
//! high nibble of a byte in the level's 256 x 256 map at [0x1d46980]). The G400 version
//! - makes every kind but 1..5 and 9..12 kind 8 when a level is loaded (its 0x422a45), so the
//!   cloud mirror (kinds 6 and 14) becomes the animated water: `water_kinds` does it once a
//!   logic tick (the map may come from a savestate), and the setting turned off shows in the
//!   next level;
//! - gives kinds 1..4, 8 and 9..12 the flags 0x100040a1 (the others 0x10881, additive), and
//!   its add_quad splits a quad with the bump flag into triangles for the binner, with
//!   config.txt's MultiTextureMode the bump flag ([0x4a5bd0]): `add_quad` does the same.

use recomp::rt::{Cpu, call_original};
use recomp::ver::Us;
use std::cell::Cell;
use std::sync::Arc;
use win32::platform::d3d::{self, ENV_BUMP, ENV_BUMP_MARK, EnvBump};
use win32::platform::options::Row;
use win32::platform::{arg, cstr, ddraw, host_path, mem};

/// load_texture(name, slot, kind): a texture file into texture slot `slot` (cdecl).
pub const LOAD_TEXTURE: Us = Us(0x4575e0);
/// ground_animate: once a logic tick.
pub const GROUND_ANIMATE: Us = Us(0x40f010);
/// The triangle binner (cdecl, one screen record): stores the face and puts it into its bin.
pub const BIN_TRIANGLE: Us = Us(0x458db0);

/// add_quad (cdecl, one quad template): whole quads go on to add_poly, not to the binner.
pub const ADD_QUAD: Us = Us(0x458570);
/// add_tri (cdecl, one record): a triangle through the near clip to the binner.
const ADD_TRI: Us = Us(0x4599d0);
/// config.txt's MultiTextureMode: the bump flag (0x10000000) or 0 (keys change it, 0x418834).
const MULTITEXTURE: Us = Us(0x4a5bd0);
/// The pointer to the level's map of water kinds (a byte a cell: the kind << 4, flips below).
const KIND_MAP: Us = Us(0x1d46980);
/// The kinds the G400 version keeps; every other becomes kind 8.
const KINDS_KEPT: u16 = 0b0001_1110_0011_1110;
/// ground_quads' template for the water's surface.
const WATER_QUAD: Us = Us(0x1c6e5e0);
/// A quad template's flags, specular colours (4) and page, its size, and the corner arrays
/// (x, y, z, u, v, diffuse, specular; 4 dwords each).
const QUAD_FLAGS: u32 = 0x50;
const QUAD_SPECULAR: u32 = 0x64;
const QUAD_PAGE: u32 = 0x84;
const QUAD_SIZE: u32 = 0x89;
const QUAD_ARRAYS: [u32; 7] = [0, 0x10, 0x20, 0x30, 0x40, 0x54, 0x64];
/// The water's page, its flags in the versions without the effect and in the G400 version.
const WATER_PAGE: u8 = 0x1e;
const WATER_PLAIN: u32 = 0x10881;
const WATER_BUMP: u32 = 0x1000_40a1;

/// draw_model_2's cdecl entry (place, angles, model, scale, colour), which runs on into it.
pub const DRAW_MODEL_2_ENTRY: Us = Us(0x44e260);
/// Where the object loop (0x42f100) calls it for an object's one-colour pass, the loop's
/// objects (by the index at the loop's [esp + 0x18]) and the flag word the face handler reads.
const OBJECT_PASS_RETURN: Us = Us(0x42f913);
const OBJECTS: Us = Us(0x1bc2320);
const OBJECT_FLAG: Us = Us(0x548520);

/// The record store and its count (as `gpu::hook`'s): 0x8c bytes a record, four corners of
/// 0x20 bytes (the diffuse colour at +0x10), the flags at +0x80, the page at +0x86.
const RECORDS: Us = Us(0x55bd08);
const RECORD_COUNT: Us = Us(0x5485e0);
/// In the screen record handed to the binner: the flags and the page.
const FLAGS_AT: u32 = 0x50;
const PAGE_AT: u32 = 0x84;
const BUMP_FLAG: u32 = 0x1000_0000;
const UNTEXTURED: u32 = 0x400_0000;

/// The first water frame's slot; the frames are 32.
const WATER_SLOTS: u32 = 0x20;

/// D3DTOP: the env map added, or multiplied four times.
const ADD: u32 = 7;
const MODULATE4X: u32 = 6;

/// Env maps: the water's, pages 16..31's, pages 0..15's (`d3d::set_env_map`).
const MAPS: [&str; 3] = ["pcx\\emap.pcx", "pcx\\emap2.pcx", "pcx\\emap3.pcx"];

thread_local! {
    static MAPS_SET: Cell<bool> = const { Cell::new(false) };
    /// springs (place, speed): the water's matrix (0x120fb44, 0x4b1e5c), the light's x
    /// (0x4b1e60, 0x4b1e68) and y (0x4b1e6c, 0x4b1e74), with their pulls
    static SPRINGS: Cell<[(f32, f32); 3]> = const { Cell::new([(0.0, 0.2), (20.0, 5.0), (25.0, 2.0)]) };
}
const PULLS: [f32; 3] = [0.02, 0.1, 0.029];

/// load_texture: the textures it wrote get their bump map, if the slot is a page or a water
/// frame.
pub fn load_texture(c: &mut Cpu) {
    let (name, slot) = (cstr(arg(c, 0)), arg(c, 1));
    let since = ddraw::stamp_now();
    call_original(c, LOAD_TEXTURE.at());
    let Some((env, op, scale, light)) = kind(slot) else {
        return;
    };
    if !MAPS_SET.replace(true) {
        for (k, file) in MAPS.iter().enumerate() {
            let (w, h, px) = pcx(file).map_or_else(|| made_map(k), |p| (p.w, p.h, p.rgba()));
            d3d::set_env_map(k, w, h, px);
        }
    }
    let heights = pcx(&format!("envbumps\\{name}")).map(|p| (p.w, p.h, Arc::from(p.grey())));
    for s in ddraw::textures_since(since) {
        let bump = EnvBump {
            heights: heights.clone(),
            env,
            op,
            scale,
            light,
        };
        d3d::set_env_bump(s, Some(bump));
    }
}

/// A texture slot's bump mapping (env map, D3DTOP, matrix diagonal, light scale).
fn kind(slot: u32) -> Option<(usize, u32, Option<f32>, f32)> {
    match slot {
        s if (WATER_SLOTS..WATER_SLOTS + 32).contains(&s) => Some((0, ADD, None, 0.2)),
        0..0x10 => Some((2, ADD, Some(3.2), 0.5)),
        0x10..WATER_SLOTS => Some((1, MODULATE4X, Some(4.0), 2.5)),
        _ => None,
    }
}

/// The triangle binner: a face with the bump flag and a page is marked in the record it
/// stored (its corners' diffuse alpha 0xff made `ENV_BUMP_MARK`).
pub fn bin_triangle(c: &mut Cpu) {
    let m = mem();
    let screen = arg(c, 0);
    let (flags, page) = (m.rd32(screen + FLAGS_AT), m.rd8(screen + PAGE_AT));
    let wanted = flags & BUMP_FLAG != 0 && flags & UNTEXTURED == 0 && page < 0x20 && ENV_BUMP.get();
    let before = m.rd32(RECORD_COUNT.at());
    call_original(c, BIN_TRIANGLE.at());
    if !wanted {
        return;
    }
    // the record it stored: the next one, or the first after a flush
    let after = m.rd32(RECORD_COUNT.at());
    if after != before + 1 && after != 1 {
        return;
    }
    let rec = RECORDS.at() + 0x8c * (after - 1);
    // the store as known (versions whose data moved: nothing)
    if m.rd32(rec + 0x80) & !BUMP_FLAG != flags & !BUMP_FLAG || m.rd16(rec + 0x86) != u16::from(page) {
        return;
    }
    // (the bump bins draw opaque whatever the face's alpha: `d3d` gives them their state)
    for a in [0, 1, 2].map(|k| rec + 0x20 * k + 0x10) {
        m.wr32(a, m.rd32(a) & 0x00ff_ffff | ENV_BUMP_MARK << 24);
    }
}

/// Is the water ours to draw as the G400 version does (that version does it itself)?
fn water_bump() -> bool {
    ENV_BUMP.get() && mem().rd32(MULTITEXTURE.at()) == BUMP_FLAG && recomp::ver::name() != crate::GOG_1999_07
}

/// The level's water kinds as the G400 version makes them at a level's start (its loop
/// leaves the last cell out too).
fn water_kinds() {
    let m = mem();
    let map = m.rd32(KIND_MAP.at());
    if map < 0x1_0000 || !water_bump() {
        return;
    }
    for a in map..map + 0xffff {
        let b = m.rd8(a);
        if KINDS_KEPT >> (b >> 4) & 1 == 0 {
            m.wr8(a, 0x80 | b & 0xf);
        }
    }
}

/// add_quad: a quad of the water's surface as the G400 version hands it on, with its flags
/// and as two triangles (corners 0, 1, 2 and 0, 2, 3) for the binner, which marks them.
pub fn add_quad(c: &mut Cpu) {
    let m = mem();
    let quad = arg(c, 0);
    let water = quad == WATER_QUAD.at()
        && m.rd8(quad + QUAD_PAGE) == WATER_PAGE
        && m.rd32(quad + QUAD_FLAGS) == WATER_PLAIN
        && ENV_BUMP.get()
        && water_bump();
    if !water {
        return call_original(c, ADD_QUAD.at());
    }
    let esp = c.r[recomp::rt::ESP];
    // a copy below the stack for each triangle (the binner changes its record)
    let copy = esp - 0x100;
    c.r[recomp::rt::ESP] = copy;
    for second in [false, true] {
        for k in 0..QUAD_SIZE {
            m.wr8(copy + k, m.rd8(quad + k));
        }
        m.wr32(copy + QUAD_FLAGS, WATER_BUMP);
        for k in 0..4 {
            // no fog, no colour (the template's is another quad's)
            m.wr32(copy + QUAD_SPECULAR + 4 * k, 0xff00_0000);
        }
        // kind 8's tiles (32 texels of a 256 page, from tables): the G400 version's tables have
        // the last tile of a row a texel earlier (95.5 for 96.5), without which a line shows
        // where a row of tiles ends
        for a in [0x30, 0x40] {
            for k in 0..4 {
                let t = f32::from_bits(m.rd32(copy + a + 4 * k)) * 256.0;
                if t == 96.5 || t == 127.5 {
                    m.wr32(copy + a + 4 * k, ((t - 1.0) / 256.0).to_bits());
                }
            }
        }
        if second {
            for a in QUAD_ARRAYS {
                m.wr32(copy + a + 4, m.rd32(copy + a + 8));
                m.wr32(copy + a + 8, m.rd32(copy + a + 12));
            }
        }
        win32::platform::guest_call(c, ADD_TRI.at(), &[copy]);
    }
    // the return address taken, as add_quad's own ret does
    c.r[recomp::rt::ESP] = esp + 4;
}

/// draw_model_2 from the object loop: the object's bump bit (+0x14 bit 0x20) as the faces'
/// flag 0x10000000, as the G400 version's loop sets it there (0x42fa77..0x42fa86 of that
/// version; the others set it only for the lit pass). The loop clears it after the call.
pub fn draw_model_2_entry(c: &mut Cpu) {
    let m = mem();
    let esp = c.r[recomp::rt::ESP];
    if ENV_BUMP.get() && recomp::ver::name() != crate::GOG_1999_07 && m.rd32(esp) == OBJECT_PASS_RETURN.at() {
        // the caller's frame: its esp before the five arguments and the return address
        let index = m.rd32(esp + 4 + 0x14 + 0x18);
        let object = m.rd32(OBJECTS.at() + 4 * index);
        if object >= 0x1_0000 {
            m.wr32(OBJECT_FLAG.at(), u32::from(m.rd8(object + 0x14) & 0x20) << 23);
        }
    }
    call_original(c, DRAW_MODEL_2_ENTRY.at());
}

/// ground_animate: the springs a step on (water and light, as 0x458270).
pub fn ground_animate(c: &mut Cpu) {
    let mut s = SPRINGS.get();
    for ((w, v), pull) in s.iter_mut().zip(PULLS) {
        if *w > 0.0 {
            *v -= pull;
        } else if *w < 0.0 {
            *v += pull;
        }
        *w += *v;
    }
    SPRINGS.set(s);
    water_kinds();
    d3d::set_water_scale(0.8 * s[0].0 + 2.3);
    d3d::set_env_light(s[1].0 * 0.5, s[2].0 * 0.5);
    call_original(c, GROUND_ANIMATE.at());
}

/// Its row in the settings menu (F10).
pub fn row() -> Row {
    Row::on_off(
        "Matrox bump mapping",
        "Shine and ripples as the Matrox G400 drew them (not Options' bump mapping)",
        || ENV_BUMP.get(),
        |v| ENV_BUMP.set(v),
    )
}

/// Its strength's row (100 %: as the G400 drew it).
pub fn strength_row() -> Row {
    Row::slider(
        "Matrox bump strength",
        "How strong the Matrox bump mapping shows; 100 %: as the G400 drew it",
        d3d::ENV_BUMP_STRENGTHS,
        "%",
        d3d::env_bump_strength,
        d3d::set_env_bump_strength,
    )
}

/// An 8-bit PCX picture: its size, colour indices and palette (RGB).
struct Pcx {
    w: u32,
    h: u32,
    index: Vec<u8>,
    palette: Vec<[u8; 3]>,
}

impl Pcx {
    fn rgba(&self) -> Vec<u32> {
        self.index
            .iter()
            .map(|&i| {
                let [r, g, b] = self.palette[i as usize];
                r as u32 | (g as u32) << 8 | (b as u32) << 16 | 0xff00_0000
            })
            .collect()
    }

    /// Each texel's grey, (r + g + b) / 3, as that version takes heights.
    fn grey(&self) -> Vec<u8> {
        self.index
            .iter()
            .map(|&i| {
                let [r, g, b] = self.palette[i as usize];
                ((r as u32 + g as u32 + b as u32) / 3) as u8
            })
            .collect()
    }
}

/// A game file as a PCX picture (8 bits, one plane, run-length coded), if it is one.
fn pcx(file: &str) -> Option<Pcx> {
    let d = std::fs::read(host_path(file)).ok()?;
    let word = |k: usize| u16::from_le_bytes([d[k], d[k + 1]]) as u32;
    if d.len() < 128 + 769 || d[0] != 10 || d[3] != 8 || d[65] != 1 {
        return None;
    }
    let (w, h, line) = (word(8) - word(4) + 1, word(10) - word(6) + 1, word(66) as usize);
    let mut rows = Vec::with_capacity(line * h as usize);
    let mut k = 128;
    while rows.len() < line * h as usize && k < d.len() {
        let b = d[k];
        k += 1;
        if b >= 0xc0 {
            let v = *d.get(k)?;
            k += 1;
            rows.extend(std::iter::repeat_n(v, (b & 0x3f) as usize));
        } else {
            rows.push(b);
        }
    }
    rows.resize(line * h as usize, 0);
    let index = rows.chunks(line).flat_map(|r| r[..w as usize].iter().copied()).collect();
    // the palette after a 12 at 769 bytes from the end; without one, grey
    let p = d.len() - 769;
    let palette = if d[p] == 12 {
        d[p + 1..].chunks(3).map(|c| [c[0], c[1], c[2]]).collect()
    } else {
        (0..=255u8).map(|v| [v, v, v]).collect()
    };
    Some(Pcx { w, h, index, palette })
}

/// Env map `k` made for versions without its file (256 x 256, fitted to the G400 version's):
/// 0 a star of light, 1 a bright disc fading to blue-grey, 2 a dim glow.
fn made_map(k: usize) -> (u32, u32, Vec<u32>) {
    let mut px = Vec::with_capacity(256 * 256);
    for y in 0..256 {
        for x in 0..256 {
            let (dx, dy) = (x as f32 - 127.5, y as f32 - 127.5);
            let r = (dx * dx + dy * dy).sqrt();
            let edge = ((128.0 - r) / 16.0).clamp(0.0, 1.0);
            let (g, blue) = match k {
                0 => {
                    let core = 90.0 * (-(r / 16.0).powi(2)).exp() + 75.0 * (-r / 55.0).exp();
                    let ray = |d: f32| (-(d / 2.0).powi(2)).exp();
                    let rays = 60.0 * (-r / 50.0).exp() * ray(dx.abs()).max(ray(dy.abs()));
                    let g = (core + rays) * edge;
                    (g, g)
                }
                1 => {
                    let g = (250.0 - 1.3 * r).max(60.0);
                    (g, g + 13.0 * (r / 128.0).min(1.5))
                }
                _ => {
                    let g = 86.0 * (-r / 55.0).exp() * edge;
                    (g, g)
                }
            };
            let (g, blue) = (g.clamp(0.0, 255.0) as u32, blue.clamp(0.0, 255.0) as u32);
            px.push(g | g << 8 | blue << 16 | 0xff00_0000);
        }
    }
    (256, 256, px)
}
