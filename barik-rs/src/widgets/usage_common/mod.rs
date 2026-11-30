//! Shared pieces of the Claude / Codex / OpenCode usage widgets: threshold
//! configuration and its settings view, the popup building blocks the three
//! Swift popups copy-pasted, the bar ring / drainable icon, the refresh
//! cadence, and time helpers.

use super::*;
use crate::config::{get_i64, get_str};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::Duration;

pub mod time;

pub use time::{now, parse_iso8601};

/// Swift `refreshInterval` of all three managers.
pub const REFRESH_INTERVAL: Duration = Duration::from_secs(60);
/// Stands in for the Swift "timer stopped" state; a poke still runs the job.
pub const IDLE_INTERVAL: Duration = Duration::from_secs(24 * 3600);

pub const POPUP_WIDTH: f64 = 280.0;

pub const ACT_SETTINGS: &str = "usage.settings";
pub const ACT_REFRESH: &str = "usage.refresh";
pub const ACT_WARNING_STEP: &str = "usage.warning-step";
pub const ACT_CRITICAL_STEP: &str = "usage.critical-step";
pub const ACT_WARNING_SLIDE: &str = "usage.warning-slide";
pub const ACT_CRITICAL_SLIDE: &str = "usage.critical-slide";

/// `plan = "..."` override shared by all three widgets.
pub fn plan_override(cfg: &Table) -> Option<String> {
    get_str(cfg, "plan").map(str::to_owned)
}

/// Plan badge color: the first `(lowercase plan, color)` match, else `fallback`.
pub fn plan_badge_color(plan: &str, colors: &[(&str, Color)], fallback: Color) -> Color {
    let plan = plan.to_lowercase();
    colors.iter().find(|(p, _)| *p == plan).map_or(fallback, |&(_, c)| c)
}

// MARK: refresh cadence

/// Poll interval shared between a usage widget and its poller: every
/// [`REFRESH_INTERVAL`] while connected, [`IDLE_INTERVAL`] otherwise, and a
/// one-off delay (e.g. a 429 `retry-after`) that replaces the next interval.
pub struct Cadence {
    active: AtomicBool,
    next_secs: AtomicU64,
}

impl Cadence {
    pub fn new(active: bool) -> Arc<Cadence> {
        Arc::new(Cadence { active: AtomicBool::new(active), next_secs: AtomicU64::new(0) })
    }

    pub fn is_active(&self) -> bool {
        self.active.load(Ordering::Acquire)
    }

    pub fn set_active(&self, active: bool) {
        self.active.store(active, Ordering::Release);
    }

    /// Makes the next wait `d` instead of the regular interval.
    pub fn delay_next(&self, d: Duration) {
        self.next_secs.store(d.as_secs().max(1), Ordering::Release);
    }

    /// For `Poller::spawn`, which re-reads it after every run.
    pub fn interval(&self) -> Duration {
        match self.next_secs.swap(0, Ordering::AcqRel) {
            0 if self.is_active() => REFRESH_INTERVAL,
            0 => IDLE_INTERVAL,
            secs => Duration::from_secs(secs),
        }
    }
}

// MARK: thresholds

/// Swift `UsageThresholdConfiguration`. Always `warning <= critical`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Thresholds {
    pub warning: i64,
    pub critical: i64,
}

impl Thresholds {
    pub fn new(warning: i64, critical: i64) -> Thresholds {
        let (w, c) = (clamp_level(warning), clamp_level(critical));
        Thresholds { warning: w.min(c), critical: w.max(c) }
    }

    pub fn from_config(cfg: &Table) -> Thresholds {
        Thresholds::new(
            get_i64(cfg, "warning-threshold").unwrap_or(60),
            get_i64(cfg, "critical-threshold").unwrap_or(80),
        )
    }

    pub fn color(&self, percentage: f64) -> Color {
        if percentage >= self.critical as f64 / 100.0 {
            Color::RED
        } else if percentage >= self.warning as f64 / 100.0 {
            Color::ORANGE
        } else {
            Color::WHITE
        }
    }

    /// Warning slider / buttons commit (Swift `onCommit` of the warning control).
    pub fn commit_warning(&mut self, value: i64) {
        self.warning = clamp_level(value);
        if self.critical < self.warning {
            self.critical = self.warning;
        }
    }

    pub fn commit_critical(&mut self, value: i64) {
        self.critical = clamp_level(value).max(self.warning);
    }

    /// `-5` / `+5` buttons, bounded by each slider's range.
    pub fn step_warning(&mut self, delta: i64) {
        self.commit_warning((self.warning + delta).clamp(0, 100));
    }

    pub fn step_critical(&mut self, delta: i64) {
        self.commit_critical((self.critical + delta).clamp(self.warning, 100));
    }

    /// Slider position (0...1) to a level, step 1.
    pub fn slide_warning(&mut self, x: f64) {
        self.commit_warning(slider_level(x, 0));
    }

    pub fn slide_critical(&mut self, x: f64) {
        self.commit_critical(slider_level(x, self.warning));
    }
}

fn clamp_level(v: i64) -> i64 {
    v.clamp(0, 100)
}

fn slider_level(x: f64, lower: i64) -> i64 {
    let x = if x.is_finite() { x.clamp(0.0, 1.0) } else { 0.0 };
    clamp_level((lower as f64 + x * (100 - lower) as f64).round() as i64)
}

fn slider_position(value: i64, lower: i64) -> f64 {
    if lower >= 100 {
        1.0
    } else {
        (value - lower) as f64 / (100 - lower) as f64
    }
}

/// Popup-local state shared by the three popups: the settings toggle and the
/// threshold editor. Lives on the main thread in the widget struct.
pub struct PopupState {
    pub show_settings: bool,
    pub thresholds: Thresholds,
    widget_key: &'static str,
    plan: Option<String>,
    dirty: bool,
}

impl PopupState {
    pub fn new(cfg: &Table, widget_key: &'static str) -> PopupState {
        PopupState {
            show_settings: false,
            thresholds: Thresholds::from_config(cfg),
            widget_key,
            plan: plan_override(cfg),
            dirty: false,
        }
    }

    /// `Widget::reconfigure` for the usage widgets: thresholds apply in place
    /// (the popup itself saves them); a changed `plan` override needs a
    /// rebuild because the poller owns it.
    pub fn reconfigure(&mut self, cfg: &Table) -> bool {
        if plan_override(cfg) != self.plan {
            return false;
        }
        // A slider edit not yet written wins over the file; it is saved on close.
        if !self.dirty {
            self.thresholds = Thresholds::from_config(cfg);
        }
        true
    }

    /// Handles the shared popup actions. `false` for actions it does not own.
    pub fn on_action(&mut self, name: &str, arg: &Arg) -> bool {
        match name {
            ACT_SETTINGS => {
                self.show_settings = !self.show_settings;
                if !self.show_settings {
                    self.flush();
                }
            }
            ACT_WARNING_STEP => {
                self.thresholds.step_warning(arg.num() as i64);
                self.persist();
            }
            ACT_CRITICAL_STEP => {
                self.thresholds.step_critical(arg.num() as i64);
                self.persist();
            }
            // The host reports every drag position and no drag end, so slider
            // writes are deferred until the settings view or popup closes;
            // writing on each event would reload the config mid-drag.
            ACT_WARNING_SLIDE => {
                self.thresholds.slide_warning(arg.num());
                self.dirty = true;
            }
            ACT_CRITICAL_SLIDE => {
                self.thresholds.slide_critical(arg.num());
                self.dirty = true;
            }
            _ => return false,
        }
        true
    }

    /// Swift popups are rebuilt on every show, so settings start hidden.
    pub fn on_popup_visibility(&mut self, open: bool) {
        if !open {
            self.show_settings = false;
            self.flush();
        }
    }

    fn flush(&mut self) {
        if self.dirty {
            self.persist();
        }
    }

    fn persist(&mut self) {
        self.dirty = false;
        let base = format!("widgets.{}", self.widget_key);
        for (key, v) in
            [("warning-threshold", self.thresholds.warning), ("critical-threshold", self.thresholds.critical)]
        {
            if let Err(e) = crate::config::edit_value(&format!("{base}.{key}"), &v.to_string(), false) {
                eprintln!("barik: saving {base}.{key}: {e}");
            }
        }
    }

    /// Swift `UsageThresholdSettingsView`.
    pub fn settings_view(&self, title: &str, accent: Color) -> Node {
        let t = self.thresholds;
        let chip = |label: &str, bg: Color, fg: Color| {
            text(label).size(10.0).weight(Weight::Medium).color(fg).pad_h(8.0).pad_v(4.0).bg(bg, Shape::Capsule)
        };
        vstack(
            16.0,
            vec![
                vstack(
                    4.0,
                    vec![
                        text("Usage thresholds").size(13.0).weight(Weight::Semibold),
                        text(format!("Adjust when {title} changes from normal to warning or critical."))
                            .size(11.0)
                            .color(Color::WHITE.opacity(0.5))
                            .lines(0),
                    ],
                )
                .align(Align::Start),
                threshold_control(
                    "Warning",
                    t.warning,
                    slider_position(t.warning, 0),
                    ACT_WARNING_SLIDE,
                    ACT_WARNING_STEP,
                    accent,
                ),
                threshold_control(
                    "Critical",
                    t.critical,
                    slider_position(t.critical, t.warning),
                    ACT_CRITICAL_SLIDE,
                    ACT_CRITICAL_STEP,
                    accent,
                ),
                hstack(
                    8.0,
                    vec![
                        chip("Normal", Color::WHITE.opacity(0.2), Color::WHITE),
                        chip("Warning", Color::ORANGE.opacity(0.25), Color::ORANGE),
                        chip("Critical", Color::RED.opacity(0.25), Color::RED),
                    ],
                ),
                text("Saved to ~/.barik-config.toml automatically.").size(10.0).color(Color::WHITE.opacity(0.35)),
            ],
        )
        .align(Align::Start)
        .fill_w(Align::Start)
        .pad_h(20.0)
        .pad_v(16.0)
    }
}

fn threshold_control(
    label: &str,
    value: i64,
    position: f64,
    slide: &'static str,
    step: &'static str,
    accent: Color,
) -> Node {
    let button = |label: &str, delta: f64| {
        text(label).size(11.0).weight(Weight::Medium).color(Color::WHITE.opacity(0.7)).msg(step, Arg::Num(delta))
    };
    vstack(
        8.0,
        vec![
            hstack(
                8.0,
                vec![
                    text(label).size(12.0).weight(Weight::Medium),
                    spacer(),
                    text(format!("{value}%")).size(12.0).weight(Weight::Semibold).mono().color(accent),
                ],
            ),
            slider(position, POPUP_WIDTH - 40.0, slide).color(accent),
            hstack(8.0, vec![button("-5", -5.0), spacer(), button("+5", 5.0)]),
        ],
    )
    .align(Align::Start)
}

// MARK: popup building blocks

pub fn popup_shell(title_bar: Node, body: Vec<Node>) -> Node {
    let mut children = vec![title_bar, section_divider()];
    children.extend(body);
    vstack(0.0, children).align(Align::Start).width(POPUP_WIDTH)
}

pub fn section_divider() -> Node {
    divider(Color::WHITE.opacity(0.2))
}

/// Icon, title, optional plan badge, settings toggle.
pub fn title_bar(icon: Node, title: &str, badge: Option<(&str, Color)>, show_settings: bool) -> Node {
    let badge = match badge {
        Some((plan, color)) if !show_settings => text(plan)
            .size(11.0)
            .weight(Weight::Medium)
            .color(color)
            .pad_h(8.0)
            .pad_v(3.0)
            .bg(color.opacity(0.3), Shape::Rounded(6.0)),
        _ => Node::Empty,
    };
    let toggle = symbol(if show_settings { "chart.bar.fill" } else { "slider.horizontal.3" })
        .size(12.0)
        .weight(Weight::Medium)
        .color(Color::WHITE.opacity(0.7))
        .msg(ACT_SETTINGS, Arg::None);
    hstack(8.0, vec![icon, text(title).size(14.0).weight(Weight::Semibold), spacer(), badge, toggle])
        .pad_h(20.0)
        .pad_v(14.0)
}

pub struct Section<'a> {
    pub icon: &'a str,
    pub title: &'a str,
    pub percentage: f64,
    pub reset: Option<f64>,
    pub reset_prefix: &'a str,
    pub subtitle: Option<String>,
}

/// Swift `rateLimitSection`: title row, optional subtitle, bar, reset line.
pub fn rate_limit_section(s: Section, thresholds: &Thresholds, now: f64) -> Node {
    let pct = s.percentage.min(1.0);
    vstack(
        8.0,
        vec![
            hstack(
                8.0,
                vec![
                    symbol(s.icon).size(12.0).color(Color::WHITE.opacity(0.6)),
                    text(s.title).size(13.0).weight(Weight::Medium),
                    spacer(),
                    text(percent_label(s.percentage)).size(24.0).weight(Weight::Semibold),
                ],
            ),
            s.subtitle.map_or(Node::Empty, |t| text(t).size(11.0).color(Color::WHITE.opacity(0.45))),
            progress(pct, None, 6.0, thresholds.color(s.percentage), Color::GRAY.opacity(0.3)),
            s.reset.map_or(Node::Empty, |r| {
                text(format!("{} {}", s.reset_prefix, reset_time_string(r, now)))
                    .size(11.0)
                    .color(Color::WHITE.opacity(0.5))
            }),
        ],
    )
    .align(Align::Start)
    .pad_h(20.0)
    .pad_v(14.0)
}

/// `Int(min(p, 1) * 100)%`.
pub fn percent_label(percentage: f64) -> String {
    format!("{}%", (percentage.min(1.0) * 100.0) as i64)
}

pub fn refresh_button() -> Node {
    symbol("arrow.clockwise").size(12.0).color(Color::WHITE.opacity(0.6)).msg(ACT_REFRESH, Arg::None)
}

/// `label` ("Updated 2 min ago"), then `extra` buttons and the refresh button.
pub fn updated_footer(label: String, extra: Vec<Node>) -> Node {
    let mut row = vec![text(label).size(11.0).color(Color::WHITE.opacity(0.4)), spacer()];
    row.extend(extra);
    row.push(refresh_button());
    hstack(8.0, row).pad_h(20.0).pad_v(10.0)
}

/// Prominent full-width button (`.buttonStyle(.borderedProminent).tint(...)`).
pub fn prominent_button(label: &str, action: &'static str, tint: Color) -> Node {
    text(label)
        .size(12.0)
        .weight(Weight::Medium)
        .color(Color::WHITE)
        .fill_w(Align::Center)
        .pad_v(6.0)
        .bg(tint, Shape::Rounded(6.0))
        .msg(action, Arg::None)
}

/// The connect / empty / error layout every popup repeats.
pub fn message_view(icon: Node, message: &str, extra: Option<Node>, button: Node, footnote: Option<&str>) -> Node {
    let centered = |s: &str, size: f64, alpha: f64| {
        text(s).size(size).color(Color::WHITE.opacity(alpha)).lines(0).text_align(Align::Center)
    };
    vstack(
        14.0,
        vec![
            icon,
            centered(message, 11.0, 0.5),
            extra.unwrap_or(Node::Empty),
            button,
            footnote.map_or(Node::Empty, |f| centered(f, 10.0, 0.3)),
        ],
    )
    .fill_w(Align::Center)
    .pad_h(30.0)
    .pad_v(30.0)
}

pub fn error_icon() -> Node {
    symbol("exclamationmark.triangle").size(24.0).color(Color::WHITE.opacity(0.5))
}

/// Swift `resetTimeString`.
pub fn reset_time_string(reset: f64, now: f64) -> String {
    let interval = reset - now;
    if interval <= 0.0 {
        return "soon".into();
    }
    let secs = interval as i64;
    let (hours, minutes) = (secs / 3600, (secs % 3600) / 60);
    if hours > 24 {
        time::weekday_time(reset)
    } else if hours > 0 {
        format!("{hours}h {minutes}m")
    } else {
        format!("{minutes}m")
    }
}

/// Swift `timeAgoString`.
pub fn time_ago(then: f64, now: f64) -> String {
    let seconds = (now - then) as i64;
    if seconds < 60 {
        return format!("{seconds} sec ago");
    }
    let minutes = seconds / 60;
    if minutes < 60 {
        format!("{minutes} min ago")
    } else {
        format!("{}h ago", minutes / 60)
    }
}

/// Foundation `String.capitalized` for plan names.
pub fn capitalized(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut word_start = true;
    for ch in s.chars() {
        if ch.is_whitespace() {
            word_start = true;
            out.push(ch);
        } else if word_start {
            out.extend(ch.to_uppercase());
            word_start = false;
        } else {
            out.extend(ch.to_lowercase());
        }
    }
    out
}

// MARK: bar pieces

/// Bar item: rings and icon in the Swift 28x28 frame, tap opens the popup.
pub fn usage_bar_item(layers: Vec<Node>, cx: &Ctx) -> Node {
    bar_item(zstack(layers).frame(28.0, 28.0), cx).popup_on_tap()
}

/// `Circle().trim(from: 0.5 - p/2, to: 0.5 + p/2).stroke(lineCap: .round)
/// .rotationEffect(90°)`: an arc centred at 12 o'clock growing both ways.
pub fn ring(diameter: f64, line_width: f64, fraction: f64, color: Color) -> Node {
    let p = if fraction.is_finite() { fraction.clamp(0.0, 1.0) } else { 0.0 };
    if p <= 0.0 {
        return Node::Empty;
    }
    arc(diameter, line_width, -p / 2.0, p, color)
}

/// Swift `drainableIcon`: a dim icon with the full icon revealed from the
/// bottom up to `remaining` (0...1) of its height.
pub fn drain_icon(dim: Node, full: Node, size: f64, remaining: f64) -> Node {
    let r = if remaining.is_finite() { remaining.clamp(0.0, 1.0) } else { 0.0 };
    let fill_h = size * r;
    let fill = if fill_h > 0.0 {
        full.frame(size, size).pad_edges(-(size - fill_h), 0.0, 0.0, 0.0).clip().frame_spec(FrameSpec {
            w: Some(size),
            h: Some(size),
            align_v: Align::End,
            ..Default::default()
        })
    } else {
        Node::Empty
    };
    zstack(vec![dim.frame(size, size), fill])
}

/// An embedded PNG, copied into a shared buffer once per process.
pub struct Png {
    bytes: &'static [u8],
    cell: OnceLock<Arc<Vec<u8>>>,
}

impl Png {
    pub const fn new(bytes: &'static [u8]) -> Png {
        Png { bytes, cell: OnceLock::new() }
    }

    pub fn image(&'static self, size: f64) -> Node {
        image(ImageSrc::Bytes(self.cell.get_or_init(|| Arc::new(self.bytes.to_vec())).clone()), size, size)
    }
}

/// A widget's full and dimmed bar icons.
pub struct BrandIcon {
    pub full: Png,
    pub dim: Png,
}

impl BrandIcon {
    /// Swift `drainableIcon` at the 16 pt bar size.
    pub fn drain(&'static self, remaining: f64) -> Node {
        drain_icon(self.dim.image(16.0), self.full.image(16.0), 16.0, remaining)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::tests::FakeMeasure;

    fn table(src: &str) -> Table {
        src.parse().unwrap()
    }

    #[test]
    fn thresholds_default_clamp_and_order() {
        assert_eq!(Thresholds::from_config(&Table::new()), Thresholds { warning: 60, critical: 80 });
        let t = Thresholds::from_config(&table("warning-threshold = 150\ncritical-threshold = -3"));
        assert_eq!(t, Thresholds { warning: 0, critical: 100 });
        assert_eq!(Thresholds::new(90, 40), Thresholds { warning: 40, critical: 90 });
        // Floats are not `intValue` in Swift either.
        assert_eq!(Thresholds::from_config(&table("warning-threshold = 50.0")).warning, 60);
    }

    #[test]
    fn threshold_colors() {
        let t = Thresholds::new(60, 80);
        assert_eq!(t.color(0.59), Color::WHITE);
        assert_eq!(t.color(0.60), Color::ORANGE);
        assert_eq!(t.color(0.79), Color::ORANGE);
        assert_eq!(t.color(0.80), Color::RED);
        assert_eq!(t.color(1.4), Color::RED);
    }

    #[test]
    fn threshold_editing_keeps_order() {
        let mut t = Thresholds::new(60, 80);
        t.commit_warning(90);
        assert_eq!(t, Thresholds { warning: 90, critical: 90 });
        t.commit_critical(50);
        assert_eq!(t.critical, 90);
        t.step_critical(5);
        assert_eq!(t.critical, 95);
        t.step_critical(10);
        assert_eq!(t.critical, 100);
        t.step_warning(-95);
        assert_eq!(t, Thresholds { warning: 0, critical: 100 });
        t.slide_warning(0.424);
        assert_eq!(t.warning, 42);
        t.slide_critical(0.5);
        assert_eq!(t.critical, 71);
        t.slide_critical(0.0);
        assert_eq!(t.critical, 42);
        assert_eq!(slider_position(71, 42), 0.5);
        assert_eq!(slider_position(100, 100), 1.0);
    }

    #[test]
    fn popup_state_toggles_and_defers_slides() {
        let mut p = PopupState::new(&Table::new(), "default.claude-usage");
        assert!(p.on_action(ACT_SETTINGS, &Arg::None));
        assert!(p.show_settings);
        assert!(p.on_action(ACT_WARNING_SLIDE, &Arg::Num(0.7)));
        assert_eq!(p.thresholds, Thresholds { warning: 70, critical: 80 });
        assert!(p.dirty);
        assert!(!p.on_action("other", &Arg::None));
        p.on_popup_visibility(false);
        assert!(!p.show_settings);
        assert!(!p.dirty);
    }

    #[test]
    fn popup_state_reconfigures_thresholds_but_not_plan() {
        let mut p = PopupState::new(&table("plan = \"Max\""), "default.claude-usage");
        p.show_settings = true;
        assert!(p.reconfigure(&table("plan = \"Max\"\nwarning-threshold = 30\ncritical-threshold = 90")));
        assert_eq!(p.thresholds, Thresholds { warning: 30, critical: 90 });
        assert!(p.show_settings);
        p.on_action(ACT_WARNING_SLIDE, &Arg::Num(0.5));
        assert!(p.reconfigure(&table("plan = \"Max\"\nwarning-threshold = 10")));
        assert_eq!(p.thresholds.warning, 50);
        assert!(!p.reconfigure(&table("plan = \"Pro\"")));
        assert!(!p.reconfigure(&Table::new()));
    }

    #[test]
    fn cadence_uses_one_off_delay_once() {
        let c = Cadence::new(true);
        assert_eq!(c.interval(), REFRESH_INTERVAL);
        c.delay_next(Duration::from_secs(120));
        assert_eq!(c.interval(), Duration::from_secs(120));
        assert_eq!(c.interval(), REFRESH_INTERVAL);
        c.set_active(false);
        assert_eq!(c.interval(), IDLE_INTERVAL);
        c.delay_next(Duration::ZERO);
        assert_eq!(c.interval(), Duration::from_secs(1));
    }

    #[test]
    fn plan_badge_lookup_is_case_insensitive() {
        let colors = [("max", Color::PURPLE), ("team", Color::BLUE)];
        assert_eq!(plan_badge_color("Max", &colors, Color::ORANGE), Color::PURPLE);
        assert_eq!(plan_badge_color("TEAM", &colors, Color::ORANGE), Color::BLUE);
        assert_eq!(plan_badge_color("Pro", &colors, Color::ORANGE), Color::ORANGE);
    }

    #[test]
    fn reset_and_ago_strings() {
        let now = 1_000_000.0;
        assert_eq!(reset_time_string(now - 5.0, now), "soon");
        assert_eq!(reset_time_string(now, now), "soon");
        assert_eq!(reset_time_string(now + 59.0, now), "0m");
        assert_eq!(reset_time_string(now + 45.0 * 60.0, now), "45m");
        assert_eq!(reset_time_string(now + 3.0 * 3600.0 + 125.0, now), "3h 2m");
        assert_eq!(reset_time_string(now + 24.0 * 3600.0 + 60.0, now), "24h 1m");
        let far = reset_time_string(now + 30.0 * 3600.0, now);
        assert!(far.ends_with(" AM") || far.ends_with(" PM"), "{far}");
        assert_eq!(time_ago(now - 12.9, now), "12 sec ago");
        assert_eq!(time_ago(now - 61.0, now), "1 min ago");
        assert_eq!(time_ago(now - 3600.0 * 2.5, now), "2h ago");
    }

    #[test]
    fn labels() {
        assert_eq!(percent_label(0.427), "42%");
        assert_eq!(percent_label(1.7), "100%");
        assert_eq!(capitalized("max"), "Max");
        assert_eq!(capitalized("CLAUDE max"), "Claude Max");
        assert_eq!(capitalized("team_plan"), "Team_plan");
    }

    fn render_node(n: &Node) -> crate::ui::Scene {
        render(n, &FakeMeasure, Size::new(100.0, 100.0), &Default::default(), Color::WHITE)
    }

    #[test]
    fn ring_draws_arc_centred_at_top() {
        assert_eq!(ring(28.0, 2.5, 0.0, Color::RED), Node::Empty);
        let scene = render_node(&ring(28.0, 2.5, 0.5, Color::RED));
        assert_eq!(
            scene.draws,
            vec![Draw::Arc {
                rect: Rect::new(0.0, 0.0, 28.0, 28.0),
                line_width: 2.5,
                start: -0.25,
                sweep: 0.5,
                color: Color::RED
            }]
        );
    }

    #[test]
    fn drain_icon_reveals_bottom_part() {
        let n = drain_icon(rect(16.0, 16.0, Color::GRAY), rect(16.0, 16.0, Color::WHITE), 16.0, 0.25);
        let scene = render_node(&n);
        let clip = scene.draws.iter().find_map(|d| if let Draw::Clip(r) = d { Some(*r) } else { None }).unwrap();
        assert_eq!(clip, Rect::new(0.0, 12.0, 16.0, 4.0));
        let full = scene
            .draws
            .iter()
            .find_map(|d| match d {
                Draw::Shape { rect, fill, .. } if *fill == Color::WHITE => Some(*rect),
                _ => None,
            })
            .unwrap();
        assert_eq!(full, Rect::new(0.0, 0.0, 16.0, 16.0));
        let empty = render_node(&drain_icon(rect(16.0, 16.0, Color::GRAY), rect(16.0, 16.0, Color::WHITE), 16.0, 0.0));
        assert!(!empty.draws.iter().any(|d| matches!(d, Draw::Clip(_))));
    }
}
