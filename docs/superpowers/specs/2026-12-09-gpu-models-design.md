# GPU model rendering — design

Date: 2026-12-09. Status: draft for the user's approval.

## Intent

Expendable does its 3D work on the CPU. Every vertex of every model is transformed,
lit and fogged in recompiled x87 code. Each face then goes through `add_poly` into
state bins and leaves as ~1200 small Direct3D 6 draws a picture. Heavy scenes cost
the most: explosions, the capital ship's beam (issue #3), fights. A slow CPU falls
far below a playable rate there.

The port has been tuned around this, with fewer locks, kept buffers and fewer
restored pages, and the gains were small (PLAN.md point 6). The user wants the real
fix: the 3D work moves to the GPU, rendered the modern way.

## Goals

- Models are drawn by the GPU. Vertex data is uploaded once per model. Each object
  sends only its matrix and light set, and a vertex shader does the transform,
  lighting and fog.
- The look stays as close to the original as possible: same lighting formula, same
  fog ramp, same blend modes, same bin order.
- Forward rendering in the existing OpenGL context, the one that `d3d.rs` draws with.
- Every step leaves the game playable and measurable. A command-line switch picks the
  old path or the new one, so pictures can be compared.
- The heavy scenes get faster: the savestate scene's lowest 2 s window, and the
  capital ship's beam.

## Non-goals

- No new visual features in this project: no per-pixel lighting, no new effects. They
  may come later, on top.
- No new graphics API (wgpu, Vulkan). The D3D / DirectDraw layer on OpenGL stays.
- HUD, text, menus and videos stay on the existing path.

## Anti-goals

- **Deferred rendering.** The user rejected it explicitly.
- A look that drifts from the original: different light intensities, fog distances,
  missing chrome or shadows.
- A renderer that only works in level 1. Every level and the demo must draw.

## Constraints

- **Code and data.** Nothing derived from the EXE is committed. Models are read from
  the game's memory at runtime and uploaded then.
- **Game addresses.** All game addresses are CD addresses through `.at()`, so the GOG
  build works too.
- **Settings.** No environment variables. Switches are command-line arguments
  (`crates/recomp/src/config.rs`).
- **Glitches.** They are fixed, not reproduced ("better than the original").
- **Measuring.** Speed is measured at the user's savestate with `--sample` and no
  `--shot` (CLAUDE.md, "Speed").

## How the original works (found 2026-12-09, from the disassembly)

This section corrects `data/symbols.txt`: 0x1dbeee0 is the fog table, not depth
buckets, and the flush is 0x45a020, not 0x459ff0. 0x459ff0 only clears the bins.

**`draw_model` 0x44d6a0 (stack entry 0x44d690) arguments:**
- eax: place, 3 floats.
- edx: angles, 3 words; 0x10000 is a full turn.
- ecx: model index. The model pointer is `[0x1b31640+4i]` and the radius `[0x1b2f340+4i]`.
- ST(0): uniform scale.
- Stack +0x14: flags, stored at 0x12763c0. Bits 0-2 are the lighting mode (3 = unlit);
  0x200 means no point lights.
- Stack +0x18: casts shadows.

`draw_model_2` 0x44e270 takes the same registers and ST(0), but it is unlit: no
lights at all and no shadows. Its one stack value (caller [esp+0x10], [esp+0x14] at
entry) is a packed RGB colour, stored at 0x12763d8; 0x445298 is called with edx = 1
and gives every vertex that diffuse colour and specular 0 (fog alpha still ORed in per
vertex). If 0x124bfb4 is set, the colour int is scaled per normal by the float table at
0x124bfb8. With 0x548534 = 2 (players, bodies) every channel is 0x124bfb0 instead and
the packing mode comes from the last draw_model's 0x12763c0. It does not write
0x12763c0 and uses depth scale 0x216da04. `draw_character` 0x448b90 morphs between two "D3DS" vertex frames
(0x1b33680) by t = its 6th stack argument (a percentage, as a float) × 0.01 (0x216d26c),
normals too; 0x4a5bcc is a one-shot scale (set back to 1.0 after every draw). Its faces come from a D3DM model.

**Model data `"D3DM"`:**
- Header: vertex count, normal count.
- Vertices: 3 floats each. Normals: 3 floats each.
- Then face records up to `"ENDM"`, an opcode table at 0x4a5c14:

| Op | Size | What it is |
|---|---|---|
| 1 | 0x38 | Gouraud triangle: 3 vertex indices, 3 normal indices, texture byte, 3 float UVs |
| 2 | 0x30 | Flat triangle: one normal |
| 3 | 0x38 | Chrome: texture 15, UVs = world normal (x, z) |
| 4 | 0x38 | Op 1, plus an additive chrome pass (texture 15, flags 0x148a1) |
| 5, 6 | 0x18, 0x20 | Skipped |

- Texture byte 0xFF means untextured. Otherwise there are 32 slots (0x553048 + 32·n);
  slot 30 is animated.
- Other opcode tables (0x4a5c30/4c/68) are used while one-shot globals are set:
  0x54853c, 0x548510, and 0x548530 (white flash).

**Transform:**
- R(angles) = Rz(w2)·Rx(w0)·Ry(w1), via 0x401040 (fsin/fcos).
- Camera = transpose of R(camera angles), at 0x1f6bbe0, shake included (`set_camera`
  0x401620).
- v_cam = (v·S·R_obj [·R(0x125ea68) if 0x548514] + pos − campos)·Cam.
- Projection: sx = 320 + X·448/(320+z), sy = 240 + Y·448/(320+z), Y down.
- Depth: sz = z/16000; rhw = 1/(sz+0.018).
- Near clip at sz ≈ 1.5e-5. Faces are dropped when all sz > 0.53.
- The original rounds z to an integer for the projection table: this is a wobble.
  The GPU uses exact z.

**Lighting, per vertex in world space:**
- Lights come from the list at 0x125eae0 (stride 0x4a, count 0x125fdac). Per object,
  the 4 nearest to the object's centre are kept (0x443edc).
- Light types: 1 directional, 2 point (intensity (1 − d²/r²)·rgb, direction from the
  centre), 4 directional with range, 8 point within range at full rgb (no falloff;
  explosions, added by 0x44e940; code 0x4440c4). 3, 5, 6, 7 are inactive. Types 2, 4
  and 8 are off when flags & 0x200.
- Colour (0x445298) = ambient (0x4a5bd4/d8/dc) + Σ max(0, −n·L)·rgb.
- Packing (0x444730) depends on the mode:
  - 0: clamp to 255.
  - 1: the excess over 255 goes into specular.
  - 2: specular above 448, steepened.
  - 3: white, unlit.
- Fog is per vertex in specular alpha: 255 below z 6656, a linear ramp down to 0 at
  8192 (table from 0x40e960). The fog colour is render state 0x22.

**Shadows:** with option 0x4a5bb4 on and the shadow argument set, picked lights with
dir.y > 0.1 (except picked light index 1, which the original skips at 0x44dfe9; at
most 0x4a5bb4 of them, nearest first) project the model onto the ground height (0x40eb50, 0x448090). The
triangles go out through 0x448698, in bins 0xB0/0x145/0x146, with an optional stencil
path (0x1187da8).

**To the screen:**
- Faces are culled on the CPU, by screen-space winding, unless 0x548538
  (double-sided). Records of 4 D3DTLVERTEX each go into state bins.
- The bin comes from texture + flag bits, with specials 0xB2+, 0xF2+, 0x132+ and
  0x143/0x144.
- The flush 0x45a020 walks the bins in the order of table 0x4b1d60 (345 entries),
  opaque first, submission order within a bin. It is called at the end of `draw_view`,
  early when the bins fill up (7000 per bin / 18000 in all), and from 0x463bb0.
- Device-wide states: Z LESSEQUAL with writes, colour key, specular add, bilinear
  filtering, MODULATE.
- Blend per bin:
  - additive ONE/ONE: flag 0x10000, fog off.
  - SRCALPHA/ONE: 0xF2+.
  - 2× modulate: 0x132+.
  - Z writes off: flags 0x800 and 0x20000.
- HUD and 2D go into the same bins at z ≈ 1e-5.

## Approaches

Three were considered.

- **A. Replace the drawers one at a time (chosen).** Hooks on `draw_model`,
  `draw_model_2` and `draw_character` first; then the ground (`draw_ground`), sprites
  and particles. Each hook reads the game's own data and draws on the GPU. Pros: the
  game is playable after every step, the switch compares old against new, and the
  biggest cost comes first.
- **B. All of `draw_view` rewritten in Rust**, the scene built straight from the
  game's tables. Cleanest, but nothing is visible until the end, and every unknown
  table blocks it. This is where A ends up, not where it starts.
- **C. Better batching in the D3D layer.** The game's CPU work stays. Rejected by the
  user: this is the "building around the problem".

The user chose A. Forward rendering, not deferred, as close to the original as
possible.

## Design

### 1. Model cache

- On a model's first use, the hook parses its D3DM data: vertices, normals, faces by
  opcode.
- It builds one GPU vertex buffer per model, with an unshared vertex per face corner:
  position index, normal, UV, and a per-face flag word.
- Faces are grouped by **bin key**, the bin the original would choose. That is the
  texture slot plus the flag bits from the opcode and face, computed the same way as
  the original (0x4458b0 and the bin code before 0x458db0).
- The key is the model pointer plus a hash of the bytes. The cache is cleared when a
  level loads or the bytes change.
- Chrome (op 3 / 4) gets its own group, with a flag that tells the shader to make the
  UVs from the world normal.

### 2. Per-object draw record

The hook does not draw at once. It appends a record:
- the model, scale, the object matrix (S·R_obj [·R(0x125ea68)]) and the position;
- the light set: the same selection of 4 lights as 0x443edc, computed on the CPU per
  object (cheap), plus the ambient and the lighting mode;
- the bin keys it touches;
- the state of the globals that change the look (flash, double-sided).

The camera matrix and the fog colour are set once per view.

Characters add two D3DS frame buffers (uploaded once per frame index) and t. The
vertex shader blends between them.

### 3. Shaders

- **Vertex shader:** the transform above, the projection matching the TL path's
  depth (same sz and rhw, so the shared depth buffer agrees with the ground, sprites
  and HUD that still go through `add_poly`), and the per-vertex lighting with the
  original's packing per mode. Mode 1/2 overbright goes into the specular colour.
  Fog alpha uses the same ramp.
- **Fragment shader:** the same as the existing TL path in `d3d.rs` (texture ×
  diffuse + specular, colour key discard, fog blend), so models and old-path polygons
  match. Reuse that code, do not fork it.
- **Clipping and culling:** clip at sz = 1.5e-5 with a clip plane or depth clamp. Cull
  by winding in GL, off when 0x548538 is set. Hardware clipping differs from the
  original's screen-space clipping only at the near edge, and is more correct.

### 4. Drawing in the original's order

- At each flush (0x45a020, hooked, also its early and 0x463bb0 calls), the bins are
  walked in the order of table 0x4b1d60.
- For each bin: the old path's polygons of that bin, then the GPU model groups with
  that bin key, in record order, with that bin's blend and Z states.
- So the opaque models come before every blended bin, and additive and alpha faces
  keep the original's order relative to everything else. The records are cleared
  after the flush.
- Draw calls: one per (object, bin group) at first. Instancing or multi-draw only if
  measuring shows the draw count matters.

### 5. Fallback

Anything not yet handled goes to `call_original`, the game's own code:
- the special opcode tables (flash and the other one-shot globals);
- unknown opcodes;
- shadows;
- the SSE path, which is never used anyway.

So the game never draws less than before. Each fallback is counted in `--sample`
output, so it is visible which cases still run on the CPU.

Shadows come right after the models in this project. They are a projection onto the
ground plus a stencil, small to port; the shadow triangles can also stay on the CPU
path at first.

### 6. Pictures in between (interpolation)

- **This project:** the existing scheme stays. `draw_view` runs again per picture, and
  the hooks read the interpolated place and angles as they do now (`src/frames.rs`).
  It only gets cheaper.
- **Once ground, sprites and particles are on the GPU too:** a picture in between can
  replay the recorded draw records with interpolated matrices, without running game
  code, and the `Statics` put-back can go. That is a later project, planned when we
  get there.

### 7. Switch and checks

- `--gpu-models off` uses the old path, for comparing pictures.
- `--shot` pictures of both paths at the savestate and in the demo go on a contact
  sheet, checked by eye. A pixel difference image goes beside them.
- Measuring: the savestate scene (mean / lowest 2 s window, before and after) and the
  capital ship beam scene in level 1 (a savestate there, made by the user).

### 8. Calls made after the builder check (the builder's, correctable)

- **Side effects of `draw_model`.** First task: find out whether anything outside
  `draw_model` reads what it leaves behind (projected positions, flags, bin counts,
  globals it writes). Method: list the globals the function writes, then look for
  readers in the code. Whatever is read must also be produced by the hook.
- **Success.** The GPU path is wanted on its own merits: it is the base for the
  pictures in between without game code (section 6). Measuring is not a go/no-go
  gate. It is done before step 1 (a profile of `draw_model` and its callees, as the
  baseline) and after each step.
- **Shadows.** Step 1 splits a shadow-casting model: the model goes to the GPU, and
  the shadow triangles are still made by the game's own shadow code (0x448090 /
  0x448698), called alone. If that code cannot be called alone, the model falls back
  until step 4.
- **Projection constants.** Read per view from the game's memory where the original
  reads them (centre, focal length, depth scale), not hard-coded. A view or a mode
  the hook does not recognise falls back.
- **GOG build.** The data formats (D3DM, opcode tables, light stride, bin order) are
  checked per version at startup. A version not yet checked uses the old path
  automatically.
- **Player setting.** "GPU models" goes in the F10 menu and the launcher (both lists
  together), saved in registry.txt. It is on by default once steps 1 and 2 hold up.
  `--gpu-models off` stays for tests.

## Order of work

0. Side effects of `draw_model` (section 8) and a baseline profile.
1. Parse D3DM, upload it, draw opaque Gouraud and flat faces with lighting and fog,
   with everything else falling back. Compare pictures, measure.
2. Blended bins, chrome, the flag states, double-sided.
3. Characters (morph in the shader).
4. Shadows.
5. Measure the beam scene. Then decide on the ground (`draw_ground`, ~8 % alone) as
   the next drawer.

## Left to the builder

- The vertex layout and buffer strategy (one big buffer or one per model), and the
  uniform or SSBO layout for draw records and lights, within GL 3.3 + what `gl.rs`
  already requires.
- How to hook the flush and interleave with `d3d.rs`'s batches (its internal API).
- The test layout: a lifter-style test for the D3DM parser on a synthetic model,
  never on game data.
