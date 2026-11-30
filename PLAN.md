# PLAN — Expendable

The way through: recomp_kit's docs/GUIDE.md. Tick off what is done, note what was learned.
Framework in `crates/`: copied from recomp_kit 718c8f1 2026-11-30.

## 1. Start

- [x] EXE's SHA-256 in `VERSIONS`, `Identity` filled in (title, exe, folder, registry key)
- [x] functions found (`rtools missing <exe>` runs; or a Ghidra export in data/functions.json): 1599 without Ghidra
- [ ] every instruction supported (`rtools missing` lists none; new ones go into recomp with a test):
  377 left, all in the SSE and 3DNow! paths (15 functions); CPUID reports neither, so the game
  should not take them (check at run time)
- [x] imports listed (`rtools imports <exe>`); the missing ones noted at start: 68, Miles
  (`mss32.dll`, 49), Smacker (9), Bink (10), WinExec, LoadCursorFromFileA
- [x] Miles Sound System (`win32/platform/miles.rs`, from nuclear_rust_strike's): 2D and 3D
  samples from WAVE files (PCM, IMA and MS ADPCM), one 3D provider, double buffering and timers
  for the movie players (they find it by GetProcAddress on MSS32.DLL; Smacker reads its version
  as string 1 of the module: LoadStringA answers "6.1a")
- [x] Smacker and Bink: the game's own SMACKW32.DLL and BINKW32.DLL compiled with the EXE
  (`Game::dlls` at 0x5f400000 / 0x5f500000, their entry points and exports as seeds); the intro
  plays (sound not checked yet)
- [x] Direct3D 6 (`win32/platform/d3d.rs`, after rustschweine's D3D 7): IDirect3D3, Device3,
  Viewport3, Material3, Texture2, vertex buffers; pre-transformed vertices only, two texture
  stages, OpenGL at the window's size. DirectDraw 4 in `ddraw.rs` (DDSURFACEDESC2, pixel
  formats, mipmap chains, stamps to keep surfaces and GL in step)
- [ ] untransformed vertices and lights, if the game uses them (a warning says so)

## 2. Window and menu

- [x] the game opens its window (missing imports implemented in win32, or in this crate)
- [x] the main menu shows (`EXPENDABLERUST_SHOT`)
- [ ] the menu answers to mouse and keys (`EXPENDABLERUST_INPUT`)

## Next session

1. `EXPENDABLERUST_INPUT` script from the main menu into the first level (GUIDE step 7): the
   menu reacts to keys? (Up/Down/Enter), screenshots along the way.
2. In the level: does the 3D picture look right (log `EXPENDABLERUST_D3D_LOG=1` for warnings:
   untransformed vertices, unsupported methods), is there sound (intro and in game)?
3. Then GUIDE 8 onwards (frame rate, widescreen, settings).

## 3. Playing

- [ ] the first level starts and plays
- [ ] sound, music, videos
- [ ] saving and loading
- [ ] the whole game played through

## 4. Port

- [ ] setup from the CD or a CD image (`required`, `video_marker`)
- [ ] high resolution, widescreen, settings
- [ ] gamepad
- [ ] release (tag `v*`)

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
