# CLAUDE.md — Expendable in Rust

Hand-over for future sessions. What is open: **PLAN.md** (keep it current); what is done, with
its measurements and dead ends: **DONE.md** (move finished points there).

## Goal

A native port of Expendable (Rage Software, 1999) with recomp_kit: the player's own EXE recompiled to native
code (Cranelift), Windows and DirectX in Rust (`win32` crate), playable on Windows and Linux.
Only code is shared; players supply their own game files. **Never commit anything derived
from the EXE** (translated code, extracted data). `game_files/` is git-ignored. Function
boundaries (`data/functions.json`) and our notes by address (`data/symbols.txt`) are fine.

## Rules

- The user speaks German (answer in German), is new to reverse engineering (plain words, a
  recommendation rather than a survey) and watches usage limits (short sessions).
- Confirm before anything outward-facing or destructive (pushing, deleting).
- No Co-Authored-By or other AI attribution in commits. Never run cargo fmt.
- Clean Rust first, performance later.
- The GPU is never the limit with this old game: a low frame rate is CPU side (game code,
  our code, draw calls, driver). Measure (recomp_kit GUIDE 8a).
- Better than the original: glitches are fixed whether or not the original has them.
- No environment variables for what is tested by hand (cheat keys: Cargo feature
  `cheats`, never in a release; settings: menu or registry). Replay recordings with exactly
  the settings they were made with.

## How it works

- The framework, copied from recomp_kit into `crates/` (`recomp`: discovery, lifter, JIT,
  runtime; `win32`: the Windows layer; `tools`: `rtools`). This project's own copy: change it
  freely, with a test for the lifter (`crates/recomp/tests/`). recomp_kit's docs/GUIDE.md is
  the way through a new port, docs/LESSONS.md the known traps. A fix that other games need
  too: also into recomp_kit (ask the user).
- `src/main.rs`: `Identity` (names, paths, registry key, CD) and `impl Game` (functions,
  self-modifying code, hooks, extensions).
- `src/hooks.rs`: game functions replaced by Rust (`call_original` runs the game's own).
- `src/gpu`: draw_model, draw_model_2 and draw_character on the GPU (`hook.rs`: hooks that
  put one marker triangle a model group into the game's state bins, `d3d.rs` draws the
  registered mesh in its place; `model.rs`: D3DM parsed and uploaded once, a mesh cache
  emptied at a level start or savestate load). Off: the F10 setting "GPU models" (launcher
  too) or `--gpu-models off` for tests; a game version whose data formats differ falls back by
  itself (one log line). `--sample` counts what still falls back. `trails.rs`: the missiles'
  smoke trails built in Rust behind markers (same setting; `--check-trails` compares with the
  game's records). Measure gains by A/B fps or the sampler, never per-call timers on hot
  functions (DONE.md point 12).
- `src/envbump.rs`: the Matrox G400 version's environment bump mapping for every version
  (setting EnvBump, shown as "Matrox bump mapping": F10, launcher, `--env-bump off`; not the
  game's own BumpMapping, the ground's tracks): faces marked in the triangle binner
  0x458db0, stages added in `d3d.rs` `pipe()` (`EnvBump`). DONE.md has how it was found.
- `data/symbols.txt`: what we know about the game's functions and data, by address.
- Switches are command-line arguments of the EXE, never environment variables (recomp_kit
  GUIDE section 0): `--name value`, `--name=value` or `--name` alone; the game folder, if
  given, comes first. `--trace-api` every import call, `--trace-msg` window messages,
  `--watch` where the game is every 2 s, `--shot file.png` screenshots,
  `--input "5000:click@320,240 8000:Enter"` scripted input (`--input @file.txt` from a file),
  `--record file.txt` records input, `--no-video`, `--window 1280x960`, `--count file` calls
  per function, `--background` (no start window, game window off the main monitor),
  `--d3d-log` (Direct3D calls and draws), `--dd-log` (DirectDraw surfaces and blits),
  `--ail-log` (Miles calls), `--replay` (pictures in between drawn again from the frame's
  recorded picture, without game code: a test, PLAN.md point 2; the player's setting "Smooth
  motion" in F10 and the launcher, on by default, `--replay off` for tests), `--check-redraw` (may the pictures in between leave drawing's
  own data as drawn? `src/redraw.rs`). Parsed in `crates/recomp/src/config.rs` (`arg`, `arg_on`).
- Players' reports: the game writes `expendable_rust.log` beside the program (Windows: when
  started without a console; Linux: the launcher sends its output there). At the start
  "system:" lines (version, OS, CPU, memory, the port's settings, OpenGL's driver,
  `platform/sysinfo.rs`), then every 10 s a "perf:" line (fps, 1 % low, longest frame, frames
  over 50 ms, level or menu; `stats.rs`). The launcher's "Detailed performance log" adds
  `--sample` (where the time goes, every 2 s; also shows the fps display).
- Cheat keys (`cargo build --release --features cheats`): Shift+F5 slow motion, Shift+F6
  scan, Shift+F7 savestate save, Shift+F8 load (one slot, `game_files/Expendable/savestate.bin`,
  only in a level; `--input "40000:save"` by name), Shift+F9 `win` (level won), Shift+F11 `end` (end video, the game's own cheat DUNKY). `--record` saves at each level's start.
- Settings the player keeps (fullscreen, resolution, MSAA, textures, vsync, max FPS) are the
  port's menu (F10), saved in `game_files/Expendable/registry.txt`. A test that changes them
  saves them: put them back afterwards.
- Scripted test run (from the project folder, Git Bash):
  `timeout 60 ./target/release/expendable_rust.exe --background --shot 'shots/s{t}.png' > run.log 2>&1`
  then look at a contact sheet (`python scripts/sheet.py shots sheet.png`, 24 pictures)
  rather than every picture (they cost tokens).
- Speed: measure at the user's savestate (cheats build, `--input "3000:Escape 7500:Enter 9000:Enter
  10500:Enter 12000:Enter 13500:Enter 25000:load" --sample`, no `--shot`: screenshots stall the
  game thread), the scene checked by picture first; replays of recordings diverge. DONE.md point 6.
- Into the demo (a level, no input needed): `--input "3000:Escape 6000:Escape
  9000:Escape"` skips the intros; idle in the menu, the top scores come at ~11 s, the demo at
  ~16 s. A crash: add `--sample`, the message then names the guest instruction
  (`rtools dis game_files/Expendable/go.exe <function>`). Values inside a function: a temporary
  hook in `src/hooks.rs` that prints them (`eprintln!`), then `git checkout src/hooks.rs`.
- Where the code for this game's libraries lives (all in this project's `crates/win32`, worth
  bringing back to recomp_kit once they hold up): `platform/miles.rs` (Miles Sound System),
  `platform/d3d.rs` (Direct3D 6 on OpenGL), `platform/ddraw.rs` (DirectDraw 4 added),
  `platform/module.rs` (MSS32.DLL as a system DLL), the heap start in `platform/mod.rs`
  `run_game`.
- Launcher: `launcher/` (crate `expendable-launcher`, its own workspace with egui 0.38, as
  future_rust_cop's `fcop/launcher`): `files.rs` its settings (`expendable-launcher.cfg`),
  the game key's DWORDs in registry.txt, backups (`expendable-backups`); every change saved at
  once (no Save button); Install runs the game with `--install` (sets the game up, then
  ends, `crates/win32/src/run.rs`) and waits on a thread; `theme.rs` the look
  after the main menu (green gunmetal, grid screen with a blue rim, electric blue Orbitron
  lettering, OFL). Its lists copy the F10 menu's choices: change both together. It also
  edits the game's own options in `config.txt` (skill, gore, effects, sound; keys and values
  as the game's Options menu, DONE.md). Play starts
  the game with `--image <path>` (a CD image) or `--from <dir>` (an installed game folder, GOG's)
  while `game_files/Expendable` is missing (`setup::install`, `from_folder`).
  Built and packaged by `.github/workflows/build.yml`.

## Known facts about the game

(addresses, threads, renderer, CD check, file formats: add as they are learned)

- Compiler passes floats in ST(0) to some functions (0x44d6a0) and has entries that run on into
  the next function without a jump (0x44d690): fixed in the lifter (test `x87_fall`).
- Function pointers can lie at odd addresses in packed tables (0x4b123c, entries 0x2b bytes):
  discovery misses them ("call to unknown address"); add them as seeds in `main.rs`
  `functions`.
- Main menu: Arcade game, Options, Credits, Exit to Windows; Escape opens "I want to quit".

- GOG version: its `go.exe` is a UPX-packed loader (2008); the game is `go_start.exe`, an
  earlier build (1999-04-27, the CD's 1999-06-11), the second entry of `VERSIONS` in main.rs
  with the address map `data/map-gog.txt` (`rtools vermatch <CD go.exe> <go_start.exe> --seeds
  <file>`: seed only function starts, the hooked ones; mid-function seeds spoil the map). Every
  game address in our code is a CD address (`Us(..)`) taken through `.at()`, data ranges too.
  Setup copies a GOG folder into game_files with go_start.exe as go.exe.
- A second GOG `go_start.exe` ("GOG 1999-07", 1999-07-14, Matrox G400 with environment bump
  mapping, `envbumps/`): third entry of `VERSIONS`, map `data/map-gog-1999-07.txt`.
- The EXE is `go.exe` (US OEM CD, eight languages), 1599 functions found without Ghidra; with
  the two RAD DLLs 2517. Image 0x400000..0x216f000 (a 30 MB data section).
- The game folder `game_files/Expendable` was put together by hand: `rtools iscab
  game_files/cd/data1.cab --extract`, the groups "Program Executable Files" and "english"
  copied over each other, plus `go.exe`, `fmv/`, `fxb/`, `bdf/` from the CD (extracted with
  `rtools iso <bin> --extract game_files/cd`). The game reads `x:mv\...` (the CD drive).
- Renderer "RND3D": DirectDraw 4 + Direct3D 6 (IDirect3DDevice3, viewports, materials for the
  background colour, IDirect3DTexture2), 640x480x16 by default (`config.txt`). It checks the
  card's vendor id (3Dlabs 0x3D3D, Matrox 0x102B) via GetDeviceIdentifier.
- SSE and 3DNow! paths (15 functions, 377 unsupported instructions) are chosen by CPUID; ours
  reports neither, so they never run.
- Renderer culling: 0x459a20 hands every polygon on and leaves it out when all corners are
  beyond one screen edge (floats: left 0x548878, right 0x118778c, top 0x548b14, bottom
  0x1187d94, set once by 0x45e2b0). Widescreen widens left/right while a view is drawn
  (`src/wide.rs` `screen_edges`).
- Sound: Miles (`mss32.dll`), 23 2D samples and 8 3D samples ("Miles Fast 2D Positional
  Audio"). Videos: Smacker (`fmv/*.fmv`) and Bink (`*.bik`) through the game's own
  SMACKW32.DLL / BINKW32.DLL (`Game::dlls`, bases 0x5f400000 / 0x5f500000).

## Next steps

See PLAN.md.
