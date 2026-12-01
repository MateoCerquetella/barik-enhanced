//! Time since boot (Swift `Uptime/`).

use super::*;
use crate::poll::Poller;
use std::time::Duration;

const REFRESH: Duration = Duration::from_secs(60);

/// `2d 3h 5m`; days and hours only when non-zero, minutes always.
fn format_uptime(secs: i64) -> String {
    let secs = secs.max(0);
    let (days, hours, minutes) = (secs / 86_400, secs % 86_400 / 3_600, secs % 3_600 / 60);
    let mut parts = Vec::with_capacity(3);
    if days > 0 {
        parts.push(format!("{days}d"));
    }
    if hours > 0 {
        parts.push(format!("{hours}h"));
    }
    parts.push(format!("{minutes}m"));
    parts.join(" ")
}

/// Seconds since `kern.boottime`.
#[cfg(target_os = "macos")]
fn uptime_secs() -> Option<i64> {
    // SAFETY: sysctl writes at most `size` bytes into a zeroed timeval.
    unsafe {
        let mut boot: libc::timeval = std::mem::zeroed();
        let mut size = std::mem::size_of::<libc::timeval>();
        let mut mib = [libc::CTL_KERN, libc::KERN_BOOTTIME];
        if libc::sysctl(
            mib.as_mut_ptr(),
            2,
            &mut boot as *mut _ as *mut libc::c_void,
            &mut size,
            std::ptr::null_mut(),
            0,
        ) != 0
        {
            return None;
        }
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?.as_secs() as i64;
        Some(now - boot.tv_sec)
    }
}

#[cfg(not(target_os = "macos"))]
fn uptime_secs() -> Option<i64> {
    None
}

pub fn create(_cfg: &Table, _root: &Config) -> Box<dyn Widget> {
    let state = Shared::new(String::new());
    let s = state.clone();
    let poller = Poller::spawn(
        "uptime",
        || REFRESH,
        move || {
            if let Some(secs) = uptime_secs() {
                s.set(format_uptime(secs));
            }
        },
    );
    Box::new(UptimeWidget { state, _poller: poller })
}

struct UptimeWidget {
    state: Shared<String>,
    _poller: Poller,
}

fn bar_view(uptime: &str, theme: &Theme) -> Node {
    hstack(
        4.0,
        vec![
            symbol("clock.arrow.circlepath").size(13.0).weight(Weight::Medium).color(theme.icon),
            text(uptime).size(10.0).weight(Weight::Medium).mono().color(theme.foreground_outside),
        ],
    )
}

impl Widget for UptimeWidget {
    fn view(&self, cx: &Ctx) -> Node {
        bar_item(bar_view(&self.state.lock(), cx.theme), cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_like_swift() {
        assert_eq!(format_uptime(59), "0m");
        assert_eq!(format_uptime(3_600), "1h 0m");
        assert_eq!(format_uptime(86_400 + 300), "1d 5m");
        assert_eq!(format_uptime(2 * 86_400 + 3 * 3_600 + 5 * 60 + 59), "2d 3h 5m");
        assert_eq!(format_uptime(-5), "0m");
    }

    #[test]
    fn bar_shows_icon_and_text() {
        let n = bar_view("1h 0m", &Theme::new(true));
        let Node::Stack { children, .. } = n else { panic!("expected stack") };
        assert!(matches!(&children[0], Node::Symbol(s) if s.name == "clock.arrow.circlepath" && s.size == 13.0));
        assert!(matches!(&children[1], Node::Text(t) if t.text == "1h 0m" && t.font.design == Design::Mono));
    }
}
