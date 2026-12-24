//! Game functions replaced by Rust functions. A hook gets the guest's registers (`Cpu`); its
//! arguments are on the guest stack above the return address (`win32::platform::arg(c, k)`).
//! `call_original(c, address)` runs the game's own function (it pops the return address
//! itself); a hook that does not call it must pop the return address (and, for stdcall, the
//! arguments) and set eax itself.
//!
//! Addresses are the reference version's (`Us(0x...)`), `.at()` gives their place in the
//! version that runs. Write what you learn about each function into data/symbols.txt.

#[allow(unused_imports)]
use recomp::rt::call_original;
use recomp::rt::{Cpu, Hook};
#[allow(unused_imports)]
use recomp::ver::Us;

/// Every hook: (address in the version that runs, function).
pub fn all() -> Vec<(u32, Hook)> {
    let table: &[(Us, Hook)] = &[
        // a level's start (recordings start there)
        (Us(0x421eb0), crate::frames::game_loop),
        // the camera between logic frames while a view is drawn
        (Us(0x4219d0), crate::frames::draw_view),
        // the loop's own picture not shown in a level (all come from the wait)
        (Us(0x40a370), crate::frames::flip),
        // models between logic frames
        (Us(0x44d6a0), crate::frames::draw_model),
        (Us(0x44e270), crate::frames::draw_model_2),
        // characters (players, soldiers) morphed on the GPU; drawn from places the players'
        // and bodies' tables give, which are mixed between logic frames as whole tables
        (Us(0x448b90), crate::gpu::hook::draw_character),
        // the bins' flush, counted for the GPU's markers
        (Us(0x45a020), crate::gpu::hook::flush_bins),
        // the plain ground quad built in Rust, drawn behind a marker
        (Us(0x410070), crate::gpu::ground::plain_quad),
        // sprites (smoke, sparks, explosions) between logic frames
        (Us(0x462b10), crate::frames::draw_sprite),
        // the missiles' smoke trails built in Rust
        (Us(0x44c600), crate::gpu::trails::trail_segment),
        // widescreen: the bodies beside the 4:3 picture
        (Us(0x4322b0), crate::wide::collect_visible),
        (Us(0x4013d0), crate::wide::view_box),
        (Us(0x40f460), crate::wide::ground_cells),
        // widescreen: the HUD's sides out to the picture's edges
        (Us(0x4193f0), crate::hud::draw_hud),
        (Us(0x464280), crate::hud::draw_text),
        (Us(0x464030), crate::hud::draw_picture),
        // gamepads: pad 1 plays player 1, pad 2 player 2
        (Us(0x40ad00), crate::pad::key_down),
        // modern steering: facing and running way set before the players' update
        (Us(0x41ea20), crate::pad::update_players),
        (Us(0x402240), crate::pad::move_by),
        // environment bump mapping: the textures that get it, the faces marked, the springs
        (crate::envbump::LOAD_TEXTURE, crate::envbump::load_texture),
        (crate::envbump::BIN_TRIANGLE, crate::envbump::bin_triangle),
        (crate::envbump::ADD_QUAD, crate::envbump::add_quad),
        (crate::envbump::DRAW_MODEL_2_ENTRY, crate::envbump::draw_model_2_entry),
        (crate::envbump::GROUND_ANIMATE, crate::envbump::ground_animate),
        // the videos' black rows between their rows filled
        (Us(0x40a680), crate::video::unlock),
        // the key that ended a video not left down for the menu
        (Us(0x465dc0), crate::video::play),
        // settings saved when the window is closed, too
        (WINDOW_PROC, window_proc),
    ];
    table.iter().map(|&(a, h)| (a.at(), h)).collect()
}

/// The game's window procedure (stdcall: window, message, wParam, lParam).
const WINDOW_PROC: Us = Us(0x441590);
/// Writes config.txt (settings, the controls' keys) and misc\savegame.dta, as "Exit to
/// Windows" does.
const SAVE_CONFIG: Us = Us(0x40afa0);
const SAVE_GAME: Us = Us(0x424b20);
const WM_DESTROY: u32 = 2;

/// WM_DESTROY (the window closed, Alt+F4) ends the game at once without saving: the controls
/// set in the options were lost. Saved first, as the menu's exit does.
fn window_proc(c: &mut Cpu) {
    use win32::platform::{arg, guest_call};
    if arg(c, 1) == WM_DESTROY {
        guest_call(c, SAVE_CONFIG.at(), &[]);
        guest_call(c, SAVE_GAME.at(), &[]);
    }
    call_original(c, WINDOW_PROC.at());
}

// Example: the game's frame wait, where debug commands and savestates can run.
//
// const FRAME_WAIT: Us = Us(0x406a30);
//
// fn frame_wait(c: &mut Cpu) {
//     win32::platform::savestate::frame();
//     win32::platform::cheats::run_pending(c);
//     call_original(c, FRAME_WAIT.at());
// }

#[allow(dead_code)]
fn _example(_c: &mut Cpu) {}
