//! Direct3D 6: IDirect3D3 from IDirectDraw4::QueryInterface, one hardware device (HAL),
//! IDirect3DDevice3 with its viewports (IDirect3DViewport3), materials (only their colour,
//! for a viewport's background) and textures (IDirect3DTexture2 from a texture surface),
//! vertex buffers. Lights and untransformed vertices are not drawn yet: only pre-transformed
//! vertices (XYZRHW), with two texture stages of the fixed-function pipeline.
//!
//! Drawing is OpenGL (`Render`): the render target (a DirectDraw surface in guest memory) is a
//! colour texture with a depth buffer in a framebuffer, at the size the window shows it
//! (`Render::phys`), the game's coordinates staying the target's. The two are kept in step
//! lazily: before drawing, pixels written by DirectDraw since (the surface's stamp changed) are
//! loaded into the colour texture; before DirectDraw touches the surface again (`flush`), what
//! was drawn is written back to its pixels. A flip of a picture drawn here shows the colour
//! texture (`show`). `--d3d-log 1` logs the device's calls.
//!
//! Methods that are not needed yet say "unsupported".

use super::mesh::{self, DOUBLE_SIDED, MeshVertex, Object, View};
use super::{Import, alloc, arg, com_new, ddraw, free, guest_call, log, mem, new_cstr};
use glow::HasContext;
use recomp::rt::Cpu;
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{LazyLock, Mutex, MutexGuard, OnceLock};

const OK: u32 = 0;
const E_NOINTERFACE: u32 = 0x8000_4002;
const DDERR_INVALIDPARAMS: u32 = 0x8007_0057;
const DDERR_GENERIC: u32 = 0x8000_4005;

/// IID_IDirect3D3
pub const IID_D3D3: u32 = 0xbb22_3240;
/// IID_IDirect3DTexture2, IID_IDirect3DTexture
pub const IID_TEXTURE2: u32 = 0x9328_1502;
pub const IID_TEXTURE: u32 = 0x2cdc_d9e0;

/// IID_IDirect3DHALDevice {84E63DE0-46AA-11CF-816F-0000C020156E}
const HAL_GUID: [u32; 4] = [0x84e6_3de0, 0x11cf_46aa, 0x0000_6f81, 0x6e15_20c0];

fn trace() -> bool {
    static T: OnceLock<bool> = OnceLock::new();
    *T.get_or_init(|| recomp::config::arg_on("D3D_LOG"))
}

macro_rules! d3d_log {
    ($($t:tt)*) => { if trace() { log!($($t)*) } };
}

pub fn new_d3d3() -> u32 {
    com_new(D3D3, 0)
}

fn ok(_: &mut Cpu) -> u32 {
    OK
}
fn add_ref(_: &mut Cpu) -> u32 {
    1
}
fn release(_: &mut Cpu) -> u32 {
    0
}
fn unsupported(_: &mut Cpu) -> u32 {
    log!("warn: unsupported Direct3D method");
    DDERR_GENERIC
}

fn query_none(c: &mut Cpu) -> u32 {
    let id = mem().rd32(arg(c, 1));
    log!("warn: Direct3D QueryInterface({id:#010x}) not supported");
    mem().wr32(arg(c, 2), 0);
    E_NOINTERFACE
}

// ---- IDirect3D3 ---------------------------------------------------------------------------------

/// D3DPRIMCAPS (56 bytes): what a hardware card of 1999 offered for triangles (and lines).
fn prim_caps(p: u32) {
    let m = mem();
    let caps = [
        56,
        0x0000_00f2, // misc: mask Z, cull none/CW/CCW
        0x0003_01b1, // raster: dither, z-test, fog vertex/table, mipmap LOD bias, z-bias, anisotropy
        0xff,        // z compare: all
        0x1fff,      // source blend: all
        0x1fff,      // destination blend: all
        0xff,        // alpha compare: all
        0x0002_4aa8, // shade: Gouraud colour, specular, alpha, fog
        0x0000_0145, // texture: perspective, alpha, transparency, ...
        0x0000_3f3f, // texture filter: point, linear, mip
        0x0000_00ff, // texture blend (legacy)
        0x0000_001f, // texture address: wrap, mirror, clamp, border, independent UV
        0,
        0,
    ];
    for (k, v) in caps.into_iter().enumerate() {
        m.wr32(p + 4 * k as u32, v);
    }
}

/// D3DDEVICEDESC of DirectX 6 (252 bytes) of our one device.
fn device_desc(p: u32) {
    let size = match mem().rd32(p) {
        s @ 1..=252 => s,
        _ => 252,
    };
    let mut d = vec![0u8; 252];
    let mut put = |at: usize, v: u32| d[at..at + 4].copy_from_slice(&v.to_le_bytes());
    put(0, size);
    put(4, 0x7ff); // every field below is valid
    put(8, 2); // D3DCOLOR_RGB
    put(12, 0x0008_2e51); // devcaps: HW rasterization, TL vertices, DrawPrimitive, video memory
    put(16, 8);
    put(20, 1); // transform caps: clip
    put(24, 1); // clipping
    put(28, 16);
    put(32, 0x7); // lighting: point, spot, directional
    put(36, 1); // D3DLIGHTINGMODEL_RGB
    put(40, 8);
    put(156, 0x500); // render bit depths 16, 32
    put(160, 0x600); // z-buffer bit depths 16, 24
    put(164, 0);
    put(168, 65535);
    put(172, 1);
    put(176, 1);
    put(180, 2048);
    put(184, 2048);
    put(204, 2048);
    put(208, 2048);
    put(212, 16);
    for (k, v) in [-4096.0f32, -4096.0, 4096.0, 4096.0].into_iter().enumerate() {
        put(216 + 4 * k, v.to_bits());
    }
    put(240, 2); // FVF caps: 2 texture coordinate sets
    put(244, 0x00ff_ffff); // texture op caps
    d[248..250].copy_from_slice(&8u16.to_le_bytes()); // blend stages
    d[250..252].copy_from_slice(&2u16.to_le_bytes()); // simultaneous textures
    // the primitive caps go in place before the rest is copied over them
    let m = mem();
    let mut tri = [0u8; 56];
    {
        let at = alloc(56);
        prim_caps(at);
        tri.copy_from_slice(m.slice(at, 56));
        free(at);
    }
    d[44..100].copy_from_slice(&tri);
    d[100..156].copy_from_slice(&tri);
    m.slice(p, size as usize).copy_from_slice(&d[..size as usize]);
    if size < 252 {
        // a smaller descriptor (an older SDK): only what fits
        m.slice(p + size, (252 - size) as usize).fill(0);
    }
}

/// EnumDevices(callback, context): callback(GUID*, description, name, HAL desc, HEL desc,
/// context).
fn d3d_enum_devices(c: &mut Cpu) -> u32 {
    let (cb, ctx) = (arg(c, 1), arg(c, 2));
    static DESC: OnceLock<(u32, u32, u32, u32)> = OnceLock::new();
    let &(guid, desc, name, dd) = DESC.get_or_init(|| {
        let guid = alloc(16);
        for (k, v) in HAL_GUID.into_iter().enumerate() {
            mem().wr32(guid + 4 * k as u32, v);
        }
        let dd = alloc(252);
        mem().wr32(dd, 252);
        device_desc(dd);
        (
            guid,
            new_cstr("Direct3D HAL"),
            new_cstr("Direct3D HAL"),
            dd,
        )
    });
    guest_call(c, cb, &[guid, desc, name, dd, dd, ctx]);
    OK
}

/// EnumZBufferFormats(device GUID, callback, context): callback(DDPIXELFORMAT*, context);
/// 16 and 24 bits.
fn d3d_enum_zbuffer_formats(c: &mut Cpu) -> u32 {
    let (cb, ctx) = (arg(c, 2), arg(c, 3));
    let pf = alloc(32);
    let m = mem();
    for (bits, mask) in [(16u32, 0xffffu32), (24, 0xff_ffff)] {
        m.slice(pf, 32).fill(0);
        m.wr32(pf, 32);
        m.wr32(pf + 4, 0x400); // DDPF_ZBUFFER
        m.wr32(pf + 0xc, bits);
        m.wr32(pf + 0x14, mask);
        if guest_call(c, cb, &[pf, ctx]) == 0 {
            break;
        }
    }
    free(pf);
    OK
}

/// CreateDevice(device GUID, render target surface, out, outer)
fn d3d_create_device(c: &mut Cpu) -> u32 {
    let (target, out) = (arg(c, 2), arg(c, 3));
    d3d_log!("CreateDevice on surface {target:#x}");
    let dev = com_new(DEVICE3, 0);
    STATE.with_borrow_mut(|st| st.target = target);
    mem().wr32(out, dev);
    OK
}

/// CreateViewport(out, outer)
fn d3d_create_viewport(c: &mut Cpu) -> u32 {
    let vp = com_new(VIEWPORT3, 0);
    lock(&VIEWPORTS).insert(
        vp,
        Viewport {
            rect: [0, 0, 640, 480],
            background: 0,
        },
    );
    mem().wr32(arg(c, 1), vp);
    OK
}

/// CreateMaterial(out, outer)
fn d3d_create_material(c: &mut Cpu) -> u32 {
    let mat = com_new(MATERIAL3, 0);
    lock(&MATERIALS).insert(mat, 0xff00_0000);
    mem().wr32(arg(c, 1), mat);
    OK
}

/// CreateLight(out, outer): lights are not used yet (pre-transformed vertices carry their
/// colour).
fn d3d_create_light(c: &mut Cpu) -> u32 {
    mem().wr32(arg(c, 1), com_new(LIGHT, 0));
    OK
}

/// CreateVertexBuffer(D3DVERTEXBUFFERDESC*, out, flags, outer): the vertices in guest memory.
fn d3d_create_vertex_buffer(c: &mut Cpu) -> u32 {
    let (desc, out) = (arg(c, 1), arg(c, 2));
    let m = mem();
    let (fvf, n) = (m.rd32(desc + 8), m.rd32(desc + 12));
    let stride = Layout::fvf(fvf, 0).stride;
    let vb = com_new(VERTEX_BUFFER, 0);
    lock(&BUFFERS).insert(
        vb,
        Buffer {
            fvf,
            n,
            data: alloc((stride * n).max(4)),
        },
    );
    d3d_log!("CreateVertexBuffer {vb:#x}: {n} vertices of FVF {fvf:#x}");
    m.wr32(out, vb);
    OK
}

fn d3d_find_device(_: &mut Cpu) -> u32 {
    log!("warn: IDirect3D3::FindDevice is not supported");
    DDERR_INVALIDPARAMS
}

static D3D3: &[Import] = &[
    ("IDirect3D3::QueryInterface", 3, query_none),
    ("IDirect3D3::AddRef", 1, add_ref),
    ("IDirect3D3::Release", 1, release),
    ("IDirect3D3::EnumDevices", 3, d3d_enum_devices),
    ("IDirect3D3::CreateLight", 3, d3d_create_light),
    ("IDirect3D3::CreateMaterial", 3, d3d_create_material),
    ("IDirect3D3::CreateViewport", 3, d3d_create_viewport),
    ("IDirect3D3::FindDevice", 3, d3d_find_device),
    ("IDirect3D3::CreateDevice", 5, d3d_create_device),
    ("IDirect3D3::CreateVertexBuffer", 5, d3d_create_vertex_buffer),
    ("IDirect3D3::EnumZBufferFormats", 4, d3d_enum_zbuffer_formats),
    ("IDirect3D3::EvictManagedTextures", 1, ok),
];

// ---- objects ------------------------------------------------------------------------------------

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

struct Viewport {
    /// x, y, width, height
    rect: [u32; 4],
    /// the material whose colour Clear fills with
    background: u32,
}

struct Buffer {
    fvf: u32,
    n: u32,
    data: u32,
}

type Map<T> = LazyLock<Mutex<HashMap<u32, T>>>;

static VIEWPORTS: Map<Viewport> = LazyLock::new(Default::default);
/// materials: their diffuse colour as ARGB
static MATERIALS: Map<u32> = LazyLock::new(Default::default);
static BUFFERS: Map<Buffer> = LazyLock::new(Default::default);
/// IDirect3DTexture2 objects by their surface (one each), and the surface of each
static TEXTURES: LazyLock<Mutex<(HashMap<u32, u32>, HashMap<u32, u32>)>> =
    LazyLock::new(Default::default);

/// The IDirect3DTexture2 of a texture surface (IDirectDrawSurface4::QueryInterface).
pub fn texture_of(surface: u32) -> u32 {
    let mut t = lock(&TEXTURES);
    if let Some(&obj) = t.0.get(&surface) {
        return obj;
    }
    let obj = com_new(TEXTURE2, 0);
    t.0.insert(surface, obj);
    t.1.insert(obj, surface);
    obj
}

/// The surface of a texture object or handle (0: none).
fn surface_of(texture: u32) -> u32 {
    lock(&TEXTURES).1.get(&texture).copied().unwrap_or(0)
}

/// A surface was released: its texture object and GL texture go.
pub fn surface_gone(surface: u32) {
    {
        let mut t = lock(&TEXTURES);
        if let Some(obj) = t.0.remove(&surface) {
            t.1.remove(&obj);
        }
    }
    if !RENDER.with_borrow(|r| r.as_ref().is_some_and(|r| r.textures.contains_key(&surface))) {
        return;
    }
    super::window::with_gl(|gl| {
        RENDER.with_borrow_mut(|r| {
            if let Some(r) = r
                && let Some(t) = r.textures.remove(&surface)
            {
                r.flush_batch(gl);
                unsafe { gl.delete_texture(t.tex) };
            }
        })
    });
}

// ---- IDirect3DTexture2, IDirect3DMaterial3, IDirect3DLight ----------------------------------------

/// GetHandle(device, &handle): the texture object itself.
fn tex_get_handle(c: &mut Cpu) -> u32 {
    mem().wr32(arg(c, 2), arg(c, 0));
    OK
}

/// Load(source texture): its surface's pixels into ours.
fn tex_load(c: &mut Cpu) -> u32 {
    let (dst, src) = (surface_of(arg(c, 0)), surface_of(arg(c, 1)));
    if ddraw::load(dst, src) {
        OK
    } else {
        log!("warn: IDirect3DTexture2::Load {src:#x} -> {dst:#x}: not the same size");
        DDERR_INVALIDPARAMS
    }
}

fn tex_query_interface(c: &mut Cpu) -> u32 {
    let (this, id, out) = (arg(c, 0), mem().rd32(arg(c, 1)), arg(c, 2));
    match id {
        IID_TEXTURE2 | IID_TEXTURE => {
            mem().wr32(out, this);
            OK
        }
        // a surface interface: the surface itself
        0x6c14_db81 | 0x5780_5885 | 0xda04_4e00 | 0x0b2b_8630 => {
            mem().wr32(out, surface_of(this));
            OK
        }
        _ => query_none(c),
    }
}

static TEXTURE2: &[Import] = &[
    ("IDirect3DTexture2::QueryInterface", 3, tex_query_interface),
    ("IDirect3DTexture2::AddRef", 1, add_ref),
    ("IDirect3DTexture2::Release", 1, release),
    ("IDirect3DTexture2::GetHandle", 3, tex_get_handle),
    ("IDirect3DTexture2::PaletteChanged", 3, ok),
    ("IDirect3DTexture2::Load", 2, tex_load),
];

/// D3DMATERIAL's diffuse colour (4 floats at +4) as ARGB.
fn mat_set_material(c: &mut Cpu) -> u32 {
    let (this, p) = (arg(c, 0), arg(c, 1));
    let m = mem();
    let ch = |k: u32| (f32::from_bits(m.rd32(p + 4 + 4 * k)).clamp(0.0, 1.0) * 255.0).round() as u32;
    let argb = ch(3) << 24 | ch(0) << 16 | ch(1) << 8 | ch(2);
    lock(&MATERIALS).insert(this, argb);
    OK
}

fn mat_get_material(c: &mut Cpu) -> u32 {
    let (this, p) = (arg(c, 0), arg(c, 1));
    let argb = lock(&MATERIALS).get(&this).copied().unwrap_or(0);
    let m = mem();
    let size = m.rd32(p).clamp(8, 80);
    m.slice(p + 4, size as usize - 4).fill(0);
    for (k, s) in [16, 8, 0, 24].into_iter().enumerate() {
        m.wr32(p + 4 + 4 * k as u32, ((argb >> s & 0xff) as f32 / 255.0).to_bits());
    }
    OK
}

/// GetHandle(device, &handle): the material object itself.
fn mat_get_handle(c: &mut Cpu) -> u32 {
    mem().wr32(arg(c, 2), arg(c, 0));
    OK
}

static MATERIAL3: &[Import] = &[
    ("IDirect3DMaterial3::QueryInterface", 3, query_none),
    ("IDirect3DMaterial3::AddRef", 1, add_ref),
    ("IDirect3DMaterial3::Release", 1, release),
    ("IDirect3DMaterial3::SetMaterial", 2, mat_set_material),
    ("IDirect3DMaterial3::GetMaterial", 2, mat_get_material),
    ("IDirect3DMaterial3::GetHandle", 3, mat_get_handle),
];

static LIGHT: &[Import] = &[
    ("IDirect3DLight::QueryInterface", 3, query_none),
    ("IDirect3DLight::AddRef", 1, add_ref),
    ("IDirect3DLight::Release", 1, release),
    ("IDirect3DLight::Initialize", 2, ok),
    ("IDirect3DLight::SetLight", 2, ok),
    ("IDirect3DLight::GetLight", 2, unsupported),
];

// ---- IDirect3DViewport3 -------------------------------------------------------------------------

/// SetViewport(D3DVIEWPORT*) and SetViewport2(D3DVIEWPORT2*): x, y, width, height at +4.
fn vp_set_viewport(c: &mut Cpu) -> u32 {
    let (this, p) = (arg(c, 0), arg(c, 1));
    let m = mem();
    let rect = [4, 8, 12, 16].map(|o| m.rd32(p + o));
    d3d_log!("viewport {this:#x}: {rect:?}");
    if let Some(v) = lock(&VIEWPORTS).get_mut(&this) {
        v.rect = rect;
    }
    STATE.with_borrow_mut(|st| {
        if st.viewport_obj == this {
            st.viewport = rect;
        }
    });
    OK
}

/// GetViewport(D3DVIEWPORT*): scale and maximum as Direct3D derives them.
fn vp_get_viewport(c: &mut Cpu) -> u32 {
    let (this, p) = (arg(c, 0), arg(c, 1));
    let [x, y, w, h] = lock(&VIEWPORTS).get(&this).map_or([0; 4], |v| v.rect);
    let m = mem();
    let f = |v: f32| v.to_bits();
    for (k, v) in [
        x,
        y,
        w,
        h,
        f(w as f32 / 2.0),
        f(h as f32 / 2.0),
        f(1.0),
        f(1.0),
        f(0.0),
        f(1.0),
    ]
    .into_iter()
    .enumerate()
    {
        m.wr32(p + 4 + 4 * k as u32, v);
    }
    OK
}

/// GetViewport2(D3DVIEWPORT2*): the clip volume of a projection to -1...1.
fn vp_get_viewport2(c: &mut Cpu) -> u32 {
    let (this, p) = (arg(c, 0), arg(c, 1));
    let [x, y, w, h] = lock(&VIEWPORTS).get(&this).map_or([0; 4], |v| v.rect);
    let m = mem();
    let f = |v: f32| v.to_bits();
    for (k, v) in [x, y, w, h, f(-1.0), f(1.0), f(2.0), f(2.0), f(0.0), f(1.0)]
        .into_iter()
        .enumerate()
    {
        m.wr32(p + 4 + 4 * k as u32, v);
    }
    OK
}

fn vp_set_background(c: &mut Cpu) -> u32 {
    if let Some(v) = lock(&VIEWPORTS).get_mut(&arg(c, 0)) {
        v.background = arg(c, 1);
    }
    OK
}

fn vp_get_background(c: &mut Cpu) -> u32 {
    let b = lock(&VIEWPORTS).get(&arg(c, 0)).map_or(0, |v| v.background);
    mem().wr32(arg(c, 1), b);
    if arg(c, 2) != 0 {
        mem().wr32(arg(c, 2), (b != 0) as u32);
    }
    OK
}

/// The D3DRECTs (x1, y1, x2, y2) at `p`.
fn rects(n: u32, p: u32) -> Vec<[i32; 4]> {
    let m = mem();
    (0..n)
        .map(|k| p + 16 * k)
        .map(|r| [0, 4, 8, 12].map(|o| m.rd32(r + o) as i32))
        .collect()
}

/// Clear(count, rects, flags): the colour of the background material, depth 1.
fn vp_clear(c: &mut Cpu) -> u32 {
    let (this, n, p, flags) = (arg(c, 0), arg(c, 1), arg(c, 2), arg(c, 3));
    let bg = lock(&VIEWPORTS).get(&this).map_or(0, |v| v.background);
    let color = lock(&MATERIALS).get(&bg).copied().unwrap_or(0);
    clear(this, &rects(n, p), flags, color, 1.0);
    OK
}

/// Clear2(count, rects, flags, colour, z, stencil)
fn vp_clear2(c: &mut Cpu) -> u32 {
    let (this, n, p, flags, color) = (arg(c, 0), arg(c, 1), arg(c, 2), arg(c, 3), arg(c, 4));
    clear(this, &rects(n, p), flags, color, f32::from_bits(arg(c, 5)));
    OK
}

fn clear(vp: u32, rects: &[[i32; 4]], flags: u32, color: u32, z: f32) {
    let rect = lock(&VIEWPORTS).get(&vp).map_or([0, 0, 640, 480], |v| v.rect);
    d3d_log!("Clear {vp:#x} {rects:?} flags {flags:#x} colour {color:#010x} z {z}");
    VIEW.set(None);
    with_render(|r, _, gl| r.clear(gl, rect, rects, flags, color, z));
}

static VIEWPORT3: &[Import] = &[
    ("IDirect3DViewport3::QueryInterface", 3, query_none),
    ("IDirect3DViewport3::AddRef", 1, add_ref),
    ("IDirect3DViewport3::Release", 1, release),
    ("IDirect3DViewport3::Initialize", 2, ok),
    ("IDirect3DViewport3::GetViewport", 2, vp_get_viewport),
    ("IDirect3DViewport3::SetViewport", 2, vp_set_viewport),
    ("IDirect3DViewport3::TransformVertices", 5, unsupported),
    ("IDirect3DViewport3::LightElements", 3, unsupported),
    ("IDirect3DViewport3::SetBackground", 2, vp_set_background),
    ("IDirect3DViewport3::GetBackground", 3, vp_get_background),
    ("IDirect3DViewport3::SetBackgroundDepth", 2, ok),
    ("IDirect3DViewport3::GetBackgroundDepth", 3, unsupported),
    ("IDirect3DViewport3::Clear", 4, vp_clear),
    ("IDirect3DViewport3::AddLight", 2, ok),
    ("IDirect3DViewport3::DeleteLight", 2, ok),
    ("IDirect3DViewport3::NextLight", 4, unsupported),
    ("IDirect3DViewport3::GetViewport2", 2, vp_get_viewport2),
    ("IDirect3DViewport3::SetViewport2", 2, vp_set_viewport),
    ("IDirect3DViewport3::SetBackgroundDepth2", 2, ok),
    ("IDirect3DViewport3::GetBackgroundDepth2", 3, unsupported),
    ("IDirect3DViewport3::Clear2", 7, vp_clear2),
];

// ---- IDirect3DVertexBuffer ----------------------------------------------------------------------

/// Lock(flags, &data, &size)
fn vb_lock(c: &mut Cpu) -> u32 {
    let (this, data, size) = (arg(c, 0), arg(c, 2), arg(c, 3));
    let b = lock(&BUFFERS);
    let Some(b) = b.get(&this) else {
        return DDERR_INVALIDPARAMS;
    };
    mem().wr32(data, b.data);
    if size != 0 {
        mem().wr32(size, Layout::fvf(b.fvf, 0).stride * b.n);
    }
    OK
}

/// GetVertexBufferDesc(D3DVERTEXBUFFERDESC*)
fn vb_get_desc(c: &mut Cpu) -> u32 {
    let (this, p) = (arg(c, 0), arg(c, 1));
    let b = lock(&BUFFERS);
    let Some(b) = b.get(&this) else {
        return DDERR_INVALIDPARAMS;
    };
    let m = mem();
    m.wr32(p + 4, 0);
    m.wr32(p + 8, b.fvf);
    m.wr32(p + 12, b.n);
    OK
}

fn vb_release(c: &mut Cpu) -> u32 {
    if let Some(b) = lock(&BUFFERS).remove(&arg(c, 0)) {
        free(b.data);
    }
    0
}

static VERTEX_BUFFER: &[Import] = &[
    ("IDirect3DVertexBuffer::QueryInterface", 3, query_none),
    ("IDirect3DVertexBuffer::AddRef", 1, add_ref),
    ("IDirect3DVertexBuffer::Release", 1, vb_release),
    ("IDirect3DVertexBuffer::Lock", 4, vb_lock),
    ("IDirect3DVertexBuffer::Unlock", 1, ok),
    ("IDirect3DVertexBuffer::ProcessVertices", 8, unsupported),
    ("IDirect3DVertexBuffer::GetVertexBufferDesc", 2, vb_get_desc),
    ("IDirect3DVertexBuffer::Optimize", 3, ok),
];

// ---- IDirect3DDevice3 -----------------------------------------------------------------------------

fn dev_get_caps(c: &mut Cpu) -> u32 {
    for k in [1, 2] {
        if arg(c, k) != 0 {
            device_desc(arg(c, k));
        }
    }
    OK
}

/// EnumTextureFormats(callback, context): callback(DDPIXELFORMAT*, context); 16-bit 555, 565,
/// 1555, 4444 and 32-bit 8888.
fn dev_enum_texture_formats(c: &mut Cpu) -> u32 {
    let (cb, ctx) = (arg(c, 1), arg(c, 2));
    let pf = alloc(32);
    let m = mem();
    // (flags, bits, r, g, b, a): DDPF_RGB 0x40, DDPF_ALPHAPIXELS 1
    let formats: [(u32, u32, u32, u32, u32, u32); 5] = [
        (0x40, 16, 0x7c00, 0x03e0, 0x001f, 0),
        (0x40, 16, 0xf800, 0x07e0, 0x001f, 0),
        (0x41, 16, 0x7c00, 0x03e0, 0x001f, 0x8000),
        (0x41, 16, 0x0f00, 0x00f0, 0x000f, 0xf000),
        (0x41, 32, 0xff_0000, 0xff00, 0xff, 0xff00_0000),
    ];
    for (flags, bits, r, g, b, a) in formats {
        m.slice(pf, 32).fill(0);
        m.wr32(pf, 32);
        m.wr32(pf + 4, flags);
        m.wr32(pf + 0xc, bits);
        m.wr32(pf + 0x10, r);
        m.wr32(pf + 0x14, g);
        m.wr32(pf + 0x18, b);
        m.wr32(pf + 0x1c, a);
        if guest_call(c, cb, &[pf, ctx]) == 0 {
            break;
        }
    }
    free(pf);
    OK
}

fn dev_get_direct3d(c: &mut Cpu) -> u32 {
    mem().wr32(arg(c, 1), new_d3d3());
    OK
}

fn dev_set_current_viewport(c: &mut Cpu) -> u32 {
    let vp = arg(c, 1);
    let rect = lock(&VIEWPORTS).get(&vp).map(|v| v.rect);
    STATE.with_borrow_mut(|st| {
        st.viewport_obj = vp;
        if let Some(r) = rect {
            st.viewport = r;
        }
    });
    OK
}

fn dev_get_current_viewport(c: &mut Cpu) -> u32 {
    let vp = STATE.with_borrow(|st| st.viewport_obj);
    mem().wr32(arg(c, 1), vp);
    OK
}

fn dev_next_viewport(c: &mut Cpu) -> u32 {
    let vp = STATE.with_borrow(|st| st.viewport_obj);
    mem().wr32(arg(c, 2), vp);
    OK
}

fn dev_get_render_target(c: &mut Cpu) -> u32 {
    let t = STATE.with_borrow(|st| st.target);
    mem().wr32(arg(c, 1), t);
    OK
}

fn dev_set_render_target(c: &mut Cpu) -> u32 {
    flush_all();
    STATE.with_borrow_mut(|st| st.target = arg(c, 1));
    OK
}

fn dev_validate_device(c: &mut Cpu) -> u32 {
    if arg(c, 1) != 0 {
        mem().wr32(arg(c, 1), 1);
    }
    OK
}

fn dev_end_scene(_: &mut Cpu) -> u32 {
    finish();
    mesh::end_picture();
    VIEW.set(None);
    OK
}

fn dev_set_render_state(c: &mut Cpu) -> u32 {
    let (k, v) = (arg(c, 1), arg(c, 2));
    STATE.with_borrow_mut(|st| st.set(k as usize, v));
    OK
}

fn dev_get_render_state(c: &mut Cpu) -> u32 {
    let k = arg(c, 1) as usize;
    let v = STATE.with_borrow(|st| st.rs.get(k).copied().unwrap_or(0));
    mem().wr32(arg(c, 2), v);
    OK
}

fn dev_get_light_state(c: &mut Cpu) -> u32 {
    mem().wr32(arg(c, 2), 0);
    OK
}

fn dev_set_texture_stage_state(c: &mut Cpu) -> u32 {
    let (stage, k, v) = (arg(c, 1) as usize, arg(c, 2) as usize, arg(c, 3));
    STATE.with_borrow_mut(|st| {
        let Some(t) = st.tss.get_mut(stage) else {
            return;
        };
        if t.get(k).is_some_and(|&s| s != v) {
            d3d_log!("stage {stage} state {k} = {v:#x}");
        }
        // ADDRESS sets both directions
        let keys = if k == TSS_ADDRESS {
            &[TSS_ADDRESS, TSS_ADDRESSU, TSS_ADDRESSV][..]
        } else {
            &[k][..]
        };
        for &k in keys {
            if let Some(s) = t.get_mut(k) {
                *s = v;
            }
        }
    });
    OK
}

fn dev_get_texture_stage_state(c: &mut Cpu) -> u32 {
    let (stage, k) = (arg(c, 1) as usize, arg(c, 2) as usize);
    let v = STATE.with_borrow(|st| {
        st.tss
            .get(stage)
            .and_then(|t| t.get(k))
            .copied()
            .unwrap_or(0)
    });
    mem().wr32(arg(c, 3), v);
    OK
}

/// SetTexture(stage, IDirect3DTexture2)
fn dev_set_texture(c: &mut Cpu) -> u32 {
    let (stage, t) = (arg(c, 1) as usize, arg(c, 2));
    let s = surface_of(t);
    STATE.with_borrow_mut(|st| {
        if let Some(x) = st.tex.get_mut(stage) {
            *x = s;
        }
    });
    OK
}

fn dev_get_texture(c: &mut Cpu) -> u32 {
    let stage = arg(c, 1) as usize;
    let s = STATE.with_borrow(|st| st.tex.get(stage).copied().unwrap_or(0));
    let t = if s != 0 { texture_of(s) } else { 0 };
    mem().wr32(arg(c, 2), t);
    OK
}

/// DrawPrimitive(type, FVF, vertices, count, flags)
fn dev_draw_primitive(c: &mut Cpu) -> u32 {
    let (kind, fvf, verts, n) = (arg(c, 1), arg(c, 2), arg(c, 3), arg(c, 4));
    with_seq(|seq| {
        seq.extend(0..n);
        draw(kind, &Layout::fvf(fvf, verts), n, seq)
    });
    OK
}

/// DrawIndexedPrimitive(type, FVF, vertices, vertex count, 16-bit indices, index count, flags)
fn dev_draw_indexed_primitive(c: &mut Cpu) -> u32 {
    let (kind, fvf, verts, n, idx, ni) = (
        arg(c, 1),
        arg(c, 2),
        arg(c, 3),
        arg(c, 4),
        arg(c, 5),
        arg(c, 6),
    );
    with_seq(|seq| {
        indices(seq, idx, ni, n);
        draw(kind, &Layout::fvf(fvf, verts), n, seq)
    });
    OK
}

/// `ni` 16-bit indices at `idx` below `n`, into `seq`.
fn indices(seq: &mut Vec<u32>, idx: u32, ni: u32, n: u32) {
    let m = mem();
    seq.extend(
        (0..ni)
            .map(|k| m.rd16(idx + 2 * k) as u32)
            .filter(|&i| i < n),
    );
}

/// `f` with an empty buffer for a draw's vertex order, kept from draw to draw.
fn with_seq(f: impl FnOnce(&mut Vec<u32>)) {
    thread_local! {
        static SEQ: std::cell::Cell<Vec<u32>> = const { std::cell::Cell::new(Vec::new()) };
    }
    let mut seq = SEQ.take();
    seq.clear();
    f(&mut seq);
    SEQ.set(seq);
}

/// DrawPrimitiveStrided(type, FVF, D3DDRAWPRIMITIVESTRIDEDDATA*, count, flags)
fn dev_draw_primitive_strided(c: &mut Cpu) -> u32 {
    let (kind, fvf, data, n) = (arg(c, 1), arg(c, 2), arg(c, 3), arg(c, 4));
    with_seq(|seq| {
        seq.extend(0..n);
        draw(kind, &Layout::strided(fvf, data), n, seq)
    });
    OK
}

/// DrawIndexedPrimitiveStrided(type, FVF, strided data, vertex count, indices, index count,
/// flags)
fn dev_draw_indexed_primitive_strided(c: &mut Cpu) -> u32 {
    let (kind, fvf, data, n, idx, ni) = (
        arg(c, 1),
        arg(c, 2),
        arg(c, 3),
        arg(c, 4),
        arg(c, 5),
        arg(c, 6),
    );
    with_seq(|seq| {
        indices(seq, idx, ni, n);
        draw(kind, &Layout::strided(fvf, data), n, seq)
    });
    OK
}

fn buffer(vb: u32) -> Option<(Layout, u32)> {
    lock(&BUFFERS)
        .get(&vb)
        .map(|b| (Layout::fvf(b.fvf, b.data), b.n))
}

/// DrawPrimitiveVB(type, vertex buffer, first, count, flags)
fn dev_draw_primitive_vb(c: &mut Cpu) -> u32 {
    let (kind, vb, first, n) = (arg(c, 1), arg(c, 2), arg(c, 3), arg(c, 4));
    let Some((layout, total)) = buffer(vb) else {
        return DDERR_INVALIDPARAMS;
    };
    with_seq(|seq| {
        seq.extend((first..first.saturating_add(n)).filter(|&i| i < total));
        draw(kind, &layout, total, seq)
    });
    OK
}

/// DrawIndexedPrimitiveVB(type, vertex buffer, indices, index count, flags)
fn dev_draw_indexed_primitive_vb(c: &mut Cpu) -> u32 {
    let (kind, vb, idx, ni) = (arg(c, 1), arg(c, 2), arg(c, 3), arg(c, 4));
    let Some((layout, total)) = buffer(vb) else {
        return DDERR_INVALIDPARAMS;
    };
    with_seq(|seq| {
        indices(seq, idx, ni, total);
        draw(kind, &layout, total, seq)
    });
    OK
}

static DEVICE3: &[Import] = &[
    ("IDirect3DDevice3::QueryInterface", 3, query_none),
    ("IDirect3DDevice3::AddRef", 1, add_ref),
    ("IDirect3DDevice3::Release", 1, release),
    ("IDirect3DDevice3::GetCaps", 3, dev_get_caps),
    ("IDirect3DDevice3::GetStats", 2, unsupported),
    ("IDirect3DDevice3::AddViewport", 2, ok),
    ("IDirect3DDevice3::DeleteViewport", 2, ok),
    ("IDirect3DDevice3::NextViewport", 4, dev_next_viewport),
    (
        "IDirect3DDevice3::EnumTextureFormats",
        3,
        dev_enum_texture_formats,
    ),
    ("IDirect3DDevice3::BeginScene", 1, ok),
    ("IDirect3DDevice3::EndScene", 1, dev_end_scene),
    ("IDirect3DDevice3::GetDirect3D", 2, dev_get_direct3d),
    (
        "IDirect3DDevice3::SetCurrentViewport",
        2,
        dev_set_current_viewport,
    ),
    (
        "IDirect3DDevice3::GetCurrentViewport",
        2,
        dev_get_current_viewport,
    ),
    ("IDirect3DDevice3::SetRenderTarget", 3, dev_set_render_target),
    ("IDirect3DDevice3::GetRenderTarget", 2, dev_get_render_target),
    ("IDirect3DDevice3::Begin", 4, unsupported),
    ("IDirect3DDevice3::BeginIndexed", 6, unsupported),
    ("IDirect3DDevice3::Vertex", 2, unsupported),
    ("IDirect3DDevice3::Index", 2, unsupported),
    ("IDirect3DDevice3::End", 2, unsupported),
    ("IDirect3DDevice3::GetRenderState", 3, dev_get_render_state),
    ("IDirect3DDevice3::SetRenderState", 3, dev_set_render_state),
    ("IDirect3DDevice3::GetLightState", 3, dev_get_light_state),
    ("IDirect3DDevice3::SetLightState", 3, ok),
    ("IDirect3DDevice3::SetTransform", 3, ok),
    ("IDirect3DDevice3::GetTransform", 3, unsupported),
    ("IDirect3DDevice3::MultiplyTransform", 3, unsupported),
    ("IDirect3DDevice3::DrawPrimitive", 6, dev_draw_primitive),
    (
        "IDirect3DDevice3::DrawIndexedPrimitive",
        8,
        dev_draw_indexed_primitive,
    ),
    ("IDirect3DDevice3::SetClipStatus", 2, ok),
    ("IDirect3DDevice3::GetClipStatus", 2, unsupported),
    (
        "IDirect3DDevice3::DrawPrimitiveStrided",
        6,
        dev_draw_primitive_strided,
    ),
    (
        "IDirect3DDevice3::DrawIndexedPrimitiveStrided",
        8,
        dev_draw_indexed_primitive_strided,
    ),
    ("IDirect3DDevice3::DrawPrimitiveVB", 6, dev_draw_primitive_vb),
    (
        "IDirect3DDevice3::DrawIndexedPrimitiveVB",
        6,
        dev_draw_indexed_primitive_vb,
    ),
    ("IDirect3DDevice3::ComputeSphereVisibility", 6, unsupported),
    ("IDirect3DDevice3::GetTexture", 3, dev_get_texture),
    ("IDirect3DDevice3::SetTexture", 3, dev_set_texture),
    (
        "IDirect3DDevice3::GetTextureStageState",
        4,
        dev_get_texture_stage_state,
    ),
    (
        "IDirect3DDevice3::SetTextureStageState",
        4,
        dev_set_texture_stage_state,
    ),
    ("IDirect3DDevice3::ValidateDevice", 2, dev_validate_device),
];

// ---- device state -------------------------------------------------------------------------------

// render states (D3DRENDERSTATETYPE)
const RS_TEXTUREHANDLE: usize = 1;
const RS_TEXTUREADDRESS: usize = 3;
const RS_ZENABLE: usize = 7;
const RS_SHADEMODE: usize = 9;
const RS_ZWRITEENABLE: usize = 14;
const RS_ALPHATESTENABLE: usize = 15;
const RS_TEXTUREMAG: usize = 17;
const RS_TEXTUREMIN: usize = 18;
const RS_SRCBLEND: usize = 19;
const RS_DESTBLEND: usize = 20;
const RS_TEXTUREMAPBLEND: usize = 21;
const RS_CULLMODE: usize = 22;
const RS_ZFUNC: usize = 23;
const RS_ALPHAREF: usize = 24;
const RS_ALPHAFUNC: usize = 25;
const RS_ALPHABLENDENABLE: usize = 27;
const RS_FOGENABLE: usize = 28;
const RS_SPECULARENABLE: usize = 29;
const RS_FOGCOLOR: usize = 34;
const RS_FOGTABLEMODE: usize = 35;
const RS_FOGTABLESTART: usize = 36;
const RS_FOGTABLEEND: usize = 37;
const RS_FOGTABLEDENSITY: usize = 38;
const RS_COLORKEYENABLE: usize = 41;
const RS_TEXTUREADDRESSU: usize = 44;
const RS_TEXTUREADDRESSV: usize = 45;
const RS_TEXTUREFACTOR: usize = 60;
// texture stage states (D3DTEXTURESTAGESTATETYPE)
const TSS_COLOROP: usize = 1;
const TSS_COLORARG1: usize = 2;
const TSS_COLORARG2: usize = 3;
const TSS_ALPHAOP: usize = 4;
const TSS_ALPHAARG1: usize = 5;
const TSS_ALPHAARG2: usize = 6;
// environment bump mapping: the 2x2 matrix the offsets are turned by, the luminance's scale
// and offset (floats)
const TSS_BUMPENVMAT00: usize = 7;
const TSS_BUMPENVMAT01: usize = 8;
const TSS_BUMPENVMAT10: usize = 9;
const TSS_BUMPENVMAT11: usize = 10;
const TSS_TEXCOORDINDEX: usize = 11;
const TSS_ADDRESS: usize = 12;
const TSS_BUMPENVLSCALE: usize = 22;
const TSS_BUMPENVLOFFSET: usize = 23;
// D3DTOP: offsets for the next stage's texture coordinates, and with luminance
const TOP_BUMPENVMAP: u32 = 22;
const TOP_BUMPENVMAPLUMINANCE: u32 = 23;
const TSS_ADDRESSU: usize = 13;
const TSS_ADDRESSV: usize = 14;
const TSS_MAGFILTER: usize = 16;
const TSS_MINFILTER: usize = 17;
const TSS_MIPFILTER: usize = 18;
/// Our own alpha operation for the legacy D3DTBLEND_MODULATE: the texture's alpha if it has
/// one, else the diffuse colour's.
const TOP_TEXTURE_ALPHA_OR_DIFFUSE: u32 = 100;

/// What the device was told: render states, texture stage states, textures, viewport.
struct State {
    rs: [u32; 256],
    tss: [[u32; 32]; 8],
    /// the texture surface of each stage
    tex: [u32; 8],
    /// x, y, width, height
    viewport: [u32; 4],
    viewport_obj: u32,
    target: u32,
}

impl State {
    fn new() -> State {
        let mut rs = [0; 256];
        for (k, v) in [
            (4, 1),            // texture perspective
            (8, 3),            // fill solid
            (RS_SHADEMODE, 2), // Gouraud
            (RS_ZWRITEENABLE, 1),
            (RS_SRCBLEND, 2),  // one
            (RS_DESTBLEND, 1), // zero
            (RS_CULLMODE, 3),  // counter-clockwise
            (RS_ZFUNC, 4),     // less or equal
            (RS_ALPHAFUNC, 8), // always
            (RS_TEXTUREFACTOR, 0xffff_ffff),
        ] {
            rs[k] = v;
        }
        let mut tss = [[0; 32]; 8];
        for (k, t) in tss.iter_mut().enumerate() {
            // stage 0 modulates the texture with the diffuse colour; the others are off
            t[TSS_COLOROP] = if k == 0 { 4 } else { 1 };
            t[TSS_COLORARG1] = 2;
            t[TSS_COLORARG2] = 1;
            t[TSS_ALPHAOP] = if k == 0 { 2 } else { 1 };
            t[TSS_ALPHAARG1] = 2;
            t[TSS_ALPHAARG2] = 1;
            t[TSS_TEXCOORDINDEX] = k as u32;
            t[TSS_ADDRESSU] = 1;
            t[TSS_ADDRESSV] = 1;
            t[TSS_MAGFILTER] = 1;
            t[TSS_MINFILTER] = 1;
            t[TSS_MIPFILTER] = 1;
        }
        State {
            rs,
            tss,
            tex: [0; 8],
            viewport: [0, 0, 640, 480],
            viewport_obj: 0,
            target: 0,
        }
    }

    /// SetRenderState: the legacy texture states of DirectX 5 set stage 0's, as Direct3D 6
    /// does.
    fn set(&mut self, k: usize, v: u32) {
        let Some(s) = self.rs.get_mut(k) else {
            return;
        };
        if trace() && *s != v {
            log!("render state {k} = {v:#x}");
        }
        *s = v;
        let t = &mut self.tss[0];
        match k {
            RS_TEXTUREHANDLE => self.tex[0] = surface_of(v),
            RS_TEXTUREADDRESS => (t[TSS_ADDRESSU], t[TSS_ADDRESSV]) = (v, v),
            RS_TEXTUREADDRESSU => t[TSS_ADDRESSU] = v,
            RS_TEXTUREADDRESSV => t[TSS_ADDRESSV] = v,
            // D3DFILTER: nearest, linear, then the mipmapped ones
            RS_TEXTUREMAG => t[TSS_MAGFILTER] = if v == 1 { 1 } else { 2 },
            RS_TEXTUREMIN => {
                t[TSS_MINFILTER] = if matches!(v, 1 | 3 | 4) { 1 } else { 2 };
                t[TSS_MIPFILTER] = match v {
                    3 | 5 => 2,
                    4 | 6 => 3,
                    _ => 1,
                };
            }
            RS_TEXTUREMAPBLEND => {
                // (colour op, arg1, arg2, alpha op, arg1, arg2)
                let ops = match v {
                    // decal, decal mask, copy: the texture
                    1 | 5 | 7 => [2, 2, 1, 2, 2, 1],
                    // modulate, modulate mask
                    2 | 6 => [4, 2, 0, TOP_TEXTURE_ALPHA_OR_DIFFUSE, 2, 0],
                    // decal alpha: the texture over the diffuse colour by its alpha
                    3 => [13, 2, 0, 3, 2, 0],
                    // modulate alpha
                    4 => [4, 2, 0, 4, 2, 0],
                    // add
                    8 => [7, 2, 0, 3, 2, 0],
                    _ => return,
                };
                for (k, o) in [
                    TSS_COLOROP,
                    TSS_COLORARG1,
                    TSS_COLORARG2,
                    TSS_ALPHAOP,
                    TSS_ALPHAARG1,
                    TSS_ALPHAARG2,
                ]
                .into_iter()
                .zip(ops)
                {
                    t[k] = o;
                }
            }
            _ => {}
        }
    }
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::new());
    static RENDER: RefCell<Option<Render>> = const { RefCell::new(None) };
}

// ---- vertices -----------------------------------------------------------------------------------

/// Where a vertex's parts are: (address of vertex 0, stride) for the position, colours and two
/// texture coordinate sets.
struct Layout {
    pos: (u32, u32),
    diffuse: Option<(u32, u32)>,
    specular: Option<(u32, u32)>,
    tex: [Option<(u32, u32)>; 8],
    /// pre-transformed (XYZRHW)
    rhw: bool,
    stride: u32,
}

impl Layout {
    /// Vertices of format `fvf` one after the other at `base`: XYZ[RHW], [normal],
    /// [reserved], [diffuse], [specular], texture coordinates.
    fn fvf(fvf: u32, base: u32) -> Layout {
        let rhw = fvf & 0xe == 4;
        let mut off = if rhw { 16 } else { 12 };
        if fvf & 0x10 != 0 {
            off += 12;
        }
        if fvf & 0x20 != 0 {
            off += 4;
        }
        let mut field = |present: bool, size: u32| {
            let at = present.then_some(off);
            off += size * present as u32;
            at
        };
        let diffuse = field(fvf & 0x40 != 0, 4);
        let specular = field(fvf & 0x80 != 0, 4);
        let texs = ((fvf >> 8) & 0xf).min(8);
        let mut tex = [None; 8];
        for (k, t) in tex.iter_mut().enumerate().take(texs as usize) {
            // D3DFVF_TEXCOORDSIZE: 2 floats unless the format says otherwise
            let n = match (fvf >> (16 + 2 * k)) & 3 {
                1 => 3,
                2 => 4,
                3 => 1,
                _ => 2,
            };
            *t = field(true, 4 * n);
        }
        let stride = off;
        let at = |o: Option<u32>| o.map(|o| (base + o, stride));
        Layout {
            pos: (base, stride),
            diffuse: at(diffuse),
            specular: at(specular),
            tex: tex.map(at),
            rhw,
            stride,
        }
    }

    /// D3DDRAWPRIMITIVESTRIDEDDATA at `p`: (pointer, stride) for the position, normal,
    /// diffuse, specular and eight texture coordinate sets.
    fn strided(fvf: u32, p: u32) -> Layout {
        let m = mem();
        let part = |k: u32| (m.rd32(p + 8 * k), m.rd32(p + 8 * k + 4));
        let texs = ((fvf >> 8) & 0xf).min(8);
        let mut tex = [None; 8];
        for (k, t) in tex.iter_mut().enumerate().take(texs as usize) {
            *t = Some(part(4 + k as u32));
        }
        Layout {
            pos: part(0),
            diffuse: (fvf & 0x40 != 0).then(|| part(2)),
            specular: (fvf & 0x80 != 0).then(|| part(3)),
            tex,
            rhw: fvf & 0xe == 4,
            stride: 0,
        }
    }

    fn vertex(&self, i: u32, sets: [usize; 2]) -> Vertex {
        let m = mem();
        let f = |a: u32| f32::from_bits(m.rd32(a));
        let at = |(base, stride): (u32, u32)| base + i * stride;
        let p = at(self.pos);
        let uv = |set: usize| {
            self.tex
                .get(set)
                .copied()
                .flatten()
                .map_or([0.0; 2], |t| [f(at(t)), f(at(t) + 4)])
        };
        Vertex {
            pos: [f(p), f(p + 4), f(p + 8), f(p + 12)],
            uv: [uv(sets[0]), uv(sets[1])],
            diffuse: self.diffuse.map_or(0xffff_ffff, |d| m.rd32(at(d))),
            specular: self.specular.map_or(0xff00_0000, |s| m.rd32(at(s))),
            back: [0.0; 3],
        }
    }
}

/// A vertex as we draw it: x, y, z, rhw, two texture coordinate sets, diffuse and specular
/// (ARGB words).
#[repr(C)]
#[derive(Clone, Copy)]
struct Vertex {
    pos: [f32; 4],
    uv: [[f32; 2]; 2],
    diffuse: u32,
    specular: u32,
    /// from where it is in the world to where it was a logic frame before (`replay`; else 0)
    back: [f32; 3],
}

/// Draw `seq` (indices into `n` vertices laid out as `layout`) as primitives of `kind`
/// (D3DPRIMITIVETYPE). Strips and fans become lists, so that flat shading takes the colour of
/// each triangle's first vertex, as Direct3D does.
fn draw(kind: u32, layout: &Layout, n: u32, seq: &[u32]) {
    if !layout.rhw {
        static SAID: OnceLock<()> = OnceLock::new();
        if SAID.set(()).is_ok() {
            log!("warn: Direct3D: untransformed vertices are not drawn yet");
        }
        return;
    }
    let len = seq.len();
    // the buffers are kept from draw to draw (hundreds of thousands a second)
    let (mut order, mut vs) = DRAW_BUFS.take();
    order.clear();
    vs.clear();
    match kind {
        4 => order.extend_from_slice(&seq[..len - len % 3]),
        5 => order.extend(
            (0..len.saturating_sub(2))
                .flat_map(|i| {
                    if i % 2 == 0 {
                        [i, i + 1, i + 2]
                    } else {
                        [i, i + 2, i + 1]
                    }
                })
                .map(|i| seq[i]),
        ),
        6 => order.extend(
            (1..len.saturating_sub(1))
                .flat_map(|i| [0, i, i + 1])
                .map(|i| seq[i]),
        ),
        2 => order.extend_from_slice(&seq[..len - len % 2]),
        3 => order.extend(
            (0..len.saturating_sub(1))
                .flat_map(|i| [i, i + 1])
                .map(|i| seq[i]),
        ),
        1 => order.extend_from_slice(seq),
        _ => {
            log!("warn: Direct3D: primitive type {kind} is not supported");
            DRAW_BUFS.set((order, vs));
            return;
        }
    }
    let (sets, flat) = STATE.with_borrow(|st| {
        // the second set is the second stage drawn's: stage 2 after a bump mapping stage
        let second = if matches!(st.tss[1][TSS_COLOROP], TOP_BUMPENVMAP | TOP_BUMPENVMAPLUMINANCE) { 2 } else { 1 };
        (
            [0, second].map(|s| (st.tss[s][TSS_TEXCOORDINDEX] & 0xffff) as usize),
            st.rs[RS_SHADEMODE] == 1,
        )
    });
    vs.extend(
        order
            .iter()
            .map(|&i| layout.vertex(i.min(n.saturating_sub(1)), sets)),
    );
    let (mode, per) = match kind {
        1 => (glow::POINTS, 1),
        2 | 3 => (glow::LINES, 2),
        _ => (glow::TRIANGLES, 3),
    };
    // markers (see `mesh::marker`) are found on the vertices as read, before anything changes
    // them; the plain triangles between them are drawn in place
    if kind == 4 && vs.iter().any(|v| v.pos[0].to_bits() == mesh::MARKER_X) {
        let end = vs.len() / 3 * 3;
        let mut run = 0;
        for t in (0..end).step_by(3) {
            let x = [0, 1, 2].map(|k| vs[t + k].pos[0].to_bits());
            if !mesh::is_marker(x) {
                continue;
            }
            if run < t {
                draw_vertices(mode, per, flat, &mut vs[run..t]);
            }
            draw_marker(vs[t].diffuse, mode, per, flat);
            run = t + 3;
        }
        if run < end {
            draw_vertices(mode, per, flat, &mut vs[run..end]);
        }
        DRAW_BUFS.set((order, vs));
        return;
    }
    if trace() {
        let st = STATE.with_borrow(|st| {
            (
                st.tex[0],
                st.tex[1],
                st.tss[0][TSS_COLOROP],
                st.tss[0][TSS_ALPHAOP],
                st.tss[1][TSS_COLOROP],
                st.rs[RS_ALPHABLENDENABLE],
                st.rs[RS_SRCBLEND],
                st.rs[RS_DESTBLEND],
            )
        });
        log!(
            "draw {kind}: {} vertices, textures/ops/blend {st:x?}",
            vs.len()
        );
        for v in vs.iter().take(3) {
            log!(
                "  {:?} {:?} {:08x} {:08x}",
                v.pos,
                v.uv,
                v.diffuse,
                v.specular
            );
        }
    }
    draw_vertices(mode, per, flat, &mut vs);
    DRAW_BUFS.set((order, vs));
}

/// Hand vertices to the batch: flat shading (each primitive of `per` vertices takes its first
/// vertex's colours), full-screen widening, then the draw.
fn draw_vertices(mode: u32, per: usize, flat: bool, vs: &mut [Vertex]) {
    if flat {
        for p in vs.chunks_mut(per) {
            let (d, s) = (p[0].diffuse, p[0].specular);
            for v in p {
                v.diffuse = d;
                v.specular = s;
            }
        }
    }
    if vs.is_empty() {
        return;
    }
    // faces the game marked for environment bump mapping (`ENV_BUMP_MARK`) among the others
    // of one draw (a bin mixes them): drawn as runs of marked and unmarked primitives, the
    // marked opaque again
    let is_marked = |p: &[Vertex]| p.iter().all(|v| v.diffuse >> 24 == ENV_BUMP_MARK);
    if !vs.chunks(per).any(is_marked) {
        with_render(|r, st, gl| {
            r.full_screen(vs);
            r.draw(gl, st, mode, vs, false)
        });
        return;
    }
    let mut start = 0;
    while start < vs.len() {
        let marked = is_marked(&vs[start..(start + per).min(vs.len())]);
        let mut end = start;
        while end < vs.len() && is_marked(&vs[end..(end + per).min(vs.len())]) == marked {
            end += per;
        }
        let end = end.min(vs.len());
        let run = &mut vs[start..end];
        if marked {
            for v in run.iter_mut() {
                v.diffuse |= 0xff00_0000;
            }
        }
        with_render(|r, st, gl| {
            r.full_screen(run);
            r.draw(gl, st, mode, run, marked)
        });
        start = end;
    }
}

/// Draw what marker `id` stands for (`mesh::with_draw`), read where it lies (no copy).
fn draw_marker(id: u32, mode: u32, per: usize, flat: bool) {
    mesh::with_draw(id, |d| match d {
        Some(mesh::Draw::Mesh(m, first, count, o)) => {
            d3d_log!("draw mesh {m}: {count} vertices from {first} (marker {id})");
            draw_mesh(*m, *first, *count, o)
        }
        Some(mesh::Draw::Tl(list)) => {
            d3d_log!("draw TL list: {} vertices (marker {id})", list.len());
            let f = f32::from_bits;
            let mut run = TL_BUF.take();
            run.clear();
            mesh::with_backs(id, |backs| {
                run.extend(list.iter().enumerate().map(|(i, w)| Vertex {
                    pos: [f(w[0]), f(w[1]), f(w[2]), f(w[3])],
                    uv: [[f(w[6]), f(w[7])]; 2],
                    diffuse: w[4],
                    specular: w[5],
                    back: backs.get(i).copied().unwrap_or([0.0; 3]),
                }))
            });
            draw_vertices(mode, per, flat, &mut run);
            TL_BUF.set(run);
        }
        None => {
            static SAID: OnceLock<()> = OnceLock::new();
            if SAID.set(()).is_ok() {
                log!("warn: Direct3D: marker {id} has no registered draw");
            }
        }
    })
}

thread_local! {
    static DRAW_BUFS: std::cell::Cell<(Vec<u32>, Vec<Vertex>)> =
        const { std::cell::Cell::new((Vec::new(), Vec::new())) };
    /// a TL list's vertices as drawn (`draw_marker`), kept from draw to draw
    static TL_BUF: std::cell::Cell<Vec<Vertex>> = const { std::cell::Cell::new(Vec::new()) };
}

// ---- environment bump mapping -----------------------------------------------------------------

/// The player's setting "Environment bump mapping" (F10, the launcher; `--env-bump off`):
/// the Matrox G400's effect, for every game version.
pub static ENV_BUMP: super::setting::Setting =
    super::setting::Setting::new("EnvBump", "ENV_BUMP", true);

/// Its strength in percent (`EnvBumpStrength`; 100: as the G400 drew it), mixed with the plain
/// picture; u32::MAX until read.
static ENV_BUMP_STRENGTH: AtomicU32 = AtomicU32::new(u32::MAX);
/// The strength's range and step (the menu's slider) and its default.
pub const ENV_BUMP_STRENGTHS: (u32, u32, u32) = (10, 100, 10);
pub const ENV_BUMP_STRENGTH_DEFAULT: u32 = 100;

pub fn env_bump_strength() -> u32 {
    let v = ENV_BUMP_STRENGTH.load(Ordering::Relaxed);
    if v != u32::MAX {
        return v;
    }
    let (lo, hi, _) = ENV_BUMP_STRENGTHS;
    let v = super::advapi32::value("", "EnvBumpStrength")
        .and_then(|(_, d)| Some(u32::from_le_bytes(d.get(..4)?.try_into().ok()?)))
        .filter(|v| (lo..=hi).contains(v))
        .unwrap_or(ENV_BUMP_STRENGTH_DEFAULT);
    ENV_BUMP_STRENGTH.store(v, Ordering::Relaxed);
    v
}

pub fn set_env_bump_strength(v: u32) {
    ENV_BUMP_STRENGTH.store(v, Ordering::Relaxed);
    super::advapi32::set_value("", "EnvBumpStrength", 4, &v.to_le_bytes());
}

/// Environment bump mapping of a texture, for its draws marked by the game (`ENV_BUMP_MARK`)
/// and drawn on their own (one stage): an env map laid over the screen, read at (x + light x,
/// y + light y) / (640, 480) (`set_env_light` times `light`) moved by offsets (the heights'
/// differences to the right and below, turned by the matrix diag(`scale`)), then added (`op`
/// 7) or multiplied four times (`op` 6) to the colour (`FS`'s `bump`), as the Matrox G400
/// version draws it.
#[derive(Clone)]
pub struct EnvBump {
    /// heights, one byte a texel, `w` x `h` (`envbumps\` of the G400 version); `None`: the
    /// texture's own grey, (r + g + b) / 3, as that version does without its file
    pub heights: Option<(u32, u32, std::sync::Arc<[u8]>)>,
    /// the env map (`set_env_map`)
    pub env: usize,
    /// D3DTOP of the env map with the colour
    pub op: u32,
    /// the matrix's diagonal; `None`: the water's, changing (`set_water_scale`)
    pub scale: Option<f32>,
    /// how far the light moves the env map (`set_env_light`)
    pub light: f32,
}

/// The diffuse alpha a game gives the vertices of a face to draw with environment bump mapping
/// (instead of 0xff): drawn opaque again.
pub const ENV_BUMP_MARK: u32 = 0xfe;

#[derive(Default)]
struct EnvBumps {
    /// by texture surface, with the stamp its pixels had when it was given
    textures: HashMap<u32, (u32, EnvBump)>,
    /// env maps' RGBA texels (w, h, texels) and a generation, bumped at each change
    maps: Vec<(u32, u32, std::sync::Arc<[u32]>)>,
    generation: u32,
    water: f32,
    light: [f32; 2],
    /// the game drew environment bump mapping itself
    own: bool,
}

thread_local! {
    static ENV_BUMPS: RefCell<EnvBumps> = RefCell::new(EnvBumps::default());
}

/// Give `surface` (a texture surface, as its pixels are now) environment bump mapping, or take
/// it away (`None`).
pub fn set_env_bump(surface: u32, bump: Option<EnvBump>) {
    let stamp = ddraw::stamp(surface).unwrap_or(0);
    ENV_BUMPS.with_borrow_mut(|e| match bump {
        Some(b) => {
            e.textures.insert(surface, (stamp, b));
        }
        None => {
            e.textures.remove(&surface);
        }
    });
}

/// Env map `k`'s texels (RGBA in little-endian words, top row first).
pub fn set_env_map(k: usize, w: u32, h: u32, rgba: Vec<u32>) {
    ENV_BUMPS.with_borrow_mut(|e| {
        if e.maps.len() <= k {
            e.maps.resize(k + 1, (0, 0, std::sync::Arc::from(Vec::new())));
        }
        e.maps[k] = (w, h, rgba.into());
        e.generation += 1;
    });
}

/// The water's matrix diagonal (`EnvBump::scale` `None`).
pub fn set_water_scale(s: f32) {
    ENV_BUMPS.with_borrow_mut(|e| e.water = s);
}

/// The light's place, in screen pixels at `EnvBump::light` 1.
pub fn set_env_light(x: f32, y: f32) {
    ENV_BUMPS.with_borrow_mut(|e| e.light = [x, y]);
}

/// A bump map's offsets from heights (`EnvBump`): du = h - h right of it, dv = h - h below
/// (0 at the last column and row), as signed bytes; as `dudv` stores them.
fn offsets_of(w: u32, h: u32, heights: &[u8]) -> Vec<u32> {
    let (w, h) = (w as usize, h as usize);
    let at = |x: usize, y: usize| heights[y * w + x] as i32;
    let mut out = Vec::with_capacity(w * h);
    for y in 0..h {
        for x in 0..w {
            let c = at(x, y);
            let r = if x + 1 < w { at(x + 1, y) } else { c };
            let d = if y + 1 < h { at(x, y + 1) } else { c };
            // the difference's low byte as a signed one, as the G400 version writes it
            let s = |v: i32| (v as u8 as i8 as i32 + 128) as u32;
            out.push(s(c - r) | s(c - d) << 8 | 0xffff_0000);
        }
    }
    out
}

// ---- OpenGL -------------------------------------------------------------------------------------

/// Screen pixels to clip space, shared by both vertex shaders (so widescreen's `size.z` moves
/// both alike): `s` the screen x, y (Direct3D's, pixel centres at whole numbers) and z, `w` the
/// clip w (the vertex's depth for perspective-correct interpolation).
const PLACE: &str = r#"
uniform vec4 size;
vec4 place(vec3 s, float w) {
    // the top row at the top. A pixel whose centre is on an edge belongs to the triangle in
    // Direct3D when the edge is its left or top one; GL's rule differs (y is up there): the
    // corners go a little up and left, no centre on an edge.
    // size: the columns drawn (wider than the game's with widescreen), rows, and the columns
    // left of the game's 0
    vec2 p = (s.xy + vec2(size.z, 0.0) + 0.5 - 1.0 / 64.0) / size.xy * 2.0 - 1.0;
    return vec4(p.x, -p.y, s.z * 2.0 - 1.0, 1.0) * w;
}
"#;

/// Transformed and lit vertices (D3DTLVERTEX): w = 1 / rhw.
const VS: &str = r#"
layout(location = 0) in vec4 pos;
layout(location = 1) in vec2 t0;
layout(location = 2) in vec2 t1;
layout(location = 3) in vec4 dif;
layout(location = 4) in vec4 spe;
layout(location = 5) in vec3 back;
out vec4 diffuse;
out vec4 specular;
out vec2 uv0;
out vec2 uv1;
out float eye;
// environment bump mapping of ours (`EnvBump`): its strength (0: off), the light's offset in
// screen pixels
uniform vec3 env_light;
// a recorded picture drawn again from another camera (`replay`): the cameras it was drawn from
// and is seen from now (matrices as `VS_MODEL`'s `cam`), the projection (cx, cy, focal, eye)
// and the depth scale; `re_t`: how far (0..1) things are from where they were a logic frame
// before (`back`) to where the picture has them
uniform int re_on;
uniform float re_t;
uniform mat3 re_from;
uniform vec3 re_from_pos;
uniform mat3 re_to;
uniform vec3 re_to_pos;
uniform vec4 re_proj;
uniform float re_depth;
void main() {
    float w = pos.w != 0.0 ? 1.0 / pos.w : 1.0;
    vec3 s = pos.xyz;
    eye = w;
    // a vertex of the world (in front of the near plane, rhw as the projection gives it for
    // its z; the HUD's and other flat ones are neither): back into the world, then seen from
    // the camera of now, as `VS_MODEL` projects
    if (re_on != 0 && s.z >= 1.5e-5 && abs(pos.w * (s.z + 0.018) - 1.0) < 0.01) {
        float z = s.z * re_depth;
        float k = (re_proj.w + z) / re_proj.z;
        vec3 v = vec3((s.x - re_proj.x) * k, (s.y - re_proj.y) * k, z);
        v = re_to * (v * re_from + re_from_pos + back * (1.0 - re_t) - re_to_pos);
        k = re_proj.z / (re_proj.w + v.z);
        s = vec3(re_proj.x + v.x * k, re_proj.y + v.y * k, min(v.z / re_depth, 1.0));
        w = re_proj.w + v.z;
        eye = s.z + 0.018;
    }
    gl_Position = place(s, w);
    // ARGB words: their bytes are B G R A
    diffuse = dif.bgra;
    specular = spe.bgra;
    uv0 = t0;
    // the env map over the game's 640 x 480 screen, moved by the light (as the G400 version's
    // 0x457970)
    uv1 = env_light.x != 0.0 ? (s.xy + env_light.yz) / vec2(640.0, 480.0) : t1;
}
"#;

/// A model's vertices: the game's transform, projection, lighting and fog on the GPU. The
/// twin of `mesh::morph`, `to_camera`, `screen`, `normal_world`, `light` and `fog_alpha`, line
/// for line: change both together. Matrices go in as their rows (GL's columns), so `m * v` is
/// v.M. `pos_b`, `normal_b`: the frame a character morphs towards by `t` (its own vertices, t 0,
/// for everything else).
const VS_MODEL: &str = r#"
layout(location = 0) in vec3 pos_a;
layout(location = 1) in vec3 normal_a;
layout(location = 2) in vec2 uv;
layout(location = 3) in vec3 pos_b;
layout(location = 4) in vec3 normal_b;
uniform float t;
uniform mat3 world;
uniform vec3 origin;
uniform mat3 cam;
uniform vec3 cam_pos;
uniform vec3 ambient;
// per light: the way it travels and its colour at the object (black: off), `mesh::object_lights`
uniform vec3 light_dir[4];
uniform vec3 light_rgb[4];
uniform int mode;
uniform int chrome;
uniform int flat_on;
uniform vec4 flat_color;
uniform vec2 fog_range;
// cx, cy, focal, eye; depth, near
uniform vec4 proj;
uniform vec2 proj_depth;
out vec4 diffuse;
out vec4 specular;
out vec2 uv0;
out vec2 uv1;
out float eye;

float fog_alpha(float z) {
    if (z < fog_range.x) return 255.0;
    return clamp(255.0 - floor((z - fog_range.x) * 256.0 / (fog_range.y - fog_range.x)), 0.0, 255.0);
}

void main() {
    vec3 pos = pos_a + (pos_b - pos_a) * t;
    vec3 normal = normal_a + (normal_b - normal_a) * t;
    vec3 v = cam * (world * pos + origin - cam_pos);
    float k = proj.z / (proj.w + v.z);
    float sz = min(v.z / proj_depth.x, 1.0);
    // clip w = eye + z, not 1 / rhw: clip space is then linear in camera space, so GL clips
    // (here at the near plane) exactly; the screen place is the same
    gl_Position = place(vec3(proj.x + v.x * k, proj.y + v.y * k, sz), proj.w + v.z);
    gl_ClipDistance[0] = sz - proj_depth.y;
    eye = sz + 0.018;
    vec3 n = world * normal / length(world[0]);
    uv0 = chrome != 0 ? n.xz : uv;
    uv1 = uv0;
    float fog = fog_alpha(v.z) / 255.0;
    int m = mode & 7;
    if (flat_on != 0) {
        diffuse = flat_color;
        specular = vec4(0.0, 0.0, 0.0, fog);
    } else if (m == 3) {
        diffuse = vec4(1.0, 1.0, 1.0, 0.0);
        specular = vec4(0.0, 0.0, 0.0, fog);
    } else {
        vec3 c = ambient;
        for (int i = 0; i < 4; i++) c += max(-dot(n, light_dir[i]), 0.0) * light_rgb[i];
        ivec3 iv = max(ivec3(roundEven(c)), 0);
        ivec3 d = min(iv, 255);
        ivec3 s = m == 1 ? clamp(iv - 256, 0, 255) : m == 2 ? clamp((iv - 448) * 4, 0, 255) : ivec3(0);
        diffuse = vec4(vec3(d) / 255.0, 0.0);
        specular = vec4(vec3(s) / 255.0, fog);
    }
}
"#;

/// The model shader's own uniforms (besides `UNIFORMS`).
const MODEL_UNIFORMS: [&str; 15] = [
    "world",
    "origin",
    "cam",
    "cam_pos",
    "ambient",
    "light_dir",
    "light_rgb",
    "mode",
    "chrome",
    "flat_on",
    "flat_color",
    "fog_range",
    "proj",
    "proj_depth",
    "t",
];

/// Two texture stages of the fixed-function pipeline: colour and alpha each from an operation
/// (D3DTOP) on two arguments (D3DTA), then specular, alpha test and fog: vertex fog (the
/// specular alpha) or table fog by the distance from the eye (w = 1 / rhw).
/// Environment bump mapping (stage 1 BUMPENVMAP, stage 2 the reflection): the second stage
/// here is Direct3D's stage 2, its texture coordinates moved by the bump map's offsets (`tex2`,
/// signed du, dv in red and green, luminance in blue) turned by `bump_mat` (00, 01, 10, 11);
/// with luminance (`bump` 2) its texture is scaled by luminance * `bump_l.x` + `bump_l.y`.
const FS: &str = r#"
uniform sampler2D tex0;
uniform sampler2D tex1;
uniform sampler2D tex2;
uniform int bump;
// the texture coordinate sets of the bump map and of the stage it moves
uniform ivec2 bump_uv;
uniform vec4 bump_mat;
uniform vec2 bump_l;
// (the vertex shader's: x the strength of our environment bump mapping, 0 off)
uniform vec3 env_light;
uniform ivec2 textured;
// colour-keyed textures: their transparent texels have alpha 0 and are not drawn
uniform ivec2 keyed;
uniform ivec3 color_op0;
uniform ivec3 alpha_op0;
uniform ivec3 color_op1;
uniform ivec3 alpha_op1;
uniform vec4 factor;
uniform int alpha_func;
uniform float alpha_ref;
uniform int add_specular;
uniform int fog;
uniform vec3 fog_color;
uniform vec3 fog_table;
in vec4 diffuse;
in vec4 specular;
in vec2 uv0;
in vec2 uv1;
in float eye;
out vec4 color;

vec4 arg(int a, vec4 t, vec4 cur) {
    int s = a & 15;
    vec4 v = s == 1 ? cur : s == 2 ? t : s == 3 ? factor : s == 4 ? specular : diffuse;
    if ((a & 0x20) != 0) v = v.aaaa;
    if ((a & 0x10) != 0) v = 1.0 - v;
    return v;
}

vec4 op(ivec3 o, vec4 t, vec4 cur) {
    vec4 a = arg(o.y, t, cur);
    vec4 b = arg(o.z, t, cur);
    switch (o.x) {
    case 1: return cur;
    case 2: return a;
    case 3: return b;
    case 4: return a * b;
    case 5: return 2.0 * a * b;
    case 6: return 4.0 * a * b;
    case 7: return a + b;
    case 8: return a + b - 0.5;
    case 9: return 2.0 * (a + b - 0.5);
    case 10: return a - b;
    case 11: return a + b - a * b;
    case 12: return mix(b, a, diffuse.a);
    case 13: return mix(b, a, t.a);
    case 14: return mix(b, a, factor.a);
    case 15: return a + b * (1.0 - t.a);
    case 16: return mix(b, a, cur.a);
    case 17: return a;
    case 18: return vec4(a.rgb + a.a * b.rgb, a.a);
    case 19: return vec4(a.rgb * b.rgb, a.a);
    case 20: return vec4((1.0 - a.a) * b.rgb + a.rgb, a.a);
    case 21: return vec4((1.0 - a.rgb) * b.rgb, a.a);
    case 24: return vec4(clamp(dot(a.rgb - 0.5, b.rgb - 0.5) * 4.0, 0.0, 1.0));
    // our own: the texture's alpha (or, without a texture alpha, the diffuse colour's): the
    // caller picks 2 or 3; never here
    default: return a;
    }
}

bool passes(float a) {
    float v = floor(a * 255.0 + 0.5);
    switch (alpha_func) {
    case 1: return false;
    case 2: return v < alpha_ref;
    case 3: return v == alpha_ref;
    case 4: return v <= alpha_ref;
    case 5: return v > alpha_ref;
    case 6: return v != alpha_ref;
    case 7: return v >= alpha_ref;
    default: return true;
    }
}

void main() {
    vec4 cur = diffuse;
    vec4 t0 = textured.x != 0 ? texture(tex0, uv0) : vec4(1.0);
    if (keyed.x != 0 && t0.a < 0.5) discard;
    if (color_op0.x != 1) {
        cur = clamp(vec4(op(color_op0, t0, cur).rgb, op(alpha_op0, t0, cur).a), 0.0, 1.0);
        if (color_op1.x != 1) {
            vec2 st = uv1;
            float lum = 1.0;
            if (bump != 0) {
                vec4 b = texture(tex2, bump_uv.x == 0 ? uv0 : uv1);
                vec2 d = b.rg * (255.0 / 128.0) - 1.0;
                st = (bump_uv.y == 0 ? uv0 : uv1)
                    + vec2(dot(d, bump_mat.xz), dot(d, bump_mat.yw));
                if (bump == 2) lum = clamp(b.b * bump_l.x + bump_l.y, 0.0, 1.0);
            }
            vec4 t1 = textured.y != 0 ? texture(tex1, st) : vec4(1.0);
            t1.rgb *= lum;
            if (keyed.y != 0 && t1.a < 0.5) discard;
            vec4 a = alpha_op1.x == 1 ? cur : op(alpha_op1, t1, cur);
            vec3 plain = cur.rgb;
            cur = clamp(vec4(op(color_op1, t1, cur).rgb, a.a), 0.0, 1.0);
            // ours at the player's strength (the G400's at 1)
            if (env_light.x != 0.0) cur.rgb = mix(plain, cur.rgb, env_light.x);
        }
    }
    vec4 c = cur;
    if (add_specular != 0) c.rgb = min(c.rgb + specular.rgb, 1.0);
    if (!passes(c.a)) discard;
    // fog: 1 vertex, 2 exponential, 3 exponential squared, 4 linear (start, end, density)
    float f = 1.0;
    if (fog == 1) f = specular.a;
    else if (fog == 2) f = exp(-fog_table.z * eye);
    else if (fog == 3) f = exp(-pow(fog_table.z * eye, 2.0));
    else if (fog == 4) f = (fog_table.y - eye) / (fog_table.y - fog_table.x);
    c.rgb = mix(fog_color, c.rgb, clamp(f, 0.0, 1.0));
    color = c;
}
"#;

const UNIFORMS: [&str; 32] = [
    "size",
    "tex0",
    "tex1",
    "textured",
    "keyed",
    "color_op0",
    "alpha_op0",
    "color_op1",
    "alpha_op1",
    "factor",
    "alpha_func",
    "alpha_ref",
    "add_specular",
    "fog",
    "fog_color",
    "fog_table",
    "unused0",
    "unused1",
    "tex2",
    "bump",
    "bump_uv",
    "bump_mat",
    "bump_l",
    "env_light",
    "re_on",
    "re_from",
    "re_from_pos",
    "re_to",
    "re_to_pos",
    "re_proj",
    "re_depth",
    "re_t",
];

/// A `UNIFORMS` uniform's place in a program's `loc` (its index found at compile time).
macro_rules! loc_of {
    ($loc:expr, $name:literal) => {
        $loc[const { index_of(&UNIFORMS, $name) }].as_ref()
    };
}

/// A `MODEL_UNIFORMS` uniform's place in the models' program.
macro_rules! model_loc_of {
    ($loc:expr, $name:literal) => {
        $loc[UNIFORMS.len() + const { index_of(&MODEL_UNIFORMS, $name) }].as_ref()
    };
}

/// The values of the fragment and vertex shaders' uniforms.
#[derive(Clone, Copy, PartialEq)]
struct Fs {
    size: [f32; 4],
    /// environment bump mapping: 0 none, 1 BUMPENVMAP, 2 with luminance (`FS`)
    bump: i32,
    bump_uv: [i32; 2],
    bump_mat: [f32; 4],
    bump_l: [f32; 2],
    /// ours (`EnvBump`): on, and the light's offset in screen pixels (the second set's
    /// coordinates made from the screen place, `VS`)
    env_light: [f32; 3],
    textured: [i32; 2],
    keyed: [i32; 2],
    ops: [[i32; 3]; 4],
    factor: [f32; 4],
    alpha_func: i32,
    alpha_ref: f32,
    add_specular: i32,
    fog: i32,
    fog_color: [f32; 3],
    fog_table: [f32; 3],
}

/// A texture stage's GL texture and how it is sampled: magnification and minification filter,
/// wrap s and t, anisotropy (1 none).
#[derive(Clone, Copy, PartialEq)]
struct Sampler {
    tex: glow::Texture,
    params: [i32; 5],
}

/// The state a draw depends on: drawn together when equal.
#[derive(Clone, Copy, PartialEq)]
struct Pipe {
    mode: u32,
    /// tex0, tex1 and the bump map tex2 (`FS`)
    samplers: [Option<Sampler>; 3],
    fs: Fs,
    blend: Option<(u32, u32)>,
    depth: Option<u32>,
    depth_mask: bool,
    cull: Option<u32>,
    viewport: [u32; 4],
}

/// A texture surface as a GL texture, the stamp of the pixels it was made from, and whether
/// it has transparent texels from a colour key or alpha of its own.
struct Tex {
    tex: glow::Texture,
    stamp: u32,
    keyed: bool,
    alpha: bool,
}

/// A mesh in GL: its vertices (`mesh::MeshVertex`) and how they are read.
#[derive(Clone, Copy)]
struct GlMesh {
    vao: glow::VertexArray,
    vbo: glow::Buffer,
    /// the vertices uploaded
    len: u32,
}

/// One thing `Render` did to the picture, kept to do it again (`Recording`).
enum Op {
    Clear { viewport: [u32; 4], rects: Vec<[i32; 4]>, flags: u32, color: u32, z: f32 },
    Batch(Pipe, Vec<Vertex>),
    /// a mesh draw (`draw_mesh`'s arguments), and the object's `world` and `pos` a logic frame
    /// before (`Recording::follow`)
    Mesh(Pipe, u32, u32, u32, Object, Option<([[f32; 3]; 3], [f32; 3])>),
}

/// A picture as GL was given it (`record_start` .. `record_end`): every clear, batch of
/// vertices and mesh draw with its state, in order. `replay` draws it again without the game.
pub struct Recording {
    ops: Vec<Op>,
    /// nothing else changed the picture meanwhile (pixels DirectDraw wrote or read)
    whole: bool,
}

impl Recording {
    /// `before` is the picture of the logic frame before this one: each object here gets its
    /// place and turn there, so that `replay` can draw it between the two. An object is found
    /// again as the same vertices of the same mesh (a character: of any frame of its
    /// animation) nearest to its place, the one at the same turn in the picture first; none
    /// within `reach` (what something moves in a frame at most): it is new, or it jumped.
    pub fn follow(&mut self, before: &Recording, reach: f32) {
        // what is drawn (mesh or 0 for a character, first, count) -> where, in order
        type Key = (u32, u32, u32);
        let key = |id: u32, first: u32, count: u32, o: &Object| -> Key {
            (if o.morph.is_some() { 0 } else { id }, first, count)
        };
        let mut then: HashMap<Key, Vec<([[f32; 3]; 3], [f32; 3])>> = HashMap::new();
        for op in &before.ops {
            if let Op::Mesh(_, id, first, count, o, _) = op {
                then.entry(key(*id, *first, *count, o)).or_default().push((o.world, o.pos));
            }
        }
        let far = |a: [f32; 3], b: [f32; 3]| (0..3).map(|k| (a[k] - b[k]).abs()).fold(0.0, f32::max);
        let mut turn: HashMap<Key, usize> = HashMap::new();
        for op in &mut self.ops {
            let Op::Mesh(_, id, first, count, o, prev) = op else {
                continue;
            };
            let k = key(*id, *first, *count, o);
            let n = turn.entry(k).or_default();
            let Some(list) = then.get(&k) else {
                continue;
            };
            let same = list.get(*n).filter(|c| far(c.1, o.pos) < reach);
            *n += 1;
            *prev = same.or_else(|| {
                list.iter()
                    .filter(|c| far(c.1, o.pos) < reach)
                    .min_by(|a, b| far(a.1, o.pos).total_cmp(&far(b.1, o.pos)))
            })
            .copied();
        }
    }
}

/// The GL side of the device: the render target's framebuffer, and the textures.
struct Render {
    target: u32,
    /// the target's size (the game's pixels) and the framebuffer's (`phys`)
    size: (u32, u32),
    phys: (u32, u32),
    /// the framebuffer's width over the target's at the same height (1: 4:3; widescreen: the
    /// game's columns in the middle, what the game draws beside them on the sides)
    wide: f64,
    /// a flip showed the picture: the framebuffer may change its size now
    shown: bool,
    fbo: glow::Framebuffer,
    /// the target's pixels at their size, between DirectDraw and the framebuffer
    low_fbo: glow::Framebuffer,
    low: glow::Texture,
    /// the picture at the framebuffer's size (drawn into, or with MSAA resolved into)
    color: glow::Texture,
    /// `color` as a framebuffer, to resolve into (with MSAA)
    resolve_fbo: glow::Framebuffer,
    depth: glow::Renderbuffer,
    /// with MSAA (the settings' "Anti-aliasing"): the multisampled colour drawn into
    ms_color: Option<glow::Renderbuffer>,
    /// samples per pixel of `fbo` (0: none, it draws into `color`), and the most GL has
    samples: u32,
    ms_max: u32,
    /// the most anisotropy GL has (1: none)
    aniso_max: f32,
    /// the stamp of the target's pixels that the colour texture holds
    stamp: u32,
    /// drawn into since the pixels were last written
    ahead: bool,
    prog: glow::Program,
    loc: Vec<Option<glow::UniformLocation>>,
    /// models' program (`VS_MODEL`, the same `FS`): `UNIFORMS`' places in it, then
    /// `MODEL_UNIFORMS`'; the `FS` values it holds
    model_prog: glow::Program,
    model_loc: Vec<Option<glow::UniformLocation>>,
    model_fs: Option<Fs>,
    /// uploaded meshes by the caller's id (`upload_mesh`)
    meshes: HashMap<u32, GlMesh>,
    vao: glow::VertexArray,
    vbo: glow::Buffer,
    textures: HashMap<u32, Tex>,
    /// environment bump mapping (`EnvBump`): offsets by colour surface (made from its stamp),
    /// the env maps by number (made from their generation)
    env_offsets: HashMap<u32, Tex>,
    env_maps: Vec<(glow::Texture, u32)>,
    /// sources of DirectDraw blits drawn by GL (`blit`), by surface and colour key
    blits: HashMap<(u32, Option<(u32, u32)>), Tex>,
    /// the state GL is set up for (`apply`): set again only when it changes
    applied: Option<Pipe>,
    /// texture parameters set per GL texture
    params: HashMap<glow::Texture, [i32; 5]>,
    /// draws not sent to GL yet: consecutive ones with the same state are drawn as one
    batch: Option<(Pipe, Vec<Vertex>)>,
    /// the last batch's buffer, for the next (no allocation at each batch)
    spare: Vec<Vertex>,
    /// the picture being recorded (`record_start`)
    rec: Option<Recording>,
}

thread_local! {
    /// The window's size and widescreen as a scene started: asked once a scene, not at every
    /// draw (the window's size is a system call, widescreen a lock and the clock). Taken
    /// anew at each Clear and EndScene.
    static VIEW: std::cell::Cell<Option<((u32, u32), bool)>> = const { std::cell::Cell::new(None) };
}

/// Run `f` with the GL side, its framebuffer bound and loaded with the render target's pixels.
/// Nothing without a window or a render target.
fn with_render<R>(f: impl FnOnce(&mut Render, &State, &glow::Context) -> R) -> Option<R> {
    let target = STATE.with_borrow(|st| st.target);
    let info = ddraw::info(target)?;
    if !super::window::gl_here() {
        return None;
    }
    let (win, wide) = VIEW.get().unwrap_or_else(|| {
        let v = (super::display::render_size(), wide_on());
        VIEW.set(Some(v));
        v
    });
    super::window::with_gl(|gl| {
        RENDER.with_borrow_mut(|r| {
            let r = r.get_or_insert_with(|| Render::new(gl));
            r.bind(gl, target, &info, win, wide);
            STATE.with_borrow(|st| f(r, st, gl))
        })
    })
}

/// Widescreen (the settings menu): the 3D reaches beside the game's 640 columns while the game
/// says it draws a 3D view (`wide_view`); menus and screens of their own stay 4:3.
pub static WIDESCREEN: super::setting::Setting =
    super::setting::Setting::new("Widescreen", "WIDESCREEN", true);

static WIDE_UNTIL: Mutex<Option<std::time::Instant>> = Mutex::new(None);

/// The game draws a 3D view: widescreen (if it is on) for the next 250 ms.
pub fn wide_view() {
    *WIDE_UNTIL.lock().unwrap() = Some(std::time::Instant::now() + std::time::Duration::from_millis(250));
}

/// How much wider than 4:3 the picture is now (1: not wide), for the game's visibility.
pub fn wide() -> f64 {
    RENDER.with_borrow(|r| r.as_ref().map_or(1.0, |r| r.wide))
}

fn wide_on() -> bool {
    WIDESCREEN.get()
        && WIDE_UNTIL
            .lock()
            .unwrap()
            .is_some_and(|t| std::time::Instant::now() < t)
}

/// Write what was drawn into `surface` to its pixels (before DirectDraw reads or writes them).
pub fn flush(surface: u32) {
    if !ahead(surface) {
        return;
    }
    if let Some(info) = ddraw::info(surface) {
        let done = super::window::with_gl(|gl| {
            RENDER.with_borrow_mut(|r| r.as_mut().map(|r| r.write_back(gl, &info)))
        });
        if done.flatten().is_some() {
            // the pixels changed: their new stamp is what the colour texture holds
            let stamp = ddraw::mark_written(surface);
            RENDER.with_borrow_mut(|r| {
                if let Some(r) = r {
                    r.stamp = stamp;
                }
            });
        }
    }
}

fn flush_all() {
    if let Some(t) = RENDER.with_borrow(|r| r.as_ref().map(|r| r.target)) {
        flush(t);
    }
}

/// Upload a model's mesh as `id` (replacing the one it had).
pub fn upload_mesh(id: u32, vs: &[MeshVertex]) {
    with_gl_render(|r, gl| r.upload_mesh(gl, id, vs));
}

/// Forget every uploaded mesh.
pub fn drop_meshes() {
    with_gl_render(|r, gl| r.drop_meshes(gl));
}

/// Draw `count` vertices of mesh `id` from `first` (triangles) as object `o`, under the current
/// Direct3D state, after the draws that wait.
pub fn draw_mesh(id: u32, first: u32, count: u32, o: &Object) {
    with_render(|r, st, gl| r.draw_mesh(gl, st, id, first, count, o, None));
}

/// Run `f` with the GL side, without binding a render target (GL objects only).
fn with_gl_render<R>(f: impl FnOnce(&mut Render, &glow::Context) -> R) -> Option<R> {
    if !super::window::gl_here() {
        return None;
    }
    super::window::with_gl(|gl| {
        RENDER.with_borrow_mut(|r| f(r.get_or_insert_with(|| Render::new(gl)), gl))
    })
}

/// Whether a picture is being recorded (`record_start`).
pub fn recording() -> bool {
    RENDER.with_borrow(|r| r.as_ref().is_some_and(|r| r.rec.is_some()))
}

/// From now on every draw is also kept (`record_end`).
pub fn record_start() {
    with_gl_render(|r, gl| {
        r.flush_batch(gl);
        r.rec = Some(Recording { ops: Vec::new(), whole: true });
    });
}

/// What was drawn since `record_start`; None when it cannot be drawn again as it was (pixels
/// went between DirectDraw and the picture meanwhile).
pub fn record_end() -> Option<Recording> {
    let rec = with_gl_render(|r, gl| {
        r.flush_batch(gl);
        r.rec.take()
    })
    .flatten();
    rec.filter(|r| r.whole)
}

/// Draw a recorded picture again into the render target. `views`: the camera it was drawn from
/// and the one to see it from now (the world's vertices are moved, models drawn from there;
/// what is flat on the screen stays). `t` (0..1): objects are drawn that far from where they
/// were a logic frame before (`Recording::follow`) to where they were recorded. False when
/// there is nothing to draw into.
pub fn replay(rec: &Recording, views: Option<(&View, &View)>, t: f32) -> bool {
    with_render(|r, st, gl| {
        r.flush_batch(gl);
        let rows = |m: &[[f32; 3]; 3]| m.concat();
        if let Some((from, to)) = views {
            let p = &from.proj;
            unsafe {
                gl.use_program(Some(r.prog));
                gl.uniform_1_i32(loc_of!(r.loc, "re_on"), 1);
                gl.uniform_matrix_3_f32_slice(loc_of!(r.loc, "re_from"), false, &rows(&from.cam));
                gl.uniform_3_f32_slice(loc_of!(r.loc, "re_from_pos"), &from.cam_pos);
                gl.uniform_matrix_3_f32_slice(loc_of!(r.loc, "re_to"), false, &rows(&to.cam));
                gl.uniform_3_f32_slice(loc_of!(r.loc, "re_to_pos"), &to.cam_pos);
                gl.uniform_4_f32(loc_of!(r.loc, "re_proj"), p.cx, p.cy, p.focal, p.eye);
                gl.uniform_1_f32(loc_of!(r.loc, "re_depth"), p.depth);
                gl.uniform_1_f32(loc_of!(r.loc, "re_t"), t);
            }
        }
        for op in &rec.ops {
            match op {
                Op::Clear { viewport, rects, flags, color, z } => {
                    r.clear(gl, *viewport, rects, *flags, *color, *z)
                }
                Op::Batch(pipe, verts) => r.draw_batch(gl, pipe, verts),
                Op::Mesh(pipe, id, first, count, o, prev) => {
                    let mut o = match views {
                        Some((_, to)) => Object { cam: to.cam, cam_pos: to.cam_pos, ..*o },
                        None => *o,
                    };
                    if let Some((world, pos)) = prev {
                        let mix = |a: [f32; 3], b: [f32; 3]| [0, 1, 2].map(|i| a[i] + (b[i] - a[i]) * t);
                        o.world = [0, 1, 2].map(|r| mix(world[r], o.world[r]));
                        o.pos = mix(*pos, o.pos);
                    }
                    r.draw_mesh(gl, st, *id, *first, *count, &o, Some(*pipe))
                }
            }
        }
        if views.is_some() {
            unsafe {
                gl.use_program(Some(r.prog));
                gl.uniform_1_i32(loc_of!(r.loc, "re_on"), 0);
            }
        }
        r.ahead = true;
    })
    .is_some()
}

/// Show the picture `replay` drew, as a flip of the render target would (its turn waited for,
/// `Game::before_flip`); the target's pixels are not touched.
pub fn show_replay() {
    crate::game::game().before_flip();
    if let Some(stamp) = RENDER.with_borrow(|r| r.as_ref().map(|r| r.stamp)) {
        show(stamp);
    }
}

/// Draw what waits (before a flip shows the picture, and at the end of a scene).
pub fn finish() {
    if !RENDER.with_borrow(|r| r.as_ref().is_some_and(|r| r.batch.is_some())) {
        return;
    }
    super::window::with_gl(|gl| {
        RENDER.with_borrow_mut(|r| {
            if let Some(r) = r {
                r.flush_batch(gl);
            }
        });
    });
}

/// Whether `surface` is the render target and has drawing not written to its pixels.
pub fn ahead(surface: u32) -> bool {
    surface != 0
        && RENDER.with_borrow(|r| r.as_ref().is_some_and(|r| r.ahead && r.target == surface))
}

/// A flip of the render target that was drawn into (`ahead`): show the colour texture in the
/// window. The target's pixels changed under it (the flip swaps them): it takes their new
/// stamp and keeps its colour (the pixels get the picture written when DirectDraw touches
/// them).
pub fn show(stamp: u32) {
    super::window::with_gl(|gl| {
        RENDER.with_borrow_mut(|r| {
            if let Some(r) = r {
                r.resolve(gl);
            }
        })
    });
    let shown = RENDER.with_borrow_mut(|r| {
        r.as_mut().map(|r| {
            r.stamp = stamp;
            r.shown = true;
            (r.color, r.phys)
        })
    });
    if let Some((tex, (w, h))) = shown {
        super::window::show_texture(tex, w, h, 1.0);
    }
}

/// A DirectDraw blit onto the render target while it holds drawing not written to its pixels
/// (text and HUD after the 3D): drawn by GL into the picture, instead of reading the picture
/// back, copying on the CPU and loading it again. False when the target is not ahead.
pub fn blit(dst: u32, src: u32, dr: [i32; 4], sr: [i32; 4], key: Option<(u32, u32)>) -> bool {
    if src == dst || !ahead(dst) {
        return false;
    }
    let Some(info) = ddraw::info(src).filter(|i| matches!(i.bpp, 16 | 32)) else {
        return false;
    };
    super::window::with_gl(|gl| {
        RENDER.with_borrow_mut(|r| r.as_mut().map(|r| r.blit(gl, src, &info, dr, sr, key)))
    })
    .flatten()
    .is_some()
}

/// A channel of a pixel by its mask, as 0...255 (255 without a mask).
fn channel(v: u32, mask: u32) -> u32 {
    if mask == 0 {
        return 255;
    }
    let max = mask >> mask.trailing_zeros();
    ((v & mask) >> mask.trailing_zeros()) * 255 / max
}

/// A surface's pixels as RGBA bytes (in little-endian words), top or bottom row first; texels
/// inside the colour key range `key` transparent.
fn rgba(info: &ddraw::Info, bottom_first: bool, key: Option<(u32, u32)>) -> Vec<u32> {
    let m = mem();
    let [flags, r, g, b, a] = info.fmt;
    let a = if flags & 1 != 0 { a } else { 0 };
    let mut out = Vec::with_capacity((info.w * info.h) as usize);
    for k in 0..info.h {
        let y = if bottom_first { info.h - 1 - k } else { k };
        let row = info.pixels + y * info.pitch;
        for x in 0..info.w {
            let v = match info.bpp {
                8 => m.rd8(row + x) as u32,
                16 => m.rd16(row + 2 * x) as u32,
                24 => m.rd16(row + 3 * x) as u32 | (m.rd8(row + 3 * x + 2) as u32) << 16,
                _ => m.rd32(row + 4 * x),
            };
            let px = if info.bpp == 8 {
                // 0RGB palette entries
                let e = info.palette.as_ref().map_or(0, |p| p[v as usize & 255]);
                (e >> 16 & 0xff) | (e & 0xff00) | (e & 0xff) << 16 | 0xff00_0000
            } else {
                channel(v, r) | channel(v, g) << 8 | channel(v, b) << 16 | channel(v, a) << 24
            };
            let keyed = key.is_some_and(|(lo, hi)| v >= lo && v <= hi);
            out.push(if keyed { px & 0x00ff_ffff } else { px });
        }
    }
    out
}

/// DDPIXELFORMAT flags of a bump map: signed du, dv offsets (in the red and green masks' places),
/// and luminance (in the blue mask's place).
const DDPF_BUMPLUMINANCE: u32 = 0x4_0000;
const DDPF_BUMPDUDV: u32 = 0x8_0000;

/// A bump map's texels for GL: du and dv in red and green as 128 + 128 * offset (offset in
/// -1..1, signed as stored), luminance in blue (0..255).
fn dudv(info: &ddraw::Info) -> Vec<u32> {
    let m = mem();
    let [flags, du, dv, l, _] = info.fmt;
    let signed = |v: u32, mask: u32| {
        if mask == 0 {
            return 128;
        }
        let bits = mask.count_ones();
        let raw = (v & mask) >> mask.trailing_zeros();
        // sign-extended, then as 8 bits
        let s = ((raw << (32 - bits)) as i32) >> (32 - bits);
        (128 + (s * 128 >> (bits - 1))).clamp(0, 255) as u32
    };
    let mut out = Vec::with_capacity((info.w * info.h) as usize);
    for y in 0..info.h {
        let row = info.pixels + y * info.pitch;
        for x in 0..info.w {
            let v = match info.bpp {
                16 => m.rd16(row + 2 * x) as u32,
                24 => m.rd16(row + 3 * x) as u32 | (m.rd8(row + 3 * x + 2) as u32) << 16,
                _ => m.rd32(row + 4 * x),
            };
            let lum = if flags & DDPF_BUMPLUMINANCE != 0 && l != 0 {
                channel(v, l)
            } else {
                255
            };
            out.push(signed(v, du) | signed(v, dv) << 8 | lum << 16 | 0xff00_0000);
        }
    }
    out
}

/// D3DBLEND as a GL blend factor.
fn blend(b: u32) -> u32 {
    match b {
        1 => glow::ZERO,
        3 => glow::SRC_COLOR,
        4 => glow::ONE_MINUS_SRC_COLOR,
        5 => glow::SRC_ALPHA,
        6 => glow::ONE_MINUS_SRC_ALPHA,
        7 => glow::DST_ALPHA,
        8 => glow::ONE_MINUS_DST_ALPHA,
        9 => glow::DST_COLOR,
        10 => glow::ONE_MINUS_DST_COLOR,
        11 => glow::SRC_ALPHA_SATURATE,
        _ => glow::ONE,
    }
}

/// D3DCMPFUNC as a GL comparison.
fn compare(f: u32) -> u32 {
    match f {
        1 => glow::NEVER,
        2 => glow::LESS,
        3 => glow::EQUAL,
        4 => glow::LEQUAL,
        5 => glow::GREATER,
        6 => glow::NOTEQUAL,
        7 => glow::GEQUAL,
        _ => glow::ALWAYS,
    }
}

fn argb(v: u32) -> [f32; 4] {
    [16, 8, 0, 24].map(|s| (v >> s & 0xff) as f32 / 255.0)
}

impl Render {
    fn new(gl: &glow::Context) -> Render {
        let prog = super::gl::compile(gl, &format!("{PLACE}{VS}"), FS);
        let model_prog = super::gl::compile(gl, &format!("{PLACE}{VS_MODEL}"), FS);
        let locs = |prog, names: &[&str]| {
            names
                .iter()
                .map(|n| unsafe { gl.get_uniform_location(prog, n) })
                .collect::<Vec<_>>()
        };
        let loc = locs(prog, &UNIFORMS);
        let model_loc = [locs(model_prog, &UNIFORMS), locs(model_prog, &MODEL_UNIFORMS)].concat();
        unsafe {
            let vao = gl.create_vertex_array().expect("GL vertex array");
            let vbo = gl.create_buffer().expect("GL buffer");
            gl.bind_vertex_array(Some(vao));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
            let stride = size_of::<Vertex>() as i32;
            gl.enable_vertex_attrib_array(0);
            gl.vertex_attrib_pointer_f32(0, 4, glow::FLOAT, false, stride, 0);
            gl.enable_vertex_attrib_array(1);
            gl.vertex_attrib_pointer_f32(1, 2, glow::FLOAT, false, stride, 16);
            gl.enable_vertex_attrib_array(2);
            gl.vertex_attrib_pointer_f32(2, 2, glow::FLOAT, false, stride, 24);
            gl.enable_vertex_attrib_array(3);
            gl.vertex_attrib_pointer_f32(3, 4, glow::UNSIGNED_BYTE, true, stride, 32);
            gl.enable_vertex_attrib_array(4);
            gl.vertex_attrib_pointer_f32(4, 4, glow::UNSIGNED_BYTE, true, stride, 36);
            gl.enable_vertex_attrib_array(5);
            gl.vertex_attrib_pointer_f32(5, 3, glow::FLOAT, false, stride, 40);
            gl.bind_vertex_array(None);
            gl.use_program(Some(prog));
            gl.uniform_1_i32(loc_of!(loc, "tex0"), 0);
            gl.uniform_1_i32(loc_of!(loc, "tex1"), 1);
            gl.uniform_1_i32(loc_of!(loc, "tex2"), 2);
            gl.use_program(Some(model_prog));
            gl.uniform_1_i32(loc_of!(model_loc, "tex0"), 0);
            gl.uniform_1_i32(loc_of!(model_loc, "tex1"), 1);
            gl.uniform_1_i32(loc_of!(model_loc, "tex2"), 2);
            Render {
                target: 0,
                size: (0, 0),
                phys: (0, 0),
                wide: 1.0,
                shown: false,
                fbo: gl.create_framebuffer().expect("GL framebuffer"),
                low_fbo: gl.create_framebuffer().expect("GL framebuffer"),
                low: super::gl::texture(gl, false),
                color: super::gl::texture(gl, true),
                resolve_fbo: gl.create_framebuffer().expect("GL framebuffer"),
                depth: gl.create_renderbuffer().expect("GL renderbuffer"),
                ms_color: None,
                samples: 0,
                ms_max: gl.get_parameter_i32(glow::MAX_SAMPLES).max(0) as u32,
                aniso_max: if gl
                    .supported_extensions()
                    .iter()
                    .any(|e| e.ends_with("texture_filter_anisotropic"))
                {
                    gl.get_parameter_f32(glow::MAX_TEXTURE_MAX_ANISOTROPY_EXT)
                } else {
                    1.0
                },
                stamp: 0,
                ahead: false,
                prog,
                loc,
                model_prog,
                model_loc,
                model_fs: None,
                meshes: HashMap::new(),
                vao,
                vbo,
                textures: HashMap::new(),
                env_offsets: HashMap::new(),
                env_maps: Vec::new(),
                blits: HashMap::new(),
                applied: None,
                params: HashMap::new(),
                batch: None,
                spare: Vec::new(),
                rec: None,
            }
        }
    }

    /// The framebuffer's size for a target of w x h in a window of `win`: as the window shows
    /// it, at least the target's; `wide` times as wide.
    fn phys((w, h): (u32, u32), win: (u32, u32), wide: f64) -> (u32, u32) {
        let s = super::window::fit(w, h, win.0.max(1), win.1.max(1)).2.max(1.0);
        (
            (w as f64 * s * wide).round() as u32,
            (h as f64 * s).round() as u32,
        )
    }

    /// How much wider than the target the framebuffer is in a window of `win` (widescreen).
    fn wide_for((w, h): (u32, u32), win: (u32, u32), on: bool) -> f64 {
        if !on || win.1 == 0 || h == 0 {
            return 1.0;
        }
        let k = (win.0 as f64 / win.1 as f64) / (w as f64 / h as f64);
        // a little wider is not worth it (and stays exact)
        if k < 1.01 { 1.0 } else { k.min(4.0) }
    }

    /// The game's columns left of its 0 (widescreen).
    fn left(&self) -> f64 {
        self.size.0 as f64 * (self.wide - 1.0) / 2.0
    }

    /// The vertex shader's `size`: columns, rows, columns left of 0.
    fn span(&self) -> [f32; 4] {
        [
            (self.size.0 as f64 * self.wide) as f32,
            self.size.1 as f32,
            self.left() as f32,
            0.0,
        ]
    }

    /// Widescreen: a rectangle over the target's whole screen (a flash or tint over the view,
    /// drawn 0..640 by 0..480) covers the whole picture, not only its 4:3 middle.
    fn full_screen(&self, vs: &mut [Vertex]) {
        let (w, h) = (self.size.0 as f32, self.size.1 as f32);
        let edge = |p: f32, max: f32| p <= 0.0 || p >= max;
        if self.wide <= 1.0
            || !vs.iter().all(|v| edge(v.pos[0], w) && edge(v.pos[1], h))
            || !vs.iter().any(|v| v.pos[0] <= 0.0)
            || !vs.iter().any(|v| v.pos[0] >= w)
        {
            return;
        }
        let left = self.left() as f32;
        for v in vs {
            v.pos[0] += if v.pos[0] <= 0.0 { -left } else { left };
        }
    }

    /// A game x, y as the framebuffer's pixel edge (y from the top).
    fn edge(&self, x: f32, y: f32) -> (i32, i32) {
        let sx = self.phys.0 as f64 / (self.size.0.max(1) as f64 * self.wide);
        let sy = self.phys.1 as f64 / self.size.1.max(1) as f64;
        (
            ((x as f64 + self.left()) * sx).floor() as i32,
            (y as f64 * sy).floor() as i32,
        )
    }

    /// Bind the framebuffer for `target`: sized for it in a window of `win`, holding its pixels.
    fn bind(
        &mut self,
        gl: &glow::Context,
        target: u32,
        info: &ddraw::Info,
        win: (u32, u32),
        wide_on: bool,
    ) {
        let wide = Render::wide_for((info.w, info.h), win, wide_on);
        let phys = Render::phys((info.w, info.h), win, wide);
        let samples = super::glide::msaa_now().min(self.ms_max);
        let samples = if samples < 2 { 0 } else { samples };
        // a new size (or MSAA) only between pictures (or with nothing drawn): the drawing is lost
        let resize = (phys != self.phys || samples != self.samples) && (self.shown || !self.ahead);
        self.shown = false;
        if target != self.target || self.size != (info.w, info.h) || self.stamp != info.stamp || resize
        {
            self.flush_batch(gl);
        }
        if target != self.target || self.size != (info.w, info.h) || resize {
            if self.ahead && !resize {
                log!("warn: Direct3D: render target changed with drawing not written back");
            }
            self.target = target;
            self.size = (info.w, info.h);
            self.phys = phys;
            self.wide = wide;
            self.stamp = 0;
            self.ahead = false;
            self.applied = None;
            unsafe {
                let (pw, ph) = (phys.0 as i32, phys.1 as i32);
                if resize {
                    self.samples = samples;
                }
                let n = self.samples as i32;
                gl.bind_renderbuffer(glow::RENDERBUFFER, Some(self.depth));
                if n > 0 {
                    gl.renderbuffer_storage_multisample(
                        glow::RENDERBUFFER,
                        n,
                        glow::DEPTH_COMPONENT24,
                        pw,
                        ph,
                    );
                } else {
                    gl.renderbuffer_storage(glow::RENDERBUFFER, glow::DEPTH_COMPONENT24, pw, ph);
                }
                super::gl::upload(
                    gl,
                    self.color,
                    &vec![0; (phys.0 * phys.1) as usize],
                    phys.0,
                    phys.1,
                );
                super::gl::upload(
                    gl,
                    self.low,
                    &vec![0; (info.w * info.h) as usize],
                    info.w,
                    info.h,
                );
                gl.bind_framebuffer(glow::FRAMEBUFFER, Some(self.low_fbo));
                gl.framebuffer_texture_2d(
                    glow::FRAMEBUFFER,
                    glow::COLOR_ATTACHMENT0,
                    glow::TEXTURE_2D,
                    Some(self.low),
                    0,
                );
                gl.bind_framebuffer(glow::FRAMEBUFFER, Some(self.resolve_fbo));
                gl.framebuffer_texture_2d(
                    glow::FRAMEBUFFER,
                    glow::COLOR_ATTACHMENT0,
                    glow::TEXTURE_2D,
                    Some(self.color),
                    0,
                );
                gl.bind_framebuffer(glow::FRAMEBUFFER, Some(self.fbo));
                if let Some(rb) = self.ms_color.take() {
                    gl.delete_renderbuffer(rb);
                }
                if n > 0 {
                    let rb = gl.create_renderbuffer().expect("GL renderbuffer");
                    gl.bind_renderbuffer(glow::RENDERBUFFER, Some(rb));
                    gl.renderbuffer_storage_multisample(glow::RENDERBUFFER, n, glow::RGBA8, pw, ph);
                    gl.framebuffer_renderbuffer(
                        glow::FRAMEBUFFER,
                        glow::COLOR_ATTACHMENT0,
                        glow::RENDERBUFFER,
                        Some(rb),
                    );
                    self.ms_color = Some(rb);
                } else {
                    gl.framebuffer_texture_2d(
                        glow::FRAMEBUFFER,
                        glow::COLOR_ATTACHMENT0,
                        glow::TEXTURE_2D,
                        Some(self.color),
                        0,
                    );
                }
                gl.framebuffer_renderbuffer(
                    glow::FRAMEBUFFER,
                    glow::DEPTH_ATTACHMENT,
                    glow::RENDERBUFFER,
                    Some(self.depth),
                );
                gl.disable(glow::SCISSOR_TEST);
                gl.depth_mask(true);
                gl.clear_depth_f32(1.0);
                gl.clear(glow::DEPTH_BUFFER_BIT);
            }
        }
        // the framebuffer and viewport are set where GL draws (`apply`, `clear`), not at every
        // draw (two driver calls each, hundreds of thousands a second)
        if self.stamp != info.stamp {
            // DirectDraw wrote the pixels since: they replace the colour, the depth stays
            if self.ahead {
                log!("warn: Direct3D: drawing lost to a DirectDraw write");
            }
            if let Some(rec) = &mut self.rec {
                rec.whole = false;
            }
            // the framebuffer's first row is the bottom of the picture
            super::gl::upload(gl, self.low, &rgba(info, true, None), info.w, info.h);
            self.copy(gl, true);
            self.stamp = info.stamp;
            self.ahead = false;
        }
    }

    /// Write the colour texture to the target's pixels.
    fn write_back(&mut self, gl: &glow::Context, info: &ddraw::Info) {
        self.flush_batch(gl);
        if let Some(rec) = &mut self.rec {
            rec.whole = false;
        }
        let (w, h) = (info.w, info.h);
        let mut buf = vec![0u8; (w * h * 4) as usize];
        self.copy(gl, false);
        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(self.low_fbo));
            gl.read_pixels(
                0,
                0,
                w as i32,
                h as i32,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelPackData::Slice(Some(&mut buf)),
            );
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(self.fbo));
        }
        let [_, rm, gm, bm, _] = info.fmt;
        let pack = |c: u8, mask: u32| {
            if mask == 0 {
                return 0;
            }
            let max = mask >> mask.trailing_zeros();
            ((c as u32 * max + 127) / 255) << mask.trailing_zeros()
        };
        let m = mem();
        for y in 0..h {
            let row = info.pixels + (h - 1 - y) * info.pitch;
            for x in 0..w {
                let i = ((y * w + x) * 4) as usize;
                let v = pack(buf[i], rm) | pack(buf[i + 1], gm) | pack(buf[i + 2], bm);
                match info.bpp {
                    16 => m.wr16(row + 2 * x, v as u16),
                    32 => m.wr32(row + 4 * x, v),
                    _ => {}
                }
            }
        }
        self.ahead = false;
    }

    /// Copy the target's pixels (`low`) into the framebuffer, stretched (`up`), or the
    /// framebuffer into them, shrunk. The framebuffer is bound afterwards.
    fn copy(&mut self, gl: &glow::Context, up: bool) {
        let (w, h) = (self.size.0 as i32, self.size.1 as i32);
        let (pw, ph) = (self.phys.0 as i32, self.phys.1 as i32);
        if !up {
            self.resolve(gl);
        }
        // with MSAA through `color` (a blit from a multisampled framebuffer keeps its size)
        let big = if self.samples > 0 {
            self.resolve_fbo
        } else {
            self.fbo
        };
        let (read, draw) = if up {
            (self.low_fbo, big)
        } else {
            (big, self.low_fbo)
        };
        let (x0, _) = self.edge(0.0, 0.0);
        let (x1, _) = self.edge(w as f32, 0.0);
        let (src, dst) = if up {
            ([0, 0, w, h], [x0, 0, x1, ph])
        } else {
            ([x0, 0, x1, ph], [0, 0, w, h])
        };
        unsafe {
            // the scissor cuts blits too
            gl.disable(glow::SCISSOR_TEST);
            self.applied = None;
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(read));
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(draw));
            if up && self.wide > 1.0 {
                // the game's pixels have nothing beside them
                gl.color_mask(true, true, true, true);
                gl.clear_color(0.0, 0.0, 0.0, 1.0);
                gl.clear(glow::COLOR_BUFFER_BIT);
            }
            let filter = if (w, h) == (pw, ph) {
                glow::NEAREST
            } else {
                glow::LINEAR
            };
            gl.blit_framebuffer(
                src[0],
                src[1],
                src[2],
                src[3],
                dst[0],
                dst[1],
                dst[2],
                dst[3],
                glow::COLOR_BUFFER_BIT,
                filter,
            );
            if up && self.samples > 0 {
                // into every sample
                self.blit_same(gl, self.resolve_fbo, self.fbo);
            }
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(self.fbo));
        }
    }

    /// With MSAA: the samples drawn resolved into `color`. The framebuffer is bound afterwards.
    fn resolve(&mut self, gl: &glow::Context) {
        if self.samples > 0 {
            self.blit_same(gl, self.fbo, self.resolve_fbo);
            unsafe { gl.bind_framebuffer(glow::FRAMEBUFFER, Some(self.fbo)) };
        }
    }

    /// The colour of one framebuffer of the framebuffer's size into another.
    fn blit_same(&mut self, gl: &glow::Context, read: glow::Framebuffer, draw: glow::Framebuffer) {
        let (pw, ph) = (self.phys.0 as i32, self.phys.1 as i32);
        unsafe {
            gl.disable(glow::SCISSOR_TEST);
            self.applied = None;
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(read));
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(draw));
            gl.blit_framebuffer(
                0,
                0,
                pw,
                ph,
                0,
                0,
                pw,
                ph,
                glow::COLOR_BUFFER_BIT,
                glow::NEAREST,
            );
        }
    }

    /// Draw only into a rectangle (x, y, width, height; y down; the target's pixels).
    fn scissor(&self, gl: &glow::Context, [x, y, w, h]: [u32; 4]) {
        let ((mut x0, y0), (mut x1, y1)) = (
            self.edge(x as f32, y as f32),
            self.edge((x + w) as f32, (y + h) as f32),
        );
        // widescreen: a view over the target's whole width reaches the sides
        if x == 0 && x + w >= self.size.0 {
            x0 = 0;
            x1 = self.phys.0 as i32;
        }
        unsafe {
            gl.enable(glow::SCISSOR_TEST);
            gl.scissor(x0, self.phys.1 as i32 - y1, x1 - x0, y1 - y0);
        }
    }

    fn clear(
        &mut self,
        gl: &glow::Context,
        viewport: [u32; 4],
        rects: &[[i32; 4]],
        flags: u32,
        color: u32,
        z: f32,
    ) {
        self.flush_batch(gl);
        if let Some(rec) = &mut self.rec {
            rec.ops.push(Op::Clear { viewport, rects: rects.to_vec(), flags, color, z });
        }
        // sets the colour and depth masks and the scissor
        self.applied = None;
        let mut mask = 0;
        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(self.fbo));
            gl.viewport(0, 0, self.phys.0 as i32, self.phys.1 as i32);
            if flags & 1 != 0 {
                let [r, g, b, a] = argb(color);
                gl.clear_color(r, g, b, a);
                gl.color_mask(true, true, true, true);
                mask |= glow::COLOR_BUFFER_BIT;
                self.ahead = true;
            }
            if flags & 2 != 0 {
                gl.clear_depth_f32(z);
                gl.depth_mask(true);
                mask |= glow::DEPTH_BUFFER_BIT;
            }
            if mask == 0 {
                return;
            }
            if rects.is_empty() {
                self.scissor(gl, viewport);
                gl.clear(mask);
            }
            for &[x0, y0, x1, y1] in rects {
                self.scissor(
                    gl,
                    [
                        x0.max(0) as u32,
                        y0.max(0) as u32,
                        (x1 - x0).max(0) as u32,
                        (y1 - y0).max(0) as u32,
                    ],
                );
                gl.clear(mask);
            }
        }
    }

    /// The GL texture of a texture surface, loaded again when its pixels changed.
    fn texture(&mut self, gl: &glow::Context, surface: u32) -> Option<(glow::Texture, bool, bool)> {
        // the common case, the pixels as uploaded: no copy of the surface's description
        let stamp = ddraw::stamp(surface)?;
        if let Some(t) = self.textures.get(&surface)
            && t.stamp == stamp
        {
            return Some((t.tex, t.keyed, t.alpha));
        }
        let info = ddraw::info(surface)?;
        if self
            .textures
            .get(&surface)
            .is_none_or(|t| t.stamp != info.stamp)
        {
            // waiting draws may use the texture's old pixels
            self.flush_batch(gl);
        }
        let t = self.textures.entry(surface).or_insert_with(|| Tex {
            tex: super::gl::texture(gl, false),
            stamp: 0,
            keyed: false,
            alpha: false,
        });
        if t.stamp != info.stamp {
            // v = 0 is the top row, GL's t = 0 the first row
            let px = if info.fmt[0] & DDPF_BUMPDUDV != 0 {
                d3d_log!("bump map {surface:#x}: {}x{}, format {:x?}", info.w, info.h, info.fmt);
                dudv(&info)
            } else {
                rgba(&info, false, info.ckey)
            };
            super::gl::upload(gl, t.tex, &px, info.w, info.h);
            unsafe { gl.generate_mipmap(glow::TEXTURE_2D) };
            t.stamp = info.stamp;
            t.keyed = info.ckey.is_some();
            t.alpha = info.fmt[0] & 1 != 0;
            // its parameters as GL has them now (`super::gl::texture`)
            self.params.remove(&t.tex);
            self.applied = None;
        }
        Some((t.tex, t.keyed, t.alpha))
    }

    /// Queue a blit of `src`'s rectangle `sr` to the rectangle `dr` (`blit`): a textured quad
    /// whose colour-keyed texels are not drawn.
    fn blit(
        &mut self,
        gl: &glow::Context,
        src: u32,
        info: &ddraw::Info,
        dr: [i32; 4],
        sr: [i32; 4],
        key: Option<(u32, u32)>,
    ) {
        if self
            .blits
            .get(&(src, key))
            .is_none_or(|t| t.stamp != info.stamp)
        {
            self.flush_batch(gl);
        }
        let t = self.blits.entry((src, key)).or_insert_with(|| Tex {
            tex: super::gl::texture(gl, false),
            stamp: 0,
            keyed: false,
            alpha: false,
        });
        if t.stamp != info.stamp {
            let mut px = rgba(info, false, key);
            if key.is_none() {
                for p in &mut px {
                    *p |= 0xff00_0000;
                }
            }
            super::gl::upload(gl, t.tex, &px, info.w, info.h);
            t.stamp = info.stamp;
            self.params.remove(&t.tex);
        }
        let sampler = Sampler {
            tex: t.tex,
            params: [
                glow::NEAREST as i32,
                glow::NEAREST as i32,
                glow::CLAMP_TO_EDGE as i32,
                glow::CLAMP_TO_EDGE as i32,
                1,
            ],
        };
        let pipe = Pipe {
            mode: glow::TRIANGLES,
            samplers: [Some(sampler), None, None],
            fs: Fs {
                size: self.span(),
                bump: 0,
                bump_uv: [0, 0],
                bump_mat: [0.0; 4],
                bump_l: [0.0; 2],
                env_light: [0.0; 3],
                textured: [1, 0],
                keyed: [1, 0],
                // the texture as it is
                ops: [[2, 2, 0], [2, 2, 0], [1, 2, 1], [1, 2, 1]],
                factor: [1.0; 4],
                alpha_func: 8,
                alpha_ref: 0.0,
                add_specular: 0,
                fog: 0,
                fog_color: [0.0; 3],
                fog_table: [0.0; 3],
            },
            blend: None,
            depth: None,
            depth_mask: false,
            cull: None,
            viewport: [0, 0, self.size.0, self.size.1],
        };
        // pixel edges are half a pixel before the centres
        let (x0, y0, x1, y1) = (
            dr[0] as f32 - 0.5,
            dr[1] as f32 - 0.5,
            dr[2] as f32 - 0.5,
            dr[3] as f32 - 0.5,
        );
        let (w, h) = (info.w as f32, info.h as f32);
        let (u0, v0, u1, v1) = (
            sr[0] as f32 / w,
            sr[1] as f32 / h,
            sr[2] as f32 / w,
            sr[3] as f32 / h,
        );
        let v = |x, y, u, v| Vertex {
            pos: [x, y, 0.0, 1.0],
            uv: [[u, v], [0.0; 2]],
            diffuse: !0,
            specular: 0,
            back: [0.0; 3],
        };
        let quad = [
            v(x0, y0, u0, v0),
            v(x1, y0, u1, v0),
            v(x0, y1, u0, v1),
            v(x1, y0, u1, v0),
            v(x1, y1, u1, v1),
            v(x0, y1, u0, v1),
        ];
        self.queue(gl, pipe, &quad);
    }

    /// Queue vertices to draw with `pipe`: they join the waiting ones when its state is theirs.
    fn queue(&mut self, gl: &glow::Context, pipe: Pipe, verts: &[Vertex]) {
        match &mut self.batch {
            Some((p, v)) if *p == pipe => v.extend_from_slice(verts),
            _ => {
                self.flush_batch(gl);
                let mut v = std::mem::take(&mut self.spare);
                v.clear();
                v.extend_from_slice(verts);
                self.batch = Some((pipe, v));
            }
        }
        self.ahead = true;
    }

    /// A texture stage's sampler: the stage's texture with its filter and wrap.
    fn sampler(&mut self, gl: &glow::Context, st: &State, stage: usize) -> Option<(Sampler, bool, bool)> {
        let s = st.tex[stage];
        if s == 0 {
            return None;
        }
        let (tex, keyed, alpha) = self.texture(gl, s)?;
        let ts = &st.tss[stage];
        let mag = if ts[TSS_MAGFILTER] >= 2 {
            glow::LINEAR
        } else {
            glow::NEAREST
        };
        // linear minification is trilinear (the settings' "Textures"; "Original" is
        // bilinear): the game's textures have no smaller levels of their own (or GL's are as
        // good), and without them distant ground shimmers; 2...16 also anisotropic
        let filter = super::glide::filtering_now();
        let (min, aniso) = match ts[TSS_MINFILTER] {
            0 | 1 => (glow::NEAREST, 1),
            _ if filter == 0 => (glow::LINEAR, 1),
            _ => (glow::LINEAR_MIPMAP_LINEAR, filter.max(1) as i32),
        };
        let wrap = |a: u32| match a {
            2 => glow::MIRRORED_REPEAT,
            3 | 4 => glow::CLAMP_TO_EDGE,
            _ => glow::REPEAT,
        } as i32;
        Some((
            Sampler {
                tex,
                params: [
                    mag as i32,
                    min as i32,
                    wrap(ts[TSS_ADDRESSU]),
                    wrap(ts[TSS_ADDRESSV]),
                    aniso,
                ],
            },
            keyed,
            alpha,
        ))
    }

    /// Environment bump mapping for a draw of texture `surface` (`EnvBump`): the offsets' and
    /// the env map's samplers, the env map's D3DTOP, the matrix's diagonal and the light's
    /// offset in screen pixels.
    fn env_bump(
        &mut self,
        gl: &glow::Context,
        surface: u32,
        wrap: [i32; 2],
    ) -> Option<(Sampler, Sampler, u32, f32, [f32; 2], bool)> {
        let (stamp, b, map, generation, water, light) = ENV_BUMPS.with_borrow(|e| {
            let (stamp, b) = e.textures.get(&surface)?;
            let map = e.maps.get(b.env).filter(|m| m.0 > 0)?.clone();
            Some((*stamp, b.clone(), map, e.generation, e.water, e.light))
        })?;
        // its pixels changed since it was given: another texture now
        if ddraw::stamp(surface) != Some(stamp) {
            return None;
        }
        let have = self.env_offsets.get(&surface).is_some_and(|t| t.stamp == stamp);
        if !have {
            let (w, h, heights) = match &b.heights {
                Some((w, h, px)) if px.len() >= (w * h) as usize => (*w, *h, px.to_vec()),
                _ => {
                    let info = ddraw::info(surface)?;
                    let grey = rgba(&info, false, None)
                        .iter()
                        .map(|p| (((p & 0xff) + (p >> 8 & 0xff) + (p >> 16 & 0xff)) / 3) as u8)
                        .collect::<Vec<u8>>();
                    (info.w, info.h, grey)
                }
            };
            let px = offsets_of(w, h, &heights);
            self.flush_batch(gl);
            let t = self.env_offsets.entry(surface).or_insert_with(|| Tex {
                tex: super::gl::texture(gl, false),
                stamp: 0,
                keyed: false,
                alpha: false,
            });
            super::gl::upload(gl, t.tex, &px, w, h);
            unsafe { gl.generate_mipmap(glow::TEXTURE_2D) };
            t.stamp = stamp;
            self.params.remove(&t.tex);
            self.applied = None;
        }
        let offsets = self.env_offsets[&surface].tex;
        while self.env_maps.len() <= b.env {
            self.env_maps.push((super::gl::texture(gl, false), u32::MAX));
        }
        if self.env_maps[b.env].1 != generation {
            self.flush_batch(gl);
            let tex = self.env_maps[b.env].0;
            super::gl::upload(gl, tex, &map.2, map.0, map.1);
            unsafe { gl.generate_mipmap(glow::TEXTURE_2D) };
            self.env_maps[b.env].1 = generation;
            self.params.remove(&tex);
            self.applied = None;
        }
        let linear = |tex, wrap: [i32; 2]| Sampler {
            tex,
            params: [
                glow::LINEAR as i32,
                glow::LINEAR_MIPMAP_LINEAR as i32,
                wrap[0],
                wrap[1],
                1,
            ],
        };
        let clamp = glow::CLAMP_TO_EDGE as i32;
        Some((
            linear(offsets, wrap),
            linear(self.env_maps[b.env].0, [clamp, clamp]),
            b.op,
            b.scale.unwrap_or(water),
            light.map(|l| l * b.light),
            b.scale.is_none(),
        ))
    }

    /// Queue a draw: it joins the waiting ones when its state is theirs. `marked`: the game
    /// marked it for environment bump mapping (`ENV_BUMP_MARK`).
    fn draw(&mut self, gl: &glow::Context, st: &State, mode: u32, verts: &[Vertex], marked: bool) {
        let pipe = self.pipe(gl, st, mode, marked);
        self.queue(gl, pipe, verts);
    }

    /// The state a draw of primitives `mode` gets from the device's state; `marked` as `draw`.
    fn pipe(&mut self, gl: &glow::Context, st: &State, mode: u32, marked: bool) -> Pipe {
        let rs = &st.rs;
        let s0 = self.sampler(gl, st, 0);
        // stage 1 only when stage 0 is on. Environment bump mapping (stage 1 BUMPENVMAP, with
        // luminance: its texture holds offsets for stage 2's texture coordinates, no colours):
        // stage 2 is drawn as our second stage, stage 1's texture its offsets (`FS`)
        // Both only with the setting on (`ENV_BUMP`); with it, a texture given environment bump
        // mapping (`set_env_bump`) drawn on its own gets it here as well.
        let env_on = ENV_BUMP.get();
        let on0 = st.tss[0][TSS_COLOROP] != 1;
        let op1 = st.tss[1][TSS_COLOROP];
        let bump_op = matches!(op1, TOP_BUMPENVMAP | TOP_BUMPENVMAPLUMINANCE);
        let offsets = if env_on && on0 && bump_op && st.tss[2][TSS_COLOROP] != 1 {
            self.sampler(gl, st, 1)
        } else {
            None
        };
        // a game that draws it itself (the G400 version) gets nothing of ours
        if offsets.is_some() {
            ENV_BUMPS.with_borrow_mut(|e| e.own = true);
        }
        // (a marked face's own second stage, if any, gives way, as in the G400 version's bins)
        let ours = if env_on
            && marked
            && on0
            && !bump_op
            && !ENV_BUMPS.with_borrow(|e| e.own)
            && let Some(s) = s0
        {
            let b = self.env_bump(gl, st.tex[0], [s.0.params[2], s.0.params[3]]);
            d3d_log!("env bump: marked draw of {:#x}, {}", st.tex[0], if b.is_some() { "drawn with it" } else { "no bump map" });
            b
        } else {
            None
        };
        let bump = offsets.is_some() || ours.is_some();
        let second = if bump { 2 } else { 1 };
        let on1 = on0 && op1 != 1 && (bump || !bump_op);
        let s1 = if on1 { self.sampler(gl, st, second) } else { None };
        let (offsets, s1) = match ours {
            Some((o, e, ..)) => (Some((o, false, false)), Some((e, false, false))),
            None => (offsets, s1),
        };
        let on1 = on1 || ours.is_some();
        let colorkey = rs[RS_COLORKEYENABLE] != 0;
        let ops = |stage: usize, alpha: bool| {
            let t = &st.tss[stage];
            let mut o = [t[TSS_COLOROP], t[TSS_COLORARG1], t[TSS_COLORARG2]];
            if alpha {
                o = [t[TSS_ALPHAOP], t[TSS_ALPHAARG1], t[TSS_ALPHAARG2]];
                if o[0] == TOP_TEXTURE_ALPHA_OR_DIFFUSE {
                    o[0] = if s0.is_some_and(|s| s.2) { 2 } else { 3 };
                }
            }
            o.map(|v| v as i32)
        };
        let fog = match (rs[RS_FOGENABLE], rs[RS_FOGTABLEMODE]) {
            (0, _) => 0,
            (_, t @ 1..=3) => t as i32 + 1,
            _ => 1,
        };
        let f = |k: usize| f32::from_bits(rs[k]);
        let fc = argb(rs[RS_FOGCOLOR]);
        // the bump values only with bump mapping on: draws without it stay one batch
        let (t1, t2) = match ours {
            // ours: the matrix diag(scale)
            Some((_, _, _, scale, ..)) => {
                let mut t1 = [0; 32];
                t1[TSS_BUMPENVMAT00] = scale.to_bits();
                t1[TSS_BUMPENVMAT11] = scale.to_bits();
                (t1, [0; 32])
            }
            None if bump => (st.tss[1], st.tss[2]),
            None => ([0; 32], [0; 32]),
        };
        let fs = Fs {
            size: self.span(),
            bump: if !bump {
                0
            } else if op1 == TOP_BUMPENVMAPLUMINANCE {
                2
            } else {
                1
            },
            // the vertices' sets are stage 0's and stage 2's (`draw`): the bump map reads
            // stage 2's only when it names that one and not stage 0's
            bump_uv: [
                (bump && ours.is_none() && {
                    let set = |t: &[u32; 32]| t[TSS_TEXCOORDINDEX] & 0xffff;
                    set(&t1) != set(&st.tss[0]) && set(&t1) == set(&t2)
                }) as i32,
                bump as i32,
            ],
            env_light: match ours {
                Some((_, _, _, _, light, _)) => [env_bump_strength() as f32 / 100.0, light[0], light[1]],
                None => [0.0; 3],
            },
            bump_mat: [
                f32::from_bits(t1[TSS_BUMPENVMAT00]),
                f32::from_bits(t1[TSS_BUMPENVMAT01]),
                f32::from_bits(t1[TSS_BUMPENVMAT10]),
                f32::from_bits(t1[TSS_BUMPENVMAT11]),
            ],
            bump_l: [
                f32::from_bits(t1[TSS_BUMPENVLSCALE]),
                f32::from_bits(t1[TSS_BUMPENVLOFFSET]),
            ],
            textured: [s0.is_some() as i32, s1.is_some() as i32],
            keyed: [
                (colorkey && s0.is_some_and(|s| s.1)) as i32,
                (colorkey && s1.is_some_and(|s| s.1)) as i32,
            ],
            ops: [
                ops(0, false),
                ops(0, true),
                match ours {
                    // the env map (TEXTURE 2) with the colour (CURRENT 1)
                    Some((_, _, op, ..)) => [op as i32, 2, 1],
                    None if on1 => ops(second, false),
                    None => [1, 2, 1],
                },
                if on1 && ours.is_none() { ops(second, true) } else { [1, 2, 1] },
            ],
            factor: argb(rs[RS_TEXTUREFACTOR]),
            alpha_func: if rs[RS_ALPHATESTENABLE] != 0 {
                rs[RS_ALPHAFUNC] as i32
            } else {
                8
            },
            alpha_ref: (rs[RS_ALPHAREF] & 0xff) as f32,
            add_specular: (rs[RS_SPECULARENABLE] != 0) as i32,
            fog,
            fog_color: [fc[0], fc[1], fc[2]],
            fog_table: [
                f(RS_FOGTABLESTART),
                f(RS_FOGTABLEEND),
                f(RS_FOGTABLEDENSITY),
            ],
        };
        let mut blend = (rs[RS_ALPHABLENDENABLE] != 0).then(|| match rs[RS_SRCBLEND] {
            // the "both" factors set the destination's as well
            12 => (glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA),
            13 => (glow::ONE_MINUS_SRC_ALPHA, glow::SRC_ALPHA),
            s => (blend(s), blend(rs[RS_DESTBLEND])),
        });
        let mut depth_mask = rs[RS_ZWRITEENABLE] != 0 && rs[RS_ZENABLE] != 0;
        // ours in the state the G400 version's bump bins have (0x457330): the water added
        // without depth writes, the rest opaque with them
        if let Some((.., water)) = ours {
            blend = water.then_some((glow::ONE, glow::ONE));
            depth_mask = !water && rs[RS_ZENABLE] != 0;
        }
        // both name the order as seen on the screen; GL's front faces are counter-clockwise
        let cull = match rs[RS_CULLMODE] {
            2 => Some(glow::BACK),
            3 => Some(glow::FRONT),
            _ => None,
        };
        Pipe {
            mode,
            samplers: [s0.map(|s| s.0), s1.map(|s| s.0), offsets.map(|s| s.0)],
            fs,
            blend,
            depth: (rs[RS_ZENABLE] != 0).then(|| compare(rs[RS_ZFUNC])),
            depth_mask,
            cull,
            viewport: st.viewport,
        }
    }

    /// Upload a mesh's vertices as `id`, in place of the one it had.
    fn upload_mesh(&mut self, gl: &glow::Context, id: u32, vs: &[MeshVertex]) {
        let mut m = match self.meshes.get(&id) {
            Some(&m) => m,
            None => unsafe {
                let m = GlMesh {
                    vao: gl.create_vertex_array().expect("GL vertex array"),
                    vbo: gl.create_buffer().expect("GL buffer"),
                    len: 0,
                };
                gl.bind_vertex_array(Some(m.vao));
                gl.bind_buffer(glow::ARRAY_BUFFER, Some(m.vbo));
                let stride = size_of::<MeshVertex>() as i32;
                gl.enable_vertex_attrib_array(0);
                gl.vertex_attrib_pointer_f32(0, 3, glow::FLOAT, false, stride, 0);
                gl.enable_vertex_attrib_array(1);
                gl.vertex_attrib_pointer_f32(1, 3, glow::FLOAT, false, stride, 12);
                gl.enable_vertex_attrib_array(2);
                gl.vertex_attrib_pointer_f32(2, 2, glow::FLOAT, false, stride, 24);
                gl.enable_vertex_attrib_array(3);
                gl.enable_vertex_attrib_array(4);
                morph_from(gl, m.vbo);
                gl.bind_vertex_array(None);
                m
            },
        };
        m.len = vs.len() as u32;
        self.meshes.insert(id, m);
        unsafe {
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(m.vbo));
            let bytes = std::slice::from_raw_parts(vs.as_ptr() as *const u8, size_of_val(vs));
            gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, bytes, glow::STATIC_DRAW);
        }
    }

    /// Forget every mesh.
    fn drop_meshes(&mut self, gl: &glow::Context) {
        for (_, m) in self.meshes.drain() {
            unsafe {
                gl.delete_vertex_array(m.vao);
                gl.delete_buffer(m.vbo);
            }
        }
    }

    /// Draw `count` vertices of mesh `id` from `first` as triangles, as object `o`, under the
    /// device's state (what a TL draw would get now). Faces facing away are culled as the
    /// original culls them on the screen (it keeps those clockwise there: D3DCULL_CCW, GL's
    /// FRONT, as `pipe` maps it), unless `o.mode` has `DOUBLE_SIDED`; GL clips them at the near
    /// plane.
    /// `fixed`: the state of a recorded draw (`replay`), instead of the device's.
    #[allow(clippy::too_many_arguments)]
    fn draw_mesh(
        &mut self,
        gl: &glow::Context,
        st: &State,
        id: u32,
        first: u32,
        count: u32,
        o: &Object,
        fixed: Option<Pipe>,
    ) {
        let Some(&GlMesh { vao, vbo, len }) = self.meshes.get(&id) else {
            return;
        };
        // the frame it morphs towards: laid out as this one
        let morph = o.morph.and_then(|(b, t)| match self.meshes.get(&b) {
            Some(m) if m.len == len => Some((m.vbo, t)),
            _ => {
                static SAID: OnceLock<()> = OnceLock::new();
                if SAID.set(()).is_ok() {
                    log!("warn: mesh {id}: no mesh {b} of its length to morph towards");
                }
                None
            }
        });
        if first.checked_add(count).is_none_or(|end| end > len) {
            static SAID: OnceLock<()> = OnceLock::new();
            if SAID.set(()).is_ok() {
                log!("warn: mesh {id}: draw of {count} from {first} is beyond its {len} vertices");
            }
            return;
        }
        self.flush_batch(gl);
        // (objects with bump-mapped faces are left to the game: never a mesh)
        let pipe = fixed.unwrap_or_else(|| {
            let mut pipe = self.pipe(gl, st, glow::TRIANGLES, false);
            pipe.cull = (o.mode & DOUBLE_SIDED == 0).then_some(glow::FRONT);
            if let Some(rec) = &mut self.rec {
                rec.ops.push(Op::Mesh(pipe, id, first, count, *o, None));
            }
            pipe
        });
        self.apply(gl, &pipe, true);
        let lights = mesh::object_lights(o);
        let rows = |m: &[[f32; 3]; 3]| m.concat();
        let flat = o.flat.map_or([0.0; 4], argb);
        unsafe {
            gl.uniform_matrix_3_f32_slice(model_loc_of!(self.model_loc, "world"), false, &rows(&o.world));
            gl.uniform_3_f32_slice(model_loc_of!(self.model_loc, "origin"), &o.pos);
            gl.uniform_matrix_3_f32_slice(model_loc_of!(self.model_loc, "cam"), false, &rows(&o.cam));
            gl.uniform_3_f32_slice(model_loc_of!(self.model_loc, "cam_pos"), &o.cam_pos);
            gl.uniform_3_f32_slice(model_loc_of!(self.model_loc, "ambient"), &o.ambient);
            gl.uniform_3_f32_slice(model_loc_of!(self.model_loc, "light_dir"), &lights.map(|l| l.0).concat());
            gl.uniform_3_f32_slice(model_loc_of!(self.model_loc, "light_rgb"), &lights.map(|l| l.1).concat());
            gl.uniform_1_i32(model_loc_of!(self.model_loc, "mode"), o.mode as i32);
            gl.uniform_1_i32(model_loc_of!(self.model_loc, "chrome"), o.chrome as i32);
            gl.uniform_1_i32(model_loc_of!(self.model_loc, "flat_on"), o.flat.is_some() as i32);
            gl.uniform_4_f32_slice(model_loc_of!(self.model_loc, "flat_color"), &flat);
            gl.uniform_2_f32(model_loc_of!(self.model_loc, "fog_range"), o.fog.0, o.fog.1);
            let p = &o.proj;
            gl.uniform_4_f32(model_loc_of!(self.model_loc, "proj"), p.cx, p.cy, p.focal, p.eye);
            gl.uniform_2_f32(model_loc_of!(self.model_loc, "proj_depth"), p.depth, p.near);
            gl.uniform_1_f32(model_loc_of!(self.model_loc, "t"), morph.map_or(0.0, |m| m.1));
            gl.enable(glow::CLIP_DISTANCE0);
            gl.bind_vertex_array(Some(vao));
            if let Some((b, _)) = morph {
                morph_from(gl, b);
            }
            gl.draw_arrays(glow::TRIANGLES, first as i32, count as i32);
            if morph.is_some() {
                morph_from(gl, vbo);
            }
            gl.bind_vertex_array(None);
            gl.disable(glow::CLIP_DISTANCE0);
        }
        self.ahead = true;
    }

    /// Draw the waiting draws.
    fn flush_batch(&mut self, gl: &glow::Context) {
        let Some((pipe, verts)) = self.batch.take() else {
            return;
        };
        self.draw_batch(gl, &pipe, &verts);
        match &mut self.rec {
            Some(rec) => rec.ops.push(Op::Batch(pipe, verts)),
            None => self.spare = verts,
        }
    }

    /// Draw `verts` with `pipe`'s state.
    fn draw_batch(&mut self, gl: &glow::Context, pipe: &Pipe, verts: &[Vertex]) {
        self.apply(gl, pipe, false);
        unsafe {
            gl.bind_vertex_array(Some(self.vao));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.vbo));
            let bytes = std::slice::from_raw_parts(verts.as_ptr() as *const u8, size_of_val(verts));
            gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, bytes, glow::STREAM_DRAW);
            gl.draw_arrays(pipe.mode, 0, verts.len() as i32);
            gl.bind_vertex_array(None);
        }
    }

    /// Set GL up to draw into the target with `pipe`'s state, with the TL program or (`model`)
    /// the models' one.
    fn apply(&mut self, gl: &glow::Context, pipe: &Pipe, model: bool) {
        // each program keeps the `FS` values it was last given
        let have = if model {
            self.model_fs.replace(pipe.fs)
        } else {
            self.applied.replace(*pipe).map(|o| o.fs)
        };
        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(self.fbo));
            gl.viewport(0, 0, self.phys.0 as i32, self.phys.1 as i32);
            gl.use_program(Some(if model { self.model_prog } else { self.prog }));
            for (k, s) in pipe.samplers.iter().enumerate() {
                let Some(s) = s else { continue };
                gl.active_texture(glow::TEXTURE0 + k as u32);
                gl.bind_texture(glow::TEXTURE_2D, Some(s.tex));
                let have = self.params.entry(s.tex).or_insert([-1; 5]);
                for (i, name) in [
                    glow::TEXTURE_MAG_FILTER,
                    glow::TEXTURE_MIN_FILTER,
                    glow::TEXTURE_WRAP_S,
                    glow::TEXTURE_WRAP_T,
                ]
                .into_iter()
                .enumerate()
                {
                    if have[i] != s.params[i] {
                        gl.tex_parameter_i32(glow::TEXTURE_2D, name, s.params[i]);
                        have[i] = s.params[i];
                    }
                }
                if have[4] != s.params[4] && self.aniso_max > 1.0 {
                    let a = (s.params[4] as f32).min(self.aniso_max);
                    gl.tex_parameter_f32(glow::TEXTURE_2D, glow::TEXTURE_MAX_ANISOTROPY_EXT, a);
                    have[4] = s.params[4];
                }
            }
            gl.active_texture(glow::TEXTURE0);
            if have != Some(pipe.fs) {
                let fs = &pipe.fs;
                let loc = if model { &self.model_loc } else { &self.loc };
                gl.uniform_4_f32(loc_of!(loc, "size"), fs.size[0], fs.size[1], fs.size[2], fs.size[3]);
                gl.uniform_2_i32(loc_of!(loc, "textured"), fs.textured[0], fs.textured[1]);
                gl.uniform_1_i32(loc_of!(loc, "bump"), fs.bump);
                gl.uniform_2_i32(loc_of!(loc, "bump_uv"), fs.bump_uv[0], fs.bump_uv[1]);
                gl.uniform_4_f32_slice(loc_of!(loc, "bump_mat"), &fs.bump_mat);
                gl.uniform_2_f32_slice(loc_of!(loc, "bump_l"), &fs.bump_l);
                gl.uniform_3_f32_slice(loc_of!(loc, "env_light"), &fs.env_light);
                gl.uniform_2_i32(loc_of!(loc, "keyed"), fs.keyed[0], fs.keyed[1]);
                gl.uniform_3_i32_slice(loc_of!(loc, "color_op0"), &fs.ops[0]);
                gl.uniform_3_i32_slice(loc_of!(loc, "alpha_op0"), &fs.ops[1]);
                gl.uniform_3_i32_slice(loc_of!(loc, "color_op1"), &fs.ops[2]);
                gl.uniform_3_i32_slice(loc_of!(loc, "alpha_op1"), &fs.ops[3]);
                gl.uniform_4_f32_slice(loc_of!(loc, "factor"), &fs.factor);
                gl.uniform_1_i32(loc_of!(loc, "alpha_func"), fs.alpha_func);
                gl.uniform_1_f32(loc_of!(loc, "alpha_ref"), fs.alpha_ref);
                gl.uniform_1_i32(loc_of!(loc, "add_specular"), fs.add_specular);
                gl.uniform_1_i32(loc_of!(loc, "fog"), fs.fog);
                gl.uniform_3_f32_slice(loc_of!(loc, "fog_color"), &fs.fog_color);
                gl.uniform_3_f32_slice(loc_of!(loc, "fog_table"), &fs.fog_table);
            }
            match pipe.blend {
                Some((s, d)) => {
                    gl.enable(glow::BLEND);
                    gl.blend_func(s, d);
                }
                None => gl.disable(glow::BLEND),
            }
            match pipe.depth {
                Some(f) => {
                    gl.enable(glow::DEPTH_TEST);
                    gl.depth_func(f);
                }
                None => gl.disable(glow::DEPTH_TEST),
            }
            gl.depth_mask(pipe.depth_mask);
            match pipe.cull {
                Some(f) => {
                    gl.enable(glow::CULL_FACE);
                    gl.cull_face(f);
                }
                None => gl.disable(glow::CULL_FACE),
            }
            gl.color_mask(true, true, true, true);
        }
        self.scissor(gl, pipe.viewport);
    }
}

/// The bound mesh's frame to morph towards (`VS_MODEL` `pos_b`, `normal_b`): `vbo`'s places and
/// normals.
unsafe fn morph_from(gl: &glow::Context, vbo: glow::Buffer) {
    let stride = size_of::<MeshVertex>() as i32;
    unsafe {
        gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
        gl.vertex_attrib_pointer_f32(3, 3, glow::FLOAT, false, stride, 0);
        gl.vertex_attrib_pointer_f32(4, 3, glow::FLOAT, false, stride, 12);
    }
}

/// `name`'s index in `names`, at compile time (a name not there does not compile).
const fn index_of(names: &[&str], name: &str) -> usize {
    let mut k = 0;
    while k < names.len() {
        let (a, b) = (names[k].as_bytes(), name.as_bytes());
        if a.len() == b.len() {
            let mut i = 0;
            while i < a.len() && a[i] == b[i] {
                i += 1;
            }
            if i == a.len() {
                return k;
            }
        }
        k += 1;
    }
    panic!("no such uniform")
}
