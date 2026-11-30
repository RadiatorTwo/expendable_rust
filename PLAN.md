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
- [ ] Miles Sound System (start from nuclear_rust_strike `platform/miles.rs`; 2D and 3D samples)
- [ ] Smacker: the game's own SMACKW32.DLL compiled with the EXE (`Game::dlls`, as motorhead_rust)
- [ ] Bink: not needed if BinkOpen fails and the game falls back to the .fmv (Smacker) files
- [ ] Direct3D 6 (IDirect3D3, IDirect3DDevice3; start from rustschweine `platform/d3d.rs`, D3D 7)

## 2. Window and menu

- [ ] the game opens its window (missing imports implemented in win32, or in this crate)
- [ ] the main menu shows (`EXPENDABLERUST_SHOT`)
- [ ] the menu answers to mouse and keys (`EXPENDABLERUST_INPUT`)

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
