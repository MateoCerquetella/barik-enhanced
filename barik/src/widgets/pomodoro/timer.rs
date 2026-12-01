//! Pomodoro state machine (Swift `PomodoroManager`), driven by one `tick()`
//! per second.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Idle,
    Working,
    ShortBreak,
    LongBreak,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Pomodoro {
    pub phase: Phase,
    /// Seconds left in the current phase.
    pub remaining: i64,
    pub completed: i64,
    pub work: i64,
    pub short_break: i64,
    pub long_break: i64,
    pub before_long_break: i64,
}

impl Default for Pomodoro {
    fn default() -> Self {
        Pomodoro {
            phase: Phase::Idle,
            remaining: 25 * 60,
            completed: 0,
            work: 25 * 60,
            short_break: 5 * 60,
            long_break: 15 * 60,
            before_long_break: 4,
        }
    }
}

impl Pomodoro {
    pub fn time_string(&self) -> String {
        format!("{:02}:{:02}", self.remaining / 60, self.remaining % 60)
    }

    pub fn progress(&self) -> f64 {
        let total = match self.phase {
            Phase::Idle => return 0.0,
            Phase::Working => self.work,
            Phase::ShortBreak => self.short_break,
            Phase::LongBreak => self.long_break,
        };
        if total > 0 {
            1.0 - self.remaining as f64 / total as f64
        } else {
            0.0
        }
    }

    pub fn start_work(&mut self) {
        self.phase = Phase::Working;
        self.remaining = self.work;
    }

    pub fn start_break(&mut self) {
        // Swift traps on `% 0`; treat a zero setting as "every pomodoro".
        let every = self.before_long_break.max(1);
        if self.completed > 0 && self.completed % every == 0 {
            self.phase = Phase::LongBreak;
            self.remaining = self.long_break;
        } else {
            self.phase = Phase::ShortBreak;
            self.remaining = self.short_break;
        }
    }

    pub fn stop(&mut self) {
        self.phase = Phase::Idle;
        self.remaining = self.work;
    }

    /// One second elapsed. Returns the notification (title, body) when a
    /// phase completes. Like Swift, a phase ends on the tick after reaching 0.
    pub fn tick(&mut self) -> Option<(&'static str, String)> {
        if self.phase == Phase::Idle {
            return None;
        }
        if self.remaining > 0 {
            self.remaining -= 1;
            return None;
        }
        let note = match self.phase {
            Phase::Working => {
                ("Pomodoro Complete!", format!("Time for a break. You've completed {} pomodoros.", self.completed + 1))
            }
            _ => ("Break Over!", "Ready for another focus session?".to_owned()),
        };
        match self.phase {
            Phase::Working => {
                self.completed += 1;
                self.start_break();
            }
            _ => self.stop(),
        }
        Some(note)
    }

    /// Config values in minutes, applied like `PomodoroWidget.onAppear`.
    pub fn configure(&mut self, work: Option<i64>, short: Option<i64>, long: Option<i64>, count: Option<i64>) {
        if let Some(m) = work {
            self.work = m * 60;
        }
        if let Some(m) = short {
            self.short_break = m * 60;
        }
        if let Some(m) = long {
            self.long_break = m * 60;
        }
        if let Some(c) = count {
            self.before_long_break = c;
        }
        if self.phase == Phase::Idle {
            self.remaining = self.work;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quick() -> Pomodoro {
        let mut p = Pomodoro::default();
        p.configure(Some(1), Some(1), Some(2), Some(2));
        p
    }

    #[test]
    fn defaults_and_time_string() {
        let p = Pomodoro::default();
        assert_eq!(p.time_string(), "25:00");
        assert_eq!(p.progress(), 0.0);
        let p = Pomodoro { remaining: 65, ..Pomodoro::default() };
        assert_eq!(p.time_string(), "01:05");
        let p = Pomodoro { remaining: 9, ..Pomodoro::default() };
        assert_eq!(p.time_string(), "00:09");
    }

    #[test]
    fn configure_sets_minutes_and_idle_remaining() {
        let p = quick();
        assert_eq!((p.work, p.short_break, p.long_break, p.before_long_break), (60, 60, 120, 2));
        assert_eq!(p.remaining, 60);
        let mut running = Pomodoro::default();
        running.start_work();
        running.remaining = 100;
        running.configure(Some(50), None, None, None);
        assert_eq!(running.remaining, 100);
        assert_eq!(running.work, 3000);
    }

    #[test]
    fn progress_counts_up_through_phase() {
        let mut p = Pomodoro::default();
        p.start_work();
        assert_eq!(p.progress(), 0.0);
        p.remaining = 15 * 60;
        assert!((p.progress() - 0.4).abs() < 1e-12);
        p.phase = Phase::ShortBreak;
        p.remaining = 60;
        assert!((p.progress() - 0.8).abs() < 1e-12);
    }

    #[test]
    fn work_completes_one_tick_after_zero_and_starts_short_break() {
        let mut p = quick();
        p.start_work();
        for _ in 0..60 {
            assert_eq!(p.tick(), None);
        }
        assert_eq!((p.phase, p.remaining), (Phase::Working, 0));
        let note = p.tick().unwrap();
        assert_eq!(note.0, "Pomodoro Complete!");
        assert_eq!(note.1, "Time for a break. You've completed 1 pomodoros.");
        assert_eq!((p.phase, p.remaining, p.completed), (Phase::ShortBreak, 60, 1));
    }

    #[test]
    fn every_nth_pomodoro_earns_a_long_break() {
        let mut p = quick();
        p.completed = 1;
        p.start_work();
        p.remaining = 0;
        assert_eq!(p.tick().unwrap().1, "Time for a break. You've completed 2 pomodoros.");
        assert_eq!((p.phase, p.remaining, p.completed), (Phase::LongBreak, 120, 2));
    }

    #[test]
    fn break_end_returns_to_idle() {
        let mut p = quick();
        p.phase = Phase::LongBreak;
        p.remaining = 0;
        assert_eq!(p.tick(), Some(("Break Over!", "Ready for another focus session?".to_owned())));
        assert_eq!((p.phase, p.remaining), (Phase::Idle, 60));
        assert_eq!(p.tick(), None);
        assert_eq!(p.remaining, 60);
    }

    #[test]
    fn stop_resets_to_work_duration() {
        let mut p = quick();
        p.start_work();
        p.tick();
        p.stop();
        assert_eq!((p.phase, p.remaining), (Phase::Idle, 60));
    }

    #[test]
    fn zero_long_break_interval_does_not_panic() {
        let mut p = quick();
        p.before_long_break = 0;
        p.completed = 3;
        p.start_break();
        assert_eq!(p.phase, Phase::LongBreak);
    }
}
