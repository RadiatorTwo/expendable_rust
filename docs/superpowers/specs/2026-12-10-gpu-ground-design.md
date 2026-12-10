# GPU ground (draw_ground): design

Date: 2026-12-10. Status: draft for the user's approval. Follows the GPU models design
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

- The 16 ground handlers 0x410070..0x411750 (0x140 apart): their UVs, pages, flags.
- What writes 0x1d46948 / 0x1d4697c (the water's scroll) and 0x533ffc.
- Is there water in level 1 at the savestate? (For pictures; else the demo or another level.)
- Widescreen: the water quads' x test (0x416a30 / 0x416a71) is not patched out like the
  ground's: water may be cut at the 4:3 edges. Check by picture; patch it as the ground's.

## Checks

As the models': `--gpu-models off` (the same setting covers the ground) for pictures side by
side, `--sample` counts what falls back, measured at the savestate (mean and lowest 2 s
window, on and off in turn).
