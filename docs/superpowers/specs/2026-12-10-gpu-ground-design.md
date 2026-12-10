# GPU ground (draw_ground): design

Date: 2026-12-10. Status: approach A approved by the user (2026-12-10). Step 1 done for the
plain quad (handler 0x410070; other handlers still the game's), measured ~+7 % (PLAN.md
point 9). Follows the GPU models design
(2026-12-09-gpu-models-design.md): same aims, same marker scheme, same switch.

## Why

At the savestate, with GPU models on (742 pictures a second), the ground is the biggest
cost left: 0x414ca0 9.6 %, 0x415230 6.6 %, 0x416680 4.5 %, draw_ground 1.2 %, add_quad
1.2 %, plus its share of add_poly (3.8 %) and vec_mat (1.5 %). About a quarter of the time.

## How the original works (2026-12-10, `data/symbols.txt`)

- The level is a 256x256 map of cells, 512 units each, held as byte maps: height (× 32, y
  down), r, g, b, a water level, a wave byte, a light rgb, a darkening, and per cell bytes for
  the ground's handler, the water's kind and tiles.
- Each picture `draw_ground` walks a grid (at most 64x64 vertices, records of 0x68 bytes at
  0x1d469a0) in front of the camera. Per vertex 0x414ca0 projects the ground point (screen
  table by int z: the wobble the models had) and makes its colours; 0x415230 makes the water
  surface's point over it (moved by the wave) and its colours.
- 0x416680 then draws per cell: the ground quad through one of 16 handlers (by the cell's
  byte +0x64), the water quad (15 kinds: scrolling tiles, screen-space reflections, tiles
  with flips), and optionally a quad a row. All through add_quad into the bins.
- **Side effects that are game state:** the light and darkening bytes fade by 0x10 at each
  visit of a vertex, the wave byte steps by 2 at each visit. So they run per drawn frame and
  only where the camera looks (pictures in between put them back: `Statics`). The column
  ranges of the grid are widened while it is walked (water).

## Approaches

- **A. Two steps (recommended).**
  1. Hook 0x416680: Rust reads the grid records the game's 0x414ca0 / 0x415230 left, and
     builds the quads itself (the 16 ground handlers and the 15 water kinds ported), one
     vertex buffer a picture, one marker a bin key. Saves 0x416680, the handlers, add_quad and
     add_poly's share: ~8..10 %. The look is the game's own vertex data, so pictures can be
     compared exactly.
  2. Hook draw_ground whole: the vertex work in Rust (the map side effects done the same way,
     per visited vertex), positions and projection on the GPU (a static grid of the map
     uploaded at a level's start, the camera as uniforms), colours per vertex from the byte
     maps. Saves most of the rest: another ~15 %. And it is the base for pictures in between
     without game code (models' spec section 6).
- **B. Straight to step 2.** Less code twice, but nothing measurable until the end, and the
  16 handlers must be understood anyway.
- **C. Only step 1.** The vertex work (the bigger half) stays on the CPU.

## Open before step 1

- Done (2026-12-10, `data/symbols.txt` 0x49f020 ff.): the 16 handlers are two kinds. Handler 0
  is the plain quad (tile 0x1e39880[+0x61]: page tile>>4, a quarter of the page by tile & 15,
  half-texel inset, flips by +0x63 bits 0..2; diffuse +0x30, specular +0x44, flags 0x40a1).
  Handlers 1..15 draw the plain quad, then an additive overlay on page 0xf (flags 0x948a1,
  uv from the screen position times 0x1e39988 / 0x1e39984, plus 0x533ffc on u), whose corner
  i is black when bit i of the handler number is set; fog darkens its diffuse (alpha / 256).
- Done: 0x1d46948, 0x1d4697c and 0x533ffc are written only by 0x40f010, once a logic tick
  (with the tile animation), so the scroll follows the logic, not the pictures.
- New: the overlay's uv comes from screen pixels, so widescreen moves it (check by picture
  whether that shows).
- Done: the table 0x49f020 has 256 entries (cell byte +0x64 unmasked), see symbols.txt: 0..15
  as above, 16 a screen-fixed page 0xf quad, 17/18 plain + a random effect (rand, game state),
  19..28/31 nothing, 29/30 blinking plain, 32..95 bump mapping (only with BumpMapping, else
  plain), 96/112 plain, 97..127 plain + an additive page 0x1e pass, 128..255 plain.
- Decision for step 1: Rust takes the cells whose handler it knows (plain, 1..15, 29/30,
  96..127, the empty ones); every other cell calls the game's own handler in the same cell
  order, so its quads go into the bins beside ours (as the models' fallback) and 17/18 call
  rand as before. Counted with `--count` (2026-12-10, CD, BumpMapping off): at the savestate
  per second ~900 ground_quads calls, ~150k..285k plain quads (0x410070), ~1k..2k bump cells
  drawn plain (0x412200 to 0x40fe10), ~40k..115k empty cells (0x456930, shared with other
  callers); no other handler. Before the load (the menu's level) handlers 10 and 11 (0x4114d0,
  0x411610, the overlay) ran too. So the plain quad is nearly all of the savestate's ground.
- Part C (0x49e54c = level header 0x1c0c61c & 15, cases 1..4) reads fields ground_vertex does
  not write: keep it on the game's code until a level that uses it is found.
- No water at the savestate (level 1, street): pictures of water need another level.
- Is there water in level 1 at the savestate? (For pictures; else the demo or another level.)
- Widescreen: the water quads' x test (0x416a30 / 0x416a71) is not patched out like the
  ground's: water may be cut at the 4:3 edges. Check by picture; patch it as the ground's.

## Step 2 (draft, 2026-12-10)

Decision by the user (2026-12-10): variant B, the projection on the GPU (camera as uniforms),
not only the vertex work rebuilt in Rust on the CPU. Pictures then stop being bit-identical
to the original (the screen table by int z, the wobble, goes, as with the models).

Proposed order, each stage measurable and checkable on its own:

- **2a. The vertex work in Rust, records as the game's.** Hook draw_ground (0x40f990): the
  grid walk, ground_vertex (0x414ca0) and water_vertex (0x415230) in Rust, writing the same
  records (0x1d469a0, 0x68 bytes) and doing the same map side effects per visited vertex
  (light and darkening -0x10, the wave's step of 2 and its target ^ 0x7e, the stamps, the
  pass counter 0x49f464 and its wrap, the column ranges 0x1d28b94 / 0x1d28f98, the water
  counter 0x1d2939c). 0x416680 and step 1's plain quad stay as they are. Check as step 1:
  `--check-ground` runs the original into a copy and compares records and map bytes.
  Expected gain: most of 0x414ca0 + 0x415230 (~16 %), native code without the lifted
  code's overhead; the cache misses on the map stay.
- **2b. Plain quads projected on the GPU.** Per picture one vertex buffer of the visited
  grid in camera space (or world space with the camera matrix 0x1d293e0 as a uniform),
  colours and fog per vertex from 2a; each plain quad's two triangles index it, still one
  marker a bin (bin order kept). Screen edges, the near plane and the half-texel inset
  move to the shader / GL clipping. A new `mesh::Draw` kind for it. Other handlers and water
  keep using 2a's records through the game's code.
- **2c. Pictures in between.** With 2b the ground needs only the camera: an in-between
  picture can redraw the logic frame's ground buffer with an interpolated camera (models'
  spec section 6). The side effects stay tied to drawn frames as now (`Statics` puts them
  back).

Open before 2a (reverse engineering): draw_ground's grid walk (which rows and columns, from
the camera; the order matters for the fades only if a vertex is visited twice), the fog
table 0x1dff6dc and the screen table 0x1febc5c (to rebuild 2a exactly), part C (0x49e54c
cases 1..4, kept on the game's code), the 0x49e550 wave colour path, the record fields other
code reads (0x416680, the handlers, water).

## Checks

As the models': `--gpu-models off` (the same setting covers the ground) for pictures side by
side, `--sample` counts what falls back, measured at the savestate (mean and lowest 2 s
window, on and off in turn).
