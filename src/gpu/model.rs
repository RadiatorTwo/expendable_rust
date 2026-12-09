//! The game's D3DM models (the data draw_model 0x444730 walks) turned into triangle groups.

use std::hash::{DefaultHasher, Hash, Hasher};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Corner {
    pub pos: [f32; 3],
    pub normal: [f32; 3],
    pub uv: [f32; 2],
}

/// Where a group's texture coordinates come from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Uv {
    /// The face's own UVs.
    Face,
    /// Made from the turned normal (x, z) when drawn; `Corner::uv` is 0.
    Chrome,
}

/// Faces that share a texture, flags and UV source, in file order.
#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    /// 0..=31, or 15 for the chrome pass.
    pub texture: u8,
    /// Only the bits the face or its opcode contributes (the original ORs the draw call's
    /// flag argument on top, per draw): 0x40a1 base (0x4081 for the first pass of opcode 4),
    /// 0x4000000 untextured, 0x148a1 for the chrome pass of opcode 4 (0x10000 additive,
    /// 0x800 Z writes off).
    pub flags: u32,
    pub uv: Uv,
    /// `len() % 3 == 0`.
    pub corners: Vec<Corner>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Model {
    pub groups: Vec<Group>,
}

const UNTEXTURED: u32 = 0x4000000;
const END: u32 = 0x4d444e45; // "ENDM"
const CHROME_TEXTURE: u8 = 15;

struct Reader<'a> {
    bytes: &'a [u8],
}

impl Reader<'_> {
    fn u8(&self, at: usize) -> Option<u8> {
        self.bytes.get(at).copied()
    }
    fn u32(&self, at: usize) -> Option<u32> {
        Some(u32::from_le_bytes(self.bytes.get(at..at.checked_add(4)?)?.try_into().ok()?))
    }
    fn f32(&self, at: usize) -> Option<f32> {
        self.u32(at).map(f32::from_bits)
    }
    fn vec3(&self, at: usize) -> Option<[f32; 3]> {
        Some([self.f32(at)?, self.f32(at + 4)?, self.f32(at + 8)?])
    }
}

/// Parses a D3DM model. `None` for a bad magic, an opcode other than 1 to 6, an index out of
/// range, truncated data or a missing "ENDM".
pub fn parse(bytes: &[u8]) -> Option<Model> {
    let r = Reader { bytes };
    if bytes.get(..4)? != b"D3DM" {
        return None;
    }
    let nv = r.u32(4)? as usize;
    let nn = r.u32(8)? as usize;
    let verts_at = 16usize;
    let normals_at = verts_at.checked_add(nv.checked_mul(12)?)?;
    let mut at = normals_at.checked_add(nn.checked_mul(12)?)?;
    if at > bytes.len() {
        return None;
    }
    let vertex = |i: u32| -> Option<[f32; 3]> {
        let i = i as usize;
        if i >= nv {
            return None;
        }
        r.vec3(verts_at + i * 12)
    };
    let normal = |i: u32| -> Option<[f32; 3]> {
        let i = i as usize;
        if i >= nn {
            return None;
        }
        r.vec3(normals_at + i * 12)
    };

    let mut groups: Vec<Group> = Vec::new();
    let mut push = |texture: u8, flags: u32, uv: Uv, tri: [Corner; 3]| {
        let g = match groups.iter().position(|g| g.texture == texture && g.flags == flags && g.uv == uv) {
            Some(i) => &mut groups[i],
            None => {
                groups.push(Group { texture, flags, uv, corners: Vec::new() });
                groups.last_mut().unwrap()
            }
        };
        g.corners.extend(tri);
    };

    loop {
        let op = r.u32(at)?;
        if op == END {
            return Some(Model { groups });
        }
        match op {
            1..=4 => {
                let flat = op == 2;
                let size = if flat { 0x30 } else { 0x38 };
                if at.checked_add(size)? > bytes.len() {
                    return None;
                }
                let v = [vertex(r.u32(at + 4)?)?, vertex(r.u32(at + 8)?)?, vertex(r.u32(at + 12)?)?];
                let (n, tex_at, uv_at) = if flat {
                    let n = normal(r.u32(at + 0x10)?)?;
                    ([n; 3], at + 0x14, at + 0x18)
                } else {
                    let n = [normal(r.u32(at + 0x10)?)?, normal(r.u32(at + 0x14)?)?, normal(r.u32(at + 0x18)?)?];
                    (n, at + 0x1c, at + 0x20)
                };
                let tex = r.u8(tex_at)?;
                let mut uvs = [[0.0f32; 2]; 3];
                for (k, uv) in uvs.iter_mut().enumerate() {
                    *uv = [r.f32(uv_at + k * 8)?, r.f32(uv_at + k * 8 + 4)?];
                }
                let tri = |uvs: [[f32; 2]; 3]| {
                    [0, 1, 2].map(|k| Corner { pos: v[k], normal: n[k], uv: uvs[k] })
                };
                if op == 3 {
                    push(CHROME_TEXTURE, 0x40a1, Uv::Chrome, tri([[0.0; 2]; 3]));
                } else {
                    let (texture, extra) = if tex == 0xff { (0, UNTEXTURED) } else { (tex & 0x1f, 0) };
                    let base = if op == 4 { 0x4081 } else { 0x40a1 };
                    push(texture, base | extra, Uv::Face, tri(uvs));
                    if op == 4 {
                        push(CHROME_TEXTURE, 0x148a1, Uv::Chrome, tri([[0.0; 2]; 3]));
                    }
                }
                at += size;
            }
            5 => at = at.checked_add(0x18)?,
            6 => at = at.checked_add(0x20)?,
            _ => return None,
        }
    }
}

/// A character's animation frame (a "D3DS": magic, vertex count, normal count, a word, then
/// its vertices and normals as a D3DM's) with the faces of its D3DM `model`, which draw_character
/// (0x448b90) finds after the frame's counts of vertices and normals, not the model's own.
/// `None` as `parse`, or for a frame that is not a "D3DS".
pub fn parse_frame(model: &[u8], frame: &[u8]) -> Option<Model> {
    let r = Reader { bytes: frame };
    if frame.get(..4)? != b"D3DS" {
        return None;
    }
    let data = 12usize.checked_mul((r.u32(4)? as usize).checked_add(r.u32(8)? as usize)?)?;
    let end = 16usize.checked_add(data)?;
    let mut d3dm = Vec::with_capacity(model.len().max(end));
    d3dm.extend_from_slice(b"D3DM");
    d3dm.extend_from_slice(frame.get(4..end)?);
    d3dm.extend_from_slice(model.get(end..)?);
    parse(&d3dm)
}

/// Key for a model cache: the pointer and a hash of the model's bytes (the game reuses
/// addresses for different models).
pub fn cache_key(ptr: u32, bytes: &[u8]) -> u64 {
    let mut h = DefaultHasher::new();
    bytes.hash(&mut h);
    (u64::from(ptr) << 32) ^ h.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(x: f32) -> u32 {
        x.to_bits()
    }

    /// 4 vertices, 2 normals, the given face words, "ENDM".
    fn synth(faces: &[&[u32]]) -> Vec<u8> {
        let mut w: Vec<u32> = vec![u32::from_le_bytes(*b"D3DM"), 4, 2, 0];
        for v in [[0., 0., 0.], [1., 0., 0.], [0., 1., 0.], [0., 0., 1.]] {
            w.extend(v.map(f));
        }
        for n in [[0., 0., 1.], [0., 1., 0.]] {
            w.extend(n.map(f));
        }
        for face in faces {
            w.extend(*face);
        }
        w.push(END);
        w.iter().flat_map(|x| x.to_le_bytes()).collect()
    }

    fn op1(v: [u32; 3], n: [u32; 3], tex: u32, uv: [f32; 6]) -> Vec<u32> {
        let mut w = vec![1, v[0], v[1], v[2], n[0], n[1], n[2], tex];
        w.extend(uv.map(f));
        w
    }

    fn op_with(op: u32, tex: u32) -> Vec<u32> {
        let mut w = op1([0, 1, 2], [0, 1, 1], tex, [0.; 6]);
        w[0] = op;
        w
    }

    #[test]
    fn parses_gouraud_face() {
        let m = parse(&synth(&[&op1([0, 1, 2], [0, 1, 1], 3, [0., 0., 1., 0., 0., 1.])])).unwrap();
        assert_eq!(m.groups.len(), 1);
        assert_eq!(m.groups[0].texture, 3);
        assert_eq!(m.groups[0].flags, 0x40a1);
        assert_eq!(m.groups[0].uv, Uv::Face);
        assert_eq!(m.groups[0].corners.len(), 3);
        assert_eq!(m.groups[0].corners[1].pos, [1., 0., 0.]);
        assert_eq!(m.groups[0].corners[2].uv, [0., 1.]);
        assert_eq!(m.groups[0].corners[0].normal, [0., 0., 1.]);
        assert_eq!(m.groups[0].corners[2].normal, [0., 1., 0.]);
    }

    #[test]
    fn flat_face_uses_one_normal_for_all_corners() {
        // op 2: v 0,1,2, normal 1, texture 5, UVs
        let mut face = vec![2, 0, 1, 2, 1, 5];
        face.extend([0., 0., 1., 0., 0., 1.].map(f));
        let m = parse(&synth(&[&face])).unwrap();
        let g = &m.groups[0];
        assert_eq!(g.texture, 5);
        assert!(g.corners.iter().all(|c| c.normal == [0., 1., 0.]));
        assert_eq!(g.corners[1].uv, [1., 0.]);
    }

    #[test]
    fn untextured_face_gets_flag() {
        let m = parse(&synth(&[&op_with(1, 0xff)])).unwrap();
        assert_ne!(m.groups[0].flags & 0x4000000, 0);
    }

    #[test]
    fn op3_is_chrome() {
        let m = parse(&synth(&[&op_with(3, 7)])).unwrap();
        assert_eq!(m.groups.len(), 1);
        assert_eq!((m.groups[0].texture, m.groups[0].flags, m.groups[0].uv), (15, 0x40a1, Uv::Chrome));
    }

    #[test]
    fn op4_adds_chrome_group() {
        let m = parse(&synth(&[&op_with(4, 3)])).unwrap();
        assert_eq!(m.groups.len(), 2);
        assert_eq!((m.groups[0].texture, m.groups[0].flags, m.groups[0].uv), (3, 0x4081, Uv::Face));
        assert_eq!((m.groups[1].texture, m.groups[1].flags, m.groups[1].uv), (15, 0x148a1, Uv::Chrome));
        assert_eq!(m.groups[1].corners.len(), 3);
        assert_eq!(m.groups[1].corners[1].pos, [1., 0., 0.]);
    }

    #[test]
    fn same_state_faces_share_a_group() {
        let a = op_with(1, 3);
        let m = parse(&synth(&[&a, &a])).unwrap();
        assert_eq!(m.groups.len(), 1);
        assert_eq!(m.groups[0].corners.len(), 6);
    }

    #[test]
    fn skips_op5_op6() {
        let a = op_with(1, 3);
        let mut s5 = vec![5];
        s5.extend([0; 5]); // 0x18 bytes in all
        let mut s6 = vec![6];
        s6.extend([0; 7]); // 0x20 bytes
        let m = parse(&synth(&[&a, &s5, &s6, &a])).unwrap();
        assert_eq!(m.groups[0].corners.len(), 6);
    }

    #[test]
    fn rejects_bad_index_and_unknown_op_and_missing_end() {
        assert!(parse(&synth(&[&op1([0, 1, 4], [0, 1, 1], 3, [0.; 6])])).is_none(), "vertex index");
        assert!(parse(&synth(&[&op1([0, 1, 2], [0, 1, 2], 3, [0.; 6])])).is_none(), "normal index");
        assert!(parse(&synth(&[&[0u32]])).is_none(), "op 0");
        assert!(parse(&synth(&[&[7u32]])).is_none(), "op 7");
        let mut b = synth(&[&op_with(1, 3)]);
        b.truncate(b.len() - 4);
        assert!(parse(&b).is_none(), "no ENDM");
        let mut b = synth(&[]);
        b[0] = b'X';
        assert!(parse(&b).is_none(), "magic");
        assert!(parse(&[]).is_none());
    }

    #[test]
    fn frame_takes_its_vertices_and_the_models_faces() {
        let model = synth(&[&op1([0, 1, 2], [0, 1, 1], 3, [0., 0., 1., 0., 0., 1.])]);
        // the frame: the model's counts, its vertices moved by 10 in x, its normals flipped
        let mut frame = model[..16 + 12 * 6].to_vec();
        frame[..4].copy_from_slice(b"D3DS");
        for k in 0..18 {
            let at = 16 + 4 * k;
            let x = f32::from_le_bytes(frame[at..at + 4].try_into().unwrap());
            let x = if k >= 12 { -x } else if k % 3 == 0 { x + 10. } else { x };
            frame[at..at + 4].copy_from_slice(&x.to_le_bytes());
        }
        let m = parse_frame(&model, &frame).unwrap();
        let base = parse(&model).unwrap();
        assert_eq!(m.groups.len(), base.groups.len());
        let (g, b) = (&m.groups[0], &base.groups[0]);
        assert_eq!((g.texture, g.flags, g.corners.len()), (b.texture, b.flags, b.corners.len()));
        assert_eq!(g.corners[1].pos, [11., 0., 0.]);
        assert_eq!(g.corners[0].normal, [0., 0., -1.]);
        assert_eq!(g.corners[1].normal, [0., -1., 0.]);
        assert_eq!(g.corners[2].uv, [0., 1.]);
        // not a "D3DS", or cut short
        assert!(parse_frame(&model, &model).is_none());
        assert!(parse_frame(&model, &frame[..40]).is_none());
    }

    #[test]
    fn cache_key_changes_with_bytes() {
        let a = synth(&[&op_with(1, 3)]);
        let mut b = a.clone();
        b[20] ^= 1;
        assert_ne!(cache_key(0x1000, &a), cache_key(0x1000, &b));
        assert_eq!(cache_key(0x1000, &a), cache_key(0x1000, &a));
        assert_ne!(cache_key(0x1000, &a), cache_key(0x2000, &a));
    }
}
