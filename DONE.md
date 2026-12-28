# DONE — Expendable

What is done, moved out of PLAN.md on 2026-12-11 (open work stays there). The numbered points
keep the numbers they had in PLAN.md (commits and notes refer to them). Open remarks inside
them are history; what is still open is copied into PLAN.md.

## Start

- [x] EXE's SHA-256 in `VERSIONS`, `Identity` filled in (title, exe, folder, registry key)
- [x] functions found (`rtools missing <exe>` runs; or a Ghidra export in data/functions.json): 1599 without Ghidra
- [x] imports listed (`rtools imports <exe>`); the missing ones noted at start: 68, Miles
  (`mss32.dll`, 49), Smacker (9), Bink (10), WinExec, LoadCursorFromFileA
- [x] Miles Sound System (`win32/platform/miles.rs`, from nuclear_rust_strike's): 2D and 3D
  samples from WAVE files (PCM, IMA and MS ADPCM), one 3D provider, double buffering and timers
  for the movie players (they find it by GetProcAddress on MSS32.DLL; Smacker reads its version
  as string 1 of the module: LoadStringA answers "6.1a")
- [x] 3D sound (config.txt `3D_Sound_attempt [1]`) silenced every 3D sample (2026-12-17): the
  game (Miles 5.0h) passes AIL_set_3D_sample_distances integers, pushed as immediates
  (0x460701: max 200, min 63, back 200 / 43; 0x461525: 200, 33, 200, 33), not floats. Read as
  floats they were denormals, every sound lay past its maximum distance. `miles.rs` `distance`
  takes a word with exponent 0 as an integer; the back pair is used behind the listener
  (z < 0). Places are ~100 units away (min / distance gives ~0.6). Demo: 47 of 47 3D starts
  audible (before: 0). `--ail-log` logs the distances and each start's gain.
- [x] Smacker and Bink: the game's own SMACKW32.DLL and BINKW32.DLL compiled with the EXE
  (`Game::dlls` at 0x5f400000 / 0x5f500000, their entry points and exports as seeds); the intro
  plays (sound not checked yet)
- [x] Direct3D 6 (`win32/platform/d3d.rs`, after rustschweine's D3D 7): IDirect3D3, Device3,
  Viewport3, Material3, Texture2, vertex buffers; pre-transformed vertices only, two texture
  stages, OpenGL at the window's size. DirectDraw 4 in `ddraw.rs` (DDSURFACEDESC2, pixel
  formats, mipmap chains, stamps to keep surfaces and GL in step)

## Window and menu

- [x] the game opens its window (missing imports implemented in win32, or in this crate)
- [x] the main menu shows (`--shot`)
- [x] the menu answers to keys (`--input`): Escape opens "I want to quit";
  idle, it shows the top scores, then a demo (a level played by itself)

## Speed, pictures in between, GPU (points 1 to 11)

1. GUIDE 8a (speed) is done: in level 1 the game waits for its own brake nearly all the
   time (the sampler: mostly GetTickCount). Unbraked, in the menu, it makes ~690 fps.
   The menus count pictures: outside a level the port paces at 60 a second
   (`frame_limit::pace_fixed`, vsync kept only when the display's refresh fits).
2. GUIDE 8b step 1 done: fixed logic (`src/frames.rs`). The game's GetTickCount is ours
   (`Game::import`); called from the frame wait it waits on a `LogicClock` and answers so
   that the game takes exactly its step: 15 ms in a level (66.7 Hz), 30 ms while `wait_30`
   is set, 45 ms in the demo. Tested: level 1 and the demo play.
   FrameScaling (config.txt, on by default) is kept 0 at every frame: it only makes the game
   run its 70 Hz ticks two a frame (0x4235f3), the game speed is the same; single 15 ms
   steps give the pictures in between each tick and the input sooner.
   `input_clock::start` at a level's first frame (hook on `game_loop` 0x421eb0, not in the
   demo): a recording saves the game there, a replay loads it (tested: loads, level plays
   on). The savestate's fingerprint left out Miles' samples (`dsound::buffers`): playing or
   not at a level's start depends on the timing. Worth bringing to recomp_kit.
   The other GetTickCount calls: 0x4233a9 (return 0x4233ab) gives a value
   max(3, frame time / 50) in 0x1c2df48 (real time: differs in a replay only after a
   hitch of 200 ms), 0x423ad3 and 0x423c05 only store times at the level's end.
3. GUIDE 8b steps 2 to 4 done (`src/frames.rs`): the loop draws *before* its logic (wait,
   `draw_view(2)` with the HUD inside, logic, `flip`). Pictures in between run in the wait:
   `draw_view(2)`, `end_scene`, `flip`, then the game's data (0x48d000..0x216e000) put back
   (`Statics`). Paced at the flip (`Game::before_flip`, new in win32: `frame_limit::pace`,
   vsync and MaxFps from the port's settings). Level 1 at ~220 pictures a second, the demo
   plays as recorded. Interpolated, one frame late: the camera (noted at the wait's start,
   which holds the newest logic frame) and every model drawn through `draw_model` /
   `draw_model_2` (place and angles noted by address in the logic frame's own picture;
   places on the stack and jumps over 1500 units left alone).
   The player did not move smoothly: players and bodies are not drawn from a pointer to
   their place but from copies made while drawing (parts at offsets turned by their
   thing's angles). Now whole tables are mixed for a picture (`TABLES`: the bodies
   0x1b8ce40 and the players 0x1c70aa0), and the game computes the parts from them.
   The loop's own picture is no longer shown in a level (hook on `flip` at 0x423b71): drawn
   before the logic and shown after it, it came a refresh late with nothing newer to show.
   Pacing: at most what the pictures manage (their drawing time, GUIDE 8b point 14), and the
   time a picture is shown at counts its drawing (`Pacer::next_shown_after`): measured, the
   player moves 2.02..2.11 units a ms in every picture shown (before: 1.4, 3.1 around each
   logic frame). One alpha per picture for everything.
   After a level the screen stayed black until a key, and the pause menu (Escape) never
   showed: older than the pictures in between. Those screens are drawn on the CPU and shown
   through `gl.rs` `paint`, but Direct3D's renderer shares the GL context and left its depth
   test on: the picture failed it, only the clear was shown. `paint` now turns it off.
   Found by setting the level's end by hand (0x534178 = 0, 0x534174 = 1: "LEVEL COMPLETE").
   Also (kept, harmless): no pictures in between while 0x5485cc is set (an in-level prompt
   that the loop shows through another flip, 0x40a3e0).
   Slow motion to check it (cheat `slow`, Shift+F5, `--features cheats`): each logic step
   ten times as long, the pictures in between as many a second. Seen with it: explosion
   debris (polygons), rain, some particles, sprite explosions and big explosions jump at
   the logic rate. Next: find their tables (a search for floats that change steadily from
   one logic frame to the next) and add them to `TABLES`; sprite animation frames stay
   at the logic rate. Angles are mixed one by one (check rolls).
   The search: cheat `scan` (Shift+F6, `src/scan.rs`, data and heap), groups of moving
   floats on stderr. Now interpolated besides: debris (`FLOATS`: 0x125fdc0, 512 triangles
   of 0xb3 bytes, floats at odd addresses), every sprite drawn by 0x462b10 (place as its
   first argument, by address like the models; a projectile is drawn as a model and as a
   sprite from one place, so the history is keyed by place and angles). Seen fine in slow
   motion: debris, sprites, rain, projectiles. Projectiles (0x1188be0, 0x118 bytes) and
   the things of 0x455f60 (0x11e2380, 0x48 bytes) are whole `TABLES`: their light on the
   ground (0x40e770 / 0x40e5d0) takes the place by value. The other drawers in `draw_view`
   (0x4219d0) are HUD, text, ground or arithmetic. Tested by the user in level 1 (slow
   motion): everything moves smoothly. Sprite animation frames stay at the logic rate on
   purpose (whole pictures; blending two frames would only blur them).
   0x1d46940.. is the ground grid (0x40f990, made anew each picture), 0x55c000..0x5a0000
   vertex buffers.
   A picture costs ~3.2 ms (~240 a second at most): worth measuring (GUIDE 8a) if a
   faster display should get more. Open: a replay of a played recording checked by hand
   (does the level go exactly as recorded?).
4. Start a game by script: `--input "3000:Escape 7500:Enter 9000:Enter
   10500:Enter 12000:Enter 13500:Enter"` (one Escape skips the intros, a second one opens
   "I want to quit"), level 1 from ~13 s.
5. Widescreen gaps fixed (2026-12-03, commit 2ddfcb1): the renderer's screen edges in
   0x459a20 (see section 4). The HUD's sides moved out to the wide picture's edges
   (`src/hud.rs`, see section 4). Dropped by the user: the explosion cut along a straight
   edge (not seen again) and unreliable replays.
   How the gaps were found, worth doing again for what is not drawn: make the clear colour
   magenta (what is not drawn shows), skip one drawer at a time with a temporary hook (walls
   and street are `draw_ground` 0x40f990, signs and barriers `draw_bodies` 0x42f100), then
   `--count` the drawing functions with a bigger range: when more primitives are handed on
   but the picture stays the same, the cut is later, in the renderer. Never conclude "the
   level has nothing there" without walking there (it was wrong twice).

6. CPU speed (2026-12-06), level 1 unpaced, `--sample` without `--shot` (screenshots read the
   picture back on the game thread: ~90 ms hitches, every measurement with them is off):
   479 -> 565 pictures a second. Direct3D asked the window's size (a system call) and the
   widescreen clock (lock + clock) at every draw (~1200 a picture): now once a scene (`VIEW`),
   and the draw's buffers are kept. The lifter brought up to recomp_kit (small functions
   inlined at direct calls: `float_to_int` 0x465bf0 was 4.7 %; x87 stores as self-modifying
   code). Sampler: `CONTEXT` 16-aligned (GetThreadContext failed with 998 under LTO).
   Measured, no gain: thin LTO (565 -> 563), a cache for `ddraw::info` (something calls
   `dd()` between two draws: slower). The demo drops to ~300 in fights (the user: below 200
   at times). Host code ~48 % there (map: `cargo rustc --release --bin expendable_rust -- -C
   link-arg=/MAP:<file>` with its own target folder, `--sample-raw <file>`):
   pictures in between put back ~190 pages (760 KB) each, 3 GetWriteWatch over 30 MB:
   ~12 %; the draw path ~12 % (2-3 locks and map lookups a draw, the whole pipeline state
   built and compared at every draw: a state version would skip that); `Instant::now` ~6 %
   is the pacing's spin (pictures paced at 1.25 times their drawing time, on purpose).
   The draw path, part 1: the framebuffer and viewport bound where GL draws (a batch, a
   clear), not at every draw; the draw's vertex order and a batch's vertices in kept
   buffers. A recorded fight: 386 -> 430 a second. But replays diverge (fpstest1.txt was
   elsewhere by 40 s): measure from the user's savestate instead (cheats build, `--input
   "3000:Escape 7500:Enter 9000:Enter 10500:Enter 12000:Enter 13500:Enter 25000:load"`,
   standing still: the dropship scene, checked by picture). There, 27..43 s, mean / lowest
   2 s window: start of the day 379 / 193, b21ed89 452 / 239, fd774b2 494 / 274. The lowest
   window is the first big explosion: game code drawing models (0x401f20 a point into the
   camera, sine tables; add_poly; draw_model; 0x44c600, 0x4440c4, 0x4022a0, 0x401c00).
   Next, in this order: (a) the draw path, part 2 (a state version: the pipeline only built
   when the game changed a state); (b) pages the pictures need not put back
   (vertices 0x55c000..0x5a0000, terrain 0x1d46940..0x1d70000, ~80 of the 190 pages) only
   once proven that the logic never reads them (25 and 332 references in the code, some
   outside drawing: 0x4062a9, 0x4074fb); (c) hot drawing functions in Rust, identical, with
   a check switch (GUIDE 8a, 4): terrain 0x414ca0 ~7 %, 0x416680, 0x415230, add_poly.
   Measured again (2026-12-06, evening; this machine now 472 / 223 at fd774b2, three runs
   within 5): the profile with a map (`target/map`, `--sample-raw`) puts the draw path at
   only ~3.5 % (draw, flush_batch, queue, bind, ddraw::info), so (a) is worth ~2 % at most.
   The data put back per picture (`Statics`, timed): ~280 us of ~2100 us: GetWriteWatch
   27 us (logic's ~30 pages) + 66 us (the picture's ~190) + 60 us (the reset after putting
   back), copying back 120 us (~0.6 us a page: writing watched pages is slow). Tried, no
   gain: no reset after putting back (the next save copies those pages again: 465), a page
   only written back when it differs (~30 % are unchanged; 471). So (b) is the way to cut
   it: fewer pages, not cheaper pages. Its proof by test: the vertex and terrain pages
   made inaccessible while the logic runs; a read faults with the guest instruction.
   (b) done: `--check-redraw` (`src/redraw.rs`) runs the frame's own `draw_view` twice,
   the second time with the regions filled with 0xff, and compares all the game's data;
   outside drawing the regions' pages are inaccessible (`platform::guard`, the guest
   instruction logged). Savestate scene and ~3300 demo frames: no read outside drawing (one
   hit: the savestate load itself), drawing never depends on their old content. The ground
   grid starts at 0x1d469a0, not 0x1d46940 (pointers to the height map there: poisoned, the
   game crashed) and reaches to ~0x1d71000 (0x1d81000 taken: the next data the code names
   is 0x1d81024). `frames::DRAWING_OWN`, `Statics::skip`. Gain small: put back ~340 -> ~295
   us a picture (the rest: ~110 single pages all over the data, our mixing among them).
   (c) put back: 0x414ca0 (8 %) is one grid cell a call, mostly globals and map data
   (cache misses), calls 0x4015b0 / 0x415230 / float_to_int, and changes map data as it
   goes (colours fading); the lifted code is fine (control word 0x23f: x87 on its fast
   way). A rebuild in Rust would give ~2-4 %. Worth it only at a place where the user's
   computer falls below ~150 a second: measure there.
   `gl::stage` (~2.6 %, driver heap): not the attachments (0.3 us) but the first sync call
   of a picture (glWaitSync 40-60 us; with the present thread freeing done fences instead,
   glFenceSync took the same): the driver sending the picture's commands. Left as it is.
   GUIDE 8a's end is reached: no item over ~10 % that could sensibly be replaced; the
   savestate scene ~470 a second, its lowest 2 s ~220.
7. Issue #2 (2026-12-07, fixed 2026-12-08): Linux, NVIDIA: the hub (loading) picture stayed on
   screen while the level ran (sound, "perf: ... (level)"). Reproduced on Linux (RTX 4090,
   615.78, Wayland), every setting; `--present 0` showed the level. Cause: off Windows the
   present thread's context is first made current without a surface (`without_surface`), so
   the default framebuffer's draw/read buffer is GL_NONE and stays so once it gets the window:
   it drew nothing, the window kept the last picture the window's thread drew. Fix:
   `Shared::present` sets BACK after `take_surface` (gl.rs). Menus worked because the
   window's thread (whose context first had the surface) draws them.
8. GPU models (2026-12-09, branch gpu-models; spec `docs/superpowers/specs/2026-12-09-gpu-models-design.md`).
   Task 0 done: the model pipeline in `data/symbols.txt`, the side effects, the baseline.
   Baseline at 9debebc (cheats build, the savestate command, `--background --sample`, three
   runs, the eight 2 s windows after the load, ~27..43 s): mean / lowest window 541 / 263,
   604 / 267, 564 / 257 (mean of runs ~570 / ~262). In the lowest window (the first big
   explosion) the model path takes ~13..16 %: draw_model 2.0..2.9, light_model 0x445298
   2.9..3.2, face_gouraud 0x4458b0 2.2..2.3, light_prepare 0x443edc + 0x4440c4 1.9..2.7 (per
   light per model; explosions add type-8 lights), the turns 0x401b20 / 0x401b90 / 0x401c00
   ~4..5 (shared with other callers), 0x4015b0 ~0.9; bin_tri 0x458db0 2.4..2.8 is shared with
   every other triangle. add_poly 5.3..6.1 and 0x401f20 5.6..6.3 are other drawers.
   Side effects: nothing that game logic reads. What later drawing reads, so a hook must
   leave it as draw_model does: 0x12763c0 (flags; 0x444730 of later calls reads its mode),
   the picked lights 0x125eac0 / 0x125ead4, the ambient copies 0x125ea90 / 0x125ea94 /
   0x548518 and the light records' +0x2a..+0x49 (0x443270 lights with them without picking),
   the one-shot flags (0x548538 cleared always; 0x54853c, 0x548530, 0x548520 as described
   in symbols.txt). draw_model_2 is unlit (one colour, no lights), not "draw_model without
   light selection". The shadow code can be called alone once the globals are set (Task 4).
   Task 4 done: `src/gpu/hook.rs` draws draw_model and draw_model_2 on the GPU (the game's
   own 0x44450c and 0x443edc still run; one marker triangle a group in the game's bin, the
   flush copies records as they are). Falls back (counts every 2 s with `--sample`) for
   `--gpu-models off`, other versions than the CD's, the one-shot tables, the
   0x445298 variants (0x124bfb4, 0x548534 = 2: players' and bodies' parts), the second UV set.
   At the savestate ~90 % of the models drawn are GPU's (per 2 s: ~20000 drawn, ~1700
   one-shot, ~1700 second UV). Pictures on/off at the same frame differ only at edges.
   Measured (same session, eight 2 s windows after the load): off 577 / 244, 597 / 269 (a
   third run hiccuped); on 668 / 290, 612 / 288, 661 / 305 (two further on runs: 665 / 307,
   and two outliers 620 / 196, 362 / 142, not seen with off). Against Task 0's 541..604 /
   257..267: mean ~+10 %, lowest window ~+12 %, as the 13..16 % model share allowed.
   Task 5 done: shadows (draw_model's) from the game's own shadow code beside GPU models; a
   shadow corner off the height map lies at the shadow's place (the original's spike fixed).
   Task 6 done: characters (draw_character) on the GPU, frames a and b morphed in the vertex
   shader, their shadows as draw_model's (seen 2026-12-10 with ShadowStyle poked on at the
   savestate: the player's shadow the same as the game's own, still and walking). Task 7 done: the player setting "GPU models" (F10
   Display page and the launcher, `GpuModels` in registry.txt, on by default; `--gpu-models
   off` forces it off for tests; switching takes effect at the next model, no restart), and a
   check per game version at the first model (`hook::formats_hold`: face opcode table 0x4a5c14
   = the known handlers, light step 0x4a in draw_model and draw_character, bin order 0x4b1d60
   345 bins each once): else the old path and one log line (a model that does not parse
   falls back alone). The CD's
   passes. Open: the GOG version. The hook writes the game's data arrays through `.at()` (bin
   lists, records, counts, the character and light globals, the shadow scratch), and
   data/map-gog.txt has runs that look wrong for data (`7c30c8 -2607604`, gaps of delta 0), so
   every version but the CD's keeps the game's own drawing ("gpu models: off for the GOG
   version (unchecked version ...)" in the log) until it is checked on a GOG install.
   Measured (mean / lowest 2 s window at the savestate, three runs; the lowest window is the
   load): Task 0 baseline 541 / 263, 604 / 267, 564 / 257; after Task 4 668 / 290, 612 / 288,
   661 / 305; after Task 5 668 / 295, 699 / 297, 692 / 300; after Task 6 721 / 306, 666 / 296,
   763 / 291 (each against the baseline of its own day, not side by side).
   Final check (2026-12-10, 9f30d21, one session, on and off taken in turn, windows 14..21):
   on 785 / 313, 770 / 314, 805 / 317; off (`--gpu-models off`) 594 / 254, 584 / 251,
   602 / 261. Mean ~787 against ~593 (+33 %), lowest window ~315 against ~255 (+23 %). The
   lowest window is the one right after the load in both (the next lowest too: ~573 on, ~462
   off), so it is the game's own, not the first upload: a temporary count showed ~30..45
   models parsed and uploaded in the windows after the load, ~1.3..2.6 ms of the 2 s. Task 4's
   outliers (362 / 142, 620 / 196) did not come back in these runs.
   Still on the game's own code: the one-shot face tables and the second UV set (~8 % of the
   models at the savestate), the glowing redraw of the players (0x548534 = 1, ~25 % of the
   character draws), draw_model_2's 0x445298 variants (0x124bfb4, 0x548534 = 2), the other
   renderer 0x7c30c8 and the all-additive 0x55bd00.
   Deferred: uniform buffers (14 uniform calls a model draw; only if measuring asks), the
   near clip of triangles crossing the camera plane (inexact depth, not seen), fully fogged
   faces still drawn, a CPU-vs-GPU readback test, the cache key's pointer mix (collisions possible in theory).
   Open: the capital ship beam scene in level 1 (spec section 7) needs a savestate there,
   made by the user; then measure it as above.
   Next: the ground (`draw_ground`, ~8 % alone) on the GPU, then pictures in between without
   game code (spec section 6: replay the recorded draws with interpolated matrices).
9. GPU ground (2026-12-10, spec `docs/superpowers/specs/2026-12-10-gpu-ground-design.md`, a
   draft for the user). Measured at the savestate with GPU models on (742 a second): the
   ground is ~25 % (0x414ca0 9.6, 0x415230 6.6, 0x416680 4.5, draw_ground, add_quad, part of
   add_poly). Its functions are in `data/symbols.txt` (0x414ca0, 0x415230, 0x416680,
   0x458570). Found on the way: the water quads' x test (0x416a30 / 0x416a71) is not patched
   for widescreen like the ground's, water may be cut at the 4:3 edges (not yet seen).
   Step 1 done (branch gpu-ground): the plain ground quad (handler 0x410070, nearly all of the
   savestate's ground) is built in Rust (`src/gpu/ground.rs`) and drawn as a TL triangle list
   behind one marker a bin (`mesh::register_tl`). Every other handler, the stipple mode, a
   corner at or behind the eye, another version or renderer, and `--gpu-models off` run the
   game's own code. `--check-ground` ran the original beside it: 2,847,729 quads bit-identical,
   0 mismatches. `--sample` prints "gpu ground: drawn, culled, fallback" (at the savestate per
   2 s ~300k..450k drawn, ~100k..150k culled, "near" only right around the load).
   Pictures (2026-12-10, `--window 1280x720`, Widescreen=1, so a wide picture; on against
   `--gpu-models off`, pictures paired by the closest time after the load): four pairs were
   counted (9065, 11916, 17574 and 56146 of 921600 pixels differ by more than 8) but only the
   first and third were looked at side by side: rain, the blinking "INCOMING" / "PRESS FIRE",
   an explosion and a small object in another place; street, pavement and barriers the same.
   The 56146 pair (an explosion scene that had diverged) was not looked at, and after ~29 s
   the two runs diverge, so later pairs mean nothing. Ground complete to the wide edges and
   steady in slow motion (24 pictures over 12 s). The demo (two Escapes; three reached the
   quit dialog) and level 1 from its start: ground everywhere, no warning but the old
   DirectDraw QueryInterface one.
   Not checked: water (the savestate has none, so the ground's water and the water quads'
   widescreen x test 0x416a30 / 0x416a71 need another level).
   Checked (2026-12-10): the ground's lists across early bin flushes. A temporary flush
   (`hook::flush`) before every 37th plain quad, savestate scene, 24 pictures over 10 s:
   street, pavement and walls complete, no gaps (the code put back afterwards).
   Measured (one session, windows 14..21, mean / lowest): models and ground on 720 / 266,
   713 / 305, 763 / 311; both off (`--gpu-models off`) 580 / 252, 490 / 245, 554 / 256. The
   ground alone (models on, ground off by a temporary switch, not committed; five pairs in
   turn): on 745 / 320, 700 / 284, 598 / 234, 692 / 329, 764 / 290; off 654 / 297, 658 / 285,
   520 / 209, 435 / 55 (a hiccup), 718 / 310. Median mean ~700 against ~654 (~+7 %, the
   5..8 % expected), lowest window the same (~290: the load, the game's own). The machine
   was slower and noisier than at point 8's final check: its off runs gave ~593 then, ~541
   now, so today's numbers compare only with each other.
   Step 2: the user chose the projection on the GPU (variant B, 2026-12-10); the spec's
   section "Step 2" splits it into 2a (vertex work in Rust, records checked bit-exact), 2b
   (plain quads projected on the GPU), 2c (pictures in between). Next: the reverse
   engineering listed there, then 2a.
   2a first part (2026-12-10, branch gpu-ground-2a): ground_vertex 0x414ca0 in Rust
   (`src/gpu/ground_vertex.rs`), water_vertex still the game's (called from Rust).
   `--check-ground` compares the record, its grid neighbours, the cell's map bytes and
   draw_ground's globals: savestate ~1,000,000 and the demo ~1,300,000 vertices, 0 different.
   But no gain: timed in the hook (every other vertex Rust or the original, one session) Rust
   ~315 ns a vertex against the original's ~250 ns (both with water_vertex, ~100 ns of it the
   guest call); fps at the savestate, three runs each, the same within the noise (mean of
   windows 13..20: 723 / 702 / 752 against 759 / 699 / 799). The lifted code was already about
   as fast as Rust here (point 6 (c) said ~2-4 % at best); the per-vertex work is map reads
   and writes, not arithmetic. So step 2's "+15 %" is doubtful: the side effects stay per
   visited vertex in any variant; only the projection (vec_mat, the table, ~10 % of the
   vertex) moves to the GPU. Before going on, decide: (1) drop 2a/2b and take 2c's aim
   (pictures in between without game code) another way, (2) port water_vertex too and
   measure again (removes the guest call, ~1400 instructions, 15 kinds), (3) stop the ground
   work here. The hook is not on master.
   Left for step 2: the vertex work (0x414ca0, 0x415230, ~16 %), draw_ground itself, the
   other handlers (1..15 overlay, 29/30, 96..127), water (and its widescreen x test).
   For a later measurement: `mesh::take` clones each TL list per draw (a borrow would avoid
   it), and `hook::report()` per quad slightly inflates `--sample` costs.

10. The user's goal behind points 6, 8 and 9 (said again 2026-12-11): a slower computer (the
   reference) must not collapse in fights; there the dropship savestate fell to 0 fps. The
   cause was ours, not the game's cost: in a level only pictures in between are shown (the
   loop's own is held back at `flip`), and `LogicClock::frame` draws one only if it is shown
   before the next logic frame is due. A computer that needs more than a step (15 ms) for the
   logic and the loop's own drawing got no picture at all: the game ran on, the screen stood.
   Proven here with a temporary 16 ms spin per logic frame: no screenshot after the load;
   fixed (`frames.rs` `WAIT_PICTURES`: no picture in the wait, the loop's own is shown): 57 fps
   under the same load, explosion pictures fine. Normal runs unchanged.
   That fix had a trap (found 2026-12-11): the average picture time (`PICTURE_NS`) was only
   taken from pictures in between. One slow picture (the first after a cold load) set it over
   a step, the wait then drew none, the loop's own flip paced at that stale time, and nothing
   measured it again: stuck at 25 fps here (8 fps with a 100 ms value forced at the load).
   Now the loop's own picture is timed too and one picture counts a step at most: 795 fps
   after the forced 100 ms, 58 fps under a 16 ms spin per picture, 22 fps under 45 ms.
   Measuring from now on: the worst windows at the savestate's explosion (window 15 here: 3.1
   ms a picture against ~1 ms), and if possible on the reference computer, not the mean.
   There the explosion's drawers grow (temporary timers per drawer of draw_view: 0x44cb10
   from ~5 to ~380 ms per 2 s, the rest of the time outside the drawers, to be split next).
   Still open: the loop draws before its logic and that picture is thrown away whenever
   pictures in between are drawn; on a slow computer it is a whole picture's cost per step.
11. SIMD (2026-12-11, the user asked: recomp_kit is getting MMX / SSE): little gain for
   Expendable, even with CPUID reporting MMX, SSE and 3DNow!. SIMD only speeds code written
   with it; the game's x87 code stays x87 whatever CPUID says, and the lifter does not turn
   x87 into SIMD. `rtools missing`: 377 instructions in 15 functions (0x448090, 0x403cd0,
   0x444170, 0x44e270, 0x44d6a0, 0x44cf50, 0x403300, 0x403880, 0x443270, 0x442f10, 0x403090,
   0x457f10, 0x458900, 0x458710, 0x45ac30): movups/shufps/mulps/addps (SSE), pfadd/pfmul
   (3DNow!), only 20 MMX ones, all inside the 3DNow! paths. Their share: calm window none of
   them in the 25 most costly; explosion window draw_model 0.7 % (on the GPU anyway), the rest
   under 0.6 % each. Check once recomp_kit has them: report SSE / 3DNow!, measure the savestate
   with and without (the SSE paths round in single precision: the bit-exact checks then no
   longer hold).
12. Smoke trails in Rust (2026-12-11, `src/gpu/trails.rs`, spec and plan
   `docs/superpowers/*/2026-12-11-gpu-trails*`): trail_segment 0x44c600 hooked; project
   0x401f20 ported bit-exact (10.5 million calls compared), both screen bands and add_poly's
   records for flags 0x14880 (no screen-edge cull, diffuse alpha 0x7f, specular 0) built in
   Rust and appended to a TL list behind one marker per bin run, a new marker whenever
   anything else entered the bin (the order is the original's). `--check-trails` runs the
   original and compares records, bin and order: 1.2 million segments, no mismatch, widescreen
   on and off. Falls back: setting "GPU models" off, other version, other renderer,
   all-additive, x87 control word, near (a z at or below 0), far (b's int z past 0x60000).
   Gain, A/B of the same build with and without the hook (three runs each, `--sample` fps of
   the 2 s windows after the load): the two explosion windows ~690 against ~665 fps and ~417
   against ~408 (+2..4 %), the rest the same. Then rhw per end (two divisions a band, not four;
   ands 104 -> 63 ns alone) and fistp as cvtsd2si: ~700 against ~668 and ~434 against ~404
   (+5..7 %), still bit-exact (1.13 million segments).
13. Light picking (2026-12-11, `hook.rs` `pick_lights`): in the explosion each model saw up to
   64 lights (calm: 2..4) and 0x443edc ran for every one (~2.9 of the 3.5 us a model there).
   Now each light's pick key (+0x2a active, +0x46 distance squared) is written in Rust and
   only the picked ones (at most 4) run the game's 0x443edc for direction and colour; the
   others keep only their key (only picked ones are read). Keys compared with the game's for
   6 million lights, no mismatch. A/B (three runs each): worst explosion window ~435 against
   ~420 fps (+3.5 %). The picking still costs ~6500 cycles a model at 64 lights.
   Lesson: the measurement that chose trails was wrong. Temporary per-call timers
   (`Instant::now` twice a call) and counting hooks on project (2.4 million calls) cost more
   than the functions they timed, so trail_segment (~1.4 million timed calls with its bands)
   looked like a quarter of the drawing (397 ms per 2 s). Per-call timers only for functions
   called rarely; for hot small functions the sampler (`--sample`) or an A/B of fps.
14. Sprites in Rust (2026-12-11/12, `src/gpu/sprites.rs`): draw_sprite 0x462b10 (fire, sparks;
   ~780 a picture in the explosion window, ~320 calm) built whole in Rust (projection,
   corners, turn, fade, caps, add_poly's edge cull, lens flares), the quad as TL triangles
   behind a marker (trails' `append`, shared); `bin_of` knows 0x20000 (bin 0x80).
   `--check-sprites`: 5.5 million sprites, no mismatch; falls back only "near" (5..20 per
   2 s). First the floor/ceiling A/B: skipping sprites altogether gave ~+30 % in the worst
   explosion window (~405 -> ~545, spread). The port, A/B on a quiet PC (5 runs each, in turn,
   27..43 s, very steady): worst explosion window ~452 -> ~481 fps (+6.5 %), mean ~846 ->
   ~870 (+3 %). Far below the ceiling: the ceiling also skipped the quads' binning, flush and
   drawing, which the port still pays (a guess, not measured). A first A/B with OBS and
   Discord running was useless (calm windows ~650 instead of ~900): close them first.
15. The flush's triangles (2026-12-12, `gpu::hook::code_patches`): counted with temporary
   probes (per view, worst explosion window against calm): flush 347 against 130 us, our
   d3d `draw` 296 against 109 us of it; records 114 markers / 179 triangles / 62 quads against
   55 / 0 / 57; DrawPrimitive calls 352 against 111, all of 4 vertices or fewer. The flush
   0x45a020 gathers triangles for one DrawIndexedPrimitive of up to 600 vertices, but its
   record loop's end (0x45ab7a) drew what was gathered after every record: one call a
   triangle (the explosion's bins 0x14f, 0x7a, 0x17). The loop's end (0x45ab7a..0x45abe3, 105
   bytes) rewritten: gathered triangles drawn only before a quad (drawn from its record, so
   the order stays) and at the bin's last record; CD version only. Pictures as before. A/B (5
   runs each, in turn; the PC slower that day, base ~405): worst explosion window ~405 ->
   ~415 (+2.5 %), mean ~700 -> ~713 (+2 %), every run with the patch above every run
   without. Less than the ~5 % hoped: the calls saved were the cheap ones (OpenGL already
   batched them in `Render::batch`; ~0.4 us each of our per-call work).
16. Our per-call work in d3d.rs (2026-12-12): a marker list no longer copies anything (the
   draw read in place, `mesh::with_draw`, instead of a clone of its object or TL list; the
   plain triangles between markers drawn in place instead of split into new Vecs), uniform
   places found at compile time (`loc_of!`, `model_loc_of!`) instead of ~30 name searches a
   mesh draw, and a texture whose pixels are as uploaded asks DirectDraw for its stamp only
   (`ddraw::stamp`) instead of a copy of the surface's description. Pictures as before. A/B
   (5 runs each, in turn): worst explosion window ~409 -> ~438 fps (+7 %), mean ~707 -> ~729
   (+3 %), every run with it above every run without. More than the flush's own patch: the
   per-call work was worth more than the calls themselves.
17. Small per-call costs (2026-12-23, found with the sampler and a link map, `scripts/sym.py`):
   `frames::by_address` asked std's SipHash for every sprite and model (`AddrHash` now);
   `ver::at`, `Us::at` and `platform::mem` were calls across crates for every global read
   (`#[inline]`); a Box a sprite (`sprites::Plan::Drawn` holds the sprite itself); TL lists
   freed and grown again every picture (`mesh::SPARE` keeps their room). A/B (4 runs each, in
   turn; one run whose load came late left out): worst explosion window 405, 411, 402, 394 ->
   484, 487, 457 fps (+17 %), mean ~641 -> ~698 (+8 %). The sampler: `--sample-raw` appends
   every 2 s window, `--sample-deep N` names up to N of our own callers.
18. Pictures in between without game code, first version (2026-12-23, switch `--replay`, off
   by default; PLAN.md point 2 has what is left). `d3d.rs` can record a picture where it meets
   GL (`record_start` .. `record_end`: every clear, batch of TL vertices and mesh draw with its
   state, `Recording`) and draw it again (`replay`). `frames.rs`: at the wait's start the
   frame's own `draw_view(2)` and `end_scene` run once, for real (no `Statics`), recorded; the
   loop's own `draw_view` after the wait is skipped (`SKIP_OWN`: it would draw the same again);
   each picture in the wait is a replay shown by `d3d::show_replay` (paced as a flip).
   The camera: the TL vertex shader takes a world vertex (sz at or beyond the near plane and
   rhw = 1 / (sz + 0.018), which the HUD's vertices (sz 0.00001) and the rain's are not) back
   into the world by the recorded camera and projects it from the camera between the last two
   frames (`mesh::View::mix`, read by `gpu::hook::view`), as `VS_MODEL` projects; mesh draws
   get that camera. Objects: `Recording::follow` finds each mesh draw in the frame before's
   recording (same vertices of the same mesh, a character of any animation frame; the same
   turn in the picture first, else the nearest within `REACH`), `replay` mixes place and
   matrix. Checked by pictures at the savestate, standing and walking, against the old way:
   the same scene, HUD in place. Measured (savestate, 2 s windows): worst explosion window
   ~480 -> 1117, 1175, 1297 fps, mean ~700 -> 1402, 1433, 1690 (the old way's numbers from point 17's build).
   Only with "GPU models" on and the CD version; a recording DirectDraw wrote pixels into is
   not replayed (the old `picture` then).
19. Sprites and smoke trails in between (2026-12-23, with `--replay`): a TL vertex carries the
   way back to where it was in the world a logic frame before (`Vertex::back`, attribute 5;
   `mesh::append_tl_from`, kept beside the lists by draw id), and `VS` adds it times (1 - t)
   before it projects from the camera of now. Who was where: `trails::Places`, by a key that
   names the thing, for the frame being recorded and the one before (`frames::frame_number`;
   not the pictures' count: `end_scene` runs twice a frame now). Sprites: the caller and the
   address of the place (measured: 65..90 % of the sprites come from 0x462381 with a place
   that is not on the stack, ~96 % of those asked for are found again; 0x4623fd's do not
   move). Trails: an end by the caller (one call site a segment) and the caller's registers
   that name the trail, found by trying each: esi in draw_fading_trails, ebp and edi in
   draw_objects_a (93..99 % found; all four registers: 8..74 %). A first guess was wrong: a
   trail's points do not move on by one place a frame, a trail left behind drifts as a whole
   (seen: -4, -8, +2.3 a frame). Further than `REACH` or a key twice in a frame: not moved.
   `--sample` shows "found again for in between: n of m". Pictures at the savestate as
   before; fps with `--replay` as in point 18 (worst window ~1250), without it the same as
   before (two runs each in turn: 454, 482 against 482, 458).
20. Vsync's pace from rust_pod_gold (2026-12-23, its issue #22; the user: 120 Hz with vsync
    was not smooth, the limiter alone was): the display's own refreshes (`vblank.rs`, a
    thread on `D3DKMTWaitForVerticalBlankEvent`) instead of the compositor's, each picture
    with its refresh (`Pacer::pace_on`, `Turns`), the pace never left to the driver
    (glFinish after a vsync swap, or one picture kept ready in fullscreen from 100 Hz on,
    `gl::set_queue`), `LogicClock::frame` starts half a period earlier. Savestate, window on
    a 120 Hz display: 120 fps, 1 % low 8.35 ms, longest 8.4 ms; menus 60 as before.
    Fullscreen (the kept picture) is for the user to look at. "Smooth motion" on by default.
21. Triple buffering (2026-12-28; the user: the fps halve with vsync), a setting under VSync
    (F10, launcher, `TripleBuffering`, `--triple-buffering`), off by default. The halving was
    ours, not the driver's: `frame_limit::period_on` rounded 1.25 x the drawing time up to whole
    refreshes, and the picture kept ready (`gl::set_queue`) went off just then. On: not rounded,
    a picture always kept ready, also in a window and below 100 Hz. Savestate, 240 Hz, 4 ms
    added to every picture: vsync off 187 fps, on 120, with triple buffering 197 (two runs,
    longest picture 23.6 and 8.3 ms). With the GPU slowed instead (fullscreen, 240 Hz, where a
    picture was kept ready before too) no difference beyond the noise (185, 198 against 186,
    213). Not tested: a slow GPU below 100 Hz, the user's Intel laptop.
22. `--background` took the focus after all when Fullscreen was saved (2026-12-28): winit brings
    a window made fullscreen to the front whatever `with_active(false)` says (it even presses
    Alt). Now a window without a frame as large as the second monitor. Checked: the foreground
    window polled for 45 s, never ours. In two later runs it was in front for a while (seen, not
    explained; perhaps the window in front closed): WS_EX_NOACTIVATE set too.

## Port

- [x] launcher (`launcher/`, as fcop's, look after the main menu): CD image, the F10
  settings, steering, backups; Play hands the image over (`--image`, a .cue's first FILE)
  and closes. Tested: the settings read from registry.txt, an empty folder installed from
  the .cue by `--image`, the demo runs. Not yet: Play clicked by hand, Linux.

- [x] launcher Install (as recomp_kit's): the game program with `--image`/`--from` and
  `--install` sets the game up with its start window and ends (exit 0); the launcher waits
  on a thread, then reads the installed game's settings. No Save button: a change is saved
  at once (compared with what was read or saved last, so opening writes nothing). Tested:
  Install clicked in an empty folder with the GOG folder chosen, 79 files, the options shown.

- [x] launcher tidied: tabs General, Video, Audio, Controls (gamepad and mouse), Backups; the
  game's own options in config.txt edited beside the port's (`files::read_config`,
  `write_config`: only the value between the brackets changes). Keys and values from the
  game's menus (video 0x426df0 / 0x427540, audio 0x4279f0 / 0x427df0, save_config 0x40afa0):
  GameDifficulty 0..2 (Beginner, Normal, Expert), ApplePieMode (gore), FilterMode (0 none, 1
  bilinear, up to [0x5339fc]), LensflareMode, CoronaMode, ShadowStyle (0 disk, 1
  projected), VideoTexture, BumpMapping (the ground's tracks, 0x412200), DetailLevel 0..2,
  Sound_Attempt, 3D_Sound_attempt (off without sound), Audio_mastervolume and
  CD_Audio_Volume 0..100 in steps of 5 (the music, a Miles sample, no louder than the
  master). Left out: the gamma (DisplayGamma*, 66..508, shown as v * 100 / 255 %: the menu
  only offers it with DirectDraw gamma, [0x5339f4], which ours has not), Speaker_Setup 1..5
  (headphones, mono, quad, stereo, surround) and Speaker_Orientation 5..180 (our Miles has
  no speakers), FrameScaling (the port keeps it 0), MistMode, LightingMode, PolyBBMode (in no
  menu). The port's "Env. bump mapping" is now "Matrox bump mapping" (F10, launcher; the
  value still EnvBump), so it is not taken for the game's own BumpMapping.

- [x] GOG version: go_start.exe (an earlier build) through the address map
  `data/map-gog.txt` (rtools vermatch); setup copies an installed game folder (`--from`, or
  a GOG folder found in game_files: the loader go.exe kept as go.exe.loader; a game's files
  straight in game_files, CD's or GOG's, moved into game_files/Expendable); the launcher
  chooses a CD image or a game folder. Tested: copied from H:\Games\Expendable into an empty
  folder, intro, menu, level 1 with widescreen and HUD. Not yet: Play clicked by hand, Linux.

- [x] second GOG version ("GOG 1999-07"): another go_start.exe (built 1999-07-14, later than the
  CD's, for the Matrox G400), map `data/map-gog-1999-07.txt`. rtools vermatch took no address
  past the reference's image end for one (this EXE is 0x88000 bytes larger): the range now
  covers both EXEs. Checked: 166 of our data addresses agree with the instructions using them
  (not 0x7c30c8, GPU models only). It draws environment bump mapping (stage 1 op 22/23 with a
  V8U8 texture, stage 2 the reflection): first left out, now drawn (see the next point). Its own
  crash at "Exit to Windows" (0x4097ab, wrong field released) is patched in main.rs. Tested:
  set up in game_files, menu, demo, level 1 played by script, exit.

- [x] GOG 1999-07's environment bump mapping (the Matrox G400's): stage 0 the surface, stage 1
  BUMPENVMAP (22) with a 256x256 V8U8 map (DDPF_BUMPDUDV, du 0xff, dv 0xff00), the matrix in
  stage states 7-10 (level 1: 3.2 or 4.0 on the diagonal, 0 off it), stage 2 the reflection
  (ADD or MODULATE4X, texture coordinates 1, clamped by D3DTSS_ADDRESS 12, which now sets U
  and V). `d3d.rs`: bump maps go up as 128 + 128 * offset in red and green (`dudv`), FS's
  second stage is then stage 2 with its coordinates moved by the turned offsets (`bump`,
  `tex2`); luminance (23) scales its texture. Level 1: the light pools on the wet street
  ripple; nothing else changed (difference picture against the build before), fps alike.
  `--d3d-log` now logs stage state changes and bump map uploads. The vertices' second set is
  stage 2's then (it was stage 1's, the offsets' set 0).

- [x] environment bump mapping for every version (`src/envbump.rs`, `d3d.rs` `EnvBump`; setting
  EnvBump, default on: F10 "Matrox bump mapping", the launcher; its strength
  `EnvBumpStrength` 10..100 %, default 100 (50 until 2026-12-24), mixes the result with the plain picture in the
  fragment shader, `env_light.x`; 100 % as the G400 drew it, felt too strong, `--env-bump off`). Which faces:
  flag 0x10000000, set by opcode 1's face handler (0x4458b0, at 0x445b81) for objects drawn
  with the second UV set ([0x548520], the GPU path's "second-uv" fallbacks); the triangle
  binner 0x458db0 puts them into bins 0x148 + page only with [0x1187dd4] (the CD: 0; the G400
  version draws those bins with the effect, the CD plainly at 0x45a902). Ours: the hook on
  0x458db0 marks the record it stored (diffuse alpha 0xfe, `ENV_BUMP_MARK`), `draw_vertices`
  splits a draw into runs of marked and unmarked triangles (a bin mixes them), puts 0xff back
  and `pipe()` adds the stages (replacing the game's own second stage, as the G400 version's
  bins do; opaque with depth writes, the water added) for the texture's registration
  (load_texture 0x4575e0 hook: slot -> env map, op, matrix, light scale; heights from
  `envbumps\<file>` or the texture's grey). The env map lies over the 640 x 480 screen at
  (x + light x * s, y + light y * s) (the G400 version's 0x457970, in `VS`); the light and the
  water's matrix are springs stepped in ground_animate (as its 0x458270). Without
  `pcx\emap*.pcx` (CD, GOG 1999-04) look-alikes are made. Tested in level 1: CD and GOG
  1999-04 change the same places as the G400 version's own drawing (the gun pickup shines,
  the light pools on the wet street ripple, the hovering ship stays), CD fps alike.
  The flag is the object's level data bit (+0x14 bit 0x20, << 23) put in [0x548520] by the
  object loop 0x42f100; the G400 version sets it for the one-colour pass (draw_model_2) too,
  the others not: the hook on draw_model_2's entry 0x44e260 does it from the loop's object.
  First tried keyed by texture (every face of slots 0x10..0x1f, env map at the texture's UV):
  wrong faces, wrong look. Not yet seen: walls with it (level 1 has few marked objects).

- [x] the G400 version's water for every version (`envbump.rs` `water_kinds`, `add_quad`; with
  "Matrox bump mapping" on and config.txt's MultiTextureMode the bump flag, [0x4a5bd0]). The
  G400 version makes every water kind but 1..5 and 9..12 kind 8 when a level is loaded (the
  loop at its 0x422a45 over the map at [0x1d46980], the high nibble of a cell's byte): level
  1's cloud mirror (kinds 6 / 14, page 0xf, flags 0x16881) becomes the animated water (page
  0x1e, tiles by the cell's +0x60 & 0x3f). It gives kinds 1..4, 8, 9..12 the flags 0x100040a1
  (the others 0x10881) and its add_quad never hands a quad with the bump flag on whole: two
  triangles for the binner, which bins them for the effect. Ours: the map changed once a
  logic tick (stateless, so a savestate's map too; turned off, the next level has the old
  kinds), a hook on add_quad 0x458570 for the water template 0x1c6e5e0 (flags, specular
  0xff000000: the template's is another quad's, two triangles through add_tri 0x4599d0). The
  tiles' tables differ: the G400 version's last tile of a row starts at 95.5 / 256, the
  others' at 96.5, which showed as bright lines between the rows of tiles (corrected in the
  hook). Checked at a savestate beside level 1's water against the G400 version's own picture
  there; fps alike (1350 with, 951 without, one run each). Dead ends: the GOG folder's
  `<level>efm.raw` / `<level>obm.dta` (no EXE names them), 0x4a5bd0 taken for a level's flag.

- [x] setup from the CD or a CD image (`required`, `video_marker`): go.exe, bdf, fxb, fmv lie
  on the CD, the rest only in data1.cab (groups: one per language, "Program Executable
  Files"); `cab_left_out` leaves every language but English out, and `from_cab` takes the
  EXE from beside the cabinets (`exe_beside`). Tested in an empty folder from the .bin and
  from a copied CD: intro, menu and demo run. Worth bringing to recomp_kit.

Partly done (the open rest is in PLAN.md):

- [ ] high resolution, widescreen, settings: the settings menu (F10, `Game::options` in
  `main.rs`) has the page Display: fullscreen, resolution, anti-aliasing, textures, vsync,
  max FPS, frame rate display, saved in `registry.txt`. Direct3D (`d3d.rs`) got MSAA (a
  multisampled framebuffer, resolved into `color` before it is shown or read) and the
  texture filter (Original bilinear, trilinear, anisotropic). Tested in the demo: the menu
  opens and closes, the level plays on, MSAA smooths edges. Still open: gamepad page.
- [ ] widescreen (Hor+, setting "Widescreen", on by default): the projection (0x1febc5c,
  one table for x and y, centre 0x20abc6c / 0x20abc58) stays; `d3d.rs` draws the 3D wider
  than 640 columns at the same scale (`Render::wide`, the game's columns in the middle,
  only while `draw_view` ran in the last 250 ms: `d3d::wide_view`), so the HUD and the 2D
  stay in the 4:3 middle and menus 4:3. What the game left out beside the screen
  (`src/wide.rs`): bodies within 10400 of the camera (wider while `collect_visible` runs),
  the ground grid's box (0x40f460, corners x times the ratio times 1.3), the ground quads'
  x test in 0x416680 (patched out). Tested in the demo at 1920x1080: the street and walls
  reach the edges, HUD and text in the middle; 21:9 runs. The ground grid is cut to the
  room of its vertex store (64 by 64, 0x1d469a0) keeping the original's cells (cut evenly,
  the far rows and the fog went; 0x40f460 is called twice, the stack put back between), the bodies' square to the
  visible list's room (296, 0x1bc2320: three times the square overran it and crashed).
  Wrongly first called the level's own emptiness: the user saw geometry vanish at the same
  place while walking. It was `draw_model`'s sphere test (0x44450c: screen x -250..890,
  12000 from the camera), widened while wide (`model_bounds`). The bodies' square only in
  pictures in between (`frames::in_between`): the loop's own lists are read by the logic
  (0x435250 from 0x43ffb4), and an unbounded square crashed there.   The "sphere" the user saw (walls, signs cut beside the 4:3 picture, everything ended
  there; wrongly called the level's end a second time, until a sign showed up a step later):
  the renderer leaves out every polygon whose corners all lie left of 0x548878 or right of
  0x118778c (0x459a20 and the clipping 0x457f10/0x458710/0x458db0), the screen's edges set
  once with the display mode (0x45e2b0); widened while a view is drawn (`screen_edges`).
  The background is the game's own clear colour (the fog's) also when wide: it was black
  while the sides were wrongly thought empty, and then the fog ahead was missing. Open: switching it in the pause
  menu and the window size while a level runs, aim/markers.
  HUD at the edges (GUIDE 8c point 3): while the HUD is drawn (0x4193f0), every text
  (0x464280) and picture (0x464030) whose x (first argument, a float in the 640 columns)
  lies in the left or right third is moved by 320 * (ratio - 1) to the picture's edge; the
  middle third (time, weapons, "DEMO MODE") stays. The level's briefing text (bottom left)
  goes with the left side. Tested in the demo at 1920x1080. Not checked: split screen.
- [ ] gamepad (`src/pad.rs`): the game asks `key_down` (0x40ad00) for control codes (below
  0x100 keys, 0x100... joystick 1, 0x138... joystick 2) from the players' tables (0x49d768,
  0x49d790, ten each: forward, backpedal, turn left/right, fire weapon, strafe, grenade, switch
  weapon, sidestep left/right). Pad 1 plays player 1, pad 2 player 2; keys still work; the
  game's own joystick codes answer only through these pads (else one pad played both
  players). F10 page Gamepad: Steering (Original: tank controls, left stick forward/back and
  sidestep, right stick and D-pad turn; Modern: run where the left stick points, facing that
  way, strafe held keeps the facing; Twin stick: left stick moves, right stick aims; Twin stick
  turning: left stick moves, right stick sideways turns, faster the further, a full turn in 1 s) and the
  buttons of the six actions (registry PadSteering, PadMap). The modern ones set the player's
  facing (+0x32, a word) and forward/backpedal bytes (+0x1fe...) before the players' update
  (0x41ea20, structs 0x20e bytes at 0x1c70aa0) and swap the facing for its move call (0x402240:
  x += sin(yaw) v, z += cos(yaw) v); stick directions are seen from the camera (0x1f296a2).
  Running forward the game's speed (+0x40) goes up to 30, backpedalling down to -24, 2 a
  frame: a change between them near a right angle braked through 0 (the hero stuck), so the
  speed's sign is turned with the change, with hysteresis, and backpedalling moves at 30/24.
  Outside a level pad 1 is keys for the menus (D-pad arrows, A Enter, B Escape). Tested with
  the scripted pad: menus to level 1, all three steerings (facing and way in the log, shots
  firing right while running left). Open: test with a real pad; analog speed; the game's
  Controller setup no longer binds pad buttons (the page does).
- [x] mouse (2026-12-12, `platform/dinput.rs`, `window.rs`): the game never calls ShowCursor;
  it reads DirectInput's mouse (SetCooperativeLevel 5, EXCLUSIVE|FOREGROUND, 0x453b21;
  GetDeviceState 0x453b80 into 0x548550...; 0x441850 adds the motion up, the buttons go to
  0x1b33658..., control codes 0x126..0x129 = mouse buttons 1-4 in `key_down`). It also takes
  WM_LBUTTON*/WM_RBUTTON* in its window procedure (0x1b31488, 0x1b31480). Two faults: the
  cursor flew over the screen (only ShowCursor caught it; now an exclusively acquired mouse
  hides it and keeps it in the window, `window::mouse_exclusive`), and no motion arrived (the
  game acquires the mouse before every read, and our Acquire cleared the gathered motion each
  time; now an acquired device stays as it is, DI_NOEFFECT, as DirectInput does). Tested with
  scripted clicks in a level: the game gets the motion and button 1. Tested by hand
  (2026-12-12): the real mouse turns the player (0x41f876: facing 0x1c70ad2 += motion x * [0x4a4d64],
  96). Left over: the game reads only the mouse's x for turning; a mode (flag 0x40000 in
  [obj+0xbe], 0x46b1ef) reads both axes but takes an axis only when the other moved in the same
  frame (an original fault).
- [x] releases v0.1.0 to v0.2.2, by tag `v*` (`.github/workflows/build.yml`)

## Learned

(what was found out and why, dead ends included)

- The CD (US OEM, eight languages) has the EXE loose (`go.exe`) and everything else in
  InstallShield 5 cabinets (`data1.cab`: "Program Executable Files" plus one group per
  language). `fmv/`, `fxb/` and `bdf/` lie loose on the CD; the game reads them as
  `x:mv\...` (x: the CD drive). Setup handles either an EXE on the image or one in the
  cabinets, not this mix: for now the game folder was put together by hand (`rtools iscab
  --extract`, then the English group and go.exe over it). Setup has to learn the mix (section 4).
- The movies come twice: `.bik` (Bink) and `.fmv` (Smacker, `SMK2`).
- Direct3D 6 (`IDirect3DDevice3`), DirectDraw, DirectInput, DirectPlay (DPLAYX ordinals 1, 2),
  Miles, Smacker, Bink. The game has SSE (Pentium III) and 3DNow! paths chosen by CPUID.
- Registry: `HKLM\Software\Rage\Expendable\Options`. Options also in `config.txt`.
- The EXE's data section is 30 MB (the image ends at 0x216f000): the kit's heap started at
  0x1000000, inside it, and overwrote the game's globals. The heap now starts above the EXE.
- The game asks the primary surface for IDirectDrawGammaControl and copes without it.
- Demo crashed in draw_model 0x44d6a0 (depth bucket index of -2e7): its stack-argument entry
  0x44d690 loads a float with `fld` and runs on into 0x44d6a0 without a jump. The lifter
  wrote the x87 register cache back before jumps and branch targets, not before running on
  into the next function: the float was lost. Fixed in `lift.rs` `emit` (test `x87_fall`).
  Worth bringing to recomp_kit.
- Function pointers in a packed table (0x4b123c, entries 0x2b bytes apart) lie at odd
  addresses; discovery looks for code addresses in data at 2-byte steps. The table's
  entries are seeds in `main.rs` `functions`.
- Frame brake (`game_loop` 0x421eb0, 0x422c91): the game measures the frame with GetTickCount
  against `frame_start` 0x1c2df44 and waits at least 15 ms (32 ms if 0x538af4 is set, 30 ms if
  0x5485cc is set, 50 ms in the demo). The time step `frame_ms` 0x1c70a84 is the elapsed time
  rounded down to a multiple of 15 ms (15..499), the rest carries over. So the logic runs in
  whole 15 ms steps: the demo at 45 ms (22 fps), level 1 at exactly 30 ms (33 fps).
- The sampler (`SAMPLE=1`) only started for Glide games: now also at the first DirectDraw
  Flip (`ddraw.rs` `s_flip`). Worth bringing to recomp_kit.
- Switches were environment variables (`EXPENDABLERUST_...`); now command-line arguments
  (`--shot`, `--input`, ...: `config::arg`), as recomp_kit's GUIDE section 0 asks. Worth
  bringing to recomp_kit (its PLAN, Next 0).
- `scripts/sheet.py` needs Pillow: run it with `python`, not `python -I`.
- Widescreen water (2026-12-17): the water surface's quads (0x416680 part B) were left out beside the 4:3 picture by their own x test (0x416a30 / 0x416a71), so level 1's water ended far from the player. Patched out like the ground's (`wide::code_patches`; GOG 1999-07 has other jump distances). Confirmed by the user.
