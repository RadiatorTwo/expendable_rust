//! What the core needs to know about the game that runs: the switches on the command line
//! (`--shot s.png --input "5000:Enter" --trace-api`) and what CPUID reports.
//!
//! No environment variables (recomp_kit GUIDE section 0): they stay set until deleted by
//! hand. A switch is `--name value`, `--name=value` or `--name` alone ("1"); the name is
//! looked up in capitals with `_` for `-` (`--trace-api` is "TRACE_API"). A value may not
//! start with "--". Words before the first switch are positional (the game's folder or EXE).

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

struct Args {
    positional: Vec<String>,
    switches: Vec<(String, String)>,
}

fn parse(args: impl IntoIterator<Item = String>) -> Args {
    let mut a = Args {
        positional: Vec::new(),
        switches: Vec::new(),
    };
    let mut it = args.into_iter().peekable();
    while let Some(w) = it.next() {
        let Some(sw) = w.strip_prefix("--") else {
            a.positional.push(w);
            continue;
        };
        let (name, value) = match sw.split_once('=') {
            Some((n, v)) => (n, v.to_string()),
            None => match it.next_if(|v| !v.starts_with("--")) {
                Some(v) => (sw, v),
                None => (sw, "1".to_string()),
            },
        };
        a.switches.push((name.to_uppercase().replace('-', "_"), value));
    }
    a
}

fn args() -> &'static Args {
    static A: OnceLock<Args> = OnceLock::new();
    A.get_or_init(|| parse(std::env::args().skip(1)))
}

/// A switch's value, if given (the last one counts): `arg("SHOT")` for `--shot`.
pub fn arg(name: &str) -> Option<String> {
    let a = args();
    a.switches.iter().rev().find(|(n, _)| n == name).map(|(_, v)| v.clone())
}

/// Is the switch given with something other than "" and "0"?
pub fn arg_on(name: &str) -> bool {
    arg(name).is_some_and(|v| !v.is_empty() && v != "0")
}

/// The n-th word on the command line that is not a switch.
pub fn positional(n: usize) -> Option<&'static str> {
    args().positional.get(n).map(String::as_str)
}

static CPUID_MMX: AtomicBool = AtomicBool::new(false);

/// Whether CPUID reports MMX (edx bit 23). Off by default: only movd/movq are lifted, and
/// programs that see MMX take paths that need the rest. Future Cop sets it on (its own
/// behaviour since the start).
pub fn set_cpuid_mmx(on: bool) {
    CPUID_MMX.store(on, Ordering::Relaxed);
}

/// Does CPUID report MMX?
pub fn cpuid_mmx() -> bool {
    CPUID_MMX.load(Ordering::Relaxed)
}

#[cfg(test)]
mod tests {
    use super::parse;

    #[test]
    fn switches() {
        let w = |s: &str| s.split(' ').map(str::to_string).collect::<Vec<_>>();
        let a = parse(w("game --shot s.png --trace-api --input=5000:Enter --sample insn --watch"));
        assert_eq!(a.positional, ["game"]);
        let s: Vec<(&str, &str)> = a.switches.iter().map(|(n, v)| (n.as_str(), v.as_str())).collect();
        assert_eq!(
            s,
            [("SHOT", "s.png"), ("TRACE_API", "1"), ("INPUT", "5000:Enter"), ("SAMPLE", "insn"), ("WATCH", "1")]
        );
    }
}
