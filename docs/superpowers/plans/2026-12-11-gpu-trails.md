# Smoke trails behind a marker — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** trail_segment (0x44c600) done in native Rust, its two bands appended to TL lists behind markers in the game's bins, the same records as the game's.

**Architecture:** A hook in a new `src/gpu/trails.rs` (the pattern of `src/gpu/ground.rs`): `project` ported exactly, the two bands built, add_poly's (0x459a20) output for flags 0x14880 built in Rust, appended to a per-bin TL list whose marker `hook::insert` puts into the bin. `--check-trails` runs the original and compares bit for bit, order included.

**Tech Stack:** Rust, recomp runtime (`Cpu`, `call_original`, `mem()`), `win32::platform::mesh`.

**Spec:** `docs/superpowers/specs/2026-12-11-gpu-trails-design.md` (its section "How the original works" has the formulas and addresses).

## Global Constraints

- Game addresses only as `Us(0x...)` constants through `.at()`; nothing derived from the EXE in git.
- Off with the setting "GPU models" (`hook::on()`), another version (`hook::formats_hold()`), the other renderer (`hook::ALT_RENDERER`), all-additive (`hook::ALL_ADDITIVE`), x87 control word not 53 bits to nearest (`c.fcw & 0xf00 != 0x200`): then `call_original`, nothing written before.
- Any corner z <= 0 as an i32 (add_quad's near split path): the whole segment falls back to the original.
- Order in the bin as the original's: a list is appended to only while its marker is still the bin's last record.
- Arithmetic in f64 in the x87's order, rounded to f32 wherever the original stores a dword (`fst dword`), so results are bit-exact.
- No cargo fmt. No AI attribution in commits. Commit messages in the repo's style (plain English sentence).

## Review Focus

- A flush between two bands of one segment (bin full): the second band needs a new list; `--check-trails` counts it as "flushed between", not a mismatch. Test: Task 3 step "forced flush".
- A segment where band 1 is culled and band 2 not (or the reverse): each band decided alone. Test: Task 2 `cull_each_band_alone`.
- A fallen-back segment between two Rust ones in the same bin: the next Rust band starts a new marker. Test: Task 3 `new_list_when_bin_moved`.
- The savestate loaded mid-picture or a new picture: lists keyed by (flush, picture) as the ground's, never reused across. Covered by reusing the ground's keying; Task 3 test `new_list_when_bin_moved` also checks a changed picture count.
- Widescreen on (x offset of the view, `wide.rs` edges): add_poly's x offset and edges read at run time, as `ground::read` does. Verified in Task 3's picture comparison with Widescreen=1.

---

### Task 1: `project` in Rust

**Files:**
- Create: `src/gpu/trails.rs`
- Modify: `src/gpu/mod.rs` (add `pub mod trails;`)

**Interfaces:**
- Produces: `pub(super) struct View { cam: [f32; 3], angles: [u16; 3], centre: [f32; 2] }` read by `fn view() -> View` from 0x20abc60 (3 floats), 0x212bc80/82/84 (words), 0x20abc6c / 0x20abc58 (centre x, y);
  `fn project_with(p: [f32; 3], v: &View, sin: impl Fn(u16) -> f32, cos: impl Fn(u16) -> f32, recip: impl Fn(u32) -> f32) -> ([f32; 3], [f32; 2])` returns (out x, y, z; the two scratch floats the original leaves at 0x1f6bc1c and 0x1f6bc24);
  `fn project(p: [f32; 3]) -> [f32; 3]` reads the tables 0x1f6bc40 (`sin`, by angle*4), 0x212bca0 (`cos`), 0x1fabc60 (`recip`, by index*4) from guest memory and writes the two scratch floats as the original does.

Which of 0x1f6bc40 / 0x212bca0 is sine: name them after reading 0x401f20 (104 instructions); the closures are only names.

- [ ] **Step 1: Write the failing test** in `trails.rs`:

```rust
#[test]
fn project_turns_nothing_at_zero_angles() {
    let v = View { cam: [1.0, 2.0, 3.0], angles: [0; 3], centre: [320.0, 240.0] };
    // tables as the game's at angle 0: one of them 0, the other 1; recip constant 2.0
    let (out, _) = project_with([11.0, 22.0, 103.0], &v, |_| 0.0, |_| 1.0, |_| 2.0);
    assert_eq!(out, [320.0 + 10.0 * 2.0, 240.0 + 20.0 * 2.0, 100.0]);
}
```
(Adjust the expected x/y signs and which closure is 0 to what 0x401f20 does at angle 0; the z out is the turned z, 100.0.)

- [ ] **Step 2: Run** `cargo test --release project_turns` — Expected: FAIL (not defined).
- [ ] **Step 3: Implement** `View`, `view`, `project_with`, `project` as the Interfaces say: the index of `recip` is `float_to_int(z) + 0xffff` clamped to 0xd11f..=0x12edf (float_to_int: round to nearest even, `round_ties_even`); every `fst/fstp dword` of the original rounded to f32 at the same place.
- [ ] **Step 4: Run** `cargo test --release project_turns` — Expected: PASS.
- [ ] **Step 5: Temporary in-game check:** hook 0x401f20 in `src/hooks.rs` with a function that computes `project`, runs the original, and `eprintln!`s the first 5 differences of the 3 out floats (bits) and a count every 2 s. Run at the savestate (CLAUDE.md "Speed" input line, 45 s, `--background`). Expected: 0 differences over > 1 million calls. Then `git checkout src/hooks.rs`.
- [ ] **Step 6: Commit** `src/gpu/trails.rs src/gpu/mod.rs` — "Trails: the game's project (0x401f20) in Rust, bit-exact."

### Task 2: the bands and add_poly for 0x14880, `--check-trails`

**Files:**
- Modify: `src/gpu/trails.rs`, `src/hooks.rs` (hook 0x44c600 → `crate::gpu::trails::trail_segment`), `data/symbols.txt` (0x44c600 arguments as in the spec; 0x458570 add_quad: all z > 0 → add_poly, else the near split path, table 0x4b2b28, far value 0x4b1d58; the band record layout)

**Interfaces:**
- Consumes: `project`, `view` (Task 1); `hook::{on, formats_hold, bin_of, ALT_RENDERER, ALL_ADDITIVE, RECORDS, RECORD_COUNT, BIN_COUNTS}`; `ground::Edges` and the edge / view constants of `ground.rs` (make them `pub(super)` if shared).
- Produces: `struct Args { a: [f32; 3], b: [f32; 3], colour_a: u32, colour_b: u32, half_width: i32, kind: u32, v_a: f32, v_b: f32 }` read by `fn args(c: &Cpu) -> Args`;
  `enum Band { Culled, Near, Tris([Tl; 6]) }` (as `ground::Quad`);
  `fn bands(args: &Args, entry: &TypeEntry, k: &Consts, pa: [f32; 3], pb: [f32; 3], scale: f32, e: &Edges, view_x: Option<f32>) -> [Band; 2]` — pure: the two band records of the spec ("Band 1", "Band 2", u, v, colours, +0x74, page) through add_poly's 0x14880 path; `TypeEntry { t: [f32; 4], page: u8 }` from 0x4b91e0 + 0x1c * kind; `Consts` the floats 0x216d964 (K1), double 0x216d95c (K2), 0x216d958 / 0x216d954 / 0x216d950 / 0x216d94c (z scales); `scale` = `PROJ_SCALE` table [int z_b] (both bands; read once, int z_b of band 1 equals band 2's);
  `pub fn trail_segment(c: &mut Cpu)` — the hook. In this task it always runs the original; with `--check-trails` (`recomp::config::arg_on("CHECK_TRAILS")`) it first computes `bands`, then runs the original and compares.

add_poly 0x459a20 is to be read for flags 0x14880 (446 instructions; `ground::build` is its 0x40a1 path, the model for the code). Leaving trail_segment: ST(0) and registers as the original leaves them (read both callers, 0x44cb10 and 0x44c260); the check mode is the place to find out (it runs the original, so the leave is the original's).

- [ ] **Step 1: Write the failing tests** in `trails.rs` with a hand-made `Args` / `TypeEntry` / `Consts` (K1 = 1, K2 = 1, z scales 1) and pa / pb given directly:
  - `band_one_widens_y`: pa = [100, 100, 50], pb = [200, 100, 60], scale 0.5, half width 10 → band 1's corners (sx, sy) are (100, 95), (100, 105), (200, 105), (200, 95).
  - `band_two_widens_x`: same input → band 2's corners (95, 100), (105, 100), (205, 100), (195, 100).
  - `uv_from_type_entry`: t = [0.25, 0.5, 0.125, 0.25], v_a = 0.2, v_b = 0.3 → u (0.25, 0.375, 0.375, 0.25), v (0.5 + 0.25 * 0.8, same, 0.5 + 0.25 * 0.7, same), each as add_poly then puts them into the TL vertex.
  - `cull_each_band_alone`: a segment whose band 1 lies beyond the left edge and band 2 crosses into the screen → `[Band::Culled, Band::Tris(_)]`.
  - `near_when_z_not_positive`: pa z = 0 → both `Band::Near`.
  (Exact TL words beyond sx, sy and uv: as add_poly makes them, fixed in the tests once read.)
- [ ] **Step 2: Run** `cargo test --release trails` — Expected: FAIL.
- [ ] **Step 3: Implement** `args`, `TypeEntry`, `Consts`, `bands`, and `trail_segment` (check mode only) in `trails.rs`; hook it in `hooks.rs`. The check (as `ground::check`): record count and bin count before, `call_original`, then the original's two records (0x8c bytes each from `RECORDS`) compared with ours word for word (4 TL corners, +0x80 flags, +0x84 count, +0x86 page) and the bin each landed in; counts matches / mismatches / culled agree / flushed between, a line every 2 s, the first 5 mismatches printed.
- [ ] **Step 4: Run** `cargo test --release trails` — Expected: PASS.
- [ ] **Step 5: Run the check** at the savestate (cheats build, the CLAUDE.md speed input line, `--check-trails --background`, 45 s). Expected: "check trails: matches N, mismatches 0" with N > 100000 by the end; then once more with Widescreen=1 (F10 setting in `target/release/game_files/Expendable/registry.txt`, put back afterwards).
- [ ] **Step 6: Commit** `src/gpu/trails.rs src/hooks.rs data/symbols.txt` (and `ground.rs` if shared) — "Trails: both bands and add_poly's 0x14880 records in Rust, checked against the game's."

### Task 3: draw them: marker lists, counts

**Files:**
- Modify: `src/gpu/trails.rs`, `src/gpu/hook.rs` (`report()` prints `trails::sample_line()` beside the ground's)

**Interfaces:**
- Consumes: Task 2's `bands`, `args`; `hook::insert`, `hook::bin_of`, `mesh::{register_tl, append_tl, flush_count, picture_count}`.
- Produces: `fn append(c: &mut Cpu, t: &[Tl; 6], page: u8)`; `pub(super) fn sample_line() -> String` ("gpu trails: drawn D, culled C, fallback: <why k, ...>").

Lists: `thread_local! LISTS: RefCell<HashMap<u32, (u32, u32, u32, u16)>>` or an array of `hook::BINS` entries — bin → (flush, picture, list id, the bin's count right after our marker). A band is appended to the bin's list only when (flush, picture) are current and the bin's count (`BIN_COUNTS` word) is still that value; otherwise `register_tl` + `hook::insert` and the new count stored. Flags for `bin_of` / `insert`: 0x14880, page from the type entry.

`trail_segment` without check: fallback reasons (off, version, renderer, stipple, x87, near) → `call_original`; else for each band: `Culled` counted, `Tris` appended; then leave as Task 2 found the original leaves.

- [ ] **Step 1: Write the failing test** `new_list_when_bin_moved` — the decision as a pure function `fn reuse(entry: Option<(u32, u32, u32, u16)>, now: (u32, u32), bin_count: u16) -> Option<u32>`: same (flush, picture) and count → `Some(id)`; count changed → `None`; picture changed → `None`; flush changed → `None`.
- [ ] **Step 2: Run** `cargo test --release new_list_when` — Expected: FAIL.
- [ ] **Step 3: Implement** `reuse`, `append`, the drawing path of `trail_segment`, the counts and `sample_line`; wire `sample_line` in `hook::report()`.
- [ ] **Step 4: Run** `cargo test --release` — Expected: all PASS.
- [ ] **Step 5: Forced flush:** temporarily flush the bins (`hook`'s `flush`, made callable) before every 50th band's `append`; run `--check-trails` is not meaningful here, so run the savestate with `--shot 'shots/s{t}.png'` 45 s and look at the contact sheet (`python scripts/sheet.py shots sheet.png`): trails whole, no warning "marker ... has no registered draw" in the log. Remove the forced flush.
- [ ] **Step 6: Pictures on and off:** savestate with `--shot` at the explosion (shots between 30 and 40 s), once as built and once with `--gpu-models off`; sheets side by side: the trails the same. Same with Widescreen=1 (put the setting back).
- [ ] **Step 7: Commit** `src/gpu/trails.rs src/gpu/hook.rs` — "Trails drawn from Rust behind markers in the game's bins, in its order."

### Task 4: measure and write down

**Files:**
- Modify: `PLAN.md`, `DONE.md`, `CLAUDE.md` (the `src/gpu` line: trails too; `--check-trails`)

- [ ] **Step 1: Measure** with the temporary timers of PLAN.md point 12.1 (draw_view, trail_segment) at the savestate, three runs each with the trails on and with `--gpu-models off` taken in turn, no `--shot`; plus `--sample` for the fps lines. Expected (the spec's success): trail time under 50 ms per 2 s in the explosion window (was 397), the window's fps not lower, calm windows unchanged. `git checkout src/hooks.rs` after.
- [ ] **Step 2: Write** the numbers into DONE.md (a new point 12 part), PLAN.md point 12.1 left with the sprites next (and approach "a" only if trails still cost over a tenth of draw_view), CLAUDE.md's `src/gpu` line.
- [ ] **Step 3: Commit** `PLAN.md DONE.md CLAUDE.md` — "Trails on the CPU's fast path measured: ..." with the numbers.
