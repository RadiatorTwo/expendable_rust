//! Cheat `scan` (Shift+F6): where the things that move lie in the game's data. The data is
//! copied at `FRAMES` logic frames in a row; a float that moves steadily (every step the
//! same direction, steps of a similar size, no jump) is a place or a size of something that
//! moves. Moving floats close together make a group; a group with steps between its floats
//! that repeat is a table (the step: its entry size). The list goes to stderr ("scan:").
//! What a table holds: its drawer (`rtools dis`), then the slow motion (cheat `slow`).

use std::collections::HashMap;
use std::sync::Mutex;
use recomp::ver::Us;
use win32::platform::mem;

/// The game's data (as `frames::STATICS`) and the heap above it (to its top at the start).
const RANGE: (Us, Us) = (Us(0x48d000), Us(0x216e000));
const HEAP_LO: Us = Us(0x216f000);
const FRAMES: usize = 4;
/// Moving floats further apart than this: another group.
const GAP: u32 = 0x400;
/// The most a place moves in a logic step (a jump is not a move).
const MOST: f32 = 500.0;

/// The copies so far (`None`: no scan asked).
static COPIES: Mutex<Option<(u32, Vec<Vec<u8>>)>> = Mutex::new(None);

/// What is already interpolated: named in the list.
const KNOWN: [(u32, u32, &str); 4] = [
    // drawing's own data, made anew each picture: not listed
    (0x55c000, 0x44000, "vertices"),
    (0x1d46940, 0x296c0, "terrain"),
    (0x1b8ce40, 1024 * 0xb0, "bodies"),
    (0x1c70aa0, 16 * 0x20e, "players"),
];

pub fn start(_c: &mut recomp::rt::Cpu) {
    *COPIES.lock().unwrap() = Some((win32::platform::heap_top(), Vec::new()));
}

/// At each logic frame (`frames::frame`): a copy while a scan runs, the list after the last.
pub fn frame() {
    let mut copies = COPIES.lock().unwrap();
    let Some((top, v)) = copies.as_mut() else { return };
    let m = mem();
    let (lo, hi, heap) = (RANGE.0.at(), RANGE.1.at(), HEAP_LO.at());
    let mut c = m.slice(lo, (hi - lo) as usize).to_vec();
    c.resize((heap - lo) as usize, 0);
    c.extend_from_slice(m.slice(heap, (*top - heap) as usize));
    v.push(c);
    if v.len() == FRAMES {
        let (_, v) = copies.take().unwrap();
        report(&moving(&v));
    }
}

fn float(c: &[u8], at: usize) -> f32 {
    f32::from_le_bytes(c[at..at + 4].try_into().unwrap())
}

/// A plausible place: finite, not huge, not a tiny denormal-like value (an integer read as
/// a float).
fn plausible(x: f32) -> bool {
    x == 0.0 || (x.is_finite() && x.abs() < 1e6 && x.abs() > 1e-3)
}

/// The addresses of the floats that move steadily through the copies.
fn moving(v: &[Vec<u8>]) -> Vec<u32> {
    let mut out = Vec::new();
    for at in (0..v[0].len()).step_by(4) {
        let x: Vec<f32> = v.iter().map(|c| float(c, at)).collect();
        if !x.iter().all(|&x| plausible(x)) {
            continue;
        }
        let d: Vec<f32> = x.windows(2).map(|w| w[1] - w[0]).collect();
        let same_way = d.iter().all(|&d| d > 0.0) || d.iter().all(|&d| d < 0.0);
        if !same_way {
            continue;
        }
        let (small, big) = d.iter().fold((f32::MAX, 0f32), |(s, b), &d| (s.min(d.abs()), b.max(d.abs())));
        if big > MOST || small < 1e-4 || big > small * 4.0 {
            continue;
        }
        out.push(RANGE.0.at() + at as u32);
    }
    out
}

fn report(hits: &[u32]) {
    eprintln!("scan: {} moving floats", hits.len());
    let mut groups: Vec<Vec<u32>> = Vec::new();
    for &a in hits {
        match groups.last_mut() {
            Some(g) if a - g.last().unwrap() <= GAP => g.push(a),
            _ => groups.push(vec![a]),
        }
    }
    groups.sort_by_key(|g| std::cmp::Reverse(g.len()));
    for g in groups.iter().take(40) {
        let (first, last) = (g[0], *g.last().unwrap());
        let known = KNOWN
            .iter()
            .find(|k| first < Us(k.0).at() + k.1 && last >= Us(k.0).at())
            .map_or("", |k| k.2);
        if matches!(known, "vertices" | "terrain") {
            continue;
        }
        // the steps between moving floats (up to 0x1000 apart): an entry size repeats
        let mut steps: HashMap<u32, u32> = HashMap::new();
        for (i, &a) in g.iter().enumerate() {
            for &b in &g[i + 1..] {
                if b - a > 0x1000 {
                    break;
                }
                if b - a >= 0x10 {
                    *steps.entry(b - a).or_default() += 1;
                }
            }
        }
        let mut steps: Vec<_> = steps.into_iter().collect();
        steps.sort_by_key(|&(d, n)| (std::cmp::Reverse(n), d));
        let steps: Vec<String> = steps.iter().take(5).map(|(d, n)| format!("{d:#x}x{n}")).collect();
        let head: Vec<String> = g.iter().take(8).map(|a| format!("{a:x}")).collect();
        eprintln!(
            "scan: {first:#x}..{last:#x} {} floats {known} steps [{}] first [{}]",
            g.len(),
            steps.join(" "),
            head.join(" ")
        );
    }
}
