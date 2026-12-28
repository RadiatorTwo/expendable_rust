//! expendable_rust's launcher (egui): chooses the CD image or installed game folder (GOG's)
//! the game is installed from, edits
//! the port's settings (the REG_DWORDs of `game_files/Expendable/registry.txt`, the same as the
//! game's settings menu, F10) and the game's own options (`config.txt`, its Options menu),
//! backs up the game's settings and starts the game. The game
//! itself installs from the image (`--image`) or the folder (`--from`) and compiles, with its
//! own start window.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod files;
mod theme;

use eframe::egui::{self, ComboBox, RichText, Sense, vec2};
use files::Settings;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{Receiver, channel};
use theme::{button, display, pill, section};

const TABS: [&str; 5] = ["General", "Video", "Audio", "Controls", "Backups"];
/// The mouse's sensitivity in percent (`MouseSpeed`): the F10 menu's slider, its range and step.
const MOUSE_SPEED: (u32, u32, u32) = (1, 200, 1);
/// The Matrox bump mapping's strength in percent (`EnvBumpStrength`, d3d.rs): range, step,
/// default.
const ENV_BUMP_STRENGTH: (u32, u32, u32, u32) = (10, 100, 10, 100);
const GAME: &str = if cfg!(windows) { "expendable_rust.exe" } else { "expendable_rust" };
/// The game's log beside it (`Identity::log_file` in src/main.rs).
const LOG: &str = "expendable_rust.log";
// the choices of the game's settings menu (crates/win32/src/platform: glide.rs, frame_limit.rs,
// bloom.rs, options.rs; src/pad.rs)
const MSAA: [(u32, &str); 4] = [(0, "Off"), (2, "2x"), (4, "4x"), (8, "8x")];
const FILTER: [(u32, &str); 6] = [(0, "Original"), (1, "Trilinear"), (2, "Anisotropic 2x"), (4, "Anisotropic 4x"), (8, "Anisotropic 8x"), (16, "Anisotropic 16x")];
const MAX_FPS: [u32; 10] = [30, 60, 75, 90, 120, 144, 165, 240, 360, 0];
const BLOOM: [(u32, &str); 4] = [(0, "Off"), (1, "Low"), (2, "Medium"), (3, "High")];
const STEERING: [(u32, &str, &str); 4] = [
    (0, "Original", "Tank controls: the left stick runs and sidesteps, the right stick and the D-pad turn."),
    (1, "Modern", "The hero runs where the left stick points, seen from the camera, and turns that way."),
    (2, "Twin stick", "The left stick moves, the right stick aims."),
    (3, "Twin stick turning", "The left stick moves, the right stick turns (faster the further)."),
];
// the choices of the game's own Options menu (config.txt; its menus 0x426df0 / 0x427540 video,
// 0x4279f0 / 0x427df0 audio)
const SKILL: [(u32, &str); 3] = [(0, "Beginner"), (1, "Normal"), (2, "Expert")];
const DETAIL: [(u32, &str); 3] = [(0, "Low"), (1, "Medium"), (2, "High")];
const SHADOWS: [(u32, &str); 2] = [(0, "Disk style"), (1, "Projected")];
/// The volumes in percent, in the menu's steps.
const VOLUME_STEP: u32 = 5;
/// The window sizes the settings menu offers: 4:3, then 16:9 and wider.
const SIZES: [(u32, u32); 11] = [
    (960, 720),
    (1280, 960),
    (1440, 1080),
    (1600, 1200),
    (1920, 1440),
    (1280, 720),
    (1600, 900),
    (1920, 1080),
    (2560, 1440),
    (3440, 1440),
    (3840, 2160),
];

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(concat!("Expendable - Launcher v", env!("CARGO_PKG_VERSION")))
            .with_inner_size([780.0, 760.0])
            .with_min_inner_size([700.0, 640.0]),
        ..Default::default()
    };
    eframe::run_native("expendable-launcher", options, Box::new(|cc| {
        theme::install(&cc.egui_ctx);
        Ok(Box::new(App::new()))
    }))
}

/// The launcher's folder: its settings, backups and the game program beside it.
fn launcher_dir() -> PathBuf {
    std::env::current_exe().ok().and_then(|p| p.parent().map(PathBuf::from)).unwrap_or_else(|| PathBuf::from("."))
}

/// The folder holding `game_files`, as the game finds it (`setup::root`): beside the program,
/// else the current folder's.
fn game_dir() -> PathBuf {
    let dir = launcher_dir().join("game_files");
    let root = if !dir.is_dir() && Path::new("game_files").is_dir() { PathBuf::from("game_files") } else { dir };
    root.join("Expendable")
}

/// The game's settings the launcher edits, as the settings menu saves them.
#[derive(Clone, PartialEq)]
struct Game {
    /// width << 16 | height, 0 the window's
    size: u32,
    fullscreen: bool,
    widescreen: bool,
    vsync: bool,
    /// TripleBuffering: with vsync a picture kept ready
    triple_buffering: bool,
    max_fps: u32,
    show_fps: bool,
    msaa: u32,
    filter: u32,
    bloom: u32,
    gpu_models: bool,
    /// SmoothMotion: pictures in between without game code (the game's `--replay`)
    smooth_motion: bool,
    env_bump: bool,
    env_bump_strength: u32,
    steering: u32,
    mouse_speed: u32,
    /// the game's own options; none while there is no config.txt
    options: Option<Options>,
}

/// The game's own options (config.txt), the values its Options menu gives them. The game reads
/// them at its start and writes them when it is left by Exit to Windows.
#[derive(Clone, PartialEq)]
struct Options {
    skill: u32,
    /// ApplePieMode
    gore: bool,
    /// FilterMode not 0: bilinear rather than none
    smooth: bool,
    /// FilterMode as read, kept while `smooth` stays on
    filter_mode: u32,
    lens_flares: bool,
    coronas: bool,
    shadows: u32,
    video_textures: bool,
    /// BumpMapping: the game's own, the ground's tracks and ripples
    bump: bool,
    detail: u32,
    sound: bool,
    sound_3d: bool,
    master: u32,
    music: u32,
}

impl Options {
    fn load(v: &std::collections::BTreeMap<String, String>) -> Options {
        let get = |k: &str| v.get(k).and_then(|s| s.parse::<u32>().ok());
        let on = |k: &str, d: bool| get(k).map_or(d, |x| x != 0);
        let pick = |k: &str, d: u32, of: &[(u32, &str)]| get(k).filter(|x| of.iter().any(|c| c.0 == *x)).unwrap_or(d);
        let volume = |k: &str| get(k).unwrap_or(100).min(100);
        let filter_mode = get("filtermode").unwrap_or(1);
        let master = volume("audio_mastervolume");
        Options {
            skill: pick("gamedifficulty", 1, &SKILL),
            gore: on("applepiemode", true),
            smooth: filter_mode != 0,
            filter_mode,
            lens_flares: on("lensflaremode", true),
            coronas: on("coronamode", true),
            shadows: pick("shadowstyle", 1, &SHADOWS),
            video_textures: on("videotexture", true),
            bump: on("bumpmapping", true),
            detail: pick("detaillevel", 2, &DETAIL),
            sound: on("sound_attempt", true),
            sound_3d: on("3d_sound_attempt", true),
            master,
            music: volume("cd_audio_volume").min(master),
        }
    }

    fn values(&self) -> [(&'static str, u32); 13] {
        [
            ("GameDifficulty", self.skill),
            ("ApplePieMode", self.gore as u32),
            ("FilterMode", if self.smooth { self.filter_mode.max(1) } else { 0 }),
            ("LensflareMode", self.lens_flares as u32),
            ("CoronaMode", self.coronas as u32),
            ("ShadowStyle", self.shadows),
            ("VideoTexture", self.video_textures as u32),
            ("BumpMapping", self.bump as u32),
            ("DetailLevel", self.detail),
            ("Sound_Attempt", self.sound as u32),
            // as the menu: no 3D sound without sound, no music louder than all
            ("3D_Sound_attempt", (self.sound && self.sound_3d) as u32),
            ("Audio_mastervolume", self.master),
            ("CD_Audio_Volume", self.music.min(self.master)),
        ]
    }
}

impl Game {
    fn load(game: &Path) -> Result<Game, String> {
        let v = files::read_values(game).map_err(|e| format!("Cannot read the game's settings: {e}"))?;
        let get = |k: &str, d: u32| v.get(k).copied().unwrap_or(d);
        let one_of = |k: &str, d: u32, of: &[u32]| Some(get(k, d)).filter(|x| of.contains(x)).unwrap_or(d);
        let on = |k: &str, d: bool| get(k, d as u32) & 0xff != 0;
        let config = files::read_config(game).map_err(|e| format!("Cannot read the game's options: {e}"))?;
        Ok(Game {
            options: config.as_ref().map(Options::load),
            size: get("rendersize", 0),
            fullscreen: on("fullscreen", false),
            widescreen: on("widescreen", true),
            vsync: on("vsync", true),
            triple_buffering: on("triplebuffering", false),
            max_fps: one_of("maxfps", 0, &MAX_FPS),
            show_fps: on("showfps", false),
            msaa: one_of("msaa", 4, &MSAA.map(|c| c.0)),
            filter: one_of("texturefilter", 16, &FILTER.map(|c| c.0)),
            bloom: one_of("bloomlevel", 2, &BLOOM.map(|c| c.0)),
            gpu_models: on("gpumodels", true),
            smooth_motion: on("smoothmotion", true),
            env_bump: on("envbump", true),
            env_bump_strength: {
                let (lo, hi, _, d) = ENV_BUMP_STRENGTH;
                Some(get("envbumpstrength", d)).filter(|v| (lo..=hi).contains(v)).unwrap_or(d)
            },
            steering: one_of("padsteering", 0, &STEERING.map(|c| c.0)),
            mouse_speed: Some(get("mousespeed", 100)).filter(|v| (MOUSE_SPEED.0..=MOUSE_SPEED.1).contains(v)).unwrap_or(100),
        })
    }

    fn save(&self, game: &Path) -> Result<(), String> {
        let values = [
            ("RenderSize", self.size),
            ("Fullscreen", self.fullscreen as u32),
            ("Widescreen", self.widescreen as u32),
            ("VSync", self.vsync as u32),
            ("TripleBuffering", self.triple_buffering as u32),
            ("MaxFps", self.max_fps),
            ("ShowFps", self.show_fps as u32),
            ("Msaa", self.msaa),
            ("TextureFilter", self.filter),
            ("BloomLevel", self.bloom),
            ("GpuModels", self.gpu_models as u32),
            ("SmoothMotion", self.smooth_motion as u32),
            ("EnvBump", self.env_bump as u32),
            ("EnvBumpStrength", self.env_bump_strength),
            ("PadSteering", self.steering),
            ("MouseSpeed", self.mouse_speed),
        ];
        files::write_values(game, &values, &[]).map_err(|e| format!("Cannot save the game's settings: {e}"))?;
        match &self.options {
            Some(o) => files::write_config(game, &o.values()).map_err(|e| format!("Cannot save the game's options: {e}")),
            None => Ok(()),
        }
    }
}

/// An action waiting for the player's yes.
#[derive(Clone, Copy)]
enum Ask {
    Restore,
    ResetButtons,
}

struct App {
    tab: usize,
    settings: Settings,
    game: Option<Game>,
    /// what is in the files: a change is saved at once
    saved: (Settings, Option<Game>),
    resolutions: Vec<(u32, String)>,
    backups: Vec<String>,
    backup: usize,
    status: String,
    ask: Option<Ask>,
    /// the game program installing (Install): its exit code when it ends
    installing: Option<Receiver<std::io::Result<std::process::ExitStatus>>>,
}

impl App {
    fn new() -> App {
        let settings = Settings::load(&launcher_dir());
        let mut app = App {
            tab: 0,
            saved: (settings.clone(), None),
            settings,
            game: None,
            resolutions: Vec::new(),
            backups: Vec::new(),
            backup: 0,
            status: "Ready.".into(),
            ask: None,
            installing: None,
        };
        app.reload();
        app.refresh_backups();
        app
    }

    /// Read the game's settings from its files (again).
    fn reload(&mut self) {
        let game = game_dir();
        self.game = None;
        if game.is_dir() {
            match Game::load(&game) {
                Ok(g) => {
                    self.resolutions = resolutions(g.size);
                    self.game = Some(g);
                }
                Err(e) => self.status = e,
            }
        }
        self.saved.1 = self.game.clone();
    }

    fn refresh_backups(&mut self) {
        self.backups = files::list_backups(&launcher_dir().join(files::BACKUP_DIR));
        self.backup = self.backup.min(self.backups.len().saturating_sub(1));
    }

    /// Save what changed since the last time; false when that failed.
    fn save(&mut self) -> bool {
        if self.settings != self.saved.0 {
            if let Err(e) = self.settings.save(&launcher_dir()) {
                self.status = format!("Cannot save the launcher's settings: {e}");
                return false;
            }
            self.saved.0 = self.settings.clone();
        }
        if self.game != self.saved.1
            && let Some(g) = &self.game
        {
            if let Err(e) = g.save(&game_dir()) {
                self.status = e;
                return false;
            }
            self.saved.1 = self.game.clone();
            self.status = "Settings saved.".into();
        }
        true
    }

    /// The game program, handed the CD image or game folder while the game is not installed.
    fn command(&self) -> Result<Command, String> {
        let binary = launcher_dir().join(GAME);
        if !binary.is_file() {
            return Err(format!("Game program not found: {}", binary.display()));
        }
        let mut cmd = Command::new(&binary);
        let source = self.settings.image.trim();
        if !game_dir().is_dir() && !source.is_empty() {
            let path = Path::new(source);
            if path.is_dir() {
                cmd.arg("--from").arg(source);
            } else if path.is_file() {
                cmd.arg("--image").arg(source);
            } else {
                return Err(format!("The CD image or game folder is not there: {source}"));
            }
        }
        // on Windows the game writes its messages to its log itself (without a console)
        #[cfg(not(windows))]
        if let Ok(log) = std::fs::File::create(launcher_dir().join(LOG)) {
            if let Ok(err) = log.try_clone() {
                cmd.stderr(err);
            }
            cmd.stdout(log);
        }
        Ok(cmd)
    }

    /// Start the game (it installs itself first while it is not installed) and close.
    fn play(&mut self, ctx: &egui::Context) {
        if !self.save() {
            return;
        }
        let mut cmd = match self.command() {
            Ok(cmd) => cmd,
            Err(e) => return self.status = e,
        };
        if self.settings.perf_log {
            cmd.arg("--sample");
        }
        match cmd.spawn() {
            // the game runs on its own, with its own start window while it installs and compiles
            Ok(_) => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            Err(e) => self.status = format!("Cannot start the game: {e}"),
        }
    }

    /// Install the game from the chosen CD image or game folder: the game program does it
    /// (`--install`, with its start window) and ends; the launcher waits on a thread.
    fn install(&mut self, ctx: &egui::Context) {
        if self.settings.image.trim().is_empty() {
            return self.status = "Choose your CD image or game folder first.".into();
        }
        let mut cmd = match self.command() {
            Ok(cmd) => cmd,
            Err(e) => return self.status = e,
        };
        cmd.arg("--install");
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(cmd.status());
            ctx.request_repaint();
        });
        self.installing = Some(rx);
        self.status = "Installing the game...".into();
    }

    /// The install's end, when it has ended.
    fn installed(&mut self) {
        let Some(result) = self.installing.as_ref().and_then(|rx| rx.try_recv().ok()) else { return };
        self.installing = None;
        self.status = match result {
            Ok(s) if s.success() && game_dir().is_dir() => "The game is installed.".into(),
            Ok(_) => "The game was not installed: see the game's message.".into(),
            Err(e) => format!("Cannot start the game: {e}"),
        };
        self.reload();
    }

    fn confirmed(&mut self, ask: Ask) {
        let backups = launcher_dir().join(files::BACKUP_DIR);
        let result = match ask {
            Ask::Restore => match self.backups.get(self.backup) {
                Some(name) => files::restore(&backups, name, &game_dir()).map(|n| format!("Restored {n} files; the previous ones were backed up.")),
                None => Ok("Choose a backup first.".into()),
            },
            Ask::ResetButtons => files::backup(&game_dir(), &backups)
                .and_then(|_| files::write_values(&game_dir(), &[], &["PadMap"]))
                .map(|()| "Gamepad buttons reset; the previous settings were backed up.".into()),
        };
        self.status = result.unwrap_or_else(|e| format!("Failed: {e}"));
        self.refresh_backups();
        self.reload();
    }

    fn header(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let title = theme::spaced("Expendable");
            ui.label(RichText::new(&title).font(display(28.0)).color(theme::STEEL_LIGHT));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(RichText::new(concat!("v", env!("CARGO_PKG_VERSION"))).font(display(12.0)).color(theme::TEXT_DIM));
            });
        });
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let w = (ui.available_width() - 8.0 * (TABS.len() - 1) as f32) / TABS.len() as f32;
            for (i, name) in TABS.iter().enumerate() {
                if pill(ui, name, vec2(w, 34.0), self.tab == i).clicked() {
                    self.tab = i;
                }
            }
        });
    }

    fn general_tab(&mut self, ui: &mut egui::Ui) {
        section(ui, "Installation");
        let game = game_dir();
        if game.is_dir() {
            hint(ui, &format!("Installed in {}", std::path::absolute(&game).unwrap_or(game.clone()).display()));
            if button(ui, "Open folder").clicked()
                && let Err(e) = open_folder(&game)
            {
                self.status = format!("Cannot open the folder: {e}");
            }
        } else {
            hint(ui, "Your Expendable CD image (.cue, .iso, .bin, .img, .mdf) or installed game folder (GOG): the game is copied from it by Install or at the first Play, the image or folder is not changed.");
            let idle = self.installing.is_none();
            ui.add_enabled_ui(idle, |ui| {
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut self.settings.image).desired_width(ui.available_width() - 290.0).hint_text("Nothing chosen"));
                    if button(ui, "CD image").clicked()
                        && let Some(p) = rfd::FileDialog::new().add_filter("CD image", &["cue", "iso", "bin", "img", "mdf"]).pick_file()
                    {
                        self.settings.image = p.display().to_string();
                    }
                    if button(ui, "Game folder").clicked()
                        && let Some(p) = rfd::FileDialog::new().pick_folder()
                    {
                        self.settings.image = p.display().to_string();
                    }
                });
                if button(ui, "Install").clicked() {
                    self.install(&ui.ctx().clone());
                }
            });
            hint(ui, "With nothing chosen, Play looks for a CD image in game_files and beside the program.");
        }
        if let Some(o) = self.game.as_mut().and_then(|g| g.options.as_mut()) {
            ui.add_space(6.0);
            section(ui, "Gameplay");
            row(ui, "Skill level", |ui| choice(ui, "skill", &mut o.skill, &SKILL));
            row(ui, "", |ui| {
                ui.checkbox(&mut o.gore, "Gore");
            });
        }
        ui.add_space(6.0);
        section(ui, "Problems");
        ui.checkbox(&mut self.settings.perf_log, "Detailed performance log");
        ui.label(RichText::new(format!("The game writes {LOG} beside the launcher: the computer, the settings and the frame rate every 10 s; detailed, also where the time goes (a little slower). Send it with a report.")).color(theme::TEXT_DIM));
        if button(ui, "Open log folder").clicked()
            && let Err(e) = open_folder(&launcher_dir())
        {
            self.status = format!("Cannot open the folder: {e}");
        }
    }

    fn video_tab(&mut self, ui: &mut egui::Ui) {
        let Some(g) = &mut self.game else { return not_installed(ui) };
        section(ui, "Display");
        row(ui, "Resolution", |ui| {
            let shown = self.resolutions.iter().find(|r| r.0 == g.size).map_or("", |r| r.1.as_str()).to_string();
            ComboBox::from_id_salt("resolution").selected_text(shown).height(320.0).show_ui(ui, |ui| {
                for (v, name) in &self.resolutions {
                    ui.selectable_value(&mut g.size, *v, name);
                }
            });
        });
        row(ui, "Max FPS", |ui| {
            let name = |n: u32| if n == 0 { "Unlimited".to_string() } else { n.to_string() };
            ComboBox::from_id_salt("fps").selected_text(name(g.max_fps)).show_ui(ui, |ui| {
                for n in MAX_FPS {
                    ui.selectable_value(&mut g.max_fps, n, name(n));
                }
            });
        });
        checks(ui, (&mut g.fullscreen, "Fullscreen"), Some((&mut g.vsync, "VSync")));
        ui.add_enabled_ui(g.vsync, |ui| checks(ui, (&mut g.triple_buffering, "Triple buffering"), None));
        checks(ui, (&mut g.widescreen, "Widescreen"), Some((&mut g.show_fps, "Show frame rate")));
        hint(ui, "Triple buffering: with VSync the frame rate no longer halves when a picture takes longer than a refresh. A little more delay.");
        ui.add_space(6.0);
        section(ui, "Quality");
        row(ui, "Anti-aliasing", |ui| choice(ui, "msaa", &mut g.msaa, &MSAA));
        row(ui, "Texture filtering", |ui| choice(ui, "filter", &mut g.filter, &FILTER));
        row(ui, "Bloom", |ui| choice(ui, "bloom", &mut g.bloom, &BLOOM));
        checks(ui, (&mut g.gpu_models, "GPU models"), Some((&mut g.env_bump, "Matrox bump mapping")));
        ui.add_enabled_ui(g.env_bump, |ui| {
            row(ui, "Matrox bump strength", |ui| {
                let (lo, hi, step, _) = ENV_BUMP_STRENGTH;
                ui.add(egui::Slider::new(&mut g.env_bump_strength, lo..=hi).step_by(step as f64).suffix(" %"));
            });
        });
        ui.add_enabled_ui(g.gpu_models, |ui| checks(ui, (&mut g.smooth_motion, "Smooth motion"), None));
        hint(ui, "Smooth motion: extra pictures between the game's steps. It raises the frame rate a lot (about 2.5 times in a fight). A few things still move in steps; off draws them evenly, at a lower frame rate. Needs GPU models.");
        hint(ui, "Matrox bump mapping: shine and ripples on chosen objects and the water, as the game's Matrox G400 version drew them (at 100 %). In the game: F10.");
        ui.add_space(6.0);
        section(ui, "Effects");
        let Some(o) = &mut g.options else { return no_options(ui) };
        row(ui, "Detail level", |ui| choice(ui, "detail", &mut o.detail, &DETAIL));
        row(ui, "Shadows", |ui| choice(ui, "shadows", &mut o.shadows, &SHADOWS));
        checks(ui, (&mut o.bump, "Bump mapping"), Some((&mut o.smooth, "Smooth textures")));
        checks(ui, (&mut o.lens_flares, "Lens flares"), Some((&mut o.coronas, "Coronas")));
        checks(ui, (&mut o.video_textures, "Video textures"), None);
        hint(ui, "The game's own options. Bump mapping: tracks and relief in the ground. Smooth textures off: pixels as unfiltered. In the game: Options, Video options.");
    }

    fn audio_tab(&mut self, ui: &mut egui::Ui) {
        let Some(g) = &mut self.game else { return not_installed(ui) };
        section(ui, "Sound");
        let Some(o) = &mut g.options else { return no_options(ui) };
        checks(ui, (&mut o.sound, "Sound effects"), None);
        ui.add_enabled_ui(o.sound, |ui| checks(ui, (&mut o.sound_3d, "3D sound"), None));
        hint(ui, "3D sound: the effects come from where they are, left or right, near or far.");
        ui.add_space(6.0);
        section(ui, "Volume");
        row(ui, "Master", |ui| volume(ui, &mut o.master));
        row(ui, "Music", |ui| volume(ui, &mut o.music));
        // the game's menu keeps the music no louder than all
        o.music = o.music.min(o.master);
        hint(ui, "In the game: Options, Audio options.");
    }

    fn controls_tab(&mut self, ui: &mut egui::Ui) {
        let Some(g) = &mut self.game else { return not_installed(ui) };
        section(ui, "Gamepad");
        row(ui, "Steering", |ui| {
            let names: Vec<(u32, &str)> = STEERING.iter().map(|s| (s.0, s.1)).collect();
            choice(ui, "steering", &mut g.steering, &names);
        });
        if let Some(s) = STEERING.iter().find(|s| s.0 == g.steering) {
            hint(ui, s.2);
        }
        row(ui, "Buttons", |ui| {
            if button(ui, "Reset buttons").clicked() {
                self.ask = Some(Ask::ResetButtons);
            }
        });
        hint(ui, "Change single buttons in the game: F10, Gamepad.");
        ui.add_space(6.0);
        section(ui, "Mouse");
        row(ui, "Sensitivity", |ui| {
            let (lo, hi, step) = MOUSE_SPEED;
            ui.add(egui::Slider::new(&mut g.mouse_speed, lo..=hi).step_by(step as f64).suffix(" %"));
        });
        hint(ui, "How far the game turns for a move of the mouse (100 %: the original). In the game: F10, Mouse.");
    }

    fn backups_tab(&mut self, ui: &mut egui::Ui) {
        section(ui, "Backups");
        ui.label(RichText::new("The port's settings, the game's options (config.txt) and the savestate, kept in expendable-backups beside the launcher. Close the game first.").color(theme::TEXT_DIM));
        if button(ui, "Back up now").clicked() {
            let backups = launcher_dir().join(files::BACKUP_DIR);
            self.status = match files::backup(&game_dir(), &backups) {
                Ok(p) => format!("Backup made: {}", p.file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned())),
                Err(e) => format!("Backup failed: {e}"),
            };
            self.refresh_backups();
            self.backup = 0;
        }
        ui.horizontal(|ui| {
            let shown = self.backups.get(self.backup).cloned().unwrap_or_else(|| "No backups yet".into());
            ComboBox::from_id_salt("backups").selected_text(shown).width(320.0).show_ui(ui, |ui| {
                for (i, name) in self.backups.iter().enumerate() {
                    ui.selectable_value(&mut self.backup, i, name);
                }
            });
            ui.add_enabled_ui(!self.backups.is_empty(), |ui| {
                if button(ui, "Restore").clicked() {
                    self.ask = Some(Ask::Restore);
                }
            });
        });
    }

    fn dialogs(&mut self, ctx: &egui::Context) {
        let Some(ask) = self.ask else { return };
        let text = match ask {
            Ask::Restore => "Close the game first. Restore this backup? The current files are backed up before.",
            Ask::ResetButtons => "Close the game first. Put the gamepad buttons back to the defaults? The current settings are backed up before.",
        };
        let mut answer = None;
        let frame = egui::Frame::new().fill(theme::METAL).stroke(egui::Stroke::new(2.0, theme::BLUE)).corner_radius(10).inner_margin(22);
        let modal = egui::Modal::new(egui::Id::unique("ask")).frame(frame).show(ctx, |ui| {
            ui.set_width(420.0);
            ui.label(RichText::new(theme::spaced("Please confirm")).font(display(14.0)).color(theme::BLUE_GLOW));
            ui.add_space(8.0);
            ui.label(text);
            ui.add_space(14.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if pill(ui, "Yes", vec2(110.0, 34.0), true).clicked() {
                    answer = Some(true);
                }
                if pill(ui, "No", vec2(110.0, 34.0), false).clicked() {
                    answer = Some(false);
                }
            });
        });
        if modal.should_close() {
            answer = Some(false);
        }
        if let Some(yes) = answer {
            self.ask = None;
            if yes {
                self.confirmed(ask);
            }
        }
    }
}

fn not_installed(ui: &mut egui::Ui) {
    ui.add_space(40.0);
    ui.vertical_centered(|ui| {
        ui.label(RichText::new("The game is not installed yet: choose its CD image or game folder in General and press Play.").color(theme::TEXT_DIM));
    });
}

fn no_options(ui: &mut egui::Ui) {
    hint(ui, "The game's own options appear here once the game has written its config.txt (when it is left by Exit to Windows).");
}

/// A volume in percent, in the game menu's steps.
fn volume(ui: &mut egui::Ui, v: &mut u32) {
    ui.add(egui::Slider::new(v, 0..=100).step_by(VOLUME_STEP as f64).suffix(" %"));
}

/// A line of explanation under the settings.
fn hint(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).color(theme::TEXT_DIM));
}

/// One or two on/off settings in a row, the second in a column of its own.
fn checks(ui: &mut egui::Ui, a: (&mut bool, &str), b: Option<(&mut bool, &str)>) {
    row(ui, "", |ui| {
        let start = ui.cursor().min.x;
        ui.checkbox(a.0, a.1);
        if let Some((v, name)) = b {
            ui.add_space((start + 220.0 - ui.cursor().min.x).max(8.0));
            ui.checkbox(v, name);
        }
    });
}

fn open_folder(dir: &Path) -> std::io::Result<()> {
    let program = if cfg!(windows) { "explorer.exe" } else { "xdg-open" };
    Command::new(program).arg(dir).spawn().map(drop)
}

/// A setting's row: its name in a column of its own, the control beside it.
fn row(ui: &mut egui::Ui, name: &str, control: impl FnOnce(&mut egui::Ui)) {
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(vec2(180.0, 30.0), Sense::hover());
        ui.painter().text(rect.left_center() + vec2(4.0, 0.0), egui::Align2::LEFT_CENTER, name, egui::FontId::proportional(15.0), theme::TEXT);
        control(ui);
    });
}

fn choice(ui: &mut egui::Ui, id: &str, value: &mut u32, items: &[(u32, &str)]) {
    let shown = items.iter().find(|i| i.0 == *value).map_or("", |i| i.1);
    ComboBox::from_id_salt(id).selected_text(shown).show_ui(ui, |ui| {
        for &(v, name) in items {
            ui.selectable_value(value, v, name);
        }
    });
}

/// The Resolution list as the settings menu's: Auto (the window's size), the sizes that fit the
/// display, and `current` when it is none of them.
fn resolutions(current: u32) -> Vec<(u32, String)> {
    let (dw, dh) = desktop();
    let mut items = vec![(0, "Auto (the window's size)".to_string())];
    items.extend(SIZES.iter().filter(|&&(w, h)| w <= dw && h <= dh).map(|&(w, h)| (w << 16 | h, format!("{w}x{h}"))));
    if current != 0 && !items.iter().any(|i| i.0 == current) {
        items.push((current, format!("{}x{}", current >> 16, current & 0xffff)));
    }
    items
}

#[cfg(windows)]
fn desktop() -> (u32, u32) {
    use windows_sys::Win32::Graphics::Gdi::{DEVMODEW, ENUM_CURRENT_SETTINGS, EnumDisplaySettingsW};
    let mut mode: DEVMODEW = unsafe { std::mem::zeroed() };
    mode.dmSize = std::mem::size_of::<DEVMODEW>() as u16;
    if unsafe { EnumDisplaySettingsW(std::ptr::null(), ENUM_CURRENT_SETTINGS, &mut mode) } != 0 {
        (mode.dmPelsWidth, mode.dmPelsHeight)
    } else {
        (u32::MAX, u32::MAX)
    }
}

/// Elsewhere every size (the game's menu lists those that fit).
#[cfg(not(windows))]
fn desktop() -> (u32, u32) {
    (u32::MAX, u32::MAX)
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let full = ui.max_rect();
        theme::background(ui.painter(), full);
        let inner = full.shrink2(vec2(24.0, 18.0));
        ui.scope_builder(egui::UiBuilder::new().max_rect(inner), |ui| {
            self.header(ui);
            ui.add_space(18.0);
            let rect = egui::Rect::from_min_max(ui.cursor().min, egui::pos2(inner.right(), inner.bottom() - 62.0));
            theme::panel(ui.painter(), rect);
            ui.scope_builder(egui::UiBuilder::new().max_rect(rect.shrink2(vec2(24.0, 18.0))), |ui| {
                egui::ScrollArea::vertical().id_salt(self.tab).auto_shrink(false).show(ui, |ui| match self.tab {
                    0 => self.general_tab(ui),
                    1 => self.video_tab(ui),
                    2 => self.audio_tab(ui),
                    3 => self.controls_tab(ui),
                    _ => self.backups_tab(ui),
                })
            });
            let bottom = egui::Rect::from_min_max(egui::pos2(inner.left(), inner.bottom() - 42.0), inner.max);
            ui.scope_builder(egui::UiBuilder::new().max_rect(bottom), |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&self.status).color(theme::TEXT_DIM));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let idle = self.installing.is_none();
                        if ui.add_enabled_ui(idle, |ui| pill(ui, "Play", vec2(150.0, 42.0), true)).inner.clicked() {
                            self.play(&ctx);
                        }
                        if self.tab < TABS.len() - 1 && self.game.is_some() {
                            ui.add_space(6.0);
                            if pill(ui, "Reload", vec2(130.0, 42.0), false)
                                .on_hover_text("Read the settings again from the game's files (after the game changed them)")
                                .clicked()
                            {
                                self.reload();
                                self.status = "Game settings read again.".into();
                            }
                        }
                    });
                });
            });
        });
        self.dialogs(&ctx);
        self.installed();
        // every change is saved at once
        self.save();
    }
}
