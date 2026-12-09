//! The hooks on `draw_model` (0x44d6a0) and `draw_model_2` (0x44e270): a model drawn by the GPU.
//!
//! The game's own visibility test (0x44450c) and light preparation (0x443edc) still run, so
//! every global later drawing reads is written as before (Task 0 of the GPU models plan). The
//! model's faces are uploaded once (`model::parse`), and each of its groups goes into the
//! game's state bin as one marker triangle (`mesh::marker`): the flush (0x45a020) copies the
//! bins' records as they are into its draws, and `d3d::draw` puts the registered mesh draw
//! in the marker's place, in the bins' order and under their state. Anything not handled runs
//! the game's own function (`call_original`); `--gpu-models off` always does.

use super::model::{self, Uv};
use recomp::rt::{Cpu, ESP};
use recomp::ver::Us;
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Instant;
use win32::platform::mesh::{self, DOUBLE_SIDED, Light, MeshVertex, Object, Proj};
use win32::platform::{d3d, guest_call, mem};

const DRAW_MODEL_2: Us = Us(0x44e270);

/// Model pointers and radii (floats) by index.
const MODEL_DATA: Us = Us(0x1b31640);
const MODEL_RADIUS: Us = Us(0x1b2f340);
/// draw_model's flags, left behind for later drawing (0x444730, 0x443edc).
const MODEL_FLAGS: Us = Us(0x12763c0);
/// One-shot globals that switch the face tables (or add a turn): the game's own code then.
const ONE_SHOTS: [Us; 4] = [Us(0x54853c), Us(0x548510), Us(0x548530), Us(0x548514)];
/// One-shot: faces drawn from both sides; draw_model clears it on every path.
const DOUBLE_SIDED_FLAG: Us = Us(0x548538);
/// Faces carry a second UV set (cleared by 0x44450c unless 0x54851c).
const SECOND_UV: Us = Us(0x548520);
/// 0x445298's variants: colour scaled per normal (0x124bfb4), players' and bodies' colour
/// and turn (0x548534 == 2).
const NORMAL_SCALE: Us = Us(0x124bfb4);
const LIGHT_VARIANT: Us = Us(0x548534);
/// Not 0: another renderer (0x458710 / 0x45ac30) instead of the bins.
const ALT_RENDERER: Us = Us(0x7c30c8);
/// Not 0 (set by 0x4568f0): 0x458db0 turns every non-additive 0x4000 face additive (0x459065).
const ALL_ADDITIVE: Us = Us(0x55bd00);

/// model_visible: eax place, ST(0) radius (popped), edx the camera's angles; 16 bytes reserved.
const MODEL_VISIBLE: Us = Us(0x44450c);
const CAMERA_ANGLES: Us = Us(0x212bc80);
/// What draw_model / draw_model_2 compare visible × scale with (0.0).
const CULL_ZERO: Us = Us(0x216da00);
const CULL_ZERO_2: Us = Us(0x216da18);
/// light_prepare: eax light record, edx the object's place (ecx its angles); 16 bytes reserved.
const LIGHT_PREPARE: Us = Us(0x443edc);
const LIGHTS: Us = Us(0x125eae0);
const LIGHT_COUNT: Us = Us(0x125fdac);
const LIGHT_SIZE: u32 = 0x4a;
/// The picked lights (record pointers, nearest first; a 5th slot after them) and their count.
const PICKED: Us = Us(0x125eac0);
const PICKED_COUNT: Us = Us(0x125ead4);
/// The ambient (words) and draw_model's copies of it.
const AMBIENT: [Us; 3] = [Us(0x4a5bd4), Us(0x4a5bd8), Us(0x4a5bdc)];
const AMBIENT_COPY: [Us; 3] = [Us(0x125ea90), Us(0x125ea94), Us(0x548518)];
/// R(angles) as 0x401040 builds it: (out 3x3 floats, angles 3 words), cdecl.
const ROTATION: Us = Us(0x401040);
/// The camera: its matrix (3x3 floats, rows) and place, as set_camera left them.
const CAMERA_MATRIX: Us = Us(0x1f6bbe0);
const CAMERA_POS: Us = Us(0x20abc60);
/// The projection: screen centre, the scale table (T[0] = 1.4 at 0x1febc5c), depth scales.
const CENTRE_X: Us = Us(0x20abc6c);
const CENTRE_Y: Us = Us(0x20abc58);
const PROJ_SCALE: Us = Us(0x1febc5c);
const DEPTH_SCALE: Us = Us(0x216d9d8);
const DEPTH_SCALE_2: Us = Us(0x216da04);
/// The near plane in sz (the original clips at z <= 0).
const NEAR: f32 = 1.5e-5;
/// The fog table: a dword by int z at + 4 (z + 0xffff), the alpha in its top byte.
const FOG_TABLE: Us = Us(0x1dbeee0);

/// The bins (0x458db0): records (0x8c bytes), their count, the lists (7000 a bin) and their
/// counts (345 words), a second count cleared with them, the flush.
const RECORDS: Us = Us(0x55bd08);
const RECORD_COUNT: Us = Us(0x5485e0);
const RECORD_MAX: u32 = 18000;
const BIN_LISTS: Us = Us(0x7c3728);
const BIN_COUNTS: Us = Us(0x11878b0);
const BIN_MAX: u32 = 7000;
const BINS: u32 = 345;
const COUNT_B: Us = Us(0x1187b68);
const FLUSH: Us = Us(0x45a020);

/// Shadows (draw_model's block 0x44df7a..0x44e22d): the option (how many lights cast them,
/// 0x41c270 sets it every tick from ShadowStyle 0x538a7c and DetailLevel 0x538af8).
const SHADOW_OPTION: Us = Us(0x4a5bb4);
/// The shadow lights (picked lights, nearest first) and their count.
const SHADOW_LIGHTS: Us = Us(0x125eaa0);
const SHADOW_COUNT: Us = Us(0x125eab4);
/// A light casts shadows when its direction's y is above this (0.1).
const SHADOW_MIN_Y: Us = Us(0x216d9ec);
/// The shadow's place (3 floats) and its height above the ground (a float after it).
const SHADOW_PLACE: Us = Us(0x124bfa0);
const SHADOW_HEIGHT: Us = Us(0x124bfac);
/// What the block adds to y before it asks for the ground height (10000), and the y it gives
/// the moved place before asking again.
const SHADOW_LIFT: Us = Us(0x216d9e8);
const SHADOW_LIFT_2: Us = Us(0x216d9e4);
/// ground_height: (place in, place out: y written), cdecl.
const GROUND_HEIGHT: Us = Us(0x40eb50);
/// What the shadow code reads of the model: vertex count, the vertex pointers (two, the same
/// here), the face list; it writes its screen corners from 0x1276408 = 0x1281fa0 on.
const VERTEX_COUNT: Us = Us(0x12763e0);
const VERTEX_READ: Us = Us(0x12996a0);
const VERTEX_READ_2: Us = Us(0x125ea70);
const FACE_READ: Us = Us(0x12996a4);
const SCREEN_WRITE: Us = Us(0x1276408);
const SCREEN: Us = Us(0x1281fa0);
/// The fog write pointer (0x128db20 on, a dword a vertex): only 0x448090's SSE path goes on
/// from where draw_model left it.
const FOG_WRITE: Us = Us(0x12763d4);
const FOG_VALUES: Us = Us(0x128db20);
/// The shadow's place less the camera's (3 floats).
const CAMERA_OFFSET: Us = Us(0x12763f0);
/// shadow_transform (0x403cd0 when 0x4d1318): stack place, angles, 0, scale (float), light.
const SHADOW_TRANSFORM: Us = Us(0x448090);
const SHADOW_TRANSFORM_ALT: Us = Us(0x403cd0);
const SHADOW_TRANSFORM_SWITCH: Us = Us(0x4d1318);
/// shadow_faces: eax light, edx 1 from the second shadow on; 8 bytes reserved.
const SHADOW_FACES: Us = Us(0x448698);

/// What draw_model_2 hands its faces (additive, Z writes off).
const FACE_ARG_2: u32 = 0x10800;
const UNTEXTURED: u32 = 0x4000000;

/// Why a model went to the game's own code.
#[derive(Clone, Copy)]
enum Why {
    Off,
    Version,
    OneShot,
    Renderer,
    Additive,
    Variant,
    Model,
    SecondUv,
}

const WHY_NAMES: [&str; 8] = ["off", "version", "one-shot", "renderer", "additive", "variant", "model", "second-uv"];

/// Fallbacks by `Why`, then models drawn and models culled.
static COUNTS: [AtomicU32; 10] = [const { AtomicU32::new(0) }; 10];
const DRAWN: usize = 8;
const CULLED: usize = 9;

/// Bumped by `forget`: the cache is emptied at the next draw.
static GENERATION: AtomicU32 = AtomicU32::new(0);

/// A group of an uploaded model: its vertex range and the bin key the original gives its faces.
struct Part {
    first: u32,
    count: u32,
    texture: u8,
    flags: u32,
    chrome: bool,
}

/// An uploaded model (or one `parse` refused: no parts, `None`).
struct Mesh {
    id: u32,
    parts: Vec<Part>,
}

#[derive(Default)]
struct Cache {
    generation: u32,
    /// by model pointer: (its first 16 bytes, its length, its key)
    by_ptr: HashMap<u32, ([u32; 4], u32, u64)>,
    /// by key (`model::cache_key`)
    meshes: HashMap<u64, Option<std::rc::Rc<Mesh>>>,
    next_id: u32,
    said: Option<Instant>,
}

thread_local! {
    static CACHE: RefCell<Cache> = RefCell::new(Cache::default());
}

/// Models may have changed (a level starts, a savestate was loaded): uploaded meshes are
/// dropped at the next draw.
pub fn forget() {
    GENERATION.fetch_add(1, Ordering::Relaxed);
}

fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| recomp::config::arg("GPU_MODELS").is_none_or(|v| v != "off"))
}

/// The hook: draws the model on the GPU, or runs `f`'s original.
pub fn draw(c: &mut Cpu, f: Us) {
    let saved = c.r;
    let counted = match try_draw(c, f == DRAW_MODEL_2) {
        Ok(culled) => {
            // ebx, ebp, esi, edi as the original keeps them (esp: after its `ret`)
            for r in [3, 5, 6, 7] {
                c.r[r] = saved[r];
            }
            if culled { CULLED } else { DRAWN }
        }
        Err(why) => {
            c.r = saved;
            recomp::rt::call_original(c, f.at());
            why as usize
        }
    };
    COUNTS[counted].fetch_add(1, Ordering::Relaxed);
    report();
}

/// `--sample`: the counts every 2 s.
fn report() {
    static SAMPLE: OnceLock<bool> = OnceLock::new();
    if !*SAMPLE.get_or_init(|| recomp::config::arg_on("SAMPLE")) {
        return;
    }
    let due = CACHE.with_borrow_mut(|k| {
        let due = k.said.is_none_or(|t| t.elapsed().as_secs() >= 2);
        if due {
            k.said = Some(Instant::now());
        }
        due
    });
    if !due {
        return;
    }
    let n = COUNTS.each_ref().map(|a| a.swap(0, Ordering::Relaxed));
    let fell: Vec<String> = WHY_NAMES
        .iter()
        .zip(n)
        .filter(|(_, k)| *k > 0)
        .map(|(w, k)| format!("{w} {k}"))
        .collect();
    eprintln!(
        "gpu models: drawn {}, culled {}, fallback: {}",
        n[DRAWN],
        n[CULLED],
        if fell.is_empty() { "none".into() } else { fell.join(", ") }
    );
}

fn f32_at(a: u32) -> f32 {
    f32::from_bits(mem().rd32(a))
}

fn vec3_at(a: u32) -> [f32; 3] {
    [0, 4, 8].map(|k| f32_at(a + k))
}

/// The model draw without the original. `Ok(true)`: culled. `Err`: nothing that the original
/// would not do again has been done; the registers are put back by the caller, ST(0) is the
/// scale again.
fn try_draw(c: &mut Cpu, second: bool) -> Result<bool, Why> {
    if !on() {
        return Err(Why::Off);
    }
    if recomp::ver::name() != "US OEM" {
        return Err(Why::Version);
    }
    let m = mem();
    let at = |u: Us| u.at();
    let esp = c.r[ESP];
    let (place, angles, index) = (c.r[0], c.r[2], c.r[1]);
    // flags (draw_model) or colour (draw_model_2), the shadow argument
    let arg = m.rd32(esp + 0x14);
    let shadow = m.rd32(esp + 0x18);
    if ONE_SHOTS.iter().any(|&g| m.rd32(g.at()) != 0) {
        return Err(Why::OneShot);
    }
    if m.rd32(at(ALT_RENDERER)) != 0 {
        return Err(Why::Renderer);
    }
    if m.rd32(at(ALL_ADDITIVE)) != 0 {
        return Err(Why::Additive);
    }
    let lit = second || arg & 7 != 3;
    if lit && (m.rd32(at(NORMAL_SCALE)) != 0 || m.rd32(at(LIGHT_VARIANT)) == 2) {
        return Err(Why::Variant);
    }
    let ptr = m.rd32(at(MODEL_DATA) + 4 * index);
    let mesh = mesh_of(ptr).ok_or(Why::Model)?;

    // as the original: the scale popped, flags noted, the visibility test
    let scale = c.st(0);
    c.fpop();
    if !second {
        m.wr32(at(MODEL_FLAGS), arg);
    }
    c.fpush(f64::from(f32_at(at(MODEL_RADIUS) + 4 * index)));
    c.r[0] = place;
    c.r[2] = at(CAMERA_ANGLES);
    let visible = guest_call(c, at(MODEL_VISIBLE), &[0; 4]) as i32;
    let zero = f32_at(at(if second { CULL_ZERO_2 } else { CULL_ZERO }));
    if f64::from(visible) * scale == f64::from(zero) {
        m.wr32(at(DOUBLE_SIDED_FLAG), 0);
        c.r[ESP] = esp + 4;
        return Ok(true);
    }
    if m.rd32(at(SECOND_UV)) != 0 {
        c.fpush(scale);
        return Err(Why::SecondUv);
    }

    let lights = if second || arg & 7 == 3 { [Light::default(); 4] } else { pick_lights(c, place, angles) };
    let ambient = AMBIENT.map(|a| f32::from(m.rd16(a.at()) as i16));
    let double = m.rd32(at(DOUBLE_SIDED_FLAG)) != 0;
    m.wr32(at(DOUBLE_SIDED_FLAG), 0);

    let rot = rotation(c, angles);
    let world = rot.map(|row| row.map(|x| (f64::from(x) * scale) as f32));
    let cx = f32_at(at(CENTRE_X));
    let base = Object {
        world,
        pos: vec3_at(place),
        cam: [0, 12, 24].map(|r| vec3_at(at(CAMERA_MATRIX) + r)),
        cam_pos: vec3_at(at(CAMERA_POS)),
        ambient,
        lights,
        mode: if second { 0 } else { arg & 7 } | if double { DOUBLE_SIDED } else { 0 },
        chrome: false,
        flat: second.then_some(arg),
        fog: fog_range(),
        proj: Proj {
            cx,
            cy: f32_at(at(CENTRE_Y)),
            focal: f32_at(at(PROJ_SCALE)) * cx,
            eye: cx,
            depth: 1.0 / f32_at(at(if second { DEPTH_SCALE_2 } else { DEPTH_SCALE })),
            near: NEAR,
        },
    };
    let face_arg = if second { FACE_ARG_2 } else { 0 };
    for p in &mesh.parts {
        let id = mesh::register(mesh.id, p.first, p.count, Object { chrome: p.chrome, ..base });
        insert(c, id, p.flags | face_arg, p.texture);
    }
    if !second && shadow != 0 && m.rd32(at(SHADOW_OPTION)) != 0 {
        shadows(c, place, angles, scale, ptr);
    }
    c.r[ESP] = esp + 4;
    Ok(false)
}

/// The lights draw_model picks (0x44d72a..0x44d826): each light prepared for the object by
/// the game's own 0x443edc, then the active ones sorted by distance into 0x125eac0, at most 4
/// (a 5th slot written when full, as the original). Writes the ambient copies too. Returns
/// them as the game prepared them: direction and colour at the object.
fn pick_lights(c: &mut Cpu, place: u32, angles: u32) -> [Light; 4] {
    let m = mem();
    for (a, copy) in AMBIENT.iter().zip(AMBIENT_COPY) {
        m.wr16(copy.at(), m.rd16(a.at()));
    }
    let (picked, count) = (PICKED.at(), PICKED_COUNT.at());
    m.wr32(count, 0);
    let mut i = 0;
    while (i as i32) < m.rd32(LIGHT_COUNT.at()) as i32 {
        c.r[0] = LIGHTS.at() + LIGHT_SIZE * i;
        c.r[2] = place;
        c.r[1] = angles;
        guest_call(c, LIGHT_PREPARE.at(), &[0; 4]);
        i += 1;
    }
    let n = m.rd32(LIGHT_COUNT.at()) as i32;
    for i in 0..n.max(0) as u32 {
        let rec = LIGHTS.at() + LIGHT_SIZE * i;
        if m.rd32(rec + 0x2a) == 0 {
            continue;
        }
        let d = f32_at(rec + 0x46);
        let have = m.rd32(count);
        let mut k = 0;
        while k < have && !(f32_at(m.rd32(picked + 4 * k) + 0x46) > d) {
            k += 1;
        }
        if k < 3 {
            for e in (k + 1..=3).rev() {
                m.wr32(picked + 4 * e, m.rd32(picked + 4 * (e - 1)));
            }
        }
        m.wr32(picked + 4 * k, rec);
        if have < 4 {
            m.wr32(count, have + 1);
        }
    }
    let have = m.rd32(count).min(4);
    std::array::from_fn(|k| {
        if (k as u32) >= have {
            return Light::default();
        }
        let rec = m.rd32(picked + 4 * k as u32);
        // prepared: a directional light with the direction and colour at the object
        Light { kind: 1, dir: vec3_at(rec + 0x2e), rgb: vec3_at(rec + 0x3a), ..Light::default() }
    })
}

/// draw_model's shadows (0x44df7a..0x44e22d), after its faces: the shadow lights picked as
/// the original does (from the picked lights, those with direction y above 0.1, never picked
/// index 1, nearest first, at most the option), then per shadow light the place moved along
/// the light onto the ground (0x40eb50) and the game's own shadow code (0x448090, 0x448698)
/// on the model's vertices and faces, with the pointers draw_model would have left it.
fn shadows(c: &mut Cpu, place: u32, angles: u32, scale: f64, model: u32) {
    let m = mem();
    let at = |u: Us| u.at();
    let option = m.rd32(at(SHADOW_OPTION)) as i32;
    let (lights, count) = (at(SHADOW_LIGHTS), at(SHADOW_COUNT));
    m.wr32(count, 0);
    let picked = m.rd32(at(PICKED_COUNT)) as i32;
    for k in 0..picked.max(0) as u32 {
        let rec = m.rd32(at(PICKED) + 4 * k);
        if f32_at(at(SHADOW_MIN_Y)) >= f32_at(rec + 0x32) || m.rd32(rec + 0x2a) == 0 || k == 1 {
            continue;
        }
        let d = f32_at(rec + 0x46);
        let have = m.rd32(count) as i32;
        let mut i = 0;
        while i < have && !(f32_at(m.rd32(lights + 4 * i as u32) + 0x46) > d) {
            i += 1;
        }
        let mut e = option - 1;
        while e > i {
            m.wr32(lights + 4 * e as u32, m.rd32(lights + 4 * (e - 1) as u32));
            e -= 1;
        }
        m.wr32(lights + 4 * i as u32, rec);
        let have = m.rd32(count) as i32;
        if have < option {
            m.wr32(count, (have + 1) as u32);
        }
    }

    let (nv, nn) = (m.rd32(model + 4), m.rd32(model + 8));
    let vertices = model + 16;
    let faces = vertices + 12 * (nv + nn);
    m.wr32(at(VERTEX_COUNT), nv);
    m.wr32(at(FOG_WRITE), at(FOG_VALUES) + 4 * nv);
    let spot = at(SHADOW_PLACE);
    let [x, y, z] = vec3_at(place);
    let write_f32 = |a: u32, v: f64| m.wr32(a, (v as f32).to_bits());
    let mut k = 0u32;
    while (k as i32) < m.rd32(count) as i32 {
        m.wr32(at(SCREEN_WRITE), at(SCREEN));
        m.wr32(at(VERTEX_READ), vertices);
        m.wr32(at(VERTEX_READ_2), vertices);
        m.wr32(at(FACE_READ), faces);
        // the ground below the place
        write_f32(spot, f64::from(x));
        write_f32(spot + 4, f64::from(f32_at(at(SHADOW_LIFT))) + f64::from(y));
        write_f32(spot + 8, f64::from(z));
        guest_call(c, at(GROUND_HEIGHT), &[spot, spot]);
        // the place moved along the light onto it, then the ground there
        let light = m.rd32(lights + 4 * k);
        let below = f64::from(f32_at(spot + 4)) - f64::from(y);
        write_f32(spot, f64::from(f32_at(spot)) + below * f64::from(f32_at(light + 0x2e)));
        write_f32(spot + 8, f64::from(f32_at(spot + 8)) + below * f64::from(f32_at(light + 0x36)));
        write_f32(at(SHADOW_HEIGHT), below);
        write_f32(spot + 4, f64::from(f32_at(at(SHADOW_LIFT_2))) + f64::from(y));
        guest_call(c, at(GROUND_HEIGHT), &[spot, spot]);
        for i in 0..3 {
            write_f32(at(CAMERA_OFFSET) + 4 * i, f64::from(f32_at(spot + 4 * i)) - f64::from(f32_at(at(CAMERA_POS) + 4 * i)));
        }
        // a corner off the height map is not written by 0x448090, which then projects the
        // entry left there (a spike in the original): it lies at the shadow's place instead
        let centre = [0, 4, 8].map(|i| m.rd32(spot + i));
        for v in 0..nv {
            for (i, &w) in centre.iter().enumerate() {
                m.wr32(at(SCREEN) + 12 * v + 4 * i as u32, w);
            }
        }
        let transform = if m.rd32(at(SHADOW_TRANSFORM_SWITCH)) != 0 { SHADOW_TRANSFORM_ALT } else { SHADOW_TRANSFORM };
        guest_call(c, at(transform), &[spot, angles, 0, (scale as f32).to_bits(), light]);
        c.r[0] = light;
        c.r[2] = u32::from(k >= 1);
        guest_call(c, at(SHADOW_FACES), &[0; 2]);
        k += 1;
    }
}

/// R(angles) as the game's 0x401040 makes it (rows), into the guest stack below esp.
fn rotation(c: &mut Cpu, angles: u32) -> [[f32; 3]; 3] {
    let esp = c.r[ESP];
    c.r[ESP] = esp - 0x40;
    let out = c.r[ESP];
    guest_call(c, ROTATION.at(), &[out, angles]);
    c.r[ESP] = esp;
    [0, 12, 24].map(|r| vec3_at(out + r))
}

/// The fog table's ramp as (start, end) for `mesh::fog_alpha`: the table steps down by one
/// every `step` from 255 at `start` (255 - (z - start) / step) and is 0 from `start` + 255 step.
fn fog_range() -> (f32, f32) {
    let m = mem();
    let alpha = |z: u32| m.rd32(FOG_TABLE.at() + 4 * (z + 0xffff)) >> 24;
    // the first z (0..30000) where `below` holds; the table only falls
    let first = |below: u32| {
        let (mut lo, mut hi) = (0u32, 30000u32);
        while lo < hi {
            let mid = (lo + hi) / 2;
            if alpha(mid) < below { hi = mid } else { lo = mid + 1 }
        }
        lo
    };
    let (dim, dark) = (first(255), first(1));
    if dark >= 30000 || dark <= dim {
        return (1e9, 2e9);
    }
    let step = (dark - dim) as f32 / 254.0;
    let start = dim as f32 - step;
    (start, start + 256.0 * step)
}

/// The bin 0x458db0 puts a face of these flags and texture into (only the flags model faces
/// can have here).
fn bin_of(flags: u32, texture: u8) -> u32 {
    if flags & UNTEXTURED != 0 {
        return if flags & 0x10000 != 0 { 0x144 } else { 0x143 };
    }
    let mut bin = if flags & 0x10000 != 0 { 0x20 } else { 0 };
    if flags & 0x800 != 0 {
        bin += 0x40;
    }
    bin + u32::from(texture & 0x1f)
}

/// A marker for registered draw `id` into its bin, as 0x458db0 adds a triangle, with the same
/// bookkeeping. A full bin or a full record store is flushed first (the original flushes
/// after a 7001st entry, written into the next bin's first slot, and loses the triangle that
/// finds the store full).
fn insert(c: &mut Cpu, id: u32, flags: u32, texture: u8) {
    let m = mem();
    let bin = bin_of(flags, texture);
    let counts = BIN_COUNTS.at();
    if u32::from(m.rd16(counts + 2 * bin)) >= BIN_MAX || m.rd32(RECORD_COUNT.at()) >= RECORD_MAX {
        flush(c);
    }
    let total = m.rd32(RECORD_COUNT.at());
    let rec = RECORDS.at() + 0x8c * total;
    for (k, v) in mesh::marker(id).iter().enumerate() {
        for (w, &x) in v.iter().enumerate() {
            m.wr32(rec + 0x20 * k as u32 + 4 * w as u32, x);
        }
    }
    m.wr32(rec + 0x80, flags);
    m.wr16(rec + 0x84, 3);
    // the texture byte, & 0x1f unless one of 0x7800000 (untextured: 0xff)
    let word = if flags & UNTEXTURED != 0 { 0xff } else { u16::from(texture & 0x1f) };
    m.wr16(rec + 0x86, word);
    m.wr32(rec + 0x88, 0);
    let n = u32::from(m.rd16(counts + 2 * bin));
    m.wr32(BIN_LISTS.at() + 4 * (bin * BIN_MAX + n), rec);
    m.wr16(counts + 2 * bin, (n + 1) as u16);
    m.wr32(RECORD_COUNT.at(), total + 1);
}

/// Draw the bins now and empty them, as 0x458db0 does when they are full.
fn flush(c: &mut Cpu) {
    let m = mem();
    guest_call(c, FLUSH.at(), &[]);
    for b in 0..BINS {
        m.wr16(BIN_COUNTS.at() + 2 * b, 0);
    }
    m.wr32(RECORD_COUNT.at(), 0);
    m.wr32(COUNT_B.at(), 0);
}

/// The model at `ptr`, uploaded on first sight; `None` if `parse` refuses it.
fn mesh_of(ptr: u32) -> Option<std::rc::Rc<Mesh>> {
    let m = mem();
    CACHE.with_borrow_mut(|k| {
        let generation = GENERATION.load(Ordering::Relaxed);
        if k.generation != generation {
            k.generation = generation;
            k.by_ptr.clear();
            k.meshes.clear();
            d3d::drop_meshes();
        }
        let head: [u32; 4] = std::array::from_fn(|i| m.rd32(ptr + 4 * i as u32));
        let known = k.by_ptr.get(&ptr).copied().filter(|&(h, len, _)| {
            h == head && m.rd32(ptr + len - 4) == u32::from_le_bytes(*b"ENDM")
        });
        let key = match known {
            Some((_, _, key)) => key,
            None => {
                let len = model_len(ptr)?;
                let key = model::cache_key(ptr, m.slice(ptr, len as usize));
                k.by_ptr.insert(ptr, (head, len, key));
                key
            }
        };
        if let Some(mesh) = k.meshes.get(&key) {
            return mesh.clone();
        }
        let len = k.by_ptr[&ptr].1;
        let mesh = model::parse(m.slice(ptr, len as usize)).map(|model| {
            let id = k.next_id;
            k.next_id += 1;
            let mut vs = Vec::new();
            let mut parts = Vec::new();
            for g in &model.groups {
                parts.push(Part {
                    first: vs.len() as u32,
                    count: g.corners.len() as u32,
                    texture: g.texture,
                    flags: g.flags,
                    chrome: g.uv == Uv::Chrome,
                });
                vs.extend(g.corners.iter().map(|c| MeshVertex { pos: c.pos, normal: c.normal, uv: c.uv }));
            }
            d3d::upload_mesh(id, &vs);
            std::rc::Rc::new(Mesh { id, parts })
        });
        k.meshes.insert(key, mesh.clone());
        mesh
    })
}

/// The length of the D3DM model at `ptr` up to and with its "ENDM", walking its faces as
/// draw_model does; `None` for anything else.
fn model_len(ptr: u32) -> Option<u32> {
    let m = mem();
    if m.rd32(ptr) != u32::from_le_bytes(*b"D3DM") {
        return None;
    }
    let (nv, nn) = (m.rd32(ptr + 4), m.rd32(ptr + 8));
    if nv > 0x10000 || nn > 0x10000 {
        return None;
    }
    let mut at = 16 + 12 * (nv + nn);
    while at < 0x40_0000 {
        at += match m.rd32(ptr + at) {
            0x4d44_4e45 => return Some(at + 4),
            1 | 3 | 4 => 0x38,
            2 => 0x30,
            5 => 0x18,
            6 => 0x20,
            _ => return None,
        };
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bins_as_the_original() {
        // plain faces: the texture; op 4's chrome pass (additive, Z writes off): 0x6f
        assert_eq!(bin_of(0x40a1, 7), 7);
        assert_eq!(bin_of(0x4081, 31), 31);
        assert_eq!(bin_of(0x148a1, 15), 0x6f);
        // draw_model_2's faces (| 0x10800)
        assert_eq!(bin_of(0x40a1 | FACE_ARG_2, 3), 0x63);
        // untextured
        assert_eq!(bin_of(0x40a1 | UNTEXTURED, 0), 0x143);
        assert_eq!(bin_of(0x40a1 | UNTEXTURED | FACE_ARG_2, 0), 0x144);
    }
}
