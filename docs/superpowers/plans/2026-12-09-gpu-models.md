# GPU Model Rendering Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** The game's models (`draw_model`, `draw_model_2`, `draw_character`) are transformed, lit and fogged on the GPU instead of in recompiled x87 code. The picture matches the original, in forward rendering.

**Architecture:** On first use, each D3DM model is parsed into GPU meshes, one group per state bin. A hook on the draw functions does not transform vertices. Instead, for each bin group it puts one *marker triangle* into the game's own bin. When the game's flush (0x45a020) reaches that bin, it has already set the bin's render states and texture. `d3d.rs` then finds the marker in the vertex stream and draws the cached mesh in its place, with a model vertex shader and the existing fragment shader. This keeps the original's bin order, states, textures and early flushes without reimplementing any of them.

**Tech Stack:** Rust, glow (OpenGL 3.3 core, existing context), the recomp runtime (`recomp::rt`), win32 crate (`crates/win32/src/platform/d3d.rs`).

**Spec:** `docs/superpowers/specs/2026-12-09-gpu-models-design.md`

## Global Constraints

- Nothing derived from the EXE is committed: models are read from guest memory at runtime; tests use synthetic bytes only.
- Every game address is a CD address `Us(0x...)` taken through `.at()`.
- No environment variables. The switch is `--gpu-models off`, read through `crates/recomp/src/config.rs` (`arg`, `arg_on`). The player setting goes in F10 and the launcher, saved in registry.txt.
- Forward rendering only. No deferred pass, no new visual features.
- Anything not handled falls back to `recomp::rt::call_original`: the game never draws less than before.
- Never run `cargo fmt`. No AI attribution in commits. Commit messages follow the project style: one plain English sentence, no `feat:` prefix.
- Measure speed at the user's savestate (cheats build, `--input "3000:Escape 7500:Enter 9000:Enter 10500:Enter 12000:Enter 13500:Enter 25000:load" --sample`, no `--shot`), as mean and lowest 2 s window over 27..43 s.
- The release exe reads `target/release/game_files`. A test that changes settings puts them back afterwards.

## Review Focus

1. **The picture in between (interpolation).** `frames::by_address` writes interpolated place and angles, calls the drawer, then restores them. The GPU hook must read place and angles *at call time*, not cache them per model. Test: slow motion (Shift+F5) in level 1 shows models moving smoothly (Task 4, step 6).
2. **Early flushes and the second pass (0x463bb0).** A marker must survive any flush that drains its bin. Test: the group id table lives until the end of the picture (`end_scene`), not until the first flush (Task 3 unit test `marker_ids_live_until_end_scene`).
3. **Widescreen.** `Render::full_screen` and the `size.z` column offset apply to TL vertices. Model vertices must land in the same columns. Test: a widescreen screenshot at the savestate, GPU on against off, shows no horizontal offset (Task 4, step 5).
4. **Level change and the demo.** Model pointers at 0x1b31640 change when a level loads. A stale mesh would draw the wrong model. Test: the cache is keyed by pointer + content hash (Task 1 unit test `cache_key_changes_with_bytes`). The demo run in Task 4 crosses one load.
5. **A model behind the camera, or crossing the near plane.** Original: clipped at sz ≈ 1.5e-5. Test: the dropship scene at the savestate, with objects passing the camera, has no stretched triangles across the screen (Task 4, step 5, by picture).

---

### Task 0: Side effects, baseline, notes

No product code. Answers the builder check's first question and records the baseline numbers.

**Files:**
- Modify: `data/symbols.txt`: correct 0x1dbeee0 (fog table, built by 0x40e960), 0x459ff0 (clears the bins), and add 0x45a020 flush, 0x4599d0, 0x458db0, 0x458570, 0x443edc, 0x445298, 0x444730, 0x448090, 0x448698, 0x4b1d60, 0x55bd08 (records 0x8c bytes), 0x1b31640 / 0x1b2f340, 0x12763c0, and the D3DM opcodes.
- Modify: `PLAN.md`, "Next session": a point 8 with the baseline and the side-effect findings.

- [ ] **Step 1: List the globals `draw_model` and its callees write**

Run: `./target/release/rtools.exe dis game_files/Expendable/go.exe 0x44d6a0` (and its callees: 0x4458b0, 0x4599d0, 0x458db0, 0x443edc, 0x445298, 0x444730). Collect every store to a fixed address outside the bin records (0x55bd08..) and the per-call scratch.

- [ ] **Step 2: Find readers of each global outside drawing**

Search the full disassembly for each address. Record each reader, with a yes/no on whether logic reads it. Expected: none outside drawing. If one exists, add it to Task 4's hook as "also written by the hook", and say what value it gets.

- [ ] **Step 3: Find how a record enters a bin**

Read 0x458db0 (triangle insert) and 0x458570 (quad insert). Note their arguments, whether they cull (backface or screen edges), and how the bin is chosen from the record's flags (+0x80) and texture (+0x86). Task 4 calls the one that does no culling, or writes the record and bin list itself, with the same bookkeeping including the 7000-per-bin and 18000-total early flush.

- [ ] **Step 4: Baseline**

Build `cargo build --release --features cheats`. Run the savestate command three times. Record mean and lowest 2 s window, and the `--sample` share of `draw_model` plus callees, in PLAN.md point 8.

- [ ] **Step 5: Commit**

```bash
git add data/symbols.txt PLAN.md docs/superpowers
git commit -m "GPU models: design, plan, the model pipeline in symbols.txt, the baseline"
```

---

### Task 1: D3DM parser and mesh building

**Files:**
- Create: `src/gpu/mod.rs` (module root, `pub mod model; pub mod hook;`), `src/gpu/model.rs`
- Modify: `src/main.rs` (add `mod gpu;`)

**Interfaces:**
- Produces:
  - `pub struct Corner { pub pos: [f32; 3], pub normal: [f32; 3], pub uv: [f32; 2] }`
  - `pub enum Uv { Face, Chrome }`
  - `pub struct Group { pub texture: u8, pub flags: u32, pub uv: Uv, pub corners: Vec<Corner> }`. `corners.len() % 3 == 0`. `flags` uses the record's flag bits as the original sets them (+0x80): 0x4000000 untextured, 0x10000 additive, 0x800, 0x20000.
  - `pub struct Model { pub groups: Vec<Group> }`
  - `pub fn parse(bytes: &[u8]) -> Option<Model>`. `None` on a bad magic, an unknown opcode (anything but 1-6), indices out of range, or a missing "ENDM".
  - `pub fn cache_key(ptr: u32, bytes: &[u8]) -> u64`: pointer and a hash of the bytes (`std::hash::DefaultHasher`).

Layout facts from the spec: magic "D3DM", u32 vertex count, u32 normal count, u32 unused; vertices and normals are 3 × f32 each; then the faces, each a u32 opcode first, until u32 0x4d444e45 ("ENDM").
- op 1 (0x38 bytes): v at +4/+8/+0xC, n at +0x10/+0x14/+0x18, texture byte +0x1C, UVs +0x20..+0x34.
- op 2 (0x30 bytes): v as op 1, one normal at +0x10, texture +0x14, UVs +0x18..+0x2C.
- op 3 (0x38 bytes): as op 1; texture 15, `Uv::Chrome`.
- op 4 (0x38 bytes): the op 1 face, plus the same face again in a group with texture 15, flags 0x148a1, `Uv::Chrome`.
- op 5 / 6: skip 0x18 / 0x20 bytes.

Texture byte 0xFF means untextured (flag 0x4000000); otherwise `& 0x1F`. Faces with the same (texture, flags, uv) go into one group, in file order.

Confirm the exact flags per opcode from 0x4458b0 and its siblings (table 0x4a5c14) before writing the tests. If they differ from the above, the disassembly wins: put the correction in symbols.txt.

- [ ] **Step 1: Write the failing tests** (in `src/gpu/model.rs`, `#[cfg(test)] mod tests`)

A builder `fn synth(faces: &[&[u32]]) -> Vec<u8>` makes a model with 4 vertices, (0,0,0), (1,0,0), (0,1,0), (0,0,1), and 2 normals, followed by the given face words and "ENDM".

```rust
#[test] fn parses_gouraud_face() {
    // op 1: v 0,1,2  n 0,1,1  texture 3, UVs (0,0)(1,0)(0,1)
    let m = parse(&synth(&[&op1(0,1,2, 0,1,1, 3, [0.,0.,1.,0.,0.,1.])])).unwrap();
    assert_eq!(m.groups.len(), 1);
    assert_eq!(m.groups[0].texture, 3);
    assert_eq!(m.groups[0].corners.len(), 3);
    assert_eq!(m.groups[0].corners[1].pos, [1.,0.,0.]);
    assert_eq!(m.groups[0].corners[2].uv, [0.,1.]);
}
#[test] fn flat_face_uses_one_normal_for_all_corners() { /* op 2: all three corners carry normal 1 */ }
#[test] fn untextured_face_gets_flag() { /* texture byte 0xFF -> flags & 0x4000000 != 0 */ }
#[test] fn op4_adds_chrome_group() { /* 2 groups; the second: texture 15, flags 0x148a1, Uv::Chrome */ }
#[test] fn same_state_faces_share_a_group() { /* two op1 faces, texture 3 -> 1 group, 6 corners */ }
#[test] fn skips_op5_op6() { /* op5 and op6 between two op1 faces -> 6 corners */ }
#[test] fn rejects_bad_index_and_unknown_op_and_missing_end() { /* each -> None */ }
#[test] fn cache_key_changes_with_bytes() { /* same ptr, one byte changed -> different key */ }
```

- [ ] **Step 2: Run them to see them fail**

Run: `cargo test --release --bin expendable_rust gpu::model`
Expected: FAIL to compile (`parse` not defined).

- [ ] **Step 3: Implement `parse` and `cache_key`**

Read the bytes with `u32::from_le_bytes` / `f32::from_le_bytes` slices, with a bounds check on every read (a `Option`-returning reader).

- [ ] **Step 4: Run the tests**

Run: `cargo test --release --bin expendable_rust gpu::model`
Expected: 8 passed.

- [ ] **Step 5: Commit**

```bash
git add src/gpu src/main.rs
git commit -m "GPU models: the D3DM model parsed into groups by texture and flags"
```

---

### Task 2: Model meshes and the model vertex shader in d3d.rs

The win32 crate gets a game-independent API: upload a mesh, and draw a mesh with per-object uniforms under the current Direct3D state.

**Files:**
- Create: `crates/win32/src/platform/mesh.rs`, holding the types and the pure helpers below; the GL parts stay in `d3d.rs`'s `Render`, which holds the GL objects.
- Modify: `crates/win32/src/platform/d3d.rs` (a second program: `VS_MODEL` + the same `FS`; `Render` gets `model_prog`, `model_loc`, `meshes: HashMap<u32, GlMesh>`), `crates/win32/src/platform/mod.rs` (`pub mod mesh;`)

**Interfaces:**
- Produces (in `mesh.rs`):
  - `#[repr(C)] pub struct MeshVertex { pub pos: [f32; 3], pub normal: [f32; 3], pub uv: [f32; 2] }`
  - `pub struct Light { pub kind: u32, pub dir: [f32; 3], pub pos: [f32; 3], pub rgb: [f32; 3], pub range2: f32 }`. `kind` is 1 directional, 2 point, 4 directional with range, 0 off.
  - `pub struct Object { pub world: [[f32; 3]; 3], pub pos: [f32; 3], pub cam: [[f32; 3]; 3], pub cam_pos: [f32; 3], pub ambient: [f32; 3], pub lights: [Light; 4], pub mode: u32, pub chrome: bool, pub fog: (f32, f32), pub proj: Proj }`. `world` = S·R_obj, row vectors, v·M.
  - `pub struct Proj { pub cx: f32, pub cy: f32, pub focal: f32, pub eye: f32, pub depth: f32, pub near: f32 }`. Spec values: cx 320, cy 240, focal 448, eye 320, depth 16000, near 1.5e-5.
  - `pub fn screen(v_cam: [f32; 3], p: &Proj) -> [f32; 4]`: (sx, sy, sz, rhw), the original's formula with exact z. sx = cx + X·focal/(eye+z), sy = cy + Y·focal/(eye+z), sz = z/depth, rhw = 1/(sz + 0.018). This is the CPU reference that the shader must match.
  - `pub fn light(normal_world: [f32; 3], o: &Object) -> (u32, u32)`: (diffuse ARGB, specular ARGB without the fog alpha). It is the original's formula: ambient + Σ max(0, −n·L)·rgb; point intensity (1 − d²/range2), with d measured from the object's centre; packing by `mode` (0 clamp 255; 1 excess into specular; 2 specular above 448, steepened per 0x444730; 3 0xFFFFFF). It is also the CPU reference for the shader.
  - `pub fn fog_alpha(z: f32, (start, end): (f32, f32)) -> u8`: 255 below start (6656), a linear ramp to 0 at end (8192), 0 beyond.
- Produces (in `d3d.rs`):
  - `pub fn upload_mesh(id: u32, vs: &[MeshVertex])`: replaces an existing mesh with the same id.
  - `pub fn drop_meshes()`
  - `pub fn draw_mesh(id: u32, first: u32, count: u32, o: &Object)`: flushes the pending batch, applies the current Direct3D state (the same `Pipe` as a TL draw would get), then draws `count` vertices from `first` with `model_prog`. Culling: GL_BACK with the winding that matches the original's screen-space test, or none when the caller sets `o.mode`'s double-sided bit (define `pub const DOUBLE_SIDED: u32 = 0x100` on `mode`).

`VS_MODEL` computes (sx, sy, sz, rhw) exactly as `screen`, the colours exactly as `light`, and the fog alpha as `fog_alpha`, into the specular alpha. Then it goes through the *same* screen-to-clip mapping as `VS`. Move that mapping into a shared GLSL function `vec4 place(vec4 pos)` used by both shaders, so widescreen's `size.z` applies to both. Clip at the near plane with `gl_ClipDistance[0] = sz - near`, enabling `GL_CLIP_DISTANCE0` only for model draws. For chrome, the UV is the world normal's (x, z) mapped as the original's op-3 handler maps it (read it there; record the formula in symbols.txt).

- [ ] **Step 1: Write the failing tests** (`mesh.rs`, `#[cfg(test)]`)

```rust
#[test] fn screen_matches_original() {
    let p = Proj { cx: 320., cy: 240., focal: 448., eye: 320., depth: 16000., near: 1.5e-5 };
    let s = screen([100., -50., 320.], &p);
    assert!((s[0] - (320. + 100. * 448. / 640.)).abs() < 1e-3);
    assert!((s[1] - (240. - 50. * 448. / 640.)).abs() < 1e-3);
    assert!((s[2] - 0.02).abs() < 1e-6);
    assert!((s[3] - 1. / 0.038).abs() < 1e-3);
}
#[test] fn fog_ramp() {
    assert_eq!(fog_alpha(6000., (6656., 8192.)), 255);
    assert_eq!(fog_alpha(7424., (6656., 8192.)), 127); // midpoint, rounded down
    assert_eq!(fog_alpha(9000., (6656., 8192.)), 0);
}
#[test] fn light_mode0_clamps() { /* ambient 200 + one light 100 facing -> diffuse 255, specular 0 */ }
#[test] fn light_mode1_overbright_to_specular() { /* same input -> diffuse 255, specular rgb 45 */ }
#[test] fn light_mode3_unlit() { /* -> diffuse 0x00FFFFFF with alpha as the original, specular 0 */ }
#[test] fn point_light_falls_off() { /* d² = range2/2 -> half intensity */ }
```

Take the exact alpha bytes and the mode 2 curve from 0x444730 before writing those two assertions.

- [ ] **Step 2: Run them to see them fail**

Run: `cargo test --release -p win32 mesh`
Expected: FAIL to compile.

- [ ] **Step 3: Implement `screen`, `light`, `fog_alpha`**

- [ ] **Step 4: Run the tests**

Run: `cargo test --release -p win32 mesh`
Expected: 6 passed.

- [ ] **Step 5: Implement `VS_MODEL`, `place`, `upload_mesh`, `drop_meshes`, `draw_mesh` in d3d.rs**

Lights and the object go in as uniforms, set per `draw_mesh` call. Uniform buffers only if measurement asks for them later.

- [ ] **Step 6: Build**

Run: `cargo build --release --features cheats`
Expected: builds; `cargo test --release -p win32` still passes.

- [ ] **Step 7: Commit**

```bash
git add crates/win32/src/platform/mesh.rs crates/win32/src/platform/d3d.rs crates/win32/src/platform/mod.rs
git commit -m "Direct3D: meshes drawn by a model vertex shader (the game's transform, lighting and fog) under the current state"
```

---

### Task 3: Marker triangles in the TL stream

**Files:**
- Modify: `crates/win32/src/platform/mesh.rs`, `crates/win32/src/platform/d3d.rs` (`draw`)

**Interfaces:**
- Consumes: `draw_mesh` (Task 2).
- Produces (in `mesh.rs`):
  - `pub const MARKER_X: u32 = 0x7fc0_4d4b;` (a quiet NaN that the game never makes)
  - `pub fn marker(id: u32) -> [[u32; 8]; 3]`: three D3DTLVERTEX words (x = MARKER_X, y = id bits, everything else 0), for the game's record.
  - `pub fn register(id: u32, mesh: u32, first: u32, count: u32, o: Object) -> u32`: stores a draw for the current picture and returns its marker id.
  - `pub fn take(id: u32) -> Option<(u32, u32, u32, Object)>`
  - `pub fn end_picture()`: clears the table; called from `dev_end_scene`.
  - `pub enum Piece { Tl(std::ops::Range<usize>), Marker(u32) }`, `pub fn split(xs: &[u32]) -> Vec<Piece>`: splits a triangle list's vertices (their x bits, per triangle) into runs of plain triangles and markers.

In `d3d::draw`, before `full_screen`: if `kind == 4` and any vertex has x bits == MARKER_X, walk `split`. Plain runs are drawn as now. For a marker, `take(id)`, then `draw_mesh`. Quads come as fans of their own (DrawPrimitive kind 6), so a marker is always a triangle record (kind 4 lists).

- [ ] **Step 1: Write the failing tests**

```rust
#[test] fn split_finds_markers_between_triangles() {
    // xs per vertex: tri, marker(7), tri
    let m = f32::from_bits(MARKER_X).to_bits();
    let xs = [0, 0, 0, m, 7, 0, 0, 0, 0]; // marker's id rides in y; split reads ids from a parallel slice
    /* assert: [Tl(0..3), Marker(7), Tl(6..9)] */
}
#[test] fn marker_ids_live_until_end_scene() {
    let id = register(1, 2, 0, 3, test_object());
    assert!(take(id).is_some()); // first flush
    assert!(take(id).is_some()); // an early flush or 0x463bb0 draws the bin again? take must not remove
    end_picture();
    assert!(take(id).is_none());
}
```

Give `split` the signature `split(x: &[u32], y: &[u32]) -> Vec<Piece>`, both per vertex, to make the first test concrete.

- [ ] **Step 2: Run them to see them fail**

Run: `cargo test --release -p win32 mesh`
Expected: FAIL to compile.

- [ ] **Step 3: Implement `marker`, `register`, `take`, `end_picture`, `split`, and the branch in `draw`**

- [ ] **Step 4: Run the tests**

Run: `cargo test --release -p win32`
Expected: all pass.

- [ ] **Step 5: Commit**

```bash
git add crates/win32/src/platform/mesh.rs crates/win32/src/platform/d3d.rs
git commit -m "Direct3D: marker triangles in a draw replaced by a registered mesh draw, in the game's order and state"
```

---

### Task 4: The draw_model hook (opaque and blended, flat and Gouraud, chrome)

**Files:**
- Create: `src/gpu/hook.rs`
- Modify: `src/frames.rs` (`by_address`: where it calls `call_original(c, f.at())` for DRAW_MODEL / DRAW_MODEL_2, it calls `crate::gpu::hook::draw(c, f)` instead; this also covers the in-between pictures)
- Create: `scripts/diff.py` (two PNGs to a difference image, amplified ×8)

**Interfaces:**
- Consumes: `model::parse`, `model::cache_key` (Task 1); `d3d::upload_mesh`, `mesh::{Object, Light, Proj, register, marker}` (Tasks 2-3).
- Produces: `pub fn draw(c: &mut Cpu, f: Us)`: draws the model on the GPU or calls the original; pops the return address and the stack arguments exactly as the original's `ret`.

Behaviour:
1. **Fall back** (`call_original`) when any of these hold: `--gpu-models off`; any of 0x54853c / 0x548510 / 0x548530 / 0x548514 set; the shadow argument set and option 0x4a5bb4 on (until Task 5); `parse` returned `None`; the version's data formats are not checked (Task 7; until then, only the CD version); a Task 0 reader that the hook cannot satisfy. Count each fallback reason; `--sample` prints the counts.
2. Read place (eax), angles (edx), model index (ecx), scale (ST(0)), flags (stack +0x14), shadow (stack +0x18). Do the radius test as the original does (`[0x1b2f340+4i]` × scale against the view), so the same models are skipped.
3. Look up or build the mesh: `cache_key` over the model bytes (from "D3DM" to past "ENDM"). On a miss, `parse`, `upload_mesh` (one mesh per model, groups consecutive), and remember the group ranges.
4. Build `Object`:
   - `world` = S·R(angles), with R = Rz(w2)·Rx(w0)·Ry(w1) as 0x401040 builds it;
   - `cam` and `cam_pos` from 0x1f6bbe0 and the drawing camera position;
   - the light set: call the game's own selection if Task 0 shows it can be called alone, else port 0x443edc (4 nearest by dist² to the object's centre; not for `draw_model_2`; flag 0x200 skips point lights);
   - ambient from 0x4a5bd4/d8/dc;
   - `mode` = flags & 7, plus `DOUBLE_SIDED` when 0x548538 is set;
   - fog from the table's start and end;
   - `proj` read from where the original reads it (Task 0, step 1).
5. For each group: `register` it, then put `marker(id)` into the game's bin for (texture, flags), through the insert path found in Task 0, step 3. Do this in the order the original would add the faces.
6. Pop the return address and arguments; set the registers the original leaves as callers expect (Task 0 lists them).

- [ ] **Step 1: Implement `draw` and the `frames.rs` change**

- [ ] **Step 2: Build and run the demo**

Run: `cargo build --release --features cheats`, then `timeout 60 ./target/release/expendable_rust.exe --background --input "3000:Escape 6000:Escape 9000:Escape" --shot 'shots/g{t}.png' > run.log 2>&1`
Expected: no crash; `run.log` has no `warn:` from mesh/d3d. The fallback counts are printed.

- [ ] **Step 3: Compare pictures at the savestate**

Run the savestate command twice, both with `--shot 'shots/on{t}.png'` at fixed times (`--shot` takes a time list as `--input` does; check `config.rs`): once with GPU on, once with `--gpu-models off`. Then `python scripts/sheet.py`, and `python scripts/diff.py` on 4 pairs.
Expected: same models, same places, same lighting by eye. Differences only at near-plane edges and in tiny sizes, from the exact z.

- [ ] **Step 4: Widescreen on and off, the demo crossing a load**

Expected: no column offset between models and the ground (Review Focus 3). After the load the models are right (Review Focus 4).

- [ ] **Step 5: Slow motion check**

Run the savestate in the cheats build, press Shift+F5, and take 6 shots 100 ms apart.
Expected: the dropship and the debris move in even steps (Review Focus 1). No triangle stretched across the screen (Review Focus 5).

- [ ] **Step 6: Measure**

Run the savestate command three times, GPU on.
Expected: mean and lowest 2 s window higher than Task 0's baseline. Record the numbers in PLAN.md point 8.

- [ ] **Step 7: Commit**

```bash
git add src/gpu src/frames.rs scripts/diff.py PLAN.md data/symbols.txt
git commit -m "GPU models: draw_model and draw_model_2 drawn by the GPU through marker triangles in the game's bins; --gpu-models off for the old path"
```

---

### Task 5: Shadows kept with GPU models

**Files:**
- Modify: `src/gpu/hook.rs`

Behaviour: when the model casts shadows, the hook draws the model on the GPU (Task 4) and then runs only the game's shadow code (0x448090 → 0x448698) with the state that code expects: transformed light directions, the model's vertices in world space. If Task 0 shows that this code needs the transformed vertices that `draw_model` leaves in scratch, the hook fills that scratch from the CPU reference (`mesh::screen` is not needed; world-space positions only). If it cannot be called alone, port the projection: each vertex is moved along the light direction onto the ground height 0x40eb50, and the triangles go out through 0x448698. Remove the shadow fallback from Task 4.

- [ ] **Step 1: Implement**
- [ ] **Step 2: Picture check:** shadows option on, savestate, GPU on against off, by eye: same shadows. If the scene has no shadows, find one in level 1 with the user's savestate and note where.
- [ ] **Step 3: Measure** as in Task 4, step 6.
- [ ] **Step 4: Commit** `git commit -m "GPU models: shadows from the game's own shadow code beside GPU-drawn models"`

---

### Task 6: Characters (draw_character 0x448b90)

**Files:**
- Modify: `src/gpu/hook.rs`, `src/hooks.rs` (hook 0x448b90, through `frames::by_address` if characters are interpolated by address; otherwise directly), `crates/win32/src/platform/d3d.rs` (`VS_MODEL`: a second position and normal stream and `uniform float t`)

**Interfaces:**
- Consumes: Task 4's `draw`.
- Produces: `pub fn draw_character(c: &mut Cpu)`; `mesh::Object` gains `pub morph: Option<(u32, f32)>` (second mesh id, t). `upload_mesh` takes D3DS frames as meshes with id = (model, frame).

Each D3DS frame is uploaded once, as positions and normals in the face order of its D3DM model, keyed by its pointer and hash. The shader lerps position and normal by t, the frame indices and t read as 0x444170 / 0x444e58 do. Confirm the lerp in the disassembly first: the spec marks it as a strong guess.

- [ ] **Step 1: Write the failing test:** `morph_halfway`. Frames A and B with one triangle, t = 0.5: the CPU reference `mesh::morph(a, b, t)` gives the midpoint positions and the normalised mid normals, or plain lerped normals, whichever 0x444e58 does.
- [ ] **Step 2:** `cargo test --release -p win32 mesh`. Expected: FAIL.
- [ ] **Step 3: Implement**
- [ ] **Step 4:** `cargo test --release -p win32`. Expected: PASS.
- [ ] **Step 5: Picture and slow motion check** of the players in level 1, GPU on against off.
- [ ] **Step 6: Commit** `git commit -m "GPU models: characters morphed between their animation frames in the vertex shader"`

---

### Task 7: GOG data check, player setting, notes

**Files:**
- Modify: `src/gpu/hook.rs` (a per-version check at the first call: "D3DM" models parse, opcode table 0x4a5c14's entries map to the known handlers through `.at()`, the light stride 0x4a holds, the bin table 0x4b1d60 has 345 entries. Fail: old path, one `log!` line), `crates/win32/src/platform/options.rs` and `launcher/src/` (an "GPU models" entry in both lists, `Setting::new("GPU models", "GPUMODELS", true)`), `PLAN.md`, `CLAUDE.md` (a line in "How it works" on `src/gpu`, `--gpu-models`), `data/symbols.txt`

- [ ] **Step 1: Implement the check and the setting**
- [ ] **Step 2: Run with GOG files**, if present on this machine (`--from` folder). Expected: check passes and models draw, or a clean fallback with the log line.
- [ ] **Step 3: F10 toggle** at the savestate: off → old path, on → GPU, no restart needed. Put the setting back afterwards.
- [ ] **Step 4: Final measurement:** savestate and the beam scene. The beam scene needs a savestate that the user makes. Ask the user for it, record both in PLAN.md point 8, and point to the ground (`draw_ground`) as the next drawer.
- [ ] **Step 5: Commit** `git commit -m "GPU models: a player setting (F10, launcher), checked per game version; notes"`
