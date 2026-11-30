//! Now Playing I/O: AppleScript through `osascript` (the Swift app ran the
//! same scripts in-process with `NSAppleScript`, which has no timeout) and
//! album art downloads. Scripts run on the widget's poller thread, art on a
//! short-lived thread per track change.

use super::model::{parse_song, App, Command, FailureLog, Song};
use std::time::Duration;

const SCRIPT_TIMEOUT: Duration = Duration::from_secs(3);
/// The first script can block on the Automation permission prompt until
/// the user answers it; killing osascript then would dismiss the prompt.
const FIRST_SCRIPT_TIMEOUT: Duration = Duration::from_secs(30);
#[cfg(target_os = "macos")]
const ART_TIMEOUT: Duration = Duration::from_secs(10);
#[cfg(target_os = "macos")]
const ART_MAX_BYTES: u64 = 8 * 1024 * 1024;

/// Runs the AppleScripts, logging each app's failures only when they change.
#[derive(Default)]
pub struct Scripts {
    succeeded_once: bool,
    failures: [FailureLog; 2],
}

impl Scripts {
    fn run(&mut self, app: App, script: &str) -> Option<String> {
        let timeout = if self.succeeded_once { SCRIPT_TIMEOUT } else { FIRST_SCRIPT_TIMEOUT };
        let result = match crate::cmd::run("/usr/bin/osascript", &["-e", script], timeout) {
            Ok(o) if o.ok() => Ok(String::from_utf8_lossy(&o.stdout).trim().to_owned()),
            Ok(o) => Err(format!("exited {}: {}", o.status, String::from_utf8_lossy(&o.stderr).trim())),
            Err(e) => Err(e.to_string()),
        };
        let log = &mut self.failures[app as usize];
        match result {
            Ok(out) => {
                self.succeeded_once = true;
                log.record(None);
                Some(out)
            }
            Err(e) => {
                if log.record(Some(&e)) {
                    eprintln!("barik: nowplaying: {} script failed: {e}", app.name());
                }
                None
            }
        }
    }

    /// First supported app with a playing or paused track.
    pub fn fetch_now_playing(&mut self) -> Option<Song> {
        App::ALL.into_iter().filter(|&app| is_running(app)).find_map(|app| {
            let out = self.run(app, &app.now_playing_script())?;
            if out == "stopped" {
                return None;
            }
            parse_song(app, &out)
        })
    }

    pub fn execute(&mut self, app: App, cmd: Command) {
        if is_running(app) {
            let _ = self.run(app, &app.command_script(cmd));
        }
    }
}

#[cfg(target_os = "macos")]
fn is_running(app: App) -> bool {
    use objc2_app_kit::NSRunningApplication;
    use objc2_foundation::NSString;
    // Skips spawning osascript for apps that are not running at all.
    objc2::rc::autoreleasepool(|_| {
        NSRunningApplication::runningApplicationsWithBundleIdentifier(&NSString::from_str(app.bundle_id())).count() > 0
    })
}

#[cfg(not(target_os = "macos"))]
fn is_running(_app: App) -> bool {
    false
}

/// Downloads (or reads, for `file://`) encoded artwork bytes.
#[cfg(target_os = "macos")]
pub fn load_art(url: &str) -> Option<Vec<u8>> {
    use std::io::Read;
    let mut buf = Vec::new();
    if let Some(path) = url.strip_prefix("file://") {
        std::fs::File::open(path).ok()?.take(ART_MAX_BYTES).read_to_end(&mut buf).ok()?;
    } else if url.starts_with("http://") || url.starts_with("https://") {
        let resp = crate::http::agent().get(url).timeout(ART_TIMEOUT).call().ok()?;
        resp.into_reader().take(ART_MAX_BYTES).read_to_end(&mut buf).ok()?;
    }
    (!buf.is_empty()).then_some(buf)
}

#[cfg(not(target_os = "macos"))]
pub fn load_art(_url: &str) -> Option<Vec<u8>> {
    None
}
