//! macOS implementations of [`crate::sys`].

use dispatch2::DispatchQueue;
use objc2::rc::Retained;
use objc2::{MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{NSAlert, NSAlertFirstButtonReturn, NSTextField, NSWorkspace};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString, NSUserDefaults, NSURL};
use std::sync::atomic::{AtomicBool, Ordering};

static REDRAW_PENDING: AtomicBool = AtomicBool::new(false);

/// Requests a redraw of every bar and the open popup. Callable from any
/// thread; bursts coalesce into a single redraw on the next main-loop turn.
pub fn invalidate() {
    if !REDRAW_PENDING.swap(true, Ordering::AcqRel) {
        DispatchQueue::main().exec_async(|| {
            REDRAW_PENDING.store(false, Ordering::Release);
            super::app::redraw();
        });
    }
}

pub fn run_on_main(f: impl FnOnce() + Send + 'static) {
    if MainThreadMarker::new().is_some() {
        f()
    } else {
        DispatchQueue::main().exec_async(f);
    }
}

pub fn open_url(url: &str) {
    let url = url.to_owned();
    run_on_main(move || {
        if let Some(u) = NSURL::URLWithString(&NSString::from_str(&url)) {
            NSWorkspace::sharedWorkspace().openURL(&u);
        }
    });
}

pub fn open_path(path: &str) {
    let path = path.to_owned();
    run_on_main(move || {
        let u = NSURL::fileURLWithPath(&NSString::from_str(&path));
        NSWorkspace::sharedWorkspace().openURL(&u);
    });
}

/// Modal single-line text prompt. Main thread only. `None` when cancelled.
pub fn prompt_text(title: &str, message: &str, default: &str) -> Option<String> {
    let mtm = MainThreadMarker::new().expect("prompt_text on main thread");
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&NSString::from_str(title));
    alert.setInformativeText(&NSString::from_str(message));
    alert.addButtonWithTitle(&NSString::from_str("OK"));
    alert.addButtonWithTitle(&NSString::from_str("Cancel"));
    let field = NSTextField::initWithFrame(
        NSTextField::alloc(mtm),
        NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(240.0, 24.0)),
    );
    field.setStringValue(&NSString::from_str(default));
    alert.setAccessoryView(Some(&field));
    let window = alert.window();
    window.setInitialFirstResponder(Some(&field));
    objc2_app_kit::NSApplication::sharedApplication(mtm).activate();
    let response = alert.runModal();
    (response == NSAlertFirstButtonReturn).then(|| field.stringValue().to_string())
}

/// Posts a user notification through `osascript`, which needs no
/// notification entitlement or permission prompt for an unsigned build.
pub fn notify(title: &str, body: &str) {
    let script = format!("display notification {} with title {}", applescript_string(body), applescript_string(title));
    std::thread::spawn(move || {
        let _ = crate::cmd::run("/usr/bin/osascript", &["-e", &script], std::time::Duration::from_secs(5));
    });
}

fn applescript_string(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

pub fn defaults_get(key: &str) -> Option<String> {
    NSUserDefaults::standardUserDefaults().stringForKey(&NSString::from_str(key)).map(|s| s.to_string())
}

pub fn defaults_set(key: &str, value: &str) {
    let v: Retained<NSString> = NSString::from_str(value);
    unsafe { NSUserDefaults::standardUserDefaults().setObject_forKey(Some(&v), &NSString::from_str(key)) };
}

/// Integer default; stored as a number so the Swift app can read it too.
pub fn defaults_get_int(key: &str) -> Option<i64> {
    let d = NSUserDefaults::standardUserDefaults();
    let key = NSString::from_str(key);
    d.objectForKey(&key)?;
    Some(d.integerForKey(&key) as i64)
}

pub fn defaults_set_int(key: &str, value: i64) {
    NSUserDefaults::standardUserDefaults().setInteger_forKey(value as isize, &NSString::from_str(key));
}
