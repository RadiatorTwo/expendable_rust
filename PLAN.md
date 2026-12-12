# PLAN — Expendable

What is still open. The way through: recomp_kit's docs/GUIDE.md. What is done, with its
measurements and dead ends: DONE.md (point numbers 1..11 there are the old ones of this file).
Framework in `crates/`: copied from recomp_kit 718c8f1 2026-11-30.

## Now: load the GPU more (point 12)

The user's goal (2026-12-11): a slower computer (the reference, Ryzen 2700X class) must not
collapse in fights; loading the GPU more helps in general. Measure the worst windows at the
savestate's explosion, not the mean (DONE.md point 10).

1. Effects, sprites and particles on the GPU. Explosion window at the savestate (2026-12-11,
   self time): project 0x401f20 7.7 %, add_poly 5.5 %, 0x44c600 2.8 %, 0x4022a0 2.5 %,
   0x4440c4 2.1 %, draw_sprite 0x462b10 2.1 %, 0x401c00 1.3 %, add_quad 1.0 %. Found
   (`data/symbols.txt`): missile smoke trails (draw_objects_a 0x44cb10, 8 segments an object
   by trail_segment 0x44c600: both ends projected, a screen band by 0x4022a0 into add_quad) and
   camera-facing sprites (0x462b10: fire, sparks; one add_quad each). 0x4022a0 has other
   callers (0x443610, 0x46cb90, 0x465050, 0x470200, 0x41b0f0) still to name.
   Trails done (DONE.md point 12): built in Rust behind markers, bit-exact, but only ~2..4 %
   in the explosion windows. The timers that made them look like a quarter of the drawing
   were wrong (DONE.md point 12: per-call timers cost more than the functions they time).
   Sprites: ~780 a picture in the explosion window, ~320 in calm ones; draw_sprite 3.7 % of
   the explosion window's samples. Worth it only if an A/B of fps says so (hook draw_sprite
   to a plain `call_original` against not hooked is the floor; the ceiling is skipping them).
   Where the drop comes from (2026-12-11, trails already in Rust; one timer per drawer of
   draw_view, about 20 a view, so no per-call distortion; us per view, explosion window 846
   views per 2 s against a calm one 2097): draw_view 1761 against 610 (+1150). Of that
   draw_objects_a 0x44cb10 +540 (inside it: draw_model of its objects 213, 0x44c260 168, the
   rest with the trails ~160), the bins' flush +265, draw_bodies 0x42f100 +95, 0x4623c0 +85,
   0x4622c0 +68, 0x443610 +46; the ground the same. Next: how many models draw_objects_a draws
   a view and what one costs (the GPU hook's path), what 0x44c260 is, why the flush grows.
   Models against effects (rdtsc timers, cheap; us per view, explosion 904 views against calm
   2172, +1045 in all): effects +450 (trail_segment 271 for 832 segments, still ~0.33 us
   each in Rust: to be found why; draw_sprite 261 against 112, 756 against 322 sprites;
   screen_band's other callers 36 against 4), models +275 (draw_model 326 against 50, 92
   against 42 models: 3.5 against 1.2 us each, lights?), the flush +246 (both), rest +70.
   The pictures in between are not the drop: `Memory::written` + `tween::Statics::restore`
   are ~16 % of the samples in a calm window and ~11 % in the explosion one (a first reading of
   the sampler wrongly pointed there).
   Done since (DONE.md 12, 13): trails faster (rhw per end, +5..7 %) and the models' lights
   (explosions bring up to 64 lights a model; keys in Rust, the game's 0x443edc only for the
   4 picked ones, +3.5 %), then sprites (DONE.md 14, +6.5 %). Worst explosion window
   ~404 -> ~435 fps before sprites; sprites' A/B on a quiet PC ~452 -> ~481.
   Next, in this order (all only for the drop, measure each by A/B fps, 3 runs):
   a. Sprites done (DONE.md 14): draw_sprite in Rust, worst explosion window ~452 -> ~481
      (+6.5 %). Skipping sprites altogether gave +30 %: the rest is probably their quads'
      binning, flush and drawing (see b).
   b. The flush 0x45a020 +246 us a view: why it grows (more records? more bins/pages? state
      changes?). Count records and bins per flush, calm against explosion.
      Counted 2026-12-12 (temporary probes in `flush_bins` and d3d.rs `draw`, savestate; times
      with per-call timers, so a little high): per view, worst explosion window against calm
      ones: flush 347 against 130 us; inside it our d3d `draw` 296 against 109 us; records
      114 markers / 179 triangles / 62 quads against 55 / 0 / 57; DrawPrimitive calls 352
      against 111, every one 4 vertices or fewer, all inside the flush. So one call a record:
      the flush (0x45ab7a, after each record) draws the triangles gathered so far whenever
      there are any, so its 600-vertex batching (0x45aac5) never fills. The explosion's
      triangles (bins 0x14f second UV set, 0x7a, 0x17) cost ~180 calls a view at ~0.4..0.8 us
      of our per-call work each (OpenGL already batches: `Render::batch`); mesh markers
      ~0.9 us each (+52 us a view), TL markers +29 us. The guest loop itself only +30 us.
      Next: let the triangles of a bin gather (draw them before a quad, at 600 vertices and
      at the bin's end) by a patch at 0x45ab7a or the flush's record loop in Rust; then A/B.
      Expected: up to ~100..150 us of the explosion view's ~2550 (a few %), calm a little.
      Done 2026-12-12 (`gpu::hook::code_patches`, the loop's end 0x45ab7a..0x45abe3 rewritten:
      the gathered triangles drawn only before a quad and at the bin's last record; CD version
      only). Pictures as before. A/B (5 runs each, in turn; the PC slower than in the sprites'
      A/B, base ~405 instead of ~452): worst explosion window 407/406/406/403/404 (~405) against
      418/415/410/417/413 (~415, +2.5 %), mean ~700 against ~713 (+2 %); every run with the patch
      above every run without. Less than expected: the calls saved were the cheap ones. Left
      in the flush: mesh markers ~0.9 us each, our per-call work for quads (one fan each).
   c. Light picking still ~6500 cycles a model at 64 lights (calm ~950): 64 key tests plus
      4 guest calls of 0x443edc; porting its types 1, 2, 4, 8 (they call 0x4018e0, 0x401b20,
      0x401b90) to Rust would remove the guest calls. Small gain, last.
   d. 0x44c260 (168 us a view inside draw_objects_a): unknown, name it first.
2. Pictures in between without game code: redraw the logic frame's recorded draws with the
   camera and objects moved (today each costs ~1 ms of game code).
3. The ground last (point 9 step 2 parked: Rust's ground_vertex was no faster, branch
   `gpu-ground-2a`, not on master). Decide then: drop 2a/2b and reach 2c another way, port
   water_vertex too and measure again, or stop the ground work.

## Open

Speed and drawing
- The loop draws before its logic and that picture is thrown away whenever pictures in
  between are drawn; on a slow computer it is a whole picture's cost per step.
- GPU models still on the game's code: the one-shot face tables and the second UV set (~8 %
  of the models at the savestate), the players' glowing redraw (0x548534 = 1), draw_model_2's
  0x445298 variants (0x124bfb4, 0x548534 = 2), the other renderer 0x7c30c8, the all-additive
  0x55bd00. Deferred: uniform buffers, the near clip of triangles crossing the camera plane,
  fully fogged faces still drawn, a CPU-vs-GPU readback test, the cache key's pointer mix.
- GPU models and ground for the GOG version: off until checked on a GOG install
  (data/map-gog.txt has runs that look wrong for data).
- Issue #3: the capital ship beam scene in level 1 needs a savestate from the user; then
  measure it.
- Water not checked (the savestate has none): the ground's water and the water quads'
  widescreen x test 0x416a30 / 0x416a71 (not patched like the ground's), in another level.
- `mesh::take` clones each TL list per draw; `hook::report()` per quad inflates `--sample`.
- SIMD: 377 instructions in 15 functions (SSE, 3DNow!) unsupported; CPUID reports neither,
  so they never run. Little gain (DONE.md point 11). Once recomp_kit has them: report them,
  measure the savestate with and without (bit-exact checks then no longer hold).
- Untransformed vertices and lights in Direct3D, if the game uses them (a warning says so).

Playing
- [ ] the first level starts and plays
- [ ] sound, music, videos
- [ ] saving and loading
- [ ] the whole game played through
- A replay of a played recording checked by hand (does the level go exactly as recorded?).

Port
- Widescreen: switching it in the pause menu and the window size while a level runs,
  aim/markers; split screen's HUD not checked.
- Gamepad: test with a real pad; analog speed; the game's Controller setup no longer binds pad
  buttons (the F10 page does).
- Launcher and GOG: Play clicked by hand, Linux.
- Worth bringing to recomp_kit (ask the user first): the savestate fingerprint without Miles'
  samples, setup from a CD with the EXE loose and the rest in cabinets, the lifter's x87
  fall-through fix, the sampler for DirectDraw games, command-line switches, the sampler's
  CONTEXT alignment.
