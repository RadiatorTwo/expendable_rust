//! Vsync and the most pictures a second, two settings of the port's menu (`options::vsync`,
//! `options::max_fps`), and the pace that keeps to them (`pace`, at each buffer swap; a Glide
//! game from `GlideExt::before_shown`). For a game whose logic takes its time step from the
//! clock: one with a fixed logic rate draws pictures between its frames instead
//! (`tween::LogicClock`, GUIDE.md 8b).
//!
//! Saved in the game's key: `VSync` (on by default), `TripleBuffering` (off by default), `MaxFps`
//! (pictures a second, 0 unlimited, the default).

use super::advapi32;
use super::setting::Setting;
use super::tween::Pacer;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

static VSYNC: Setting = Setting::new("VSync", "VSYNC", true);

/// Pictures change at the display's refresh (no tearing).
pub fn vsync() -> bool {
    VSYNC.get()
}

pub fn set_vsync(on: bool) {
    VSYNC.set(on)
}

static TRIPLE: Setting = Setting::new("TripleBuffering", "TRIPLE_BUFFERING", false);

/// With vsync: a finished picture waits for its refresh while the next is drawn, on every
/// display and in a window too, and pictures that take a little longer than a refresh come as
/// fast as they are drawn. Without, they come every second refresh (120 a second on 240 Hz where
/// 187 were drawn without vsync): even, but half as many. It costs up to a refresh of delay, and
/// some pictures stay a refresh longer than others.
pub fn triple_buffering() -> bool {
    TRIPLE.get()
}

pub fn set_triple_buffering(on: bool) {
    TRIPLE.set(on)
}

/// The menu's choices for the most pictures a second; 0 unlimited (with vsync: the display's
/// refresh).
pub const CHOICES: [u32; 10] = [30, 60, 75, 90, 120, 144, 165, 240, 360, 0];

/// The setting `MaxFps`, `u32::MAX` until read.
static MAX_FPS: AtomicU32 = AtomicU32::new(u32::MAX);

/// The most pictures a second, 0 unlimited.
pub fn max_fps() -> u32 {
    let v = MAX_FPS.load(Ordering::Relaxed);
    if v != u32::MAX {
        return v;
    }
    let v = advapi32::value("", "MaxFps")
        .and_then(|(_, d)| Some(u32::from_le_bytes(d.get(..4)?.try_into().ok()?)))
        .filter(|v| CHOICES.contains(v))
        .unwrap_or(0);
    MAX_FPS.store(v, Ordering::Relaxed);
    v
}

pub fn set_max_fps(v: u32) {
    MAX_FPS.store(v, Ordering::Relaxed);
    advapi32::set_value("", "MaxFps", 4, &v.to_le_bytes());
}

/// The shortest time between two pictures the setting allows (zero: unlimited).
pub fn min_period() -> Duration {
    match max_fps() {
        0 => Duration::ZERO,
        f => Duration::from_secs(1) / f,
    }
}

/// The time between two pictures on a display with a refresh `every`: the limit's (`limit`, zero
/// unlimited) and no less than `shortest`.
///
/// `shortest` in whole refreshes: a picture every refresh now, every second one then is uneven.
/// The limit too while that keeps near it (75 on 144 Hz: 72); else its own time, each picture at
/// the refresh next to its turn. (Always whole, 144 on 240 Hz was 120. A picture shows the game
/// at the time it is shown, so refreshes of 2, 2 and 1 move evenly.)
///
/// `triple` (`triple_buffering`): `shortest` as it is, the picture kept ready evens it out.
fn period_on(limit: Duration, shortest: Duration, every: Duration, triple: bool) -> Duration {
    let whole = |d: Duration| every * (d.div_duration_f64(every) - 0.02).ceil().max(1.0) as u32;
    let limited = whole(limit);
    let limited = if limited.div_duration_f64(limit.max(every)) > 1.05 {
        limit.max(every)
    } else {
        limited
    };
    limited.max(if triple { shortest } else { whole(shortest) })
}

/// The time between two pictures as `pace` keeps it (zero: unlimited), for `LogicClock::frame`.
pub fn period(shortest: Duration) -> Duration {
    let limit = min_period();
    match super::window::refresh_hz() {
        Some(hz) if vsync() => {
            let every = Duration::from_secs_f64(1.0 / hz);
            period_on(limit, shortest, every, triple_buffering())
        }
        _ => limit.max(shortest),
    }
}

/// Refreshes shorter than this may have a picture ready ahead (`gl::set_queue`: a refresh of
/// delay, below 100 Hz more than 10 ms) without `triple_buffering`.
const QUEUE_BELOW: Duration = Duration::from_millis(10);

/// At a buffer swap: vsync set as chosen, and the wait for this picture's turn, at least
/// `shortest` after the last (a game whose time step has a smallest unit: POD's whole
/// milliseconds). With vsync each picture has a refresh of the display it is shown at
/// (`vblank::grid`); without, or where the refreshes are not known, they come by the clock.
pub fn pace(pacer: &Pacer, shortest: Duration) {
    super::gl::set_vsync(vsync());
    let period = period(shortest);
    if !vsync() {
        return pacer.pace(period);
    }
    // the picture before is on its way to the display: with one each refresh its swap paces
    super::window::present_wait();
    let every = super::window::refresh_hz().map(|hz| Duration::from_secs_f64(1.0 / hz));
    let each = every.is_some_and(|e| period.div_duration_f64(e) < 1.02);
    let filled = super::window::fills_display();
    let queue = triple_buffering() || each && filled && every.is_some_and(|e| e < QUEUE_BELOW);
    super::gl::set_queue(queue);
    match super::vblank::grid() {
        Some(g) => pacer.pace_on(period.div_duration_f64(g.every()), &g, queue),
        // a variable refresh, or not Windows: the swap holds back what is too fast
        None if each => pacer.follow(period),
        None => pacer.pace(period),
    }
}

/// At a buffer swap, for a game that counts pictures instead of time (a menu made for the
/// displays of its day): exactly `every` between two pictures, whatever the settings. With
/// vsync on and a display whose refresh fits (`every` a whole number of refreshes) it keeps
/// to the refreshes; otherwise vsync is off for these pictures (60 Hz on a 144 Hz display:
/// a picture every third refresh would be 48 a second).
pub fn pace_fixed(pacer: &Pacer, every: Duration) {
    super::gl::set_queue(false);
    let refresh = super::window::refresh_hz().filter(|_| vsync());
    let n = refresh.map(|hz| every.as_secs_f64() * hz);
    let Some(n) = n.filter(|n| (n - n.round()).abs() < 0.03 && n.round() >= 1.0) else {
        super::gl::set_vsync(false);
        return pacer.pace(every);
    };
    super::gl::set_vsync(true);
    super::window::present_wait();
    match super::vblank::grid() {
        Some(g) => pacer.pace_on(n.round(), &g, false),
        None => pacer.pace(every),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limit_on_a_display() {
        let fps = |limit: f64, shortest_ms: f64, hz: f64| {
            let d = |fps: f64| {
                if fps == 0.0 {
                    Duration::ZERO
                } else {
                    Duration::from_secs_f64(1.0 / fps)
                }
            };
            let shortest = Duration::from_secs_f64(shortest_ms / 1000.0);
            (1.0 / period_on(d(limit), shortest, d(hz), false).as_secs_f64()).round()
        };
        // not a whole number of refreshes: the limit all the same
        assert_eq!(fps(144.0, 0.0, 240.0), 144.0);
        assert_eq!(fps(144.0, 0.0, 480.0), 144.0);
        assert_eq!(fps(120.0, 0.0, 144.0), 120.0);
        // whole, or nearly
        assert_eq!(fps(120.0, 0.0, 240.0), 120.0);
        assert_eq!(fps(60.0, 0.0, 59.94), 60.0);
        assert_eq!(fps(75.0, 0.0, 144.0), 72.0);
        // unlimited, or above the display: every refresh
        assert_eq!(fps(0.0, 0.0, 480.0), 480.0);
        assert_eq!(fps(144.0, 0.0, 60.0), 60.0);
        // pictures no closer than 2.4 ms: every second refresh
        assert_eq!(fps(0.0, 2.4, 480.0), 240.0);
    }

    #[test]
    fn slow_pictures_with_triple_buffering() {
        let fps = |limit: f64, shortest_ms: f64, hz: f64, triple: bool| {
            let every = Duration::from_secs_f64(1.0 / hz);
            let limit = if limit == 0.0 { Duration::ZERO } else { Duration::from_secs_f64(1.0 / limit) };
            let shortest = Duration::from_secs_f64(shortest_ms / 1000.0);
            (1.0 / period_on(limit, shortest, every, triple).as_secs_f64()).round()
        };
        // a little longer than a refresh: half the pictures without, as many as it makes with
        assert_eq!(fps(0.0, 10.0, 120.0, false), 60.0);
        assert_eq!(fps(0.0, 10.0, 120.0, true), 100.0);
        assert_eq!(fps(0.0, 20.0, 60.0, false), 30.0);
        assert_eq!(fps(0.0, 20.0, 60.0, true), 50.0);
        // fast enough: every refresh, never more; the limit as without
        assert_eq!(fps(0.0, 2.0, 120.0, true), 120.0);
        assert_eq!(fps(60.0, 2.0, 120.0, true), 60.0);
        assert_eq!(fps(75.0, 2.0, 144.0, true), 72.0);
        assert_eq!(fps(60.0, 20.0, 120.0, true), 50.0);
    }
}
