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
   ~404 -> ~435 fps before sprites; sprites' A/B on a quiet PC ~452 -> ~481. Then the
   flush's triangles gathered into one draw (DONE.md 15, +2.5 %).
   Next, in this order (all only for the drop, measure each by A/B fps, 5 runs in turn):
   a. Sprites done (DONE.md 14).
   b. The flush done (DONE.md 15, 16: its triangles gathered, our per-call work cut, +7 %).
      Still left per draw: `with_render` (a DirectDraw lock, `bind`), `pipe` built and
      compared, `apply` setting all GL state again for every mesh; a GL state shadow would
      need every other GL user (blits, clears, the window thread) to reset it.
   c. Light picking still ~6500 cycles a model at 64 lights (calm ~950): 64 key tests plus
      4 guest calls of 0x443edc; porting its types 1, 2, 4, 8 (they call 0x4018e0, 0x401b20,
      0x401b90) to Rust would remove the guest calls. Small gain, last.
   d. 0x44c260 named (2026-12-12, `data/symbols.txt`): draw_fading_trails, the smoke trails
      exploded missiles leave behind (pool 0x11ea540, 64 entries), 8 segments each through
      trail_segment, already in Rust. So its 168 us are trail segments (~0.33 us each). The
      lever: one hook for the whole trail (both drawers: 0x44c260 and draw_objects_a's trail
      loop) instead of one per segment: the 9 points projected once each instead of 16
      times, the view and constants read once, 8 guest-host switches fewer. A/B before
      deciding. Ceiling measured (2026-12-12, 5 runs each in turn, trail_segment returning
      at once, so no trail drawn at all): worst explosion window ~434 -> ~515 fps (+19 %),
      mean ~722 -> ~742 (+3 %). The ceiling also saves the trails' drawing (markers, GL),
      which a whole-trail hook still pays.
      The whole-trail hook tried and thrown away (2026-12-12, draw_fading_trails in Rust, each
      point projected once, plus trail_segment reusing the last projection; bit-exact by
      `--check-trails`: 446232 segments' arguments, 956365 records): A/B worst window ~433 ->
      ~434, i.e. no gain. So building the trails is not their cost; the +19 % lie in drawing them: the
      markers in the bins, the TL lists (12 vertices a segment, ~10000 a view) turned into
      vertices and sent to GL. Next, if anything: measure that part (sampler) before code.
   Where the time goes now (2026-12-23, v0.4.1 + cheats, savestate, sampler with a link map:
   `cargo rustc --release --features cheats --bin expendable_rust -- -C
   link-arg=/MAP:target/release/expendable_rust.map`, `--sample --sample-deep 5 --sample-raw
   raw.txt`, `python scripts/sym.py <map> raw.txt chains <window> [function]`; worst
   explosion window 405 fps against ~740 calm; shares of the game thread, callers counted in):
   - waiting on purpose 9 %: `Pacer::pace` spins (`sleep_until`, under 1.5 ms is all spin) to
     keep pictures 1.25 x their drawing time apart (`frames::shortest`). So the fps shown are
     ~10..20 % below what the CPU could do, and an A/B of fps sees a gain only through
     PICTURE_NS. Not a brake, but know it when reading numbers.
   - the pictures in between's bookkeeping 10 % (calm 18 %): `Statics::restore` (GetWriteWatch
     4.6 %, copying back 4.2 %) and `save` 1.3 %, per picture.
   - the ground 17 % (calm ~27 %), still the game's code: ground_vertex 4.5, water_vertex 3.8,
     ground_quads 3.4, ground_quad_plain with our plain_quad 3.3, draw_ground 1.1.
   - sprites 8.8 % in `sprites::draw_sprite` plus ~2.5 % of `frames::by_address` itself (a
     Mutex and a SipHash HashMap lookup per sprite and model, `TABLES`/`FLOATS` tests with
     `.at()` each); a Box allocated per sprite (0.6 %).
   - trails 8.4 % (`trail_segment`; project 3.9, bands 2.7, append 2.0).
   - models 5.3 % (`hook::draw`; pick_lights 3.3).
   - our Direct3D layer ~12 %: draw_mesh 3.3, the `with_render` closures 3.4, draw 2.1, queue
     1.8, flush_batch 1.7, apply 1.4, pipe 1.2, sampler 1.2. The driver itself (nvoglv64) 3 %.
   - small and everywhere: `ver::at` 1.3..2.3 % (not inlined across crates, called for every
     global read), `platform::mem` 1.5 %, Vec growth in `mesh::append_tl` 0.8 %.
   The cheap ones done (DONE.md 17, +17 % in the worst window). The big ones stay point 2
   below (a picture in between is ~70 % game code and hooks plus 10..18 % bookkeeping) and
   the ground.
2. Pictures in between without game code: started (2026-12-23, DONE.md 18), behind the
   setting "Smooth motion" (F10, the launcher; `SmoothMotion` in registry.txt, on by
   default since 2026-12-23, the user's wish; `--replay` / `--replay off` over it for tests): the frame's own picture is recorded as GL was given it and drawn again
   for each picture in between, the world seen from the camera between the last two frames,
   models and characters between their places. Savestate: worst explosion window ~480 ->
   ~1150 fps, mean ~700 -> ~1400. Still open:
   a. The user looks at it ("Smooth motion" on, also with cheat `slow`, Shift+F5): is the motion as
      smooth as without? Stills cannot tell.
   b. Sprites and smoke trails are drawn in between too (DONE.md 19). What still moves only
      at the logic rate (66 a second), seen from the smooth camera: the rest drawn as TL
      vertices that moves by itself: debris (0x443610), the ~8 % of models the game's code
      still draws, lights on the ground, sprites whose place is on the caller's stack (~5..10 %:
      callers 0x453806, 0x46503d, 0x456312, 0x4562b9; they need the caller's registers as
      the trails), and what a sprite or trail fades or grows by in a frame (colour, size).
   c. Characters: place and turn are mixed, the animation (`Object::morph`) is the newest
      frame's. Objects are paired by place (`Recording::follow`, `frames::REACH` 150 units):
      a key from the hook (the address the game draws it from) would be exact.
   d. Flat things that should move with the world but have no depth of their own (rain: z
      constant, rhw not the projection's) stay where the frame drew them.
   e. The edges: views are drawn 32 pixels beyond the screen (`frames::edge_margin`,
      `--replay-margin`); a test with the camera a whole frame back showed no gaps even with
      0, but the ground's cell range and `model_visible` have their own tests, not widened.
   f. Then: a setting (F10 and launcher) instead of the switch, split screen and the GOG
      versions checked (other versions and "GPU models" off keep the old pictures), the old
      `picture` kept as the fallback (a recording with DirectDraw pixels in it is not replayed),
      `Statics` no longer needed in the common case.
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
- GPU models and ground for the GOG versions: off until checked on a GOG install
  (data/map-gog.txt has runs that look wrong for data; map-gog-1999-07.txt looks right but
  for 0x7c30c8).
- Issue #3: the capital ship beam scene in level 1 needs a savestate from the user; then
  measure it.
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
