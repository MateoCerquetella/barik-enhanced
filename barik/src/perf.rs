//! Performance mode: one global setting that scales refresh intervals.

use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    BatterySaver,
    Balanced,
    MaxPerformance,
}

impl Mode {
    pub const ALL: [Mode; 3] = [Mode::BatterySaver, Mode::Balanced, Mode::MaxPerformance];

    pub fn key(self) -> &'static str {
        match self {
            Mode::BatterySaver => "battery-saver",
            Mode::Balanced => "balanced",
            Mode::MaxPerformance => "max-performance",
        }
    }

    pub fn from_key(s: &str) -> Option<Mode> {
        Mode::ALL.into_iter().find(|m| m.key() == s)
    }

    pub fn name(self) -> &'static str {
        match self {
            Mode::BatterySaver => "Battery Saver",
            Mode::Balanced => "Balanced",
            Mode::MaxPerformance => "Max Performance",
        }
    }

    /// Seconds between refreshes for a data source (Swift `getTimerIntervals`).
    pub fn seconds(self, source: Source) -> f64 {
        use Source::*;
        let row: [f64; 3] = match source {
            Spaces => [5.0, 2.0, 0.1],
            NowPlaying => [5.0, 3.0, 0.3],
            Battery => [30.0, 10.0, 1.0],
            Network => [5.0, 5.0, 5.0],
        };
        row[self as usize]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Spaces,
    NowPlaying,
    Battery,
    Network,
}

static MODE: AtomicU8 = AtomicU8::new(Mode::BatterySaver as u8);
const DEFAULTS_KEY: &str = "performance_mode";

pub fn current() -> Mode {
    Mode::ALL[MODE.load(Ordering::Relaxed) as usize]
}

/// Reads the persisted mode (same `UserDefaults` key as the Swift app).
pub fn load() {
    if let Some(m) = crate::sys::defaults_get(DEFAULTS_KEY).as_deref().and_then(Mode::from_key) {
        MODE.store(m as u8, Ordering::Relaxed);
    }
}

pub fn set(mode: Mode) {
    MODE.store(mode as u8, Ordering::Relaxed);
    crate::sys::defaults_set(DEFAULTS_KEY, mode.key());
    // Pollers re-read their interval each cycle; poke them so it applies now.
    crate::poll::poke_all();
}

pub fn interval(source: Source) -> Duration {
    Duration::from_secs_f64(current().seconds(source))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interval_table_matches_swift() {
        assert_eq!(Mode::BatterySaver.seconds(Source::Battery), 30.0);
        assert_eq!(Mode::Balanced.seconds(Source::Spaces), 2.0);
        assert_eq!(Mode::MaxPerformance.seconds(Source::NowPlaying), 0.3);
        assert_eq!(Mode::from_key("balanced"), Some(Mode::Balanced));
        assert_eq!(Mode::from_key("turbo"), None);
    }
}
