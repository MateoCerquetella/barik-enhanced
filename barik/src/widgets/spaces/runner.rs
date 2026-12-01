//! CLI runner shared by the window-manager providers, plus the failure
//! circuit breaker that keeps a wedged AeroSpace/OmniWM server from costing
//! a hung process every refresh.

use crate::cmd::{self, CmdError, Output};
use std::time::{Duration, Instant};

// OmniWM's AX-backed queries normally take 30-60 ms, but can block for
// seconds while the focused app is busy (app launch, install, window churn).
// 2 s tripped timeouts in normal use; the poller is on its own thread, so a
// longer ceiling costs nothing when the server is healthy.
pub const TIMEOUT: Duration = Duration::from_secs(5);
const FAILURES_TO_OPEN: u32 = 3;
const PAUSE: Duration = Duration::from_secs(60);

pub trait Runner: Send {
    fn run(&mut self, args: &[&str]) -> Result<Output, CmdError>;
}

pub struct Cli {
    pub path: String,
}

impl Runner for Cli {
    fn run(&mut self, args: &[&str]) -> Result<Output, CmdError> {
        cmd::run(&self.path, args, TIMEOUT)
    }
}

/// Stdout of a successful run; failures are logged and yield `None`.
pub fn plain(runner: &mut dyn Runner, label: &str, args: &[&str]) -> Option<Vec<u8>> {
    match runner.run(args) {
        Ok(o) if o.ok() => Some(o.stdout),
        Ok(o) => {
            eprintln!(
                "barik: {label} {} failed ({}): {}",
                args.join(" "),
                o.status,
                String::from_utf8_lossy(&o.stderr).trim()
            );
            None
        }
        Err(e) => {
            eprintln!("barik: {label} {}: {e}", args.join(" "));
            None
        }
    }
}

#[derive(Debug, Default)]
pub struct Breaker {
    failures: u32,
    paused_until: Option<Instant>,
}

impl Breaker {
    pub fn is_open(&self, now: Instant) -> bool {
        self.paused_until.is_some_and(|t| t > now)
    }

    fn record_failure(&mut self, now: Instant) {
        self.failures += 1;
        if self.failures >= FAILURES_TO_OPEN {
            self.paused_until = Some(now + PAUSE);
            self.failures = 0;
        }
    }

    fn record_success(&mut self) {
        self.failures = 0;
        self.paused_until = None;
    }

    /// Runs `args` unless the breaker is open. Timeouts and non-zero exits
    /// count as failures; a missing binary does not (as in the Swift app).
    pub fn call(&mut self, runner: &mut dyn Runner, label: &str, args: &[&str], now: Instant) -> Option<Vec<u8>> {
        if self.is_open(now) {
            return None;
        }
        match runner.run(args) {
            Ok(o) if o.ok() => {
                self.record_success();
                Some(o.stdout)
            }
            Ok(o) => {
                self.record_failure(now);
                eprintln!(
                    "barik: {label} command failed ({}): {}",
                    o.status,
                    String::from_utf8_lossy(&o.stderr).trim()
                );
                None
            }
            Err(CmdError::Spawn(e)) => {
                eprintln!("barik: {label} error: {e}");
                None
            }
            Err(e) => {
                self.record_failure(now);
                eprintln!("barik: {label} command {}: {e}", args.join(" "));
                None
            }
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};

    pub enum Reply {
        Ok(&'static str),
        Fail,
        Timeout,
        Missing,
    }

    /// Replays canned replies in order and records every invocation.
    #[derive(Clone, Default)]
    pub struct Fake {
        pub replies: Arc<Mutex<VecDeque<Reply>>>,
        pub calls: Arc<Mutex<Vec<String>>>,
    }

    impl Fake {
        pub fn new(replies: Vec<Reply>) -> Fake {
            Fake { replies: Arc::new(Mutex::new(replies.into())), calls: Default::default() }
        }

        pub fn calls(&self) -> Vec<String> {
            self.calls.lock().unwrap().clone()
        }
    }

    impl Runner for Fake {
        fn run(&mut self, args: &[&str]) -> Result<Output, CmdError> {
            self.calls.lock().unwrap().push(args.join(" "));
            let out =
                |status: i32, stdout: &str| Output { status, stdout: stdout.as_bytes().to_vec(), stderr: Vec::new() };
            match self.replies.lock().unwrap().pop_front() {
                Some(Reply::Ok(s)) => Ok(out(0, s)),
                Some(Reply::Fail) => Ok(out(1, "")),
                Some(Reply::Timeout) => Err(CmdError::Timeout),
                Some(Reply::Missing) | None => {
                    Err(CmdError::Spawn(std::io::Error::new(std::io::ErrorKind::NotFound, "missing")))
                }
            }
        }
    }

    #[test]
    fn three_failures_pause_calls_for_a_minute() {
        let mut fake = Fake::new(vec![Reply::Timeout, Reply::Fail, Reply::Timeout, Reply::Ok("late")]);
        let mut b = Breaker::default();
        let t0 = Instant::now();
        assert_eq!(b.call(&mut fake, "wm", &["a"], t0), None);
        assert_eq!(b.call(&mut fake, "wm", &["b"], t0), None);
        assert!(!b.is_open(t0));
        assert_eq!(b.call(&mut fake, "wm", &["c"], t0), None);
        assert!(b.is_open(t0));
        assert_eq!(b.call(&mut fake, "wm", &["d"], t0 + Duration::from_secs(59)), None);
        assert_eq!(fake.calls(), vec!["a", "b", "c"]);
        assert_eq!(b.call(&mut fake, "wm", &["e"], t0 + Duration::from_secs(61)), Some(b"late".to_vec()));
        assert_eq!(fake.calls(), vec!["a", "b", "c", "e"]);
    }

    #[test]
    fn success_resets_the_failure_count_and_missing_binary_does_not_count() {
        let mut fake = Fake::new(vec![
            Reply::Fail,
            Reply::Fail,
            Reply::Ok("x"),
            Reply::Fail,
            Reply::Missing,
            Reply::Missing,
            Reply::Fail,
        ]);
        let mut b = Breaker::default();
        let t0 = Instant::now();
        for _ in 0..7 {
            b.call(&mut fake, "wm", &["q"], t0);
        }
        assert!(!b.is_open(t0));
        assert_eq!(fake.calls().len(), 7);
    }
}
