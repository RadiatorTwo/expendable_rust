//! The files the launcher reads and writes: its own settings (`expendable-launcher.cfg` beside
//! it), the game's settings (the port's REG_DWORDs in `game_files/Expendable/registry.txt`, the
//! game's own options in `config.txt` beside it) and backups of the game's settings (`expendable-backups` beside the launcher). The game must be
//! closed while its settings are written: it keeps its own copy in memory.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub const SETTINGS_FILE: &str = "expendable-launcher.cfg";
/// Backups go here, next to the launcher (not into `game_files`).
pub const BACKUP_DIR: &str = "expendable-backups";
/// The files of the game folder a backup holds: the port's settings, the game's own options
/// (`config.txt`: controls, sound, detail) and the savestate.
pub const SAVE_FILES: [&str; 3] = ["registry.txt", "config.txt", "savestate.bin"];
/// The game's key in registry.txt (`Identity::registry_key` in src/main.rs).
const KEY: &str = r"HKEY_LOCAL_MACHINE\Software\Rage\Expendable";

/// The launcher's own settings.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Settings {
    /// the CD image or installed game folder (GOG's) to install from
    pub image: String,
    /// the game started with `--sample`: where its time goes, every 2 s in the log
    pub perf_log: bool,
}

impl Settings {
    /// Unknown lines are ignored.
    pub fn parse(s: &str) -> Settings {
        let mut r = Settings::default();
        for line in s.lines() {
            match line.split_once('=').map(|(k, v)| (k.trim(), v.trim_end_matches('\r'))) {
                Some(("image", v)) => r.image = v.to_string(),
                Some(("perf_log", v)) => r.perf_log = v == "1",
                _ => {}
            }
        }
        r
    }

    pub fn to_text(&self) -> String {
        // a value cannot hold a line break
        format!(
            "image={}\nperf_log={}\n",
            self.image.replace(['\r', '\n'], " "),
            self.perf_log as u8
        )
    }

    /// The settings in `dir` (the defaults when there is no file).
    pub fn load(dir: &Path) -> Settings {
        std::fs::read_to_string(dir.join(SETTINGS_FILE)).map(|s| Settings::parse(&s)).unwrap_or_default()
    }

    pub fn save(&self, dir: &Path) -> std::io::Result<()> {
        write_atomic(&dir.join(SETTINGS_FILE), self.to_text().as_bytes())
    }
}

/// Write through a temporary file, so `path` is whole or unchanged.
fn write_atomic(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension("launcher-tmp");
    std::fs::write(&tmp, data)?;
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

fn io_err(kind: std::io::ErrorKind, msg: &str) -> std::io::Error {
    std::io::Error::new(kind, msg)
}

/// The DWORDs of the game's key, names in lower case (none when there is no registry.txt).
pub fn read_values(game: &Path) -> std::io::Result<std::collections::BTreeMap<String, u32>> {
    let text = match std::fs::read_to_string(game.join("registry.txt")) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Default::default()),
        Err(e) => return Err(e),
    };
    let mut in_key = false;
    let mut values = std::collections::BTreeMap::new();
    for line in text.lines().map(str::trim) {
        if let Some(section) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            in_key = section.eq_ignore_ascii_case(KEY);
        } else if in_key
            && let Some((name, value)) = line.split_once('=')
            && let Some(hex) = value.trim().strip_prefix("dword:")
            && let Ok(value) = u32::from_str_radix(hex, 16)
        {
            values.insert(name.trim().to_ascii_lowercase(), value);
        }
    }
    Ok(values)
}

/// Set DWORDs of the game's key and delete the values `remove`; other lines and keys are kept.
pub fn write_values(game: &Path, updates: &[(&str, u32)], remove: &[&str]) -> std::io::Result<()> {
    if !game.is_dir() {
        return Err(io_err(std::io::ErrorKind::NotFound, "game folder not found"));
    }
    let path = game.join("registry.txt");
    let input = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e),
    };
    let new = |out: &mut String| {
        for &(name, value) in updates {
            out.push_str(&format!("{name} = dword:{value:08x}\n"));
        }
    };
    let mut out = String::new();
    let mut in_key = false;
    let mut inserted = false;
    for line in input.lines() {
        if let Some(section) = line.trim().strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            in_key = section.eq_ignore_ascii_case(KEY);
            out.push_str(line);
            out.push('\n');
            if in_key && !inserted {
                new(&mut out);
                inserted = true;
            }
            continue;
        }
        let name = line.split_once('=').map(|(n, _)| n.trim());
        let dropped = in_key
            && name.is_some_and(|n| updates.iter().map(|u| u.0).chain(remove.iter().copied()).any(|k| k.eq_ignore_ascii_case(n)));
        if !dropped {
            out.push_str(line);
            out.push('\n');
        }
    }
    if !inserted {
        out.push_str(&format!("[{KEY}]\n"));
        new(&mut out);
    }
    write_atomic(&path, out.as_bytes())
}

// ---- the game's own options (config.txt) ---------------------------------------------------------

/// A line of config.txt as `Key   [value]`: the key and the value's byte range in the line.
fn config_entry(line: &str) -> Option<(&str, std::ops::Range<usize>)> {
    if line.trim_start().starts_with('*') {
        return None;
    }
    let open = line.find('[')?;
    let close = line.rfind(']').filter(|&c| c > open)?;
    let key = line[..open].trim();
    (!key.is_empty() && !key.contains(char::is_whitespace)).then_some((key, open + 1..close))
}

/// The game's options in config.txt, names in lower case; None when there is no config.txt
/// (the game writes one when it is left by Exit to Windows).
pub fn read_config(game: &Path) -> std::io::Result<Option<std::collections::BTreeMap<String, String>>> {
    let text = match std::fs::read_to_string(game.join("config.txt")) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let values = text
        .lines()
        .filter_map(|line| config_entry(line).map(|(k, r)| (k.to_ascii_lowercase(), line[r].trim().to_string())))
        .collect();
    Ok(Some(values))
}

/// Set numbers in config.txt: the value between the brackets changes, the rest of the line and
/// file stays; a key not there is added at the end.
pub fn write_config(game: &Path, updates: &[(&str, u32)]) -> std::io::Result<()> {
    let path = game.join("config.txt");
    let input = std::fs::read_to_string(&path)?;
    let eol = if input.contains("\r\n") { "\r\n" } else { "\n" };
    let mut done = vec![false; updates.len()];
    let mut out = String::new();
    for line in input.lines() {
        let found = config_entry(line).and_then(|(k, r)| updates.iter().position(|u| u.0.eq_ignore_ascii_case(k)).map(|i| (i, r)));
        match found {
            Some((i, r)) => {
                out.push_str(&format!("{}{}{}", &line[..r.start], updates[i].1, &line[r.end..]));
                done[i] = true;
            }
            None => out.push_str(line),
        }
        out.push_str(eol);
    }
    for (&(key, value), _) in updates.iter().zip(&done).filter(|(_, d)| !**d) {
        out.push_str(&format!("{key} [{value}]{eol}"));
    }
    write_atomic(&path, out.as_bytes())
}

// ---- backups -------------------------------------------------------------------------------------

/// Copy through a temporary file, so `to` is whole or unchanged.
fn copy_atomic(from: &Path, to: &Path) -> std::io::Result<()> {
    write_atomic(to, &std::fs::read(from)?)
}

/// A backup's name as `backup` makes it: nothing that could leave the backup folder.
pub fn valid_backup_name(name: &str) -> bool {
    name.strip_prefix("backup-").is_some_and(|rest| !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit() || c == '-'))
}

/// Copy the settings files of the game folder `game` into a new folder of `root`
/// (`backup-<seconds>`). Fails with UnexpectedEof when there is nothing to back up.
pub fn backup(game: &Path, root: &Path) -> std::io::Result<PathBuf> {
    if !SAVE_FILES.iter().any(|f| game.join(f).is_file()) {
        return Err(io_err(std::io::ErrorKind::UnexpectedEof, "there are no settings files to back up"));
    }
    std::fs::create_dir_all(root)?;
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let mut dir = None;
    for n in 0..1000u32 {
        let p = root.join(if n == 0 { format!("backup-{secs}") } else { format!("backup-{secs}-{n}") });
        match std::fs::create_dir(&p) {
            Ok(()) => {
                dir = Some(p);
                break;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    let dir = dir.ok_or_else(|| io_err(std::io::ErrorKind::Other, "cannot create a backup folder"))?;
    for name in SAVE_FILES {
        let src = game.join(name);
        if src.is_file()
            && let Err(e) = copy_atomic(&src, &dir.join(name))
        {
            let _ = std::fs::remove_dir_all(&dir);
            return Err(e);
        }
    }
    Ok(dir)
}

/// The backups in `root`, newest first.
pub fn list_backups(root: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(root) else { return Vec::new() };
    let mut names: Vec<String> = entries
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| valid_backup_name(n))
        .collect();
    let key = |name: &str| {
        let mut parts = name.strip_prefix("backup-").unwrap_or("").split('-');
        let seconds = parts.next().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
        let sequence = parts.next().and_then(|s| s.parse::<u32>().ok()).unwrap_or(0);
        (seconds, sequence)
    };
    names.sort_by_key(|name| std::cmp::Reverse(key(name)));
    names
}

/// Put the files of backup `name` (in `root`) back into `game`. The current files are backed
/// up first, so a restore can be undone. Returns how many files were restored.
pub fn restore(root: &Path, name: &str, game: &Path) -> std::io::Result<usize> {
    if !valid_backup_name(name) {
        return Err(io_err(std::io::ErrorKind::InvalidInput, "not a backup name"));
    }
    let from = root.join(name);
    if !SAVE_FILES.iter().any(|f| from.join(f).is_file()) {
        return Err(io_err(std::io::ErrorKind::InvalidData, "the backup holds no files"));
    }
    if !game.is_dir() {
        return Err(io_err(std::io::ErrorKind::NotFound, "the game is not installed"));
    }
    match backup(game, root) {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => {}
        Err(e) => return Err(e),
    }
    let mut restored = 0;
    for f in SAVE_FILES {
        let src = from.join(f);
        if src.is_file() {
            copy_atomic(&src, &game.join(f))?;
            restored += 1;
        }
    }
    Ok(restored)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(tag: &str) -> PathBuf {
        let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let d = std::env::temp_dir().join(format!("expendable-launcher-{tag}-{}-{nonce}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn values_change_and_others_stay() {
        let dir = temp("registry");
        let before = format!("[{KEY}]\nMsaa = dword:00000002\nPadMap = hex(3):0102\nName = sz:x\n\n[{KEY}\\Options]\nMsaa = dword:00000009\n");
        std::fs::write(dir.join("registry.txt"), before).unwrap();
        write_values(&dir, &[("Msaa", 8), ("MaxFps", 144)], &["PadMap"]).unwrap();
        let text = std::fs::read_to_string(dir.join("registry.txt")).unwrap();
        assert!(text.contains("Name = sz:x"));
        assert!(!text.contains("PadMap"));
        assert!(text.contains("Msaa = dword:00000009"));
        let v = read_values(&dir).unwrap();
        assert_eq!(v.get("msaa"), Some(&8));
        assert_eq!(v.get("maxfps"), Some(&144));
        write_values(&dir, &[("Msaa", 4)], &[]).unwrap();
        let text = std::fs::read_to_string(dir.join("registry.txt")).unwrap();
        assert_eq!(text.lines().filter(|l| l.starts_with("Msaa =")).count(), 2);
        assert_eq!(read_values(&dir).unwrap().get("msaa"), Some(&4));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn values_without_a_registry_file() {
        let dir = temp("new");
        assert!(read_values(&dir).unwrap().is_empty());
        write_values(&dir, &[("VSync", 0)], &[]).unwrap();
        assert_eq!(read_values(&dir).unwrap().get("vsync"), Some(&0));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn config_values_change_and_the_rest_stays() {
        let dir = temp("config");
        assert!(read_config(&dir).unwrap().is_none());
        let before = "* Display Options\r\n\r\nDetailLevel      [2]\r\n3D_Sound_Provider   [Miles Fast 2D Positional Audio]\r\n* x [9]\r\nBumpMapping      [1]\r\n";
        std::fs::write(dir.join("config.txt"), before).unwrap();
        write_config(&dir, &[("bumpmapping", 0), ("DetailLevel", 1), ("GameDifficulty", 2)]).unwrap();
        let text = std::fs::read_to_string(dir.join("config.txt")).unwrap();
        assert_eq!(
            text,
            "* Display Options\r\n\r\nDetailLevel      [1]\r\n3D_Sound_Provider   [Miles Fast 2D Positional Audio]\r\n* x [9]\r\nBumpMapping      [0]\r\nGameDifficulty [2]\r\n"
        );
        let v = read_config(&dir).unwrap().unwrap();
        assert_eq!(v.get("detaillevel").map(String::as_str), Some("1"));
        assert_eq!(v.get("3d_sound_provider").map(String::as_str), Some("Miles Fast 2D Positional Audio"));
        assert_eq!(v.get("gamedifficulty").map(String::as_str), Some("2"));
        assert!(!v.contains_key("*"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn settings_survive_a_save_and_load() {
        let dir = temp("settings");
        assert_eq!(Settings::load(&dir), Settings::default());
        let s = Settings { image: r"D:\Images\Expendable.cue".into(), perf_log: true };
        s.save(&dir).unwrap();
        assert_eq!(Settings::load(&dir), s);
        assert_eq!(Settings::parse(&Settings { image: "a\nb".into(), perf_log: false }.to_text()).image, "a b");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn backup_and_restore_round_trip() {
        let root = temp("backup");
        let (game, backups) = (root.join("game"), root.join("backups"));
        std::fs::create_dir_all(&game).unwrap();
        assert!(backup(&game, &backups).is_err());
        std::fs::write(game.join("config.txt"), "old").unwrap();
        let first = backup(&game, &backups).unwrap();
        std::fs::write(game.join("config.txt"), "new").unwrap();
        let name = first.file_name().unwrap().to_str().unwrap().to_string();
        assert_eq!(restore(&backups, &name, &game).unwrap(), 1);
        assert_eq!(std::fs::read_to_string(game.join("config.txt")).unwrap(), "old");
        let all = list_backups(&backups);
        assert_eq!(all.len(), 2);
        let kept = all.iter().find(|n| **n != name).unwrap();
        assert_eq!(std::fs::read_to_string(backups.join(kept).join("config.txt")).unwrap(), "new");
        for bad in ["", "backup-", "../backup-1", "backup-x", "other"] {
            assert!(!valid_backup_name(bad), "{bad:?}");
        }
        std::fs::remove_dir_all(root).unwrap();
    }
}
