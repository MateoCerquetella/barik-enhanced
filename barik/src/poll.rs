//! Background refresh loops.
//!
//! Each [`Poller`] owns one thread that runs its job, then sleeps for the
//! current interval. A job never overlaps itself, so a slow data source cannot
//! pile up work, and dropping the handle stops the thread. That makes widget
//! teardown leak-free by construction.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::thread::{self, Thread};
use std::time::{Duration, Instant};

struct Inner {
    stop: AtomicBool,
    poked: AtomicBool,
    thread: Thread,
}

impl Inner {
    fn wake(&self) {
        self.thread.unpark();
    }
}

pub struct Poller {
    inner: Arc<Inner>,
}

static ALL: Mutex<Vec<Weak<Inner>>> = Mutex::new(Vec::new());

impl Poller {
    /// Runs `job` now and then every `interval()` until dropped.
    /// `interval` is re-read each cycle so performance-mode changes apply.
    pub fn spawn(
        name: &str,
        interval: impl Fn() -> Duration + Send + 'static,
        mut job: impl FnMut() + Send + 'static,
    ) -> Poller {
        let (tx, rx) = std::sync::mpsc::sync_channel::<Arc<Inner>>(1);
        let handle = thread::Builder::new()
            .name(format!("barik-{name}"))
            .stack_size(512 * 1024)
            .spawn(move || {
                let inner = rx.recv().expect("poller handshake");
                while !inner.stop.load(Ordering::Acquire) {
                    // One misbehaving widget must not take the app down.
                    if catch_unwind(AssertUnwindSafe(|| run_job(&mut job))).is_err() {
                        eprintln!("barik: poller job panicked; retrying next cycle");
                    }
                    let deadline = Instant::now() + interval();
                    loop {
                        if inner.stop.load(Ordering::Acquire) || inner.poked.swap(false, Ordering::AcqRel) {
                            break;
                        }
                        let now = Instant::now();
                        if now >= deadline {
                            break;
                        }
                        thread::park_timeout(deadline - now);
                    }
                }
            })
            .expect("spawn poller thread");
        let inner = Arc::new(Inner {
            stop: AtomicBool::new(false),
            poked: AtomicBool::new(false),
            thread: handle.thread().clone(),
        });
        tx.send(inner.clone()).expect("poller handshake");
        let mut all = ALL.lock().unwrap_or_else(|e| e.into_inner());
        all.retain(|w| w.strong_count() > 0);
        all.push(Arc::downgrade(&inner));
        Poller { inner }
    }

    /// Runs the job again as soon as the current run (if any) finishes.
    pub fn poke(&self) {
        self.inner.poked.store(true, Ordering::Release);
        self.inner.wake();
    }
}

impl Drop for Poller {
    fn drop(&mut self) {
        // Never join: a job blocked on I/O must not stall the main thread.
        self.inner.stop.store(true, Ordering::Release);
        self.inner.wake();
    }
}

/// Background threads have no autorelease pool by default, so anything an
/// Apple framework autoreleases inside a job would otherwise never be freed.
#[cfg(target_os = "macos")]
fn run_job(job: &mut impl FnMut()) {
    objc2::rc::autoreleasepool(|_| job());
}

#[cfg(not(target_os = "macos"))]
fn run_job(job: &mut impl FnMut()) {
    job();
}

/// Refreshes every live poller, e.g. after wake from sleep.
pub fn poke_all() {
    let all = ALL.lock().unwrap_or_else(|e| e.into_inner());
    for inner in all.iter().filter_map(Weak::upgrade) {
        inner.poked.store(true, Ordering::Release);
        inner.wake();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    fn wait_for(cond: impl Fn() -> bool) -> bool {
        let end = Instant::now() + Duration::from_secs(3);
        while Instant::now() < end {
            if cond() {
                return true;
            }
            thread::sleep(Duration::from_millis(5));
        }
        false
    }

    #[test]
    fn runs_immediately_then_on_poke_and_stops_on_drop() {
        let runs = Arc::new(AtomicUsize::new(0));
        let r = runs.clone();
        let p = Poller::spawn(
            "t",
            || Duration::from_secs(3600),
            move || {
                r.fetch_add(1, Ordering::SeqCst);
            },
        );
        assert!(wait_for(|| runs.load(Ordering::SeqCst) == 1));
        p.poke();
        assert!(wait_for(|| runs.load(Ordering::SeqCst) == 2));
        drop(p);
        thread::sleep(Duration::from_millis(50));
        assert_eq!(runs.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn slow_job_never_overlaps() {
        let active = Arc::new(AtomicUsize::new(0));
        let max_seen = Arc::new(AtomicUsize::new(0));
        let runs = Arc::new(AtomicUsize::new(0));
        let (a, m, r) = (active.clone(), max_seen.clone(), runs.clone());
        let p = Poller::spawn(
            "slow",
            || Duration::from_millis(1),
            move || {
                let now = a.fetch_add(1, Ordering::SeqCst) + 1;
                m.fetch_max(now, Ordering::SeqCst);
                thread::sleep(Duration::from_millis(20));
                a.fetch_sub(1, Ordering::SeqCst);
                r.fetch_add(1, Ordering::SeqCst);
            },
        );
        for _ in 0..20 {
            p.poke();
        }
        assert!(wait_for(|| runs.load(Ordering::SeqCst) >= 3));
        assert_eq!(max_seen.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn panicking_job_keeps_running() {
        let runs = Arc::new(AtomicUsize::new(0));
        let r = runs.clone();
        let _p = Poller::spawn(
            "panic",
            || Duration::from_millis(1),
            move || {
                if r.fetch_add(1, Ordering::SeqCst) == 0 {
                    panic!("first run fails");
                }
            },
        );
        assert!(wait_for(|| runs.load(Ordering::SeqCst) >= 2));
    }
}
