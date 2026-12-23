//! The hooks on `draw_model` (0x44d6a0), `draw_model_2` (0x44e270) and `draw_character`
//! (0x448b90): a model drawn by the GPU.
//!
//! The game's own visibility test (0x44450c) and light preparation (0x443edc) still run, so
//! every global later drawing reads is written as before (Task 0 of the GPU models plan). The
//! model's faces are uploaded once (`model::parse`), and each of its groups goes into the
//! game's state bin as one marker triangle (`mesh::marker`): the flush (0x45a020) copies the
//! bins' records as they are into its draws, and `d3d::draw` puts the registered mesh draw
//! in the marker's place, in the bins' order and under their state. A character's two animation
//! frames are uploaded as meshes of the same layout and morphed in the vertex shader. Anything
//! not handled runs the game's own function (`call_original`); so does everything with the
//! setting "GPU models" off (F10, `--gpu-models off`) or a game version whose data formats
//! differ from what the hooks know (`formats_hold`).

use super::model::{self, Uv};
use recomp::rt::{Cpu, ESP};
use recomp::ver::Us;
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Instant;
use win32::platform::mesh::{self, DOUBLE_SIDED, Light, MeshVertex, Object, Proj};
use win32::platform::options::Row;
use win32::platform::setting::Setting;
use win32::platform::{d3d, guest_call, mem};

const DRAW_MODEL_2: Us = Us(0x44e270);
/// draw_character (cdecl): place, angles, model, frame a, frame b, morph (percent, a float),
/// flags, shadow.
const DRAW_CHARACTER: Us = Us(0x448b90);

/// Model pointers and radii (floats) by index.
const MODEL_DATA: Us = Us(0x1b31640);
const MODEL_RADIUS: Us = Us(0x1b2f340);
/// Characters' animation frames ("D3DS") by index; their radii are 0x1b2f340's by frame a.
const FRAMES: Us = Us(0x1b33680);
/// What draw_character leaves of its call for draw_players (0x41bf8d.., a second, glowing draw
/// of the same character): place (3 floats), angles (3 words), model, frames a and b, morph,
/// the flags as a float.
const CHARACTER_PLACE: Us = Us(0x124bf60);
const CHARACTER_ANGLES: Us = Us(0x124bf70);
const CHARACTER_ARGS: Us = Us(0x124bf78);
const CHARACTER_FLAGS: Us = Us(0x124bf88);
/// A character's scale (one-shot, set to 1.0 after every draw) and what turns the morph
/// argument (percent) into a fraction (0.01).
const CHARACTER_SCALE: Us = Us(0x4a5bcc);
const MORPH_UNIT: Us = Us(0x216d26c);
/// The depth scale draw_character projects with (sz = z × it).
const DEPTH_SCALE_3: Us = Us(0x216d258);
/// The counts of the frame drawn last (vertices, normals, a third word), as draw_character
/// leaves them (the shadow code reads the first).
const FRAME_COUNTS: Us = Us(0x12763e0);
/// Characters' shadows: also only with ShadowStyle on and nearer the camera than this
/// distance squared.
const SHADOW_STYLE: Us = Us(0x538a7c);
const CHARACTER_SHADOW_RANGE2: Us = Us(0x216d730);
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
pub(super) const ALT_RENDERER: Us = Us(0x7c30c8);
/// Not 0 (set by 0x4568f0): 0x458db0 turns every non-additive 0x4000 face additive (0x459065).
pub(super) const ALL_ADDITIVE: Us = Us(0x55bd00);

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
pub(super) const RECORDS: Us = Us(0x55bd08);
pub(super) const RECORD_COUNT: Us = Us(0x5485e0);
const RECORD_MAX: u32 = 18000;
pub(super) const BIN_LISTS: Us = Us(0x7c3728);
pub(super) const BIN_COUNTS: Us = Us(0x11878b0);
pub(super) const BIN_MAX: u32 = 7000;
pub(super) const BINS: u32 = 345;
const COUNT_B: Us = Us(0x1187b68);
const FLUSH: Us = Us(0x45a020);

/// Shadows (draw_model's block 0x44df7a..0x44e22d, draw_character's 0x4493a0..0x44969b): the
/// option (how many lights cast them), the y a light's direction must be above (0.1), what the
/// block adds to y before it asks for the ground height (10000) and the y it gives the moved
/// place before asking again: the same values at other addresses for each.
struct Shadows {
    option: Us,
    min_y: Us,
    lift: Us,
    lift_2: Us,
}

/// draw_model's: its option 0x41c270 sets every tick from ShadowStyle 0x538a7c and
/// DetailLevel 0x538af8.
const MODEL_SHADOWS: Shadows = Shadows { option: Us(0x4a5bb4), min_y: Us(0x216d9ec), lift: Us(0x216d9e8), lift_2: Us(0x216d9e4) };
const CHARACTER_SHADOWS: Shadows = Shadows { option: Us(0x4a5bb0), min_y: Us(0x216d72c), lift: Us(0x216d724), lift_2: Us(0x216d720) };

/// What the shadow code draws from: the vertices it morphs between (two frames, or the model's
/// own twice), how far (the morph argument), their count and the faces.
struct ShadowSource {
    a: u32,
    b: u32,
    morph: u32,
    count: u32,
    faces: u32,
}

/// The shadow lights (picked lights, nearest first) and their count.
const SHADOW_LIGHTS: Us = Us(0x125eaa0);
const SHADOW_COUNT: Us = Us(0x125eab4);
/// The shadow's place (3 floats) and its height above the ground (a float after it).
const SHADOW_PLACE: Us = Us(0x124bfa0);
const SHADOW_HEIGHT: Us = Us(0x124bfac);
/// ground_height: (place in, place out: y written), cdecl.
const GROUND_HEIGHT: Us = Us(0x40eb50);
/// What the shadow code reads of the model: vertex count, the vertex pointers (frames a and b),
/// the face list; it writes its screen corners from 0x1276408 = 0x1281fa0 on.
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
/// shadow_transform (0x403cd0 when 0x4d1318): stack place, angles, morph (percent, a float),
/// scale (float), light.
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

/// Fallbacks by `Why`, then drawn and culled: models, characters.
static COUNTS: [[AtomicU32; 10]; 2] = [const { [const { AtomicU32::new(0) }; 10] }; 2];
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

/// A character's frame with its model as seen: what is checked at each draw (their first 16
/// bytes, the model's length, the frame's last dword) and the key.
#[derive(Clone, Copy)]
struct FrameSeen {
    model: [u32; 4],
    model_len: u32,
    frame: [u32; 4],
    frame_last: u32,
    key: u64,
}

#[derive(Default)]
struct Cache {
    generation: u32,
    /// by model pointer: (its first 16 bytes, its length, its key)
    by_ptr: HashMap<u32, ([u32; 4], u32, u64)>,
    /// by (model pointer, frame pointer)
    frames: HashMap<(u32, u32), FrameSeen>,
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

/// The player's setting "GPU models" (F10, the launcher; `--gpu-models off` for tests), read at
/// every call: switching it takes effect at the next model.
static GPU_MODELS: Setting = Setting::new("GpuModels", "GPU_MODELS", true);

pub(super) fn on() -> bool {
    GPU_MODELS.get()
}

/// Its row in the settings menu (F10).
pub fn row() -> Row {
    Row::on_off(
        "GPU models",
        "Models and characters drawn by the graphics card (off: the game's own code, slower)",
        on,
        |v| GPU_MODELS.set(v),
    )
}

/// The face opcode table and its handlers, by opcode, that `model::parse` stands for.
const FACE_OPS: Us = Us(0x4a5c14);
const FACE_HANDLERS: [Us; 7] =
    [Us(0x449700), Us(0x4458b0), Us(0x445bb0), Us(0x445dc0), Us(0x446030), Us(0x442ef0), Us(0x442f00)];
/// Where draw_character and draw_model step to the next light record (`add ebx, 0x4a`).
const LIGHT_STEPS: [Us; 2] = [Us(0x448cdc), Us(0x44d773)];
/// The flush's bin order (dwords, each bin once) and its length.
const BIN_ORDER: Us = Us(0x4b1d60);
const BIN_ORDER_LEN: Us = Us(0x4b2b00);

/// Does the game version that runs keep the data formats the hooks know (the CD's)? Checked
/// once, at the first model the hooks would draw; if not, the old path for the whole run and
/// one line in the log. (A model the parser refuses falls back alone: `Why::Model`.)
/// The camera the view was last drawn from and its projection (as the models' `Object` has
/// them); None for a version whose data we do not know, or with "GPU models" off.
pub fn view() -> Option<mesh::View> {
    if !on() || !formats_hold() {
        return None;
    }
    let cx = f32_at(CENTRE_X.at());
    Some(mesh::View {
        cam: [0, 12, 24].map(|r| vec3_at(CAMERA_MATRIX.at() + r)),
        cam_pos: vec3_at(CAMERA_POS.at()),
        proj: Proj {
            cx,
            cy: f32_at(CENTRE_Y.at()),
            focal: f32_at(PROJ_SCALE.at()) * cx,
            eye: cx,
            depth: 1.0 / f32_at(DEPTH_SCALE.at()),
            near: NEAR,
        },
    })
}

pub(super) fn formats_hold() -> bool {
    static HOLD: OnceLock<bool> = OnceLock::new();
    *HOLD.get_or_init(|| match formats() {
        Ok(()) => true,
        Err(what) => {
            eprintln!("gpu models: off for the {} version ({what})", recomp::ver::name());
            false
        }
    })
}

/// The checks of `formats_hold`: the version, the face opcode table, the light records' size,
/// the bin order. Only the CD version (the reference) is checked: the hook also writes the
/// game's data (bin lists, records, counts, the character and light globals, the shadow
/// scratch) through `.at()`, and the GOG map's data runs were never seen to hold on a GOG
/// install, so every other version keeps the game's own drawing until it is.
fn formats() -> Result<(), &'static str> {
    if !recomp::ver::reference() {
        return Err("unchecked version: its data addresses were never checked");
    }
    let m = mem();
    let ops = FACE_OPS.at();
    if FACE_HANDLERS.iter().zip(0..).any(|(h, k)| m.rd32(ops + 4 * k) != h.at()) {
        return Err("the face opcode table not as known");
    }
    let step = [0x83, 0xc3, LIGHT_SIZE as u8];
    if LIGHT_STEPS.iter().any(|s| (0..3).map(|i| m.rd8(s.at() + i)).ne(step)) {
        return Err("the light records' size not as known");
    }
    let order = BIN_ORDER.at();
    let mut seen = [false; BINS as usize];
    let once = |k: u32, seen: &mut [bool]| {
        let bin = m.rd32(order + 4 * k) as usize;
        bin < seen.len() && !std::mem::replace(&mut seen[bin], true)
    };
    if m.rd32(BIN_ORDER_LEN.at()) != BINS || !(0..BINS).all(|k| once(k, &mut seen)) {
        return Err("the bin order not as known");
    }
    Ok(())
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
    COUNTS[0][counted].fetch_add(1, Ordering::Relaxed);
    report();
}

/// The flush's record loop gathers triangles into a vertex buffer for one DrawIndexedPrimitive
/// of up to 600 vertices, but its end (0x45ab7a..0x45abe3) draws what was gathered after every
/// record: one call a triangle (an explosion's ~180 a view, each costing our Direct3D layer).
/// The new end draws the gathered triangles only before a quad (drawn from its record, so
/// the order stays) and at the bin's last record; the 600-vertex draw in the loop stays. Only
/// for the CD version: the bytes hold its addresses (0x1187df8 two UV sets, 0x5486f4 the
/// device, 0x7c30e0 the indices, 0x54dda0 / 0x5555e0 the buffers, 0x1187d90 the count).
pub fn code_patches() -> Vec<(u32, &'static [u8], &'static [u8])> {
    const OLD: &[u8] = &[
        0x8b, 0x0d, 0xf8, 0x7d, 0x18, 0x01, 0x33, 0xff, 0x3b, 0xcf, 0x75, 0x21, 0x3b, 0xc7, 0x74, 0x49, 0x8b,
        0x0d, 0xf4, 0x86, 0x54, 0x00, 0x6a, 0x08, 0x50, 0x68, 0xe0, 0x30, 0x7c, 0x00, 0x8b, 0x11, 0x50, 0x68,
        0xa0, 0xdd, 0x54, 0x00, 0x68, 0xc4, 0x01, 0x00, 0x00, 0xeb, 0x1f, 0x3b, 0xc7, 0x74, 0x28, 0x8b, 0x0d,
        0xf4, 0x86, 0x54, 0x00, 0x6a, 0x08, 0x50, 0x68, 0xe0, 0x30, 0x7c, 0x00, 0x8b, 0x11, 0x50, 0x68, 0xe0,
        0x55, 0x55, 0x00, 0x68, 0xc4, 0x02, 0x00, 0x00, 0x6a, 0x04, 0x51, 0xff, 0x52, 0x74, 0x33, 0xc0, 0xa3,
        0x90, 0x7d, 0x18, 0x01, 0x8b, 0x4d, 0xf4, 0x83, 0xc3, 0x04, 0x49, 0x89, 0x4d, 0xf4, 0x0f, 0x85, 0xa5,
        0xfd, 0xff, 0xff,
    ];
    const NEW: &[u8] = &[
        // eax: the gathered vertices; edi 0 (the loop and the bin's end expect it)
        0x33, 0xff, //                                  xor edi,edi
        0x83, 0xc3, 0x04, //                            add ebx,4            next entry
        0xff, 0x4d, 0xf4, //                            dec dword [ebp-0Ch]  records left
        0x74, 0x10, //                                  je draw              the bin's last
        0x8b, 0x0b, //                                  mov ecx,[ebx]
        0x66, 0x83, 0xb9, 0x84, 0x00, 0x00, 0x00, 0x03, // cmp word [ecx+84h],3
        0x0f, 0x84, 0xf4, 0xfd, 0xff, 0xff, //          je 0x45a988          a triangle: gather on
        // draw: the gathered triangles, as the original's end did
        0x85, 0xc0, //                                  test eax,eax
        0x74, 0x3c, //                                  je done
        0x8b, 0x0d, 0xf4, 0x86, 0x54, 0x00, //          mov ecx,[5486F4h]
        0x6a, 0x08, //                                  push 8
        0x50, //                                        push eax
        0x68, 0xe0, 0x30, 0x7c, 0x00, //                push 7C30E0h
        0x50, //                                        push eax
        0x39, 0x3d, 0xf8, 0x7d, 0x18, 0x01, //          cmp [1187DF8h],edi
        0x75, 0x0c, //                                  jne two
        0x68, 0xa0, 0xdd, 0x54, 0x00, //                push 54DDA0h
        0x68, 0xc4, 0x01, 0x00, 0x00, //                push 1C4h
        0xeb, 0x0a, //                                  jmp call
        0x68, 0xe0, 0x55, 0x55, 0x00, //          two:  push 5555E0h
        0x68, 0xc4, 0x02, 0x00, 0x00, //                push 2C4h
        0x8b, 0x11, //                            call: mov edx,[ecx]
        0x6a, 0x04, //                                  push 4               TRIANGLELIST
        0x51, //                                        push ecx
        0xff, 0x52, 0x74, //                            call [edx+74h]       DrawIndexedPrimitive
        0x33, 0xc0, //                                  xor eax,eax
        0xa3, 0x90, 0x7d, 0x18, 0x01, //                mov [1187D90h],eax
        0x83, 0x7d, 0xf4, 0x00, //                done: cmp dword [ebp-0Ch],0
        0x0f, 0x85, 0xaa, 0xfd, 0xff, 0xff, //          jne 0x45a988         on with the quad
        0x0f, 0x1f, 0x44, 0x00, 0x00, //                nop (5): on at 0x45abe3, the bin's end
    ];
    if !recomp::ver::reference() {
        return Vec::new();
    }
    vec![(FLUSH_LOOP_END.at(), OLD, NEW)]
}

/// Where the flush's record loop ends (see `code_patches`).
const FLUSH_LOOP_END: Us = Us(0x45ab7a);

/// The hook on the bins' flush (0x45a020): counts it for `mesh::flushed`, then runs the game's
/// own. `flush` below reaches it through `guest_call`, which enters hooked functions by their
/// hook, so it must not count again.
pub fn flush_bins(c: &mut Cpu) {
    mesh::flushed();
    recomp::rt::call_original(c, FLUSH.at());
}

/// The hook on draw_character: draws the character on the GPU, or runs the original.
pub fn draw_character(c: &mut Cpu) {
    let saved = c.r;
    let counted = match try_character(c) {
        Ok(culled) => {
            for r in [3, 5, 6, 7] {
                c.r[r] = saved[r];
            }
            c.r[0] = 0;
            if culled { CULLED } else { DRAWN }
        }
        Err(why) => {
            c.r = saved;
            recomp::rt::call_original(c, DRAW_CHARACTER.at());
            why as usize
        }
    };
    COUNTS[1][counted].fetch_add(1, Ordering::Relaxed);
    report();
}

/// `--sample`: the counts every 2 s.
pub(super) fn report() {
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
    for (what, counts) in ["models", "characters"].iter().zip(&COUNTS) {
        let n = counts.each_ref().map(|a| a.swap(0, Ordering::Relaxed));
        let fell: Vec<String> = WHY_NAMES
            .iter()
            .zip(n)
            .filter(|(_, k)| *k > 0)
            .map(|(w, k)| format!("{w} {k}"))
            .collect();
        eprintln!(
            "gpu {what}: drawn {}, culled {}, fallback: {}",
            n[DRAWN],
            n[CULLED],
            if fell.is_empty() { "none".into() } else { fell.join(", ") }
        );
    }
    eprintln!("{}", super::ground::sample_line());
    eprintln!("{}", super::trails::sample_line());
    eprintln!("{}", super::sprites::sample_line());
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
    if ptr < 0x1_0000 {
        return Err(Why::Model);
    }
    if !formats_hold() {
        return Err(Why::Version);
    }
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
        morph: None,
    };
    let face_arg = if second { FACE_ARG_2 } else { 0 };
    for p in &mesh.parts {
        let id = mesh::register(mesh.id, p.first, p.count, Object { chrome: p.chrome, ..base });
        insert(c, id, p.flags | face_arg, p.texture);
    }
    if !second && shadow != 0 && m.rd32(at(MODEL_SHADOWS.option)) != 0 {
        let (nv, nn) = (m.rd32(ptr + 4), m.rd32(ptr + 8));
        let vertices = ptr + 16;
        let faces = vertices + 12 * (nv + nn);
        let source = ShadowSource { a: vertices, b: vertices, morph: 0, count: nv, faces };
        shadows(c, place, angles, scale, &MODEL_SHADOWS, &source);
    }
    c.r[ESP] = esp + 4;
    Ok(false)
}

/// draw_character without the original, as `try_draw`. As the original: its call noted for
/// draw_players, the visibility test (radius by frame a), the light pick, then the faces of the
/// model with frame a's vertices morphed towards frame b's, the shadows, and the one-shots
/// (scale 1.0, double-sided, the colour variant) reset.
fn try_character(c: &mut Cpu) -> Result<bool, Why> {
    if !on() {
        return Err(Why::Off);
    }
    let m = mem();
    let at = |u: Us| u.at();
    let esp = c.r[ESP];
    let arg = |k: u32| m.rd32(esp + 4 + 4 * k);
    let (place, angles, index, frame_a, frame_b) = (arg(0), arg(1), arg(2), arg(3), arg(4));
    let (morph, flags, shadow) = (arg(5), arg(6), arg(7));
    if ONE_SHOTS.iter().any(|&g| m.rd32(g.at()) != 0) {
        return Err(Why::OneShot);
    }
    if m.rd32(at(ALT_RENDERER)) != 0 {
        return Err(Why::Renderer);
    }
    if m.rd32(at(ALL_ADDITIVE)) != 0 {
        return Err(Why::Additive);
    }
    // 0x548534 (any value) changes the colours and the faces' table; 0x124bfb4 the colours
    let lit = flags & 7 != 3;
    if m.rd32(at(LIGHT_VARIANT)) != 0 || lit && m.rd32(at(NORMAL_SCALE)) != 0 {
        return Err(Why::Variant);
    }
    let model = m.rd32(at(MODEL_DATA) + 4 * index);
    let (a, b) = (m.rd32(at(FRAMES) + 4 * frame_a), m.rd32(at(FRAMES) + 4 * frame_b));
    // both frames of one layout (the original uses frame a's counts for both, 0x448e7b..0x448ec4)
    let counts = |f: u32| (m.rd32(f + 4), m.rd32(f + 8));
    if [model, a, b].iter().any(|&p| p < 0x1_0000) || counts(a) != counts(b) {
        return Err(Why::Model);
    }
    // frame a's magic, as the original checks it (before the model's faces are walked)
    if m.rd32(a) != u32::from_le_bytes(*b"D3DS") {
        return Err(Why::Model);
    }
    if !formats_hold() {
        return Err(Why::Version);
    }
    let mesh_a = frame_mesh(model, a).ok_or(Why::Model)?;
    let mesh_b = frame_mesh(model, b).ok_or(Why::Model)?;

    // as the original: the call noted, the visibility test
    for k in 0..3 {
        m.wr32(at(CHARACTER_PLACE) + 4 * k, m.rd32(place + 4 * k));
        m.wr16(at(CHARACTER_ANGLES) + 2 * k, m.rd16(angles + 2 * k));
    }
    for (k, v) in [index, frame_a, frame_b, morph].into_iter().enumerate() {
        m.wr32(at(CHARACTER_ARGS) + 4 * k as u32, v);
    }
    m.wr32(at(CHARACTER_FLAGS), (flags as i32 as f32).to_bits());
    m.wr32(at(MODEL_FLAGS), flags);
    c.fpush(f64::from(f32_at(at(MODEL_RADIUS) + 4 * frame_a)));
    c.r[0] = place;
    c.r[2] = at(CAMERA_ANGLES);
    let visible = guest_call(c, at(MODEL_VISIBLE), &[0; 4]);
    let scale = f64::from(f32_at(at(CHARACTER_SCALE)));
    let done = |c: &mut Cpu| {
        m.wr32(at(CHARACTER_SCALE), 1.0f32.to_bits());
        m.wr32(at(DOUBLE_SIDED_FLAG), 0);
        m.wr32(at(LIGHT_VARIANT), 0);
        c.r[ESP] = esp + 4;
    };
    if visible == 0 {
        done(c);
        return Ok(true);
    }
    if m.rd32(at(SECOND_UV)) != 0 {
        return Err(Why::SecondUv);
    }

    let lights = if lit { pick_lights(c, place, angles) } else { [Light::default(); 4] };
    let ambient = AMBIENT.map(|a| f32::from(m.rd16(a.at()) as i16));
    let double = m.rd32(at(DOUBLE_SIDED_FLAG)) != 0;
    for (k, v) in [counts(a).0, counts(a).1, m.rd32(a + 12)].into_iter().enumerate() {
        m.wr32(at(FRAME_COUNTS) + 4 * k as u32, v);
    }
    let rot = rotation(c, angles);
    let world = rot.map(|row| row.map(|x| (f64::from(x) * scale) as f32));
    let t = (f64::from(f32::from_bits(morph)) * f64::from(f32_at(at(MORPH_UNIT)))) as f32;
    let cx = f32_at(at(CENTRE_X));
    let base = Object {
        world,
        pos: vec3_at(place),
        cam: [0, 12, 24].map(|r| vec3_at(at(CAMERA_MATRIX) + r)),
        cam_pos: vec3_at(at(CAMERA_POS)),
        ambient,
        lights,
        mode: flags & 7 | if double { DOUBLE_SIDED } else { 0 },
        chrome: false,
        flat: None,
        fog: fog_range(),
        proj: Proj {
            cx,
            cy: f32_at(at(CENTRE_Y)),
            focal: f32_at(at(PROJ_SCALE)) * cx,
            eye: cx,
            depth: 1.0 / f32_at(at(DEPTH_SCALE_3)),
            near: NEAR,
        },
        morph: Some((mesh_b.id, t)),
    };
    for p in &mesh_a.parts {
        let id = mesh::register(mesh_a.id, p.first, p.count, Object { chrome: p.chrome, ..base });
        insert(c, id, p.flags, p.texture);
    }

    let d = [0, 1, 2].map(|i| f64::from(f32_at(at(CAMERA_POS) + 4 * i)) - f64::from(f32_at(place + 4 * i)));
    let distance2 = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]) as f32;
    if shadow != 0
        && m.rd32(at(CHARACTER_SHADOWS.option)) != 0
        && m.rd32(at(SHADOW_STYLE)) as i32 > 0
        && distance2 < f32_at(at(CHARACTER_SHADOW_RANGE2))
    {
        let (nv, nn) = counts(a);
        let faces = model + 16 + 12 * (nv + nn);
        let source = ShadowSource { a: a + 16, b: b + 16, morph, count: nv, faces };
        shadows(c, place, angles, scale, &CHARACTER_SHADOWS, &source);
    }
    done(c);
    Ok(false)
}

/// The lights draw_model picks (0x44d72a..0x44d826): each light's key for the object as the
/// game's own 0x443edc leaves it (`light_key`), the active ones sorted by distance into
/// 0x125eac0, at most 4 (a 5th slot written when full, as the original), then the picked ones
/// prepared by 0x443edc (direction and colour at the object). The others keep only their key:
/// explosions bring dozens of lights in reach and each model asked every one, while only the
/// picked ones are read. Writes the ambient copies too.
fn pick_lights(c: &mut Cpu, place: u32, angles: u32) -> [Light; 4] {
    let m = mem();
    for (a, copy) in AMBIENT.iter().zip(AMBIENT_COPY) {
        m.wr16(copy.at(), m.rd16(a.at()));
    }
    let (picked, count) = (PICKED.at(), PICKED_COUNT.at());
    m.wr32(count, 0);
    let off = m.rd32(MODEL_FLAGS.at()) & 0x200 != 0;
    let mut i = 0;
    while (i as i32) < m.rd32(LIGHT_COUNT.at()) as i32 {
        light_key(LIGHTS.at() + LIGHT_SIZE * i, place, off);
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
    for k in 0..have {
        c.r[0] = m.rd32(picked + 4 * k);
        c.r[2] = place;
        c.r[1] = angles;
        guest_call(c, LIGHT_PREPARE.at(), &[0; 4]);
    }
    std::array::from_fn(|k| {
        if (k as u32) >= have {
            return Light::default();
        }
        let rec = m.rd32(picked + 4 * k as u32);
        // prepared: a directional light with the direction and colour at the object
        Light { kind: 1, dir: vec3_at(rec + 0x2e), rgb: vec3_at(rec + 0x3a), ..Light::default() }
    })
}

/// What light_prepare (0x443edc) leaves in a light record for picking: +0x2a active, +0x46 the
/// distance squared (the sort key). Type 1 (directional) active at key 0; 2, 4, 8 (point, spot,
/// explosion) active when their radius squared (+0x22) is above the distance squared (summed
/// as the x87 does) and `off` (0x12763c0 & 0x200) is not set; every other type inactive.
fn light_key(rec: u32, place: u32, off: bool) {
    let m = mem();
    match m.rd32(rec) {
        1 => {
            m.wr32(rec + 0x46, 0);
            m.wr32(rec + 0x2a, 1);
        }
        2 | 4 | 8 => {
            let (l, p) = (vec3_at(rec + 4), vec3_at(place));
            let [a, c, b] = [0, 1, 2].map(|k| f64::from(l[k]) - f64::from(p[k]));
            let d2 = (a * a + b * b) + c * c;
            m.wr32(rec + 0x46, (d2 as f32).to_bits());
            let reach = f64::from(f32_at(rec + 0x22)) > d2;
            m.wr32(rec + 0x2a, u32::from(reach && !off));
        }
        _ => m.wr32(rec + 0x2a, 0),
    }
}
/// draw_model's and draw_character's shadows (0x44df7a..0x44e22d, 0x4493a0..0x44969b), after
/// their faces: the shadow lights picked as the original does (from the picked lights, those
/// with direction y above 0.1, never picked index 1, nearest first, at most the option), then
/// per shadow light the place moved along the light onto the ground (0x40eb50) and the game's
/// own shadow code (0x448090, 0x448698) on `source`'s vertices and faces, with the pointers the
/// original would have left it.
fn shadows(c: &mut Cpu, place: u32, angles: u32, scale: f64, spec: &Shadows, source: &ShadowSource) {
    let m = mem();
    let at = |u: Us| u.at();
    let option = m.rd32(at(spec.option)) as i32;
    let (lights, count) = (at(SHADOW_LIGHTS), at(SHADOW_COUNT));
    m.wr32(count, 0);
    let picked = m.rd32(at(PICKED_COUNT)) as i32;
    for k in 0..picked.max(0) as u32 {
        let rec = m.rd32(at(PICKED) + 4 * k);
        if f32_at(at(spec.min_y)) >= f32_at(rec + 0x32) || m.rd32(rec + 0x2a) == 0 || k == 1 {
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

    let nv = source.count;
    m.wr32(at(VERTEX_COUNT), nv);
    m.wr32(at(FOG_WRITE), at(FOG_VALUES) + 4 * nv);
    let spot = at(SHADOW_PLACE);
    let [x, y, z] = vec3_at(place);
    let write_f32 = |a: u32, v: f64| m.wr32(a, (v as f32).to_bits());
    let mut k = 0u32;
    while (k as i32) < m.rd32(count) as i32 {
        m.wr32(at(SCREEN_WRITE), at(SCREEN));
        m.wr32(at(VERTEX_READ), source.a);
        m.wr32(at(VERTEX_READ_2), source.b);
        m.wr32(at(FACE_READ), source.faces);
        // the ground below the place
        write_f32(spot, f64::from(x));
        write_f32(spot + 4, f64::from(f32_at(at(spec.lift))) + f64::from(y));
        write_f32(spot + 8, f64::from(z));
        guest_call(c, at(GROUND_HEIGHT), &[spot, spot]);
        // the place moved along the light onto it, then the ground there
        let light = m.rd32(lights + 4 * k);
        let below = f64::from(f32_at(spot + 4)) - f64::from(y);
        write_f32(spot, f64::from(f32_at(spot)) + below * f64::from(f32_at(light + 0x2e)));
        write_f32(spot + 8, f64::from(f32_at(spot + 8)) + below * f64::from(f32_at(light + 0x36)));
        write_f32(at(SHADOW_HEIGHT), below);
        write_f32(spot + 4, f64::from(f32_at(at(spec.lift_2))) + f64::from(y));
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
        guest_call(c, at(transform), &[spot, angles, source.morph, (scale as f32).to_bits(), light]);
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
pub(super) fn bin_of(flags: u32, texture: u8) -> u32 {
    if flags & UNTEXTURED != 0 {
        return if flags & 0x10000 != 0 { 0x144 } else { 0x143 };
    }
    let mut bin = if flags & 0x10000 != 0 { 0x20 } else { 0 };
    if flags & 0x800 != 0 {
        bin += 0x40;
    }
    // no diffuse alpha: a bin of its own
    if flags & 0x20000 != 0 {
        bin = 0x80;
    }
    bin + u32::from(texture & 0x1f)
}

/// A marker for registered draw `id` into its bin, as 0x458db0 adds a triangle, with the same
/// bookkeeping. A full bin or a full record store is flushed first (the original flushes
/// after a 7001st entry, written into the next bin's first slot, and loses the triangle that
/// finds the store full).
pub(super) fn insert(c: &mut Cpu, id: u32, flags: u32, texture: u8) {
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
        k.fresh();
        // A pointer seen before is checked only by its first 16 bytes and its ENDM: a model
        // changed in between at the same place would be drawn stale. That relies on `forget`
        // dropping everything at a level's start and at a savestate load.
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
        let mesh = model::parse(m.slice(ptr, len as usize)).map(|model| k.upload(&model));
        k.meshes.insert(key, mesh.clone());
        mesh
    })
}

/// A character's frame at `frame` with the faces of its model at `model`, uploaded on first
/// sight (by both pointers and their bytes); `None` if `model::parse_frame` refuses it.
fn frame_mesh(model: u32, frame: u32) -> Option<std::rc::Rc<Mesh>> {
    let m = mem();
    CACHE.with_borrow_mut(|k| {
        k.fresh();
        let head = |p: u32| -> [u32; 4] { std::array::from_fn(|i| m.rd32(p + 4 * i as u32)) };
        let (nv, nn) = (m.rd32(frame + 4), m.rd32(frame + 8));
        if nv > 0x10000 || nn > 0x10000 {
            return None;
        }
        let frame_len = 16 + 12 * (nv + nn);
        let known = k.frames.get(&(model, frame)).copied().filter(|s| {
            s.model == head(model)
                && s.frame == head(frame)
                && m.rd32(model + s.model_len - 4) == u32::from_le_bytes(*b"ENDM")
                && m.rd32(frame + frame_len - 4) == s.frame_last
        });
        let key = match known {
            Some(s) => s.key,
            None => {
                let model_len = faces_end(model, frame_len)?;
                let bytes = [m.slice(model, model_len as usize), m.slice(frame, frame_len as usize)].concat();
                let key = model::cache_key(frame, &bytes) ^ u64::from(model).rotate_left(16);
                let seen = FrameSeen {
                    model: head(model),
                    model_len,
                    frame: head(frame),
                    frame_last: m.rd32(frame + frame_len - 4),
                    key,
                };
                k.frames.insert((model, frame), seen);
                key
            }
        };
        if let Some(mesh) = k.meshes.get(&key) {
            return mesh.clone();
        }
        let model_len = k.frames[&(model, frame)].model_len;
        let mesh = model::parse_frame(m.slice(model, model_len as usize), m.slice(frame, frame_len as usize))
            .map(|parsed| k.upload(&parsed));
        k.meshes.insert(key, mesh.clone());
        mesh
    })
}

impl Cache {
    /// Empty after `forget`.
    fn fresh(&mut self) {
        let generation = GENERATION.load(Ordering::Relaxed);
        if self.generation != generation {
            self.generation = generation;
            self.by_ptr.clear();
            self.frames.clear();
            self.meshes.clear();
            d3d::drop_meshes();
        }
    }

    /// `model`'s groups uploaded as one mesh under a new id.
    fn upload(&mut self, model: &model::Model) -> std::rc::Rc<Mesh> {
        let id = self.next_id;
        self.next_id += 1;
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
    }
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
    faces_end(ptr, 16 + 12 * (nv + nn))
}

/// The length of the model at `ptr` up to and with its "ENDM", its faces walked from `at`.
fn faces_end(ptr: u32, mut at: u32) -> Option<u32> {
    let m = mem();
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
