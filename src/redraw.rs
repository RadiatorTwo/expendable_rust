//! A test (`--check-redraw`): may the pictures in between leave drawing's own data
//! (`frames::DRAWING_OWN`: the vertex buffers and the ground grid) as they drew it, instead
//! of putting it back (`frames::STATICS`)? Only if nothing reads what was there before the next frame draws it
//! anew. Two checks, both reported on stderr:
//!
//! - Outside drawing (the frame's own `draw_view`, a picture in between) the pages are
//!   inaccessible (`guard`): any access is logged with its guest instruction ("guard:"; add
//!   `--sample`). Only the first after each drawing: it opens them again.
//! - The frame's own `draw_view` runs twice from the same state: once as it is, once with the
//!   regions filled with 0xff first. Every byte of the game's data that differs between the
//!   two depends on the regions' old content ("redraw:"). Inside the regions, such bytes are
//!   ones the drawing did not write anew.

use recomp::rt::{Cpu, ESP};
use recomp::ver::Us;
use std::collections::BTreeMap;
use std::sync::{Mutex, OnceLock};
use win32::platform::{guard, mem, tween};

/// The game's data, as `frames::STATICS`.
const RANGE: (Us, Us) = (Us(0x48d000), Us(0x216e000));
/// Frames between reports.
const EVERY: u32 = 300;

pub fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| recomp::config::arg_on("CHECK_REDRAW"))
}

fn regions() -> Vec<(u32, u32)> {
    crate::frames::DRAWING_OWN.iter().map(|(a, b)| (a.at(), b.at())).collect()
}

/// Drawing starts: the regions open.
pub fn open() {
    if on() {
        guard(&regions(), false);
    }
}

/// Drawing is done: the regions closed until it starts again.
pub fn close() {
    if on() {
        guard(&regions(), true);
    }
}

/// Differing ranges (start -> (end, frames seen)) and frames checked since the last report.
static SEEN: Mutex<(BTreeMap<u32, (u32, u32)>, u32)> = Mutex::new((BTreeMap::new(), 0));

/// The frame's own `draw_view` (in a level, not a picture in between): `run` twice, compared.
pub fn draw_view(c: &mut Cpu, mut run: impl FnMut(&mut Cpu)) {
    if !on() {
        return run(c);
    }
    open();
    let m = mem();
    let (lo, hi) = (RANGE.0.at(), RANGE.1.at());
    let len = (hi - lo) as usize;
    let regs = tween::save(c);
    let stack = m.slice(c.r[ESP], 64).to_vec();
    let before = m.slice(lo, len).to_vec();
    run(c);
    let first = m.slice(lo, len).to_vec();
    let regs_first = tween::save(c);
    // again from the same state, the regions filled
    m.slice(lo, len).copy_from_slice(&before);
    for (a, b) in regions() {
        m.slice(a, (b - a) as usize).fill(0xff);
    }
    tween::restore(c, &regs);
    m.slice(c.r[ESP], 64).copy_from_slice(&stack);
    run(c);
    let second = m.slice(lo, len);
    let mut s = SEEN.lock().unwrap();
    // differing bytes less than 16 apart make one range
    let mut k = 0;
    while k < len {
        if first[k] == second[k] {
            k += 1;
            continue;
        }
        let start = k;
        let mut end = k + 1;
        while k < len && k < end + 16 {
            if first[k] != second[k] {
                end = k + 1;
            }
            k += 1;
        }
        let e = s.0.entry(lo + start as u32).or_insert((lo + end as u32, 0));
        e.0 = e.0.max(lo + end as u32);
        e.1 += 1;
    }
    // the game goes on from the first run
    second.copy_from_slice(&first);
    tween::restore(c, &regs_first);
    s.1 += 1;
    if s.1 == EVERY {
        let regions = regions();
        let inside = |a: u32| regions.iter().any(|&(lo, hi)| (lo..hi).contains(&a));
        let (mut kept, mut outside) = (0, Vec::new());
        for (&a, &(b, n)) in &s.0 {
            if inside(a) {
                kept += 1;
            } else {
                outside.push(format!("{a:#x}..{b:#x} ({n}x)"));
            }
        }
        eprintln!(
            "redraw: {EVERY} frames, {} ranges differ; {kept} inside the regions (not drawn anew); outside: {}",
            s.0.len(),
            if outside.is_empty() { "none".into() } else { outside.join(" ") }
        );
        *s = (BTreeMap::new(), 0);
    }
    drop(s);
    close();
}
