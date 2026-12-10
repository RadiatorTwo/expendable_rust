# GPU Ground Step 1 (plain ground quads) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** The plain ground quad (handler 0x410070, ~95 % of the ground's quads at the savestate)
no longer goes through add_quad, add_poly and bin_tri: Rust builds its two triangles as
Direct3D TL vertices and the GPU draws them, one marker a bin.

**Architecture:** A hook replaces 0x410070. It reads the four corner records the game's
ground_quads 0x416680 left in 0x1d46950..0x1d4695c and the tile byte 0x1dbeed0, builds six TL
vertices (two triangles) in Rust, and appends them to a per-bin list registered with
`mesh.rs`. The first quad of a bin since the last flush puts one marker triangle into the
game's bin (as the models do, `hook::insert`); `d3d.rs` draws the bin's list where the marker
is. Cells Rust does not handle (a corner at or behind the near plane, anything Task 0 finds
that the quad path does differently) call the game's own 0x410070. The loop 0x416680, the
other handlers, water (Part B) and Part C stay the game's: step 2 replaces draw_ground whole.
Deliberately smaller than the spec's step 1 (which hooked 0x416680): the counts showed the
plain quad is nearly all of it, and step 2 rewrites the loop anyway.

**Tech Stack:** Rust, the recomp runtime (`recomp::rt`: `Cpu`, `mem()`, `call_original`,
`guest_call`), win32 crate (`crates/win32/src/platform/mesh.rs`, `d3d.rs`).

**Spec:** `docs/superpowers/specs/2026-12-10-gpu-ground-design.md` (and the models' spec
`2026-12-09-gpu-models-design.md` for the marker scheme).

## Global Constraints

- Nothing derived from the EXE is committed; tests use synthetic values only.
- Every game address is a CD address `Us(0x...)` taken through `.at()`. Only the CD version
  uses the hook (`hook::formats_hold` / the version gate as for the models); others call the
  original.
- No environment variables. The switch is the existing setting "GPU models" (`--gpu-models
  off`); it covers the ground too. A check switch is a command-line argument (`arg_on`).
- Anything not handled falls back to `recomp::rt::call_original`: the game never draws less.
- Never run `cargo fmt`. No AI attribution in commits. Commit messages: one plain English
  sentence, no `feat:` prefix.
- Measure at the user's savestate (cheats build, `--input "3000:Escape 7500:Enter 9000:Enter
  10500:Enter 12000:Enter 13500:Enter 25000:load" --sample`, no `--shot`), mean and lowest
  2 s window, on and off taken in turn in one session (PLAN.md point 8's final check).
- The release exe reads `target/release/game_files`; put changed settings back.

## Review Focus

1. **Early flushes.** A bin can be flushed mid-picture (full bin, full record store, the
   second pass 0x463bb0). Quads after a flush must get a new marker, never be appended to a
   list already drawn. Test: Task 1 unit test `tl_list_after_flush_gets_new_id`; Task 2's
   `--check-ground` run over the savestate reports no lost quads.
2. **Pictures in between.** `frames.rs` calls draw_ground again for interpolated pictures;
   the hook must read the records at call time and keep no state across pictures except the
   per-flush marker table. Test: slow motion (Shift+F5) at the savestate, ground steady.
3. **Widescreen culling.** add_poly drops a quad whose corners are all beyond one screen edge,
   with edges `wide.rs` widens while a view is drawn. Rust reads the same edge floats at call
   time. Test: widescreen picture, GPU on against off, no ground missing at the sides (Task 3).
4. **Order inside a bin.** The bin's ground quads are drawn together at the first one's place,
   not interleaved with other triangles of the same bin. Harmless only if that bin's state is
   opaque with depth write (flags 0x40a1): Task 0 confirms, else the bin falls back.
5. **Near plane.** A quad with a corner at sz ≤ 0 or beyond add_quad's 0.53 test goes the
   game's way (add_quad splits it through 0x4b2b28). Test: Task 2 unit test
   `near_corner_falls_back`; the dropship scene has no stretched ground.

---

### Task 0: The quad's way into the bins, written down

No product code. Answers what Task 2's builder must reproduce exactly.

**Files:**
- Modify: `data/symbols.txt` (lines for 0x410070, 0x458570, 0x459a20, 0x458db0; new lines for
  what is found).

- [ ] **Step 1:** With `rtools dis game_files/Expendable/go.exe <addr>` read 0x410070, add_quad
  0x458570 (the all-z > 0 path), add_poly 0x459a20 and bin_tri 0x458db0 for a 4-corner
  template of flags 0x40a1. Write down, per output TL vertex (8 dwords: sx, sy, sz, rhw,
  diffuse, specular, tu, tv): where each word comes from and any arithmetic (rhw's formula,
  any clamp of sz, any change to diffuse/specular), the triangle split and corner order, the
  cull test (which edge floats, strict or not), the record's flags word +0x80 and texture
  word +0x86, and the bin index 0x40a1 lands in (compare with `hook::bin_of`).
- [ ] **Step 2:** Write down the uv per corner of 0x410070: for corners 0..3 (records (c, r+1),
  (c+1, r+1), (c+1, r), (c, r)) the (u, v) with flips 0, and how flip bits 0, 1, 2 of +0x63
  change them (exact constants: the 1/512 inset, the 0.248 span).
- [ ] **Step 3:** Confirm nothing reads the template 0x1c2df60 after 0x410070 returns except
  through add_quad (grep its readers), and that the bin of 0x40a1 is drawn opaque with depth
  write (the flush's states for that bin). If not opaque, write so: Task 2 then falls back for it.
- [ ] **Step 4:** Commit: `git add data/symbols.txt && git commit -m "GPU ground: the plain ground quad's way into the bins in symbols."`

### Task 1: TL draws behind a marker

**Files:**
- Modify: `crates/win32/src/platform/mesh.rs` (registry), `crates/win32/src/platform/d3d.rs`
  (marker arm ~1315, `draw_vertices`).

**Interfaces:**
- Produces (mesh.rs):
  - `pub type Tl = [u32; 8];` one D3DTLVERTEX as words.
  - `pub enum Draw { Mesh(u32, u32, u32, Object), Tl(Vec<Tl>) }`; `DRAWS` holds `Draw`.
  - `pub fn register(mesh, first, count, o) -> u32` unchanged for callers.
  - `pub fn register_tl() -> u32` an empty TL list, its id.
  - `pub fn append_tl(id: u32, v: &[Tl])` adds triangles' vertices to list `id`.
  - `pub fn take(id: u32) -> Option<Draw>` (clone; the models' arm matches `Draw::Mesh`).
  - `pub fn flushed()` / `pub fn flush_count() -> u32`: a counter bumped at each bin flush, so
    a hook knows its markers were drawn.
- Consumes: nothing new.

- [ ] **Step 1: Failing tests** in mesh.rs `tests`:
  `tl_list_grows_until_drawn` (register_tl, append_tl twice 3 vertices each, `take` gives
  `Draw::Tl` of 6 in order), `tl_list_after_flush_gets_new_id` (ids differ after
  `flushed()`; `flush_count` went up by 1), `end_picture_forgets_tl_lists`.
- [ ] **Step 2:** `cargo test -p win32 mesh` fails (names undefined).
- [ ] **Step 3:** Implement as the interfaces say. In d3d.rs the marker arm draws `Draw::Tl`
  by turning each word set into `Vertex` (pos = sx, sy, sz, rhw; uv[0] = tu, tv; uv[1] the
  same; diffuse, specular) and calling `draw_vertices(mode, per, flat, &mut run)`.
  Call `mesh::flushed()` where the bins' flush is seen: a hook on 0x45a020 in
  `src/gpu/hook.rs` that calls `mesh::flushed()` then `call_original` (register it in
  `src/hooks.rs` beside 0x448b90).
- [ ] **Step 4:** `cargo test -p win32 mesh` and `cargo test` pass; `cargo build --release`
  clean of warnings.
- [ ] **Step 5:** Commit: "Mesh registry: lists of TL triangles drawn behind a marker, a flush counter."

### Task 2: The plain quad in Rust

**Files:**
- Create: `src/gpu/ground.rs` (pure builder + hook), `src/gpu/mod.rs` (`pub mod ground;`)
- Modify: `src/hooks.rs` (hook 0x410070 → `crate::gpu::ground::plain_quad`), `src/gpu/hook.rs`
  (make `insert`, `on`, the version gate and the `--sample` report reachable from ground.rs:
  `pub(super)`; report ground counts on the same line).

**Interfaces:**
- Consumes: `mesh::{Tl, register_tl, append_tl, flush_count}`, `hook::insert(c, id, flags,
  texture)`, `hook::on()`.
- Produces:
  - `pub struct Corner { pub sx: f32, pub sy: f32, pub sz: f32, pub diffuse: u32, pub specular: u32 }`
  - `pub struct Edges { pub left: f32, pub right: f32, pub top: f32, pub bottom: f32 }`
  - `pub enum Quad { Culled, Near, Tris([Tl; 6]) }`
  - `pub fn build(c: [Corner; 4], tile: u8, flips: u8, e: &Edges) -> Quad` — pure, exactly
    Task 0's arithmetic.
  - `pub fn plain_quad(c: &mut Cpu)` — the hook.

- [ ] **Step 1: Failing tests** in ground.rs (synthetic corners, values from Task 0):
  `uv_of_tile_and_flips` (tile 0x25, flips 0: corner uvs from u0 = v0 = 0.25 with the 1/512
  inset and 0.248 span; flips 1, 2, 4 each as Task 0 wrote), `words_as_bin_tri` (sx, sy, sz,
  rhw, diffuse, specular in the order and arithmetic Task 0 wrote; triangle split as add_quad's),
  `all_beyond_left_is_culled` (and right, top, bottom; one corner inside is drawn),
  `near_corner_falls_back` (a corner sz ≤ 0, and one past add_quad's limit: `Quad::Near`).
- [ ] **Step 2:** `cargo test ground` fails.
- [ ] **Step 3:** Implement `build`. Implement `plain_quad`: if the setting is off, the
  version gate refuses, or Task 0's bin is not opaque: `call_original`. Read the four record
  pointers 0x1d46950..0x1d4695c (sx +0x18, sy +0x1c, sz +0x20, diffuse +0x30, specular +0x44),
  the tile 0x1dbeed0 (page tile >> 4), flips from the (c, r) record's +0x63 bits 0..2, the
  edges 0x548878 / 0x118778c / 0x548b14 / 0x1187d94 at call time. `Near` → `call_original`.
  `Culled` → return. `Tris` → the bin's list for this flush (a small table bin → (flush_count,
  id); a new `register_tl` and one `hook::insert` when the flush count changed), then
  `append_tl`. Count drawn / culled / near / off for `--sample`.
  Leave the template 0x1c2df60 as 0x410070 would only if Task 0 found a reader.
- [ ] **Step 4: `--check-ground`** (command-line, `arg_on`): the hook also runs the original
  and compares its last two bin records' six vertices with `build`'s (bit-exact, sx/sy/sz/rhw
  within 1 ulp if Task 0 found float order that Rust cannot match exactly), counts matches and
  mismatches, logs the first 5 mismatches with both sides. Run: `timeout 45 ./target/release/expendable_rust.exe --background --check-ground --input "<savestate input>" > shots_w/check.log 2>&1`.
  Expected: mismatches 0, and no ground quad lost (drawn + culled + near = the original's calls).
- [ ] **Step 5:** `cargo test` passes; `cargo build --release --features cheats` clean.
- [ ] **Step 6:** Commit: "GPU ground: the plain ground quad built in Rust and drawn behind a marker, with a check against the original."

### Task 3: Pictures, speed, notes

**Files:** Modify `PLAN.md` (point 9), the spec (status of step 1), `data/symbols.txt` if new.

- [ ] **Step 1:** Pictures at the savestate, `--gpu-models off` against on, same frame
  (`--shot` at the same times, `python scripts/diff.py`): differences only at edges. Also
  widescreen on (a wide `--window 1280x720`) and slow motion (Shift+F5, cheats): ground
  complete at the sides and steady.
- [ ] **Step 2:** The demo (`--input "3000:Escape 6000:Escape 9000:Escape"`, ~40 s) and level
  1 from the start run without a warning in the log.
- [ ] **Step 3:** Measure on and off in turn, three runs each (Global Constraints). Expected
  gain: the plain quad's share of add_quad, add_poly and bin_tri plus 0x410070 (Task 0 of the
  spec: ~5..8 %).
- [ ] **Step 4:** PLAN.md point 9: what step 1 does, the numbers, what is left for step 2.
  Commit: "GPU ground step 1: measured, notes."
