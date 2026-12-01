//! `default.countdown`: days until a user-chosen date, drawn as a small
//! calendar icon, with a popup to edit the label and the target date.

use super::usage_common::time::{civil_from_days, days_from_civil};
use super::*;
use crate::poll::Poller;
use crate::sys;
use std::time::Duration;

const LABEL_KEY: &str = "countdown-label";
const YEAR_KEY: &str = "countdown-target-year";
const MONTH_KEY: &str = "countdown-target-month";
const DAY_KEY: &str = "countdown-target-day";
/// Swift refreshed the day count hourly.
const TICK: Duration = Duration::from_secs(3600);

/// A civil (proleptic Gregorian) date.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Ymd {
    y: i64,
    m: i64,
    d: i64,
}

impl Ymd {
    fn days(self) -> i64 {
        days_from_civil(self.y, self.m, self.d)
    }
}

/// The target as `Calendar` would normalize it (Feb 31 is Mar 3).
fn normalized(target: Ymd) -> Ymd {
    let (y, m, d) = civil_from_days(target.days());
    Ymd { y, m, d }
}

/// Swift `daysRemaining`: whole days from today to the target, never negative.
fn days_remaining(today: Ymd, target: Ymd) -> i64 {
    (target.days() - today.days()).max(0)
}

fn until_text(days: i64, label: &str) -> String {
    if days == 1 {
        format!("day until {label}!")
    } else {
        format!("days until {label}!")
    }
}

fn local_today() -> Ymd {
    // SAFETY: `localtime_r` writes only into the provided `tm`.
    unsafe {
        let t = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&t, &mut tm);
        Ymd { y: i64::from(tm.tm_year) + 1900, m: i64::from(tm.tm_mon) + 1, d: i64::from(tm.tm_mday) }
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Target {
    label: String,
    date: Ymd,
}

impl Target {
    fn load() -> Target {
        // Stored as numbers (readable by the Swift app); older Rust builds wrote strings.
        let int = |key, default| {
            sys::defaults_get_int(key)
                .or_else(|| sys::defaults_get(key).and_then(|v| v.trim().parse().ok()))
                .unwrap_or(default)
        };
        Target {
            label: sys::defaults_get(LABEL_KEY).unwrap_or_else(|| "Christmas".to_owned()),
            date: Ymd { y: int(YEAR_KEY, 2026), m: int(MONTH_KEY, 12), d: int(DAY_KEY, 25) },
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Field {
    Month,
    Day,
    Year,
}

impl Field {
    fn range(self) -> (i64, i64) {
        match self {
            Field::Month => (1, 12),
            Field::Day => (1, 31),
            Field::Year => (2025, 2100),
        }
    }

    fn key(self) -> &'static str {
        match self {
            Field::Month => MONTH_KEY,
            Field::Day => DAY_KEY,
            Field::Year => YEAR_KEY,
        }
    }

    fn msg(self) -> &'static str {
        match self {
            Field::Month => "month",
            Field::Day => "day",
            Field::Year => "year",
        }
    }

    fn from_msg(s: &str) -> Option<Field> {
        [Field::Month, Field::Day, Field::Year].into_iter().find(|f| f.msg() == s)
    }

    fn get(self, d: &Ymd) -> i64 {
        match self {
            Field::Month => d.m,
            Field::Day => d.d,
            Field::Year => d.y,
        }
    }

    fn get_mut(self, d: &mut Ymd) -> &mut i64 {
        match self {
            Field::Month => &mut d.m,
            Field::Day => &mut d.d,
            Field::Year => &mut d.y,
        }
    }
}

/// Swift stepper buttons: move by one, but only while inside the range.
fn step(value: i64, delta: i64, (lo, hi): (i64, i64)) -> i64 {
    if (delta < 0 && value > lo) || (delta > 0 && value < hi) {
        value + delta
    } else {
        value
    }
}

struct CountdownWidget {
    target: Target,
    today: Shared<Ymd>,
    show_settings: bool,
    _poller: Poller,
}

pub fn create(_cfg: &Table, _root: &Config) -> Box<dyn Widget> {
    let today = Shared::new(local_today());
    let t = today.clone();
    let poller = Poller::spawn("countdown", || TICK, move || t.set(local_today()));
    Box::new(CountdownWidget { target: Target::load(), today, show_settings: false, _poller: poller })
}

impl CountdownWidget {
    fn days(&self) -> i64 {
        days_remaining(*self.today.lock(), self.target.date)
    }
}

impl Widget for CountdownWidget {
    fn view(&self, cx: &Ctx) -> Node {
        bar_item(calendar_icon(self.days(), cx.theme.foreground_outside), cx).popup_on_tap()
    }

    fn popup(&self, _cx: &Ctx) -> Option<Node> {
        let body = if self.show_settings { self.settings_view() } else { self.countdown_view() };
        let header = zstack(vec![
            text("Countdown").size(13.0).weight(Weight::Semibold).color(Color::WHITE),
            hstack(
                0.0,
                vec![
                    spacer(),
                    symbol(if self.show_settings { "xmark" } else { "gearshape" })
                        .size(11.0)
                        .color(Color::GRAY)
                        .msg("toggle-settings", Arg::None),
                ],
            ),
        ]);
        Some(vstack(16.0, vec![header, body]).width(260.0).pad(24.0))
    }

    fn on_action(&mut self, name: &str, arg: &Arg) {
        match name {
            "toggle-settings" => self.show_settings = !self.show_settings,
            "edit-label" => {
                if let Some(label) = sys::prompt_text("Label", "Event name", &self.target.label) {
                    sys::defaults_set(LABEL_KEY, &label);
                    self.target.label = label;
                }
            }
            other => {
                let Some(field) = Field::from_msg(other) else { return };
                let slot = field.get_mut(&mut self.target.date);
                let next = step(*slot, arg.num() as i64, field.range());
                if next == *slot {
                    return;
                }
                *slot = next;
                sys::defaults_set_int(field.key(), next);
            }
        }
        sys::invalidate();
    }

    fn popup_visibility(&mut self, open: bool) {
        // Swift's `@State showSettings` starts fresh with every popup.
        if open {
            self.show_settings = false;
        }
    }
}

impl CountdownWidget {
    fn countdown_view(&self) -> Node {
        let days = self.days();
        vstack(
            8.0,
            vec![
                text(days.to_string()).size(40.0).weight(Weight::Bold).design(Design::Rounded).color(Color::WHITE),
                text(until_text(days, &self.target.label))
                    .size(13.0)
                    .lines(0)
                    .text_align(Align::Center)
                    .color(Color::GRAY),
                text(long_date(normalized(self.target.date)))
                    .size(11.0)
                    .color(Color::GRAY.opacity(0.6))
                    .pad_edges(4.0, 0.0, 0.0, 0.0),
            ],
        )
    }

    fn settings_view(&self) -> Node {
        let d = self.target.date;
        let caption = |s: &str| text(s).size(11.0).color(Color::GRAY);
        let label_field = text(&self.target.label)
            .size(12.0)
            .color(Color::WHITE)
            .fill_w(Align::Start)
            .pad_edges(3.0, 6.0, 3.0, 6.0)
            .bg(Color::WHITE.opacity(0.08), Shape::Rounded(5.0))
            .border(Color::GRAY.opacity(0.5), 1.0, Shape::Rounded(5.0))
            .tooltip("Event name")
            .msg("edit-label", Arg::None);
        let summary = format!("{}/{:02}/{}", month_name(d.m), d.d, d.y);
        vstack(
            12.0,
            vec![
                vstack(4.0, vec![caption("Label"), label_field]).align(Align::Start),
                vstack(
                    4.0,
                    vec![
                        caption("Target Date"),
                        hstack(6.0, vec![month_stepper(), text(summary).size(12.0).mono().color(Color::WHITE)]),
                        hstack(
                            8.0,
                            [Field::Month, Field::Day, Field::Year]
                                .into_iter()
                                .map(|f| stepper_row(f, f.get(&d)))
                                .collect(),
                        ),
                    ],
                )
                .align(Align::Start),
            ],
        )
    }
}

/// Stand-in for the compact `NSStepper` bound to the month.
fn month_stepper() -> Node {
    let arrow = |icon: &str, delta: f64| {
        symbol(icon).size(7.0).weight(Weight::Bold).color(Color::WHITE).frame(13.0, 9.0).msg("month", Arg::Num(delta))
    };
    vstack(0.0, vec![arrow("chevron.up", 1.0), arrow("chevron.down", -1.0)])
        .bg(Color::GRAY.opacity(0.3), Shape::Rounded(4.0))
}

fn stepper_row(field: Field, value: i64) -> Node {
    let button = |icon: &str, delta: f64| {
        symbol(icon)
            .size(8.0)
            .weight(Weight::Bold)
            .color(Color::WHITE)
            .frame(18.0, 18.0)
            .bg(Color::GRAY.opacity(0.3), Shape::Circle)
            .msg(field.msg(), Arg::Num(delta))
    };
    let label = match field {
        Field::Month => "Month",
        Field::Day => "Day",
        Field::Year => "Year",
    };
    vstack(
        2.0,
        vec![
            text(label).size(9.0).color(Color::GRAY),
            hstack(
                4.0,
                vec![
                    button("minus", -1.0),
                    text(value.to_string()).size(11.0).weight(Weight::Semibold).mono().color(Color::WHITE).min_w(20.0),
                    button("plus", 1.0),
                ],
            ),
        ],
    )
}

/// Swift `CalendarIcon`; SwiftUI offsets become top paddings in a 24 pt frame.
fn calendar_icon(days: i64, fg: Color) -> Node {
    let wide = days >= 100;
    let icon_w = if wide { 24.0 } else { 18.0 };
    let frame_w = if wide { 28.0 } else { 22.0 };
    let at_top = |n: Node, top: f64| {
        n.pad_edges(top, 0.0, 0.0, 0.0).frame_spec(FrameSpec {
            w: Some(frame_w),
            h: Some(24.0),
            align_h: Align::Center,
            align_v: Align::Start,
            ..Default::default()
        })
    };
    let outline = Node::Shape {
        shape: Shape::Rounded(3.0),
        fill: Color::CLEAR,
        stroke: Some((fg, 1.5)),
        w: Some(icon_w),
        h: Some(20.0),
    };
    // Top-rounded header: a rounded bar with its lower half squared off.
    let header = zstack(vec![
        Node::Shape { shape: Shape::Rounded(3.0), fill: fg, stroke: None, w: Some(icon_w), h: Some(5.0) },
        rect(icon_w, 2.5, fg).pad_edges(2.5, 0.0, 0.0, 0.0),
    ]);
    let ring = || Node::Shape { shape: Shape::Rounded(1.0), fill: fg, stroke: None, w: Some(2.0), h: Some(5.0) };
    zstack(vec![
        at_top(outline, 2.0),
        at_top(header, 2.0),
        // The rings sit at y = -0.5 in Swift; clamped to the frame edge.
        at_top(hstack(8.0, vec![ring(), ring()]), 0.0),
        text(days.to_string())
            .size(if wide { 9.0 } else { 10.0 })
            .weight(Weight::Bold)
            .color(fg)
            .pad_edges(4.0, 0.0, 0.0, 0.0)
            .frame(frame_w, 24.0),
    ])
    .frame(frame_w, 24.0)
}

#[cfg(target_os = "macos")]
fn month_name(m: i64) -> String {
    use crate::widgets::calendar::mac;
    objc2::rc::autoreleasepool(|_| {
        mac::short_month_symbols().get((m - 1).clamp(0, 11) as usize).cloned().unwrap_or_default()
    })
}

#[cfg(not(target_os = "macos"))]
fn month_name(m: i64) -> String {
    const NAMES: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    NAMES[(m - 1).clamp(0, 11) as usize].to_owned()
}

/// `DateFormatter.dateStyle = .long` of the target's local midnight.
#[cfg(target_os = "macos")]
fn long_date(d: Ymd) -> String {
    use crate::widgets::calendar::mac;
    use objc2_foundation::NSDateFormatterStyle;
    // SAFETY: `mktime` reads and normalizes the provided `tm` only.
    let ts = unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        tm.tm_year = (d.y - 1900) as i32;
        tm.tm_mon = (d.m - 1) as i32;
        tm.tm_mday = d.d as i32;
        tm.tm_isdst = -1;
        libc::mktime(&mut tm) as f64
    };
    objc2::rc::autoreleasepool(|_| mac::format(&mac::style_formatter(NSDateFormatterStyle::LongStyle), ts))
}

#[cfg(not(target_os = "macos"))]
fn long_date(d: Ymd) -> String {
    format!("{} {}, {}", month_name(d.m), d.d, d.y)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::tests::FakeMeasure;
    use crate::ui::{render, Draw, ScrollOffsets, Size};

    fn ymd(y: i64, m: i64, d: i64) -> Ymd {
        Ymd { y, m, d }
    }

    #[test]
    fn civil_round_trip_and_epoch() {
        assert_eq!(ymd(1970, 1, 1).days(), 0);
        assert_eq!(ymd(2000, 3, 1).days(), 11017);
        assert_eq!(ymd(2026, 13, 1).days(), ymd(2027, 1, 1).days());
        for z in [-1000, 0, 11017, 20_000, 60_000] {
            let (y, m, d) = civil_from_days(z);
            assert_eq!(days_from_civil(y, m, d), z);
        }
    }

    #[test]
    fn days_remaining_counts_whole_days_and_clamps_at_zero() {
        assert_eq!(days_remaining(ymd(2026, 11, 30), ymd(2026, 12, 25)), 25);
        assert_eq!(days_remaining(ymd(2026, 12, 25), ymd(2026, 12, 25)), 0);
        assert_eq!(days_remaining(ymd(2026, 12, 26), ymd(2026, 12, 25)), 0);
        assert_eq!(days_remaining(ymd(2026, 12, 31), ymd(2027, 1, 1)), 1);
        assert_eq!(days_remaining(ymd(2027, 2, 1), ymd(2028, 2, 1)), 365);
        assert_eq!(days_remaining(ymd(2028, 2, 1), ymd(2029, 2, 1)), 366);
    }

    #[test]
    fn invalid_dates_roll_over_like_calendar() {
        assert_eq!(normalized(ymd(2026, 2, 31)), ymd(2026, 3, 3));
        assert_eq!(normalized(ymd(2028, 2, 30)), ymd(2028, 3, 1));
        assert_eq!(days_remaining(ymd(2026, 2, 28), ymd(2026, 2, 31)), 3);
    }

    #[test]
    fn steppers_stay_in_range() {
        assert_eq!(step(12, 1, Field::Month.range()), 12);
        assert_eq!(step(1, -1, Field::Month.range()), 1);
        assert_eq!(step(5, 1, Field::Day.range()), 6);
        assert_eq!(step(2025, -1, Field::Year.range()), 2025);
        assert_eq!(step(2100, 1, Field::Year.range()), 2100);
    }

    #[test]
    fn label_pluralization() {
        assert_eq!(until_text(1, "Christmas"), "day until Christmas!");
        assert_eq!(until_text(0, "Christmas"), "days until Christmas!");
        assert_eq!(until_text(25, "Launch"), "days until Launch!");
    }

    #[test]
    fn defaults_load_with_swift_fallbacks_and_numeric_strings() {
        let t = Target::load();
        assert_eq!(t, Target { label: "Christmas".into(), date: ymd(2026, 12, 25) });
        sys::defaults_set(MONTH_KEY, "7");
        sys::defaults_set(LABEL_KEY, "Launch");
        let t = Target::load();
        assert_eq!(t.date.m, 7);
        assert_eq!(t.label, "Launch");
        sys::defaults_set(MONTH_KEY, "12");
        sys::defaults_set(LABEL_KEY, "Christmas");
    }

    #[test]
    fn icon_widens_at_three_digits() {
        let size = |days| {
            render(
                &calendar_icon(days, Color::WHITE),
                &FakeMeasure,
                Size::new(INF, INF),
                &ScrollOffsets::new(),
                Color::WHITE,
            )
            .size
        };
        assert_eq!(size(99), Size::new(22.0, 24.0));
        assert_eq!(size(100), Size::new(28.0, 24.0));
        let scene = render(
            &calendar_icon(25, Color::WHITE),
            &FakeMeasure,
            Size::new(INF, INF),
            &ScrollOffsets::new(),
            Color::WHITE,
        );
        let label = scene.draws.iter().find_map(|d| {
            if let Draw::Text { text, font, .. } = d {
                Some((text.clone(), font.size))
            } else {
                None
            }
        });
        assert_eq!(label, Some(("25".to_string(), 10.0)));
    }
}
