//! What the log says about the computer, for players' reports (a slow game, a crash): at the
//! start the program, the system, the processor, memory and the port's settings (`start`);
//! OpenGL's driver once the window has its context (`gl`). Lines start with "system:".

use super::log;
use std::path::Path;

/// The program, the system, the processor, memory, the port's settings.
pub fn start(game_dir: &Path) {
    let id = crate::game::id();
    log!("system: {} {} ({})", id.title, id.version, std::env::consts::OS);
    log!("system: {}", os());
    let threads = std::thread::available_parallelism().map_or(0, |n| n.get());
    log!("system: {} ({threads} threads)", cpu());
    if let Some(mb) = memory_mb() {
        log!("system: {} MB memory", mb);
    }
    log!("system: settings {}", settings(game_dir));
}

/// OpenGL's vendor, renderer and version (the driver).
pub fn gl(gl: &glow::Context) {
    use glow::HasContext;
    let s = |p| unsafe { gl.get_parameter_string(p) };
    log!(
        "system: OpenGL {} / {} / {}",
        s(glow::VENDOR),
        s(glow::RENDERER),
        s(glow::VERSION)
    );
}

/// The processor's name (CPUID's brand string).
fn cpu() -> String {
    #[cfg(target_arch = "x86_64")]
    {
        use std::arch::x86_64::__cpuid;
        if __cpuid(0x8000_0000).eax >= 0x8000_0004 {
            let mut b = Vec::with_capacity(48);
            for leaf in 0x8000_0002..=0x8000_0004u32 {
                let r = __cpuid(leaf);
                for v in [r.eax, r.ebx, r.ecx, r.edx] {
                    b.extend_from_slice(&v.to_le_bytes());
                }
            }
            let name = String::from_utf8_lossy(&b);
            return name.trim_matches(|c: char| c == '\0' || c.is_whitespace()).to_string();
        }
    }
    "unknown processor".into()
}

/// The system's name and version.
fn os() -> String {
    #[cfg(windows)]
    {
        #[repr(C)]
        struct Info {
            size: u32,
            major: u32,
            minor: u32,
            build: u32,
            platform: u32,
            sp: [u16; 128],
        }
        use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
        // RtlGetVersion tells the real version (GetVersionEx tells what the manifest allows)
        unsafe {
            let ntdll = GetModuleHandleA(c"ntdll.dll".as_ptr() as _);
            if let Some(f) = GetProcAddress(ntdll, c"RtlGetVersion".as_ptr() as _) {
                let f: unsafe extern "system" fn(*mut Info) -> i32 = std::mem::transmute(f);
                let mut i: Info = std::mem::zeroed();
                i.size = size_of::<Info>() as u32;
                if f(&mut i) == 0 {
                    let name = if i.major == 10 && i.build >= 22000 { "11" } else { "10" };
                    let name = if i.major == 10 { name.to_string() } else { format!("{}.{}", i.major, i.minor) };
                    return format!("Windows {name} (build {})", i.build);
                }
            }
        }
        "Windows (version unknown)".into()
    }
    #[cfg(not(windows))]
    {
        let pretty = std::fs::read_to_string("/etc/os-release").ok().and_then(|t| {
            t.lines()
                .find_map(|l| l.strip_prefix("PRETTY_NAME="))
                .map(|v| v.trim_matches('"').to_string())
        });
        let kernel = std::fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default();
        format!(
            "{} (kernel {})",
            pretty.unwrap_or_else(|| "Linux".into()),
            kernel.trim()
        )
    }
}

/// The computer's memory in MB.
fn memory_mb() -> Option<u64> {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
        let mut m: MEMORYSTATUSEX = std::mem::zeroed();
        m.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
        (GlobalMemoryStatusEx(&mut m) != 0).then(|| m.ullTotalPhys >> 20)
    }
    #[cfg(not(windows))]
    {
        let t = std::fs::read_to_string("/proc/meminfo").ok()?;
        let kb: u64 = t
            .lines()
            .find_map(|l| l.strip_prefix("MemTotal:"))?
            .trim()
            .trim_end_matches("kB")
            .trim()
            .parse()
            .ok()?;
        Some(kb >> 10)
    }
}

/// The port's settings: the values of the game's own key in `registry.txt` (its first part),
/// as `name=value` (dwords as numbers).
fn settings(game_dir: &Path) -> String {
    let Ok(text) = std::fs::read_to_string(game_dir.join("registry.txt")) else {
        return "(none saved)".into();
    };
    let values: Vec<String> = text
        .lines()
        .skip_while(|l| !l.starts_with('['))
        .skip(1)
        .take_while(|l| !l.starts_with('['))
        .filter_map(|l| {
            let (k, v) = l.split_once(" = ")?;
            let v = match v.strip_prefix("dword:") {
                Some(h) => u32::from_str_radix(h, 16).map_or(v.to_string(), |n| n.to_string()),
                None => v.to_string(),
            };
            Some(format!("{}={v}", k.trim()))
        })
        .collect();
    if values.is_empty() {
        "(none saved)".into()
    } else {
        values.join(" ")
    }
}
