//! Side effects widgets may trigger, independent of the UI toolkit.
//!
//! On macOS these route to `platform::sys_impl`; elsewhere they are inert so
//! the portable core (layout, config, parsers) builds and tests on any OS.

#[cfg(target_os = "macos")]
pub use crate::platform::sys_impl::*;

#[cfg(not(target_os = "macos"))]
pub use stub::*;

#[cfg(not(target_os = "macos"))]
mod stub {
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Mutex;

    pub static INVALIDATIONS: AtomicUsize = AtomicUsize::new(0);
    static DEFAULTS: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);

    /// Requests a redraw of every bar and the open popup. Callable from any thread.
    pub fn invalidate() {
        INVALIDATIONS.fetch_add(1, Ordering::Relaxed);
    }

    /// Runs `f` on the main thread (immediately here).
    pub fn run_on_main(f: impl FnOnce() + Send + 'static) {
        f()
    }

    pub fn open_url(_url: &str) {}

    pub fn open_path(_path: &str) {}

    /// Modal single-line text prompt. `None` when cancelled.
    pub fn prompt_text(_title: &str, _message: &str, default: &str) -> Option<String> {
        Some(default.to_owned())
    }

    pub fn notify(_title: &str, _body: &str) {}

    pub fn defaults_get(key: &str) -> Option<String> {
        DEFAULTS.lock().unwrap().as_ref()?.get(key).cloned()
    }

    pub fn defaults_set(key: &str, value: &str) {
        DEFAULTS.lock().unwrap().get_or_insert_with(HashMap::new).insert(key.into(), value.into());
    }

    pub fn defaults_get_int(key: &str) -> Option<i64> {
        defaults_get(key)?.parse().ok()
    }

    pub fn defaults_set_int(key: &str, value: i64) {
        defaults_set(key, &value.to_string());
    }
}
