//! Expendable recompiled to native code with recomp_kit.
//!
//! ```text
//! expendable_rust [path to the EXE]     the game (default: game_files next to the program)
//! ```

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod envbump;
mod frames;
mod gpu;
mod hooks;
mod hud;
mod pad;
mod redraw;
#[cfg(feature = "cheats")]
mod scan;
mod video;
mod wide;

use recomp::smc::SmcSpec;
use recomp::ver::Version;
use win32::platform::options;
use win32::{Game, Identity};

const GOG_1999_07: &str = "GOG 1999-07";

/// The versions of the game's EXE this port knows; the first is the reference version: every
/// address in this crate (hooks, symbols.txt) is one of its addresses (`Us(0x...)`).
static VERSIONS: [Version; 3] = [
    Version {
        // go.exe of the US OEM CD (En,Fr,De,Es,It,Nl,Pt,Sv)
        sha256: "da28c9abb8ca8c225ace77d27c1f5864ff1fb4158ddb6b142a617bc6e3d63e62",
        name: "US OEM",
        map: None,
    },
    Version {
        // GOG's go_start.exe (English): an earlier build (1999-04-27, the CD's is of
        // 1999-06-11); GOG's go.exe is a packed loader that starts it.
        // map: rtools vermatch <CD go.exe> <go_start.exe> --seeds <the hooked functions>
        sha256: "b79bbc31ffaca27867db5a381b1d86f1083b722b18b383a81ac2468b6e4c2d02",
        name: "GOG",
        map: Some(include_str!("../data/map-gog.txt")),
    },
    Version {
        // another go_start.exe of GOG's: a later build (1999-07-14) for the Matrox G400
        // (environment bump mapping), its data 0x88000 bytes larger; map made the same way
        sha256: "59b248e54127e920007cd8c991a1a7353482716a77a6684d0b7a489cafcde371",
        name: GOG_1999_07,
        map: Some(include_str!("../data/map-gog-1999-07.txt")),
    },
];

static ID: Identity = Identity {
    title: "Expendable",
    exe: "go.exe",
    versions: &VERSIONS,
    // where the original installer put the game (GetModuleFileName answers with it)
    install_dir: r"C:\Program Files\Rage\Expendable",
    // the game folder's name in game_files (and on the CD, if the CD has one)
    folder: "Expendable",
    cd_folder: None,
    // the CD's volume label and serial, if the game checks for its CD (GetVolumeInformationA)
    cd: None,
    computer_name: "PC",
    // the game reads and writes its options there (RegCreateKeyExA)
    registry_key: r"HKEY_LOCAL_MACHINE\Software\Rage\Expendable",
    registry_seed: &[],
    // files and folders next to the EXE without which the game cannot start
    required: &["master.bdf", "MODELS.BDF", "sfx", "misc", "bdf", "fxb", "fmv"],
    // other files kept in the game folder (saves, the game's own settings)
    game_files: &["config.txt"],
    // a file in the CD's video folder, if the game has videos there
    video_marker: None,
    // the game is on its CD only inside InstallShield cabinets (data1.cab): the file groups
    // not installed from them, e.g. Some(&["Uninstal Files", "AVI Files"]); None: the files
    // lie on the CD as they are
    // Expendable: go.exe, bdf, fxb and fmv lie on the CD, the rest is in data1.cab. One
    // language only, as the CD's setup installs it: the EXE names every .LBF (English last,
    // "DEFAULT : ENGLISH"), only English is tried
    cab_left_out: Some(&[
        "italian",
        "latin",
        "dutch",
        "Brazilian Portuguese",
        "spanish",
        "swedish",
        "french",
        "german",
    ]),
    // network discovery (DirectPlay over UDP): 8 bytes of the game's own, question and answer
    net_magic: (b"EXPENDB?", b"EXPENDB!"),
    log_file: "expendable_rust.log",
    version: env!("CARGO_PKG_VERSION"),
};

struct MyGame;

impl Game for MyGame {
    fn identity(&self) -> &'static Identity {
        &ID
    }

    fn place(&self) -> &'static str {
        if frames::in_level() { "level" } else { "menu" }
    }

    fn code_patches(&self) -> Vec<(u32, &'static [u8], &'static [u8])> {
        let mut patches = wide::code_patches();
        patches.extend(gpu::hook::code_patches());
        if recomp::ver::name() == GOG_1999_07 {
            // the game's own bug, a crash at "Exit to Windows": the renderer's end releases
            // the object at +0x14 through the pointer at +0x10, cleared just before (this
            // version's addresses: the other versions have no such code)
            patches.push((0x4097ab, &[0x8b, 0x46, 0x10], &[0x8b, 0x46, 0x14]));
            patches.push((0x4097b4, &[0x89, 0x7e, 0x10], &[0x89, 0x7e, 0x14]));
        }
        patches
    }

    fn functions(&self, img: &recomp::image::Image) -> Vec<(u32, u32, String)> {
        // a Ghidra export, when there is one (only function boundaries: fine to commit):
        // recomp::image::load_functions(include_str!("../data/functions.json"))
        let mut code = recomp::discover::Code::new(img);
        // the movie players' DLLs: their entry points and exports
        let mut seeds = vec![(img.entry, "entry".to_string())];
        seeds.extend(win32::platform::module::seeds());
        // a packed table of 65 entries 0x2b bytes apart, a function pointer first (called
        // from 0x456566 as [esi+8]): every other one at an odd address, which the scan for
        // code addresses in data (2-byte steps) passes over
        let table = recomp::ver::Us(0x4b123c).at();
        for k in 0..65 {
            if let Some(b) = img.read(table + k * 0x2b, 4) {
                let f = u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
                seeds.push((f, format!("sub_{f:x}")));
            }
        }
        recomp::discover::find_functions(&mut code, &seeds)
    }

    fn dlls(&self) -> &'static [(&'static str, u32)] {
        // RAD's movie players the game shipped with; both want 0x10000000, inside our heap
        &[("SMACKW32.DLL", 0x5f40_0000), ("BINKW32.DLL", 0x5f50_0000)]
    }

    fn smc(&self) -> SmcSpec {
        // self-modifying code beyond `mov [code], x` (see `rtools smc`)
        SmcSpec::default()
    }

    fn hooks(&self) -> Vec<(u32, recomp::rt::Hook)> {
        hooks::all()
    }

    fn before_flip(&self) {
        frames::before_flip();
    }

    fn options(&self) -> Vec<options::Page> {
        // the port's settings menu (F10), saved in the registry
        vec![options::Page {
            title: "Display",
            rows: vec![
                options::fullscreen(),
                options::window_size(),
                options::widescreen(),
                options::anti_aliasing(),
                options::textures(),
                gpu::hook::row(),
                frames::replay_row(),
                envbump::row(),
                envbump::strength_row(),
                options::vsync(),
                options::triple_buffering(),
                options::max_fps(),
                options::frame_rate_display(),
            ],
        }, options::Page {
            title: "Gamepad",
            rows: pad::rows(),
        }, options::Page {
            title: "Mouse",
            rows: vec![options::mouse_speed()],
        }]
    }

    #[cfg(feature = "cheats")]
    fn cheats(&self) -> &'static [win32::Cheat] {
        &[
            win32::Cheat {
                name: "slow",
                key: 5,
                run: frames::toggle_slow,
            },
            win32::Cheat {
                name: "scan",
                key: 6,
                run: scan::start,
            },
            win32::Cheat {
                name: "save",
                key: 7,
                run: win32::platform::savestate::save,
            },
            win32::Cheat {
                name: "load",
                key: 8,
                run: win32::platform::savestate::load,
            },
            win32::Cheat {
                name: "win",
                key: 9,
                run: win,
            },
            win32::Cheat {
                name: "end",
                key: 11,
                run: end,
            },
        ]
    }

    fn pad_keys(&self) -> &'static [(u32, &'static str)] {
        pad::menu_keys()
    }

    fn on_savestate_load(&self) {
        frames::forget();
        gpu::hook::forget();
    }

    fn import(&self, _dll: &str, name: &str) -> Option<&'static win32::platform::Import> {
        // the level's frame wait on a fixed grid (`frames.rs`)
        (name == "GetTickCount").then_some(&frames::GET_TICK_COUNT)
    }

    fn on_start(&self) {
        recomp::image::set_symbols(include_str!("../data/symbols.txt"));
    }
}

static GAME: MyGame = MyGame;

fn main() {
    win32::run(&GAME)
}

/// Cheat `win` (Shift+F9): the level is won, as the level's own end (0x471f80) does when a
/// player is still alive: `level_done` set, 0x5340a8 cleared. The loop then shows "LEVEL
/// COMPLETE" and goes on to the next level.
#[cfg(feature = "cheats")]
fn win(_c: &mut recomp::rt::Cpu) {
    use recomp::ver::Us;
    let m = win32::platform::mem();
    m.wr32(Us(0x534174).at(), 1);
    m.wr32(Us(0x5340a8).at(), 0);
}

/// Cheat `end` (Shift+F11): the game's own cheat DUNKY (0x441220, without its message): the
/// level counts as the last one (0x5340e8 = 0x15) and ends with both players out, so the
/// loop goes on to the end video (fmv\theend) instead of the next level.
#[cfg(feature = "cheats")]
fn end(_c: &mut recomp::rt::Cpu) {
    use recomp::ver::Us;
    let m = win32::platform::mem();
    m.wr32(Us(0x5340e8).at(), 0x15);
    m.wr32(Us(0x534174).at(), 1);
    m.wr32(Us(0x1c70b88).at(), 0);
    m.wr32(Us(0x1c70d96).at(), 0);
}
