# Smoke trails behind a marker — design

PLAN.md point 12.1, first part. Approved approach: "b" (2026-12-11).

## Intent

The user's goal: a slower computer (the reference, Ryzen 2700X class) must not collapse in
fights. Measured at the user's savestate (2026-12-11, temporary timers, 2 s windows after the
load): in the explosion window draw_view takes 1613 ms for 563 pictures, and trail_segment
(0x44c600) 397 ms of it: ~845 segments a picture, ~0.8 us each. The missiles' white smoke
trails are a quarter of the drawing in a fight. This design takes that cost out of the game
code.

## Goals

- trail_segment's work (both ends projected, two crossing screen bands, two add_quad) done
  in native Rust, its quads appended to a TL list drawn behind one marker per bin and flush,
  the ground's pattern (`src/gpu/ground.rs` `draw`, `mesh::register_tl`, `hook::insert`).
- The same picture as the game's: the quads as add_quad / add_poly would put them into the
  bin, checked bit for bit by a `--check-trails` switch (as `--check-ground`).
- Measured afterwards at the savestate's explosion window: trail time (temporary timers as in
  PLAN.md) and the window's fps against before. Success (my call): trail time under 50 ms per
  2 s (from 397), the window's fps not lower, the calm windows unchanged. Approach "a" is
  considered only if trails still cost over a tenth of draw_view there; projecting stays a
  function of its own (`project`), separate from building the records, so "a" can replace it.

## Non-goals

- The projection in a shader (approach "a"): only if the Rust build still shows in the profile
  afterwards.
- Trails moved in the pictures in between (point 12.2).
- Sprites (draw_sprite 0x462b10) and the other callers of screen_band 0x4022a0: later, maybe
  with the same pattern.

## Anti-goals

- A different look: trails thinner, thicker, shifted or sorted differently against the rest.
- Any trail lost: what the hook does not handle runs the game's own function.

## Constraints

- CLAUDE.md: game addresses as `Us(..)` through `.at()`; nothing derived from the EXE in git;
  clean Rust first.
- The switch "GPU models" (F10, launcher, `--gpu-models off`) turns this off too, and
  `hook::formats_hold()` (another game version) too. No new menu entry.
- Everything runs on the game thread (mesh's registry is thread-local).

## How the original works (found 2026-12-11)

trail_segment 0x44c600, called 8 times per object by draw_objects_a 0x44cb10 and by 0x44c260.
Arguments (the symbols.txt line was partly wrong; correct it): eax point a, edx point b (3
floats each), ecx colour at a, ST(0) v at a (popped? the builder checks), stack [ebp+0x14]
colour at b, [ebp+0x18] half width (int, world units), [ebp+0x1c] sprite type index (table
0x4b91e0, 0x1c bytes an entry), [ebp+0x24] v at b (float). Plain ret.

It fills a quad record (the one add_quad 0x458570 reads) on its stack, ebp-0x148:

- +0x00 x[4], +0x10 y[4], +0x20 z[4], +0x30 u[4], +0x40 v[4], +0x50 flags 0x14880,
  +0x54.. colours (corners 0, 1: ecx; 2, 3: colour b), +0x74 0x30000000, +0x84 page (type
  entry byte +0x18), +0x85 corner count 4. The builder maps the rest of the record from
  add_poly.
- u: corners 0 and 3 T0, corners 1 and 2 T0 + K1 * T8 (T0, T4, T8, T12: the type entry's
  floats at +0, +4, +8, +0xc; K1 float 0x216d964, K2 double 0x216d95c).
- v: corners 0, 1 T4 + K2 * T12 * (1 - v_a); corners 2, 3 T4 + K2 * T12 * (1 - v_b) (as the
  x87 computes it: K2*T12 + T4 - v*K2*T12).
- Band 1: a and b projected by project 0x401f20 (out x, y, z). z_a := float_to_int(z_a) *
  [0x216d958], z_b := float_to_int(z_b) * [0x216d954]. s := scale[int z_b] * half width, scale
  the table 0x1febc5c (`PROJ_SCALE`) indexed by b's int z for both ends (the original's
  choice; kept, so the check can be exact). Corners: (x_a, y_a - s), (x_a, y_a + s),
  (x_b, y_b + s), (x_b, y_b - s), z (z_a, z_a, z_b, z_b).
- Band 2: a and b projected again (same result), z scaled by [0x216d950] and [0x216d94c]
  instead; corners (x_a - s, y_a), (x_a + s, y_a), (x_b + s, y_b), (x_b - s, y_b).
- Each band: screen_band 0x4022a0 (record, entry edi). With flags 0x14880 (neither 0x10 nor
  0x8) it only calls add_quad. add_quad: when any corner's z is <= 0 (as an int) the near
  split path through the table 0x4b2b28 (or the quad is dropped when all are beyond the far
  value [0x4b1d58]); otherwise add_poly 0x459a20 (screen-edge cull, the bin's record).
- The dead stores of world y +- width at the start are a leftover: ignored.

## Design

### 1. The hook

`src/gpu/trails.rs`, hooked at 0x44c600 in `hooks.rs`. It reads the arguments, the type entry
and the camera, computes both bands in Rust, and:

- any corner with z <= 0 (the near split path) or any other case it does not know: runs the
  game's own trail_segment (`call_original`), nothing written before;
- a band add_poly would cull: nothing for that band;
- otherwise the band's two triangles (corners 0, 1, 2 and 0, 2, 3, as `ground::build` makes
  them) are appended to the TL list of the band's bin for this flush and picture, a new list
  with its marker (`hook::insert`) when there is none. The bins' map is the ground's
  `LISTS`, keyed by bin, sized for every bin (not 32).
- The order in the bin stays the original's (my call): flags 0x14880 go to bin 0x60 + page,
  shared with draw_model_2's blended faces (0x10800), and blending may depend on order. So a
  list is only appended to while its marker is still the bin's last record (the bin's count
  as it was right after the list's last append); anything else entering the bin in between
  (a model face, a fallen-back segment) starts a new list and marker. One object's 8 segments
  come one after another, so this costs few extra markers. `--check-trails` compares the
  order too (where each band would land in its bin).

Then it leaves as trail_segment does: return address popped, the registers the callers rely
on as the original leaves them (the builder checks the two callers), x87 stack as on return.

Cases that fall back: setting off, other version, the other renderer (0x7c30c8), all-additive
(0x55bd00), an x87 control word other than 53 bits to nearest, the near split path.

### 2. project in Rust

project 0x401f20 ported to Rust exactly (104 instructions): the point minus the camera
0x20abc60, turned by the camera's angle words through the tables 0x1f6bc40 / 0x212bca0, the
1/z table 0x1fabc60 index clamped 0xd11f..0x12edf, plus the screen centre. f64 arithmetic in
the x87's order with 53 bits to nearest gives the x87's results; float_to_int at the current
rounding (to nearest).

### 3. add_poly for flags 0x14880

What add_poly 0x459a20 makes of the record for these flags (rhw, uv from page and u/v, diffuse
and specular from the colours and +0x74, the widescreen x offset, the screen-edge cull) built
as `ground::build` does it for 0x40a1. The builder reads add_poly for this flag set; a shared
helper with `ground::build` if it falls out naturally.

### 4. Check

`--check-trails`: the hook runs the original and compares the bin records it added with what
Rust would have appended (as `ground::check`), counts matches and mismatches every 2 s with
the first mismatch's values. Done when a savestate run has no mismatches.

### 5. Counts

`--sample` line "gpu trails: drawn, culled, fallback: <why counts>" as the ground's.

## Order of work

1. project in Rust with a unit test against hand-computed values, then the check against the
   game's project (temporary, inside `--check-trails`).
2. The band record and add_poly for 0x14880; `--check-trails` without mismatches.
3. The marker lists, the hook on; pictures at the explosion on and off compared (contact sheet).
4. Measure: trail time and the explosion window's fps, before and after; PLAN.md / DONE.md.
5. symbols.txt: trail_segment's arguments corrected, add_quad's near path, the record layout.

## Left to the builder

- The exact record layout beyond what is listed, and add_poly's handling of 0x14880.
- Whether ST(0) is popped by trail_segment, and which registers its callers need kept.
- Sharing code with `ground.rs` (build, LISTS) or keeping trails separate.
