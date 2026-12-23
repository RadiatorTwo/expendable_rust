//! Models drawn by the GPU: the vertices a mesh is uploaded with, what one object's draw needs
//! (its matrices, lights, lighting mode, fog and projection), and the CPU twins of what the
//! model vertex shader (`d3d.rs` `VS_MODEL`) computes per vertex: `morph`, `screen`, `light`,
//! `fog_alpha`. Each is the shader's code line for line (same order of operations, f32, the
//! same rounding); a change to one is made to the other.

/// A mesh's vertex as uploaded: model-space place and normal, texture coordinates.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MeshVertex {
    pub pos: [f32; 3],
    pub normal: [f32; 3],
    pub uv: [f32; 2],
}

/// A light as the game keeps it: `kind` 1 directional (`dir`, the way the light travels),
/// 2 point (falls off to 0 at `range2`, distance squared), 4 directional within range,
/// 8 point within range at full colour, 0 (or anything else) off. `rgb` 0..255 a channel.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Light {
    pub kind: u32,
    pub dir: [f32; 3],
    pub pos: [f32; 3],
    pub rgb: [f32; 3],
    pub range2: f32,
}

/// The projection: screen centre, focal length and eye distance (sx = cx + X focal / (eye + z)),
/// depth scale (sz = z / depth) and the near plane (in sz).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Proj {
    pub cx: f32,
    pub cy: f32,
    pub focal: f32,
    pub eye: f32,
    pub depth: f32,
    pub near: f32,
}

/// A camera: its matrix and place (as `Object`'s `cam`, `cam_pos`) and the projection.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct View {
    pub cam: [[f32; 3]; 3],
    pub cam_pos: [f32; 3],
    pub proj: Proj,
}

impl View {
    /// The camera `t` (0..1) of the way from `self` to `b`: the place on the line between, the
    /// matrix mixed and made a turn again (rows unit and square to each other; fine for the
    /// small turn of one logic frame). `b`'s projection.
    pub fn mix(&self, b: &View, t: f32) -> View {
        let lerp = |x: [f32; 3], y: [f32; 3]| [0, 1, 2].map(|i| x[i] + (y[i] - x[i]) * t);
        let unit = |v: [f32; 3]| {
            let l = dot(v, v).sqrt();
            if l > 0.0 { v.map(|c| c / l) } else { v }
        };
        let less = |v: [f32; 3], u: [f32; 3]| {
            let d = dot(v, u);
            [0, 1, 2].map(|i| v[i] - u[i] * d)
        };
        let r0 = unit(lerp(self.cam[0], b.cam[0]));
        let r1 = unit(less(lerp(self.cam[1], b.cam[1]), r0));
        let r2 = unit(less(less(lerp(self.cam[2], b.cam[2]), r0), r1));
        View { cam: [r0, r1, r2], cam_pos: lerp(self.cam_pos, b.cam_pos), proj: b.proj }
    }
}

/// `mode`'s bit for faces drawn from both sides (no culling by winding).
pub const DOUBLE_SIDED: u32 = 0x100;

/// One object's draw. Matrices are row vectors (v·M): `world` = S·R_obj (uniform scale),
/// `cam` the camera's. `mode` & 7 is the lighting mode (0 clamped, 1 the excess into specular,
/// 2 specular above 448, 3 white), plus `DOUBLE_SIDED`. `flat`: one colour (ARGB) for every
/// vertex, no lights, no specular (draw_model_2); it wins over `mode`'s lighting. `chrome`:
/// the texture coordinates are the world normal's (x, z). `fog`: the camera z where the fog
/// starts and where it is whole. `morph`: a second mesh of the same layout (the next animation
/// frame) and how far towards it (`morph`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Object {
    pub world: [[f32; 3]; 3],
    pub pos: [f32; 3],
    pub cam: [[f32; 3]; 3],
    pub cam_pos: [f32; 3],
    pub ambient: [f32; 3],
    pub lights: [Light; 4],
    pub mode: u32,
    pub chrome: bool,
    pub flat: Option<u32>,
    pub fog: (f32, f32),
    pub proj: Proj,
    pub morph: Option<(u32, f32)>,
}

/// Vertices `t` of the way from frame `a` to frame `b` (same layout), as characters are drawn
/// (0x444170 places, 0x444e58 normals): a + (b − a) t for place and normal, the normal not
/// made unit again; `a`'s texture coordinates.
pub fn morph(a: &[MeshVertex], b: &[MeshVertex], t: f32) -> Vec<MeshVertex> {
    let lerp = |x: [f32; 3], y: [f32; 3]| [0, 1, 2].map(|i| x[i] + (y[i] - x[i]) * t);
    a.iter()
        .zip(b)
        .map(|(a, b)| MeshVertex { pos: lerp(a.pos, b.pos), normal: lerp(a.normal, b.normal), uv: a.uv })
        .collect()
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// v·M for a row vector.
pub fn times(v: [f32; 3], m: &[[f32; 3]; 3]) -> [f32; 3] {
    [0, 1, 2].map(|j| v[0] * m[0][j] + v[1] * m[1][j] + v[2] * m[2][j])
}

/// A vertex in camera space: (v·world + pos − cam_pos)·cam.
pub fn to_camera(v: [f32; 3], o: &Object) -> [f32; 3] {
    let w = times(v, &o.world);
    times([0, 1, 2].map(|i| w[i] + o.pos[i] - o.cam_pos[i]), &o.cam)
}

/// A model normal turned into the world: by `world` with its scale taken out (the original
/// turns normals by the object's angles alone).
pub fn normal_world(n: [f32; 3], o: &Object) -> [f32; 3] {
    let s = dot(o.world[0], o.world[0]).sqrt();
    times(n, &o.world).map(|c| c / s)
}

/// A camera-space vertex on the screen: (sx, sy, sz, rhw), as the original projects it but
/// with exact z (it rounds z for a table: a wobble). sz is clamped to 1 as the original's bins
/// do, rhw = 1 / (sz + 0.018).
pub fn screen(v: [f32; 3], p: &Proj) -> [f32; 4] {
    let k = p.focal / (p.eye + v[2]);
    let sz = (v[2] / p.depth).min(1.0);
    [p.cx + v[0] * k, p.cy + v[1] * k, sz, 1.0 / (sz + 0.018)]
}

/// The object's lights as the original prepares them for it (0x443edc), from its centre:
/// (direction the light travels, colour); off ones are black. Point lights shine from their
/// place towards the object's centre; type 2 fades with the distance squared.
pub fn object_lights(o: &Object) -> [([f32; 3], [f32; 3]); 4] {
    o.lights.map(|l| {
        let d = [0, 1, 2].map(|i| o.pos[i] - l.pos[i]);
        let d2 = dot(d, d);
        let toward = || {
            let len = d2.sqrt();
            if len > 0.0 { d.map(|c| c / len) } else { [0.0, 0.0, 1.0] }
        };
        match l.kind {
            1 => (l.dir, l.rgb),
            4 if d2 < l.range2 => (l.dir, l.rgb),
            2 if d2 < l.range2 => (toward(), l.rgb.map(|c| c * (1.0 - d2 / l.range2))),
            8 if d2 < l.range2 => (toward(), l.rgb),
            _ => ([0.0; 3], [0.0; 3]),
        }
    })
}

/// A vertex's colours from its world normal: (diffuse ARGB, specular ARGB without the fog
/// alpha). The original's formula (0x445298): ambient + Σ max(0, −n·dir)·rgb per channel,
/// rounded to an int (to nearest, ties to even, as its fistp), then packed by the mode
/// (0x444730): diffuse min(v, 255); specular 0, or (mode 1) clamp(v − 256, 0, 255), or
/// (mode 2) clamp(4 (v − 448), 0, 255); mode 3 white. Alpha bytes 0 as in the original.
/// Modes 4..7 (the original packs nothing then) as mode 0; a negative sum as 0.
pub fn light(n: [f32; 3], o: &Object) -> (u32, u32) {
    if let Some(c) = o.flat {
        return (c, 0);
    }
    let mode = o.mode & 7;
    if mode == 3 {
        return (0x00ff_ffff, 0);
    }
    let mut c = o.ambient;
    for (dir, rgb) in object_lights(o) {
        let k = (-dot(n, dir)).max(0.0);
        for i in 0..3 {
            c[i] += k * rgb[i];
        }
    }
    let v = c.map(|c| (c.round_ties_even() as i32).max(0));
    let d = v.map(|v| v.min(255));
    let s = v.map(|v| match mode {
        1 => (v - 256).clamp(0, 255),
        2 => ((v - 448) * 4).clamp(0, 255),
        _ => 0,
    });
    let pack = |x: [i32; 3]| (x[0] as u32) << 16 | (x[1] as u32) << 8 | x[2] as u32;
    (pack(d), pack(s))
}

/// The fog alpha (the specular's alpha byte) at camera z: 255 before `start`, then down by one
/// every (end − start) / 256, 0 from `end` (the original's table 0x1dbeee0, for exact z).
pub fn fog_alpha(z: f32, (start, end): (f32, f32)) -> u8 {
    if z < start {
        return 255;
    }
    (255.0 - ((z - start) * 256.0 / (end - start)).floor()).clamp(0.0, 255.0) as u8
}

/// The x of a marker triangle's vertices: a quiet NaN the game never makes.
pub const MARKER_X: u32 = 0x7fc0_4d4b;

/// One D3DTLVERTEX as words: sx, sy, sz, rhw, diffuse, specular, tu, tv.
pub type Tl = [u32; 8];

/// What a marker stands for: a mesh draw (mesh, first, count, object) or a list of ready TL
/// vertices (triangles, 3 vertices each).
#[derive(Clone, Debug)]
pub enum Draw {
    Mesh(u32, u32, u32, Object),
    Tl(Vec<Tl>),
}

thread_local! {
    /// The picture's registered draws. Game thread only (the hook, `d3d::draw` and
    /// `dev_end_scene` all run there), so a thread_local, no lock.
    static DRAWS: std::cell::RefCell<Vec<Draw>> = const { std::cell::RefCell::new(Vec::new()) };
    /// TL lists of ended pictures, empty, their room kept for the next ones.
    static SPARE: std::cell::RefCell<Vec<Vec<Tl>>> = const { std::cell::RefCell::new(Vec::new()) };
    /// By draw id, a TL list's vertices' ways back to where they were a logic frame before
    /// (`append_tl_from`); shorter than the list or missing: 0 for the rest.
    static BACKS: std::cell::RefCell<Vec<Vec<[f32; 3]>>> = const { std::cell::RefCell::new(Vec::new()) };
    /// How many times the bins were flushed (see `flushed`).
    static FLUSHES: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    /// How many pictures have ended (see `end_picture`).
    static PICTURES: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// The game flushed its bins (0x45a020 is hooked, so every flush is seen once): markers
/// registered before are drawn, a hook that adds to a list needs a new one.
pub fn flushed() {
    FLUSHES.set(FLUSHES.get().wrapping_add(1));
}

/// How many bin flushes there have been.
pub fn flush_count() -> u32 {
    FLUSHES.get()
}

/// An empty list of TL triangles for this picture; returns the id its marker carries.
pub fn register_tl() -> u32 {
    DRAWS.with_borrow_mut(|d| {
        d.push(Draw::Tl(SPARE.with_borrow_mut(Vec::pop).unwrap_or_default()));
        d.len() as u32 - 1
    })
}

/// Add vertices (whole triangles) to TL list `id`; anything else at `id` is left alone.
pub fn append_tl(id: u32, v: &[Tl]) {
    DRAWS.with_borrow_mut(|d| {
        if let Some(Draw::Tl(list)) = d.get_mut(id as usize) {
            list.extend_from_slice(v);
        }
    })
}

/// As `append_tl`, the vertices being `backs` away (in the world) from where they were a logic
/// frame before (one for all of them, or one a vertex): a recorded picture drawn again
/// (`d3d::replay`) shows them in between.
pub fn append_tl_from(id: u32, v: &[Tl], backs: &[[f32; 3]]) {
    let before = DRAWS.with_borrow_mut(|d| match d.get_mut(id as usize) {
        Some(Draw::Tl(list)) => {
            list.extend_from_slice(v);
            Some(list.len() - v.len())
        }
        _ => None,
    });
    let Some(before) = before else {
        return;
    };
    if backs.iter().all(|b| *b == [0.0; 3]) {
        return;
    }
    BACKS.with_borrow_mut(|b| {
        if b.len() <= id as usize {
            b.resize_with(id as usize + 1, Vec::new);
        }
        let list = &mut b[id as usize];
        list.resize(before, [0.0; 3]);
        if backs.len() == v.len() {
            list.extend_from_slice(backs);
        } else {
            list.extend(std::iter::repeat_n(backs[0], v.len()));
        }
    })
}

/// Run `f` with TL list `id`'s ways back (`append_tl_from`; empty: none).
pub fn with_backs<R>(id: u32, f: impl FnOnce(&[[f32; 3]]) -> R) -> R {
    BACKS.with_borrow(|b| f(b.get(id as usize).map_or(&[], Vec::as_slice)))
}

/// A marker triangle as three D3DTLVERTEX records of 8 words: x = `MARKER_X`, diffuse = `id`
/// (a dword the game copies untouched), the rest 0.
pub fn marker(id: u32) -> [[u32; 8]; 3] {
    [[MARKER_X, 0, 0, 0, id, 0, 0, 0]; 3]
}

/// Store a draw of `count` vertices of `mesh` from `first` as `o` for this picture; returns the
/// id its marker carries.
pub fn register(mesh: u32, first: u32, count: u32, o: Object) -> u32 {
    DRAWS.with_borrow_mut(|d| {
        d.push(Draw::Mesh(mesh, first, count, o));
        d.len() as u32 - 1
    })
}

/// A registered draw (a copy). It stays until `end_picture`: the game may draw a bin twice.
#[cfg(test)]
pub fn take(id: u32) -> Option<Draw> {
    DRAWS.with_borrow(|d| d.get(id as usize).cloned())
}

/// Run `f` with registered draw `id` (none: `None`), without copying it. `f` must not register.
pub fn with_draw<R>(id: u32, f: impl FnOnce(Option<&Draw>) -> R) -> R {
    DRAWS.with_borrow(|d| f(d.get(id as usize)))
}

/// The picture is over: forget its draws.
pub fn end_picture() {
    DRAWS.with_borrow_mut(|d| {
        SPARE.with_borrow_mut(|s| {
            for draw in d.drain(..) {
                if let Draw::Tl(mut list) = draw {
                    if s.len() < 256 {
                        list.clear();
                        s.push(list);
                    }
                }
            }
        })
    });
    BACKS.with_borrow_mut(|b| b.iter_mut().for_each(Vec::clear));
    PICTURES.set(PICTURES.get().wrapping_add(1));
}

/// How many pictures have ended: ids restart then, so a list kept by a hook is void.
pub fn picture_count() -> u32 {
    PICTURES.get()
}

/// Whether a triangle (its three vertices' x words) is a marker; its id is then the first
/// vertex's diffuse.
pub fn is_marker(x: [u32; 3]) -> bool {
    x == [MARKER_X; 3]
}

#[cfg(test)]
mod tests {
    use super::*;

    const P: Proj = Proj { cx: 320., cy: 240., focal: 448., eye: 320., depth: 16000., near: 1.5e-5 };
    const OFF: Light = Light { kind: 0, dir: [0.; 3], pos: [0.; 3], rgb: [0.; 3], range2: 0. };
    const I: [[f32; 3]; 3] = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];

    /// An object at the origin, ambient `amb`, one light shining along +z onto a normal of -z.
    fn object(mode: u32, amb: f32, l: Light) -> Object {
        Object {
            world: I,
            pos: [0.; 3],
            cam: I,
            cam_pos: [0.; 3],
            ambient: [amb; 3],
            lights: [l, OFF, OFF, OFF],
            mode,
            chrome: false,
            flat: None,
            fog: (6656., 8192.),
            proj: P,
            morph: None,
        }
    }

    fn sun(rgb: f32) -> Light {
        Light { kind: 1, dir: [0., 0., 1.], rgb: [rgb; 3], ..OFF }
    }

    #[test]
    fn screen_matches_original() {
        let s = screen([100., -50., 320.], &P);
        assert!((s[0] - (320. + 100. * 448. / 640.)).abs() < 1e-3);
        assert!((s[1] - (240. - 50. * 448. / 640.)).abs() < 1e-3);
        assert!((s[2] - 0.02).abs() < 1e-6);
        assert!((s[3] - 1. / 0.038).abs() < 1e-3);
    }

    #[test]
    fn fog_ramp() {
        assert_eq!(fog_alpha(6000., (6656., 8192.)), 255);
        assert_eq!(fog_alpha(7424., (6656., 8192.)), 127); // midpoint, rounded down
        assert_eq!(fog_alpha(9000., (6656., 8192.)), 0);
    }

    #[test]
    fn light_mode0_clamps() {
        // ambient 200 + one light 100 facing: 300 -> diffuse 255, no specular, alpha 0
        assert_eq!(light([0., 0., -1.], &object(0, 200., sun(100.))), (0x00ff_ffff, 0));
    }

    #[test]
    fn light_mode1_overbright_to_specular() {
        // 300: the excess over 256 (0x444730 keeps the low byte of 256..511) into specular
        assert_eq!(light([0., 0., -1.], &object(1, 200., sun(100.))), (0x00ff_ffff, 0x002c_2c2c));
    }

    #[test]
    fn light_mode2_steepened() {
        // 300: below 448, no specular; 480: 4 (480 - 448); 600: 255
        assert_eq!(light([0., 0., -1.], &object(2, 200., sun(100.))).1, 0);
        assert_eq!(light([0., 0., -1.], &object(2, 380., sun(100.))).1, 0x0080_8080);
        assert_eq!(light([0., 0., -1.], &object(2, 500., sun(100.))).1, 0x00ff_ffff);
    }

    #[test]
    fn light_mode3_unlit() {
        assert_eq!(light([0., 0., -1.], &object(3, 200., sun(100.))), (0x00ff_ffff, 0));
        assert_eq!(light([0., 0., -1.], &object(3, 0., OFF)), (0x00ff_ffff, 0));
    }

    #[test]
    fn light_flat_colour() {
        let o = Object { flat: Some(0x0012_3456), ..object(0, 200., sun(100.)) };
        assert_eq!(light([0., 0., -1.], &o), (0x0012_3456, 0));
    }

    #[test]
    fn light_faces_away() {
        // a normal turned away from the light gets the ambient only
        assert_eq!(light([0., 0., 1.], &object(0, 20., sun(100.))), (0x0014_1414, 0));
    }

    #[test]
    fn point_light_falls_off() {
        // d² = range2 / 2 -> half intensity, the direction from the light to the object
        let l = Light { kind: 2, pos: [0., 0., -10.], rgb: [100.; 3], range2: 200., ..OFF };
        assert_eq!(light([0., 0., -1.], &object(0, 0., l)), (0x0032_3232, 0));
        // out of range: nothing
        let far = Light { range2: 50., ..l };
        assert_eq!(light([0., 0., -1.], &object(0, 0., far)), (0, 0));
        // type 8: full colour within range
        assert_eq!(light([0., 0., -1.], &object(0, 0., Light { kind: 8, ..l })), (0x0064_6464, 0));
    }

    #[test]
    fn normal_world_undoes_the_scale() {
        let o = Object { world: [[0., 2., 0.], [-2., 0., 0.], [0., 0., 2.]], ..object(0, 0., OFF) };
        let n = normal_world([1., 0., 0.], &o);
        assert!((n[0] - 0.).abs() < 1e-6 && (n[1] - 1.).abs() < 1e-6 && n[2].abs() < 1e-6);
    }

    #[test]
    fn marker_needs_all_three_x() {
        let m = MARKER_X;
        assert!(is_marker([m, m, m]));
        assert!(!is_marker([m, 0, m]));
        assert!(!is_marker([0, 0, 0]));
    }

    #[test]
    fn marker_vertices_are_all_marker_x_with_the_id() {
        let t = marker(9);
        assert!(t.iter().all(|v| v[0] == MARKER_X && v[4] == 9 && v[1] == 0));
    }

    #[test]
    fn morph_halfway() {
        // the original (0x444170, 0x444e58) lerps both and does not normalise the normals
        let v = |pos: [f32; 3], normal: [f32; 3]| MeshVertex { pos, normal, uv: [0.25, 0.5] };
        let a = [v([0., 0., 0.], [1., 0., 0.]), v([2., 0., 0.], [0., 1., 0.]), v([0., 4., 0.], [0., 0., 1.])];
        let b = [v([2., 2., 2.], [0., 1., 0.]), v([4., 0., 0.], [0., 1., 0.]), v([0., 4., 8.], [0., 0., -1.])];
        let m = morph(&a, &b, 0.5);
        assert_eq!(m.iter().map(|v| v.pos).collect::<Vec<_>>(), [[1., 1., 1.], [3., 0., 0.], [0., 4., 4.]]);
        assert_eq!(m.iter().map(|v| v.normal).collect::<Vec<_>>(), [[0.5, 0.5, 0.], [0., 1., 0.], [0., 0., 0.]]);
        assert!(m.iter().all(|v| v.uv == [0.25, 0.5]));
        assert_eq!(morph(&a, &b, 0.), a);
    }

    fn tl(n: u32) -> Tl {
        [n, 0, 0, 0, 0, 0, 0, 0]
    }

    #[test]
    fn tl_list_grows_until_drawn() {
        end_picture();
        let id = register_tl();
        append_tl(id, &[tl(1), tl(2), tl(3)]);
        append_tl(id, &[tl(4), tl(5), tl(6)]);
        match take(id) {
            Some(Draw::Tl(v)) => assert_eq!(v, (1..=6).map(tl).collect::<Vec<_>>()),
            _ => panic!("not a TL list"),
        }
    }

    #[test]
    fn tl_list_after_flush_gets_new_id() {
        end_picture();
        let a = register_tl();
        let n = flush_count();
        flushed();
        assert_eq!(flush_count(), n + 1);
        let b = register_tl();
        assert_ne!(a, b);
    }

    #[test]
    fn end_picture_forgets_tl_lists() {
        let id = register_tl();
        append_tl(id, &[tl(1), tl(2), tl(3)]);
        end_picture();
        assert!(take(id).is_none());
    }

    #[test]
    fn marker_ids_live_until_end_picture() {
        end_picture();
        let id = register(2, 0, 3, object(0, 0., OFF));
        assert!(take(id).is_some());
        assert!(matches!(take(id), Some(Draw::Mesh(..))));
        end_picture();
        assert!(take(id).is_none());
    }
}
