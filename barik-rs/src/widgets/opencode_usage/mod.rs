//! OpenCode Go usage (Swift `OpenCodeUsageWidget` / `OpenCodeUsagePopup` /
//! `OpenCodeUsageManager`): costs of `opencode-go` messages in the local
//! `~/.local/share/opencode/opencode.db`, against the Go plan's limits.

use super::usage_common::{self as uc, time, Cadence, PopupState, Section};
use super::*;
use crate::poll::Poller;
use std::path::{Path, PathBuf};

const WIDGET_KEY: &str = "default.opencode-usage";
const ACT_DASHBOARD: &str = "opencode.dashboard";
const DASHBOARD_URL: &str = "https://opencode.ai/auth";
const PROVIDER: &str = "opencode-go";
const OPENCODE_GREEN: Color = crate::theme::rgba(0.2, 0.8, 0.5, 1.0);

const ROLLING_LIMIT: f64 = 12.0;
const WEEKLY_LIMIT: f64 = 30.0;
const MONTHLY_LIMIT: f64 = 60.0;
const ROLLING_WINDOW: f64 = 5.0 * 3600.0;
const WEEKLY_WINDOW: f64 = 7.0 * 86_400.0;
const MONTHLY_WINDOW: f64 = 30.0 * 86_400.0;

#[derive(Clone, Debug, PartialEq)]
pub struct Window {
    pub cost: f64,
    pub limit: f64,
    pub percentage: f64,
    pub reset: Option<f64>,
}

impl Window {
    fn new(cost: f64, limit: f64, reset: Option<f64>) -> Window {
        Window { cost, limit, percentage: (cost / limit).min(1.0), reset }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct UsageData {
    pub rolling: Window,
    pub weekly: Window,
    pub monthly: Window,
    pub plan: String,
    pub last_updated: f64,
    pub available: bool,
}

impl UsageData {
    fn empty(plan: String, now: f64, available: bool) -> UsageData {
        UsageData {
            rolling: Window::new(0.0, ROLLING_LIMIT, None),
            weekly: Window::new(0.0, WEEKLY_LIMIT, None),
            monthly: Window::new(0.0, MONTHLY_LIMIT, None),
            plan,
            last_updated: now,
            available,
        }
    }
}

/// One row of the cost query. NULL sums read as 0, like `sqlite3_column_double`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct CostRow {
    rolling: f64,
    weekly: f64,
    monthly: f64,
    /// Earliest message in the rolling window, epoch milliseconds.
    rolling_first_ms: Option<i64>,
}

/// Millisecond `time_created` lower bounds for the three windows.
fn window_starts_ms(now: f64) -> [i64; 3] {
    [ROLLING_WINDOW, WEEKLY_WINDOW, MONTHLY_WINDOW].map(|w| ((now - w) * 1000.0) as i64)
}

fn build_data(
    row: CostRow,
    plan: String,
    now: f64,
    weekly_reset: Option<f64>,
    monthly_reset: Option<f64>,
) -> UsageData {
    UsageData {
        rolling: Window::new(
            row.rolling,
            ROLLING_LIMIT,
            row.rolling_first_ms.map(|ms| ms as f64 / 1000.0 + ROLLING_WINDOW),
        ),
        weekly: Window::new(row.weekly, WEEKLY_LIMIT, weekly_reset),
        monthly: Window::new(row.monthly, MONTHLY_LIMIT, monthly_reset),
        plan,
        last_updated: now,
        available: true,
    }
}

fn format_cost(cost: f64, limit: f64) -> String {
    format!("${cost:.2} / ${limit:.0}")
}

#[cfg(target_os = "macos")]
mod db {
    use super::*;
    use rusqlite::{params, Connection, OpenFlags};

    /// One pass over the 30-day window instead of Swift's four queries.
    const SQL: &str = "
        SELECT SUM(CASE WHEN time_created >= ?1 THEN cost END),
               SUM(CASE WHEN time_created >= ?2 THEN cost END),
               SUM(cost),
               CAST(MIN(CASE WHEN time_created >= ?1 THEN time_created END) AS INTEGER)
        FROM (SELECT time_created, CAST(json_extract(data, '$.cost') AS REAL) AS cost
              FROM message
              WHERE time_created >= ?3 AND json_extract(data, '$.providerID') = ?4)";

    pub fn open(path: &Path) -> Option<Connection> {
        let c = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)
            .ok()?;
        // OpenCode writes to the database while it runs.
        c.busy_timeout(std::time::Duration::from_secs(2)).ok()?;
        Some(c)
    }

    /// Query errors read as zero usage, like the Swift fallbacks.
    pub fn costs(c: &Connection, now: f64) -> CostRow {
        let [rolling, weekly, monthly] = window_starts_ms(now);
        c.query_row(SQL, params![rolling, weekly, monthly, PROVIDER], |r| {
            Ok(CostRow {
                rolling: r.get::<_, Option<f64>>(0)?.unwrap_or(0.0),
                weekly: r.get::<_, Option<f64>>(1)?.unwrap_or(0.0),
                monthly: r.get::<_, Option<f64>>(2)?.unwrap_or(0.0),
                rolling_first_ms: r.get(3)?,
            })
        })
        .unwrap_or_default()
    }
}

#[cfg(not(target_os = "macos"))]
mod db {
    use super::*;

    pub struct Connection;

    pub fn open(_path: &Path) -> Option<Connection> {
        None
    }

    pub fn costs(_c: &Connection, _now: f64) -> CostRow {
        CostRow::default()
    }
}

struct Loader {
    auth_path: PathBuf,
    db_path: PathBuf,
    plan: String,
}

impl Loader {
    fn load(&self) -> UsageData {
        let now = uc::now();
        if !self.auth_path.exists() {
            return UsageData::empty(self.plan.clone(), 0.0, false);
        }
        let Some(conn) = self.db_path.exists().then(|| db::open(&self.db_path)).flatten() else {
            return UsageData::empty(self.plan.clone(), now, true);
        };
        build_data(
            db::costs(&conn, now),
            self.plan.clone(),
            now,
            time::next_monday_start(now),
            time::next_month_start(now),
        )
    }
}

struct OpenCodeUsageWidget {
    state: Shared<UsageData>,
    popup: PopupState,
    poller: Poller,
}

pub fn create(cfg: &Table, _root: &Config) -> Box<dyn Widget> {
    let plan = uc::plan_override(cfg).unwrap_or_else(|| "Go".into());
    let state = Shared::new(UsageData::empty(plan.clone(), 0.0, false));
    let cadence = Cadence::new(true);
    let dir = crate::config::home().join(".local/share/opencode");
    let loader = Loader { auth_path: dir.join("auth.json"), db_path: dir.join("opencode.db"), plan };
    let (s, a) = (state.clone(), cadence.clone());
    let poller = Poller::spawn(
        "opencode-usage",
        move || cadence.interval(),
        move || {
            let data = loader.load();
            a.set_active(data.available);
            s.set(data);
        },
    );
    Box::new(OpenCodeUsageWidget { state, popup: PopupState::new(cfg, WIDGET_KEY), poller })
}

impl OpenCodeUsageWidget {
    fn body(&self, d: &UsageData) -> Vec<Node> {
        if self.popup.show_settings {
            return vec![self.popup.settings_view("OpenCode", OPENCODE_GREEN)];
        }
        // Swift's `emptyView` branch is unreachable: connected == available.
        if !d.available {
            return vec![uc::message_view(
                symbol("terminal").size(28.0).color(Color::WHITE.opacity(0.4)),
                "Sign in to OpenCode Go to view your rate-limit usage directly in the menu bar.",
                None,
                uc::prominent_button("Check Again", uc::ACT_REFRESH, OPENCODE_GREEN),
                Some("Reads ~/.local/share/opencode/auth.json and the message database."),
            )];
        }
        let now = uc::now();
        let t = &self.popup.thresholds;
        let section = |icon, title, w: &Window| {
            uc::rate_limit_section(
                Section {
                    icon,
                    title,
                    percentage: w.percentage,
                    reset: w.reset,
                    reset_prefix: "Resets in",
                    subtitle: Some(format_cost(w.cost, w.limit)),
                },
                t,
                now,
            )
        };
        let small = |name: &str| symbol(name).size(12.0).color(Color::WHITE.opacity(0.6));
        vec![
            section("clock", "Rolling Usage", &d.rolling),
            uc::section_divider(),
            section("calendar", "Weekly Usage", &d.weekly),
            uc::section_divider(),
            section("chart.bar", "Monthly Usage", &d.monthly),
            uc::section_divider(),
            uc::updated_footer(
                format!("Updated {} · local DB", uc::time_ago(d.last_updated, now)),
                vec![small("arrow.up.right.square")
                    .msg(ACT_DASHBOARD, Arg::None)
                    .tooltip("Open opencode.ai dashboard for authoritative usage")],
            ),
        ]
    }
}

impl Widget for OpenCodeUsageWidget {
    fn view(&self, cx: &Ctx) -> Node {
        let d = self.state.lock();
        let t = &self.popup.thresholds;
        let (rolling, weekly) = (d.rolling.percentage.min(1.0), d.weekly.percentage.min(1.0));
        let rings = if d.available {
            vec![
                uc::ring(28.0, 2.5, rolling, t.color(rolling)),
                uc::ring(22.0, 1.5, weekly, t.color(weekly).opacity(0.85)),
            ]
        } else {
            vec![]
        };
        let glyph = |c: Color| symbol("terminal").size(8.0).weight(Weight::Medium).color(c);
        let monthly_remaining = (1.0 - d.monthly.percentage).clamp(0.0, 1.0);
        let mut layers = rings;
        layers.push(uc::drain_icon(
            glyph(cx.theme.foreground_outside.opacity(0.28)),
            glyph(Color::WHITE),
            12.0,
            monthly_remaining,
        ));
        uc::usage_bar_item(layers, cx)
    }

    fn popup(&self, _cx: &Ctx) -> Option<Node> {
        let d = self.state.lock();
        let icon = symbol("terminal").size(14.0).color(OPENCODE_GREEN).frame(18.0, 18.0);
        let badge = d.available.then_some((d.plan.as_str(), OPENCODE_GREEN));
        let title = uc::title_bar(icon, "OpenCode Usage", badge, self.popup.show_settings);
        Some(uc::popup_shell(title, self.body(&d)))
    }

    fn on_action(&mut self, name: &str, arg: &Arg) {
        if self.popup.on_action(name, arg) {
            return;
        }
        match name {
            uc::ACT_REFRESH => self.poller.poke(),
            ACT_DASHBOARD => crate::sys::open_url(DASHBOARD_URL),
            _ => {}
        }
    }

    fn reconfigure(&mut self, cfg: &Table) -> bool {
        self.popup.reconfigure(cfg)
    }

    fn popup_visibility(&mut self, open: bool) {
        self.popup.on_popup_visibility(open);
        if open {
            self.poller.poke();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_windows_against_go_limits() {
        let row = CostRow { rolling: 3.0, weekly: 45.0, monthly: 15.0, rolling_first_ms: Some(1_000_500) };
        let d = build_data(row, "Go".into(), 5000.0, Some(7000.0), Some(9000.0));
        assert_eq!(d.rolling, Window { cost: 3.0, limit: 12.0, percentage: 0.25, reset: Some(1000.5 + 18_000.0) });
        assert_eq!(d.weekly, Window { cost: 45.0, limit: 30.0, percentage: 1.0, reset: Some(7000.0) });
        assert_eq!(d.monthly, Window { cost: 15.0, limit: 60.0, percentage: 0.25, reset: Some(9000.0) });
        assert_eq!((d.plan.as_str(), d.last_updated, d.available), ("Go", 5000.0, true));
        let none = build_data(CostRow::default(), "Go".into(), 0.0, None, None);
        assert_eq!((none.rolling.reset, none.rolling.percentage), (None, 0.0));
    }

    #[test]
    fn window_starts_in_milliseconds() {
        assert_eq!(window_starts_ms(3_000_000.5), [2_982_000_500, 2_395_200_500, 408_000_500],);
    }

    #[test]
    fn formats_costs_like_printf() {
        assert_eq!(format_cost(3.456, 12.0), "$3.46 / $12");
        assert_eq!(format_cost(0.0, 60.0), "$0.00 / $60");
    }

    #[test]
    fn missing_auth_is_disconnected_and_missing_db_is_empty() {
        let dir = std::env::temp_dir().join(format!("barik-opencode-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let loader = Loader { auth_path: dir.join("auth.json"), db_path: dir.join("opencode.db"), plan: "Go".into() };
        let d = loader.load();
        assert!(!d.available);
        std::fs::write(dir.join("auth.json"), "{}").unwrap();
        let d = loader.load();
        assert!(d.available);
        assert_eq!((d.rolling.cost, d.weekly.reset, d.monthly.limit), (0.0, None, 60.0));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
