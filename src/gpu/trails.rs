//! The missiles' smoke trails (trail_segment 0x44c600) built in Rust.

use recomp::ver::Us;
use win32::platform::mem;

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
    let r = x.round_ties_even();
    if r >= -2147483648.0 && r < 2147483648.0 { r as i32 } else { i32::MIN }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_turns_nothing_at_zero_angles() {
        let v = View { cam: [1.0, 2.0, 3.0], angles: [0; 3], centre: [320.0, 240.0] };
        // the tables at angle 0: sine 0, cosine 1; the 1/z table a constant 2.0
        let (out, _) = project_with([11.0, 22.0, 103.0], &v, |_| 0.0, |_| 1.0, |_| 2.0);
        assert_eq!(out, [320.0 + 10.0 * 2.0, 240.0 + 20.0 * 2.0, 100.0]);
    }
}
