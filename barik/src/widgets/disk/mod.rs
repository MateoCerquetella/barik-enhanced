//! Disk usage of the boot volume (Swift `DiskUsage/`).

use super::*;
use crate::config;
use crate::poll::Poller;
use std::time::Duration;

const REFRESH: Duration = Duration::from_secs(60);
const GIB: f64 = 1024.0 * 1024.0 * 1024.0;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Usage {
    used_gb: f64,
    total_gb: f64,
    percent: f64,
}

impl Usage {
    fn from_bytes(total: u64, free: u64) -> Usage {
        let total_gb = total as f64 / GIB;
        let used_gb = total.saturating_sub(free) as f64 / GIB;
        let percent = if total_gb > 0.0 { used_gb / total_gb * 100.0 } else { 0.0 };
        Usage { used_gb, total_gb, percent }
    }
}

/// Total and available bytes of `/`, like `attributesOfFileSystem`
/// (`systemSize`, `systemFreeSize`).
#[cfg(target_os = "macos")]
fn read_root() -> Option<(u64, u64)> {
    // SAFETY: statfs fills a zeroed POD struct; the path is NUL-terminated.
    unsafe {
        let mut st: libc::statfs = std::mem::zeroed();
        if libc::statfs(c"/".as_ptr(), &mut st) != 0 {
            return None;
        }
        let bsize = st.f_bsize as u64;
        Some((st.f_blocks * bsize, st.f_bavail * bsize))
    }
}

#[cfg(not(target_os = "macos"))]
fn read_root() -> Option<(u64, u64)> {
    None
}

struct Settings {
    show_percentage: bool,
    warning: f64,
    critical: f64,
}

pub fn create(cfg: &Table, _root: &Config) -> Box<dyn Widget> {
    let state = Shared::new(Usage::default());
    let s = state.clone();
    let poller = Poller::spawn(
        "disk",
        || REFRESH,
        move || {
            // A failed read keeps the last value, as the Swift `catch {}` did.
            if let Some((total, free)) = read_root() {
                s.set(Usage::from_bytes(total, free));
            }
        },
    );
    Box::new(DiskWidget {
        state,
        settings: Settings {
            show_percentage: config::get_bool(cfg, "show-percentage").unwrap_or(true),
            warning: config::get_f64(cfg, "warning-level").unwrap_or(80.0),
            critical: config::get_f64(cfg, "critical-level").unwrap_or(90.0),
        },
        _poller: poller,
    })
}

struct DiskWidget {
    state: Shared<Usage>,
    settings: Settings,
    _poller: Poller,
}

fn icon_color(percent: f64, s: &Settings, normal: Color) -> Color {
    if percent >= s.critical {
        Color::RED.opacity(0.8)
    } else if percent >= s.warning {
        Color::ORANGE
    } else {
        normal
    }
}

fn bar_color(percent: f64) -> Color {
    if percent >= 90.0 {
        Color::RED
    } else if percent >= 80.0 {
        Color::ORANGE
    } else {
        Color::GREEN
    }
}

fn bar_view(u: &Usage, s: &Settings, theme: &Theme) -> Node {
    hstack(
        4.0,
        vec![
            symbol("internaldrive.fill").size(14.0).weight(Weight::Medium).color(icon_color(u.percent, s, theme.icon)),
            text(format!("{}%", u.percent as i64))
                .size(10.0)
                .weight(Weight::Medium)
                .mono()
                .color(theme.foreground_outside)
                .when(s.show_percentage),
        ],
    )
}

fn popup_view(u: &Usage) -> Node {
    let dim = Color::WHITE.opacity(0.7);
    vstack(
        16.0,
        vec![
            hstack(
                12.0,
                vec![
                    symbol("internaldrive.fill").size(24.0).weight(Weight::Medium).frame(30.0, 30.0),
                    vstack(
                        2.0,
                        vec![
                            text("Disk Usage").size(13.0).weight(Weight::Semibold),
                            text("Macintosh HD").size(11.0).color(dim),
                        ],
                    )
                    .align(Align::Start),
                    spacer(),
                ],
            ),
            vstack(
                8.0,
                vec![
                    progress(u.percent / 100.0, None, 8.0, bar_color(u.percent), Color::WHITE.opacity(0.2)),
                    hstack(
                        8.0,
                        vec![
                            text(format!("{:.1} GB used", u.used_gb)).size(12.0).color(dim),
                            spacer(),
                            text(format!("{:.1} GB total", u.total_gb)).size(12.0).color(dim),
                        ],
                    ),
                ],
            ),
            hstack(
                8.0,
                vec![
                    text(format!("{:.1} GB free", u.total_gb - u.used_gb)).size(14.0).weight(Weight::Medium),
                    spacer(),
                    text(format!("{:.1}%", u.percent)).size(14.0).weight(Weight::Medium).mono(),
                ],
            ),
        ],
    )
    .pad(25.0)
    .width(280.0)
    .fg(Color::WHITE)
}

impl Widget for DiskWidget {
    fn view(&self, cx: &Ctx) -> Node {
        let u = *self.state.lock();
        bar_item(bar_view(&u, &self.settings, cx.theme), cx).popup_on_tap()
    }

    fn popup(&self, _cx: &Ctx) -> Option<Node> {
        Some(popup_view(&self.state.lock()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::tests::FakeMeasure;

    fn texts(node: &Node) -> Vec<String> {
        render(node, &FakeMeasure, Size::new(INF, INF), &ScrollOffsets::new(), Color::WHITE)
            .draws
            .into_iter()
            .filter_map(|d| match d {
                Draw::Text { text, .. } => Some(text),
                _ => None,
            })
            .collect()
    }

    fn settings() -> Settings {
        Settings { show_percentage: true, warning: 80.0, critical: 90.0 }
    }

    #[test]
    fn usage_from_statfs_bytes() {
        let gib = 1u64 << 30;
        let u = Usage::from_bytes(500 * gib, 125 * gib);
        assert_eq!(u, Usage { used_gb: 375.0, total_gb: 500.0, percent: 75.0 });
        assert_eq!(Usage::from_bytes(0, 0).percent, 0.0);
    }

    #[test]
    fn colors_follow_thresholds() {
        let n = Color::WHITE;
        assert_eq!(icon_color(79.9, &settings(), n), n);
        assert_eq!(icon_color(80.0, &settings(), n), Color::ORANGE);
        assert_eq!(icon_color(90.0, &settings(), n), Color::RED.opacity(0.8));
        assert_eq!(bar_color(79.0), Color::GREEN);
        assert_eq!(bar_color(85.0), Color::ORANGE);
        assert_eq!(bar_color(95.0), Color::RED);
    }

    #[test]
    fn bar_and_popup_text() {
        let u = Usage { used_gb: 375.3, total_gb: 500.0, percent: 75.06 };
        let theme = Theme::new(true);
        assert_eq!(texts(&bar_view(&u, &settings(), &theme)), ["75%"]);
        let hidden = Settings { show_percentage: false, ..settings() };
        assert!(texts(&bar_view(&u, &hidden, &theme)).is_empty());
        assert_eq!(
            texts(&popup_view(&u)),
            ["Disk Usage", "Macintosh HD", "375.3 GB used", "500.0 GB total", "124.7 GB free", "75.1%"]
        );
    }
}
