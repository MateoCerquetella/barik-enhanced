//! `default.time`: the clock with the next calendar event, and the calendar
//! popup in its box / vertical / horizontal variants.

use super::variant;
use super::*;
use crate::config;
use crate::poll::Poller;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock, Weak};
use std::time::Duration;

pub(super) mod logic;
#[cfg(target_os = "macos")]
pub(super) mod mac;

use logic::MonthInfo;

const TIME_TICK: Duration = Duration::from_secs(5);
const EVENTS_TICK: Duration = Duration::from_secs(30);
const VARIANT_KEY: &str = "widgets.default.time.popup.view-variant";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Variant {
    Box,
    Vertical,
    Horizontal,
    Settings,
}

impl Variant {
    pub fn parse(s: &str) -> Option<Variant> {
        Some(match s {
            "box" => Variant::Box,
            "vertical" => Variant::Vertical,
            "horizontal" => Variant::Horizontal,
            "settings" => Variant::Settings,
            _ => return None,
        })
    }

    pub fn key(self) -> &'static str {
        match self {
            Variant::Box => "box",
            Variant::Vertical => "vertical",
            Variant::Horizontal => "horizontal",
            Variant::Settings => "settings",
        }
    }

    fn lists_events(self) -> bool {
        matches!(self, Variant::Vertical | Variant::Horizontal)
    }

    fn from_config(cfg: &Table) -> Variant {
        config::get_str(cfg, "popup.view-variant").and_then(Variant::parse).unwrap_or(Variant::Box)
    }
}

/// Switcher buttons; `settings` has none.
const SWITCHER: [(&str, &str); 3] = [
    ("box", "square.inset.filled"),
    ("vertical", "rectangle.portrait.inset.filled"),
    ("horizontal", "rectangle.inset.filled"),
];

#[derive(Clone, Debug, PartialEq)]
struct Row {
    id: String,
    title: String,
    time: String,
    color: Color,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Data {
    /// Bar subtitle, `None` without an event or with `show-events = false`.
    next_text: Option<String>,
    today: Vec<Row>,
    tomorrow: Vec<Row>,
    month: MonthInfo,
}

#[derive(Clone, Debug, PartialEq)]
struct Settings {
    format: String,
    time_zone: Option<String>,
    calendar_format: String,
    show_events: bool,
    allow: Vec<String>,
    deny: Vec<String>,
}

impl Settings {
    fn from(cfg: &Table) -> Settings {
        let list = |key: &str| {
            let raw: Vec<Option<String>> = config::lookup(cfg, key)
                .and_then(toml::Value::as_array)
                .map(|a| a.iter().map(|v| v.as_str().map(str::to_owned)).collect())
                .unwrap_or_default();
            logic::calendar_list(&raw)
        };
        Settings {
            format: config::get_str(cfg, "format").unwrap_or("E d, J:mm").to_owned(),
            time_zone: config::get_str(cfg, "time-zone").map(str::to_owned),
            calendar_format: config::get_str(cfg, "calendar.format").unwrap_or("J:mm").to_owned(),
            show_events: config::get_bool(cfg, "calendar.show-events").unwrap_or(true),
            allow: list("calendar.allow-list"),
            deny: list("calendar.deny-list"),
        }
    }
}

struct TimeWidget {
    time: Shared<String>,
    data: Shared<Data>,
    /// What the pollers were built with; anything but the variant changing
    /// needs a rebuild.
    settings: Settings,
    variant: Variant,
    lists_visible: Arc<AtomicBool>,
    events_poller: Arc<Poller>,
    _time_poller: Poller,
}

pub fn create(cfg: &Table, _root: &Config) -> Box<dyn Widget> {
    Box::new(build(cfg))
}

fn build(cfg: &Table) -> TimeWidget {
    let settings = Settings::from(cfg);
    let variant = Variant::from_config(cfg);
    let time = Shared::new(String::new());
    let data = Shared::new(Data::default());
    let lists_visible = Arc::new(AtomicBool::new(variant.lists_events()));

    let time_poller = {
        let time = time.clone();
        let mut tick = time_job(&settings);
        Poller::spawn("time", || TIME_TICK, move || time.set(tick()))
    };

    let slot: Arc<OnceLock<Weak<Poller>>> = Arc::new(OnceLock::new());
    let events_poller = {
        let data = data.clone();
        let mut fetch = events_job(settings.clone(), lists_visible.clone(), slot.clone());
        Arc::new(Poller::spawn(
            "calendar",
            || EVENTS_TICK,
            move || {
                if let Some(d) = fetch() {
                    data.set(d);
                }
            },
        ))
    };
    let _ = slot.set(Arc::downgrade(&events_poller));

    TimeWidget { time, data, settings, variant, lists_visible, events_poller, _time_poller: time_poller }
}

#[cfg(target_os = "macos")]
fn time_job(s: &Settings) -> impl FnMut() -> String + Send + 'static {
    let formatter = mac::template_formatter(&s.format, s.time_zone.as_deref());
    move || objc2::rc::autoreleasepool(|_| mac::format(&formatter, mac::now()))
}

#[cfg(not(target_os = "macos"))]
fn time_job(_: &Settings) -> impl FnMut() -> String + Send + 'static {
    String::new
}

#[cfg(target_os = "macos")]
fn events_job(
    s: Settings,
    lists_visible: Arc<AtomicBool>,
    slot: Arc<OnceLock<Weak<Poller>>>,
) -> impl FnMut() -> Option<Data> + Send + 'static {
    let store = mac::Store::new();
    let mut requested = false;
    let event_fmt = mac::template_formatter(&s.calendar_format, s.time_zone.as_deref());
    let row_fmt = mac::template_formatter("j:mm", None);
    move || {
        objc2::rc::autoreleasepool(|_| {
            let now = mac::now();
            let mut data = Data { month: mac::month_info(now), ..Default::default() };
            if !requested {
                requested = true;
                let slot = slot.clone();
                store.request_full_access(move || {
                    if let Some(p) = slot.get().and_then(Weak::upgrade) {
                        p.poke();
                    }
                });
            }
            let wanted = s.show_events || lists_visible.load(Ordering::Relaxed);
            if !wanted || mac::access() != mac::Access::Granted {
                return Some(data);
            }
            let bounds = mac::day_bounds(now)?;
            let events = store.events(bounds.start_of_today, bounds.end_of_tomorrow, false);
            let agenda = logic::agenda(&logic::filter_events(events, &s.allow, &s.deny), now, &bounds);
            if s.show_events {
                data.next_text = agenda.next.map(|e| {
                    if e.all_day {
                        e.title
                    } else {
                        format!("{} ({})", e.title, mac::format(&event_fmt, e.start))
                    }
                });
            }
            let row = |e: logic::RawEvent| {
                let time = if e.all_day {
                    "All day".to_owned()
                } else {
                    let f = |t| logic::strip_zero_minutes(&mac::format(&row_fmt, t));
                    format!("{} — {}", f(e.start), f(e.end))
                };
                Row { id: e.id, title: e.title, time, color: e.color }
            };
            data.today = agenda.today.into_iter().map(row).collect();
            data.tomorrow = agenda.tomorrow.into_iter().map(row).collect();
            Some(data)
        })
    }
}

#[cfg(not(target_os = "macos"))]
fn events_job(
    _: Settings,
    _: Arc<AtomicBool>,
    _: Arc<OnceLock<Weak<Poller>>>,
) -> impl FnMut() -> Option<Data> + Send + 'static {
    || None
}

impl Widget for TimeWidget {
    fn view(&self, cx: &Ctx) -> Node {
        let time = self.time.lock().clone();
        let next = self.data.lock().next_text.clone();
        bar_item(bar_content(&time, next.as_deref(), cx.theme.foreground_outside), cx).popup_on_tap()
    }

    fn popup(&self, _cx: &Ctx) -> Option<Node> {
        let data = self.data.lock();
        Some(variant::variant_view(popup_content(self.variant, &data), &SWITCHER, self.variant.key()))
    }

    fn on_action(&mut self, name: &str, arg: &Arg) {
        if name != variant::MSG {
            return;
        }
        let Some(v) = Variant::parse(arg.str()) else { return };
        if self.set_variant(v) {
            if let Err(e) = config::edit_value(VARIANT_KEY, v.key(), true) {
                eprintln!("barik: saving calendar popup variant failed: {e}");
            }
        }
    }

    fn reconfigure(&mut self, cfg: &Table) -> bool {
        if Settings::from(cfg) != self.settings {
            return false;
        }
        self.set_variant(Variant::from_config(cfg));
        true
    }
}

impl TimeWidget {
    /// `false` when `v` is already shown.
    fn set_variant(&mut self, v: Variant) -> bool {
        if v == self.variant {
            return false;
        }
        self.variant = v;
        self.lists_visible.store(v.lists_events(), Ordering::Relaxed);
        if v.lists_events() {
            self.events_poller.poke();
        }
        crate::sys::invalidate();
        true
    }
}

fn bar_content(time: &str, next: Option<&str>, fg: Color) -> Node {
    let mut rows = vec![text(time).weight(Weight::Semibold).mono_digits()];
    if let Some(n) = next {
        rows.push(text(n).size(11.0).mono_digits().color(fg.opacity(0.8)));
    }
    vstack(0.0, rows).align(Align::End).color(fg)
}

// MARK: popup

fn popup_content(variant: Variant, d: &Data) -> Node {
    let empty = d.today.is_empty() && d.tomorrow.is_empty();
    let node = match variant {
        Variant::Box => vstack(0.0, month_view(&d.month)).pad(30.0),
        Variant::Vertical => {
            let mut children = month_view(&d.month);
            if empty {
                children.push(
                    text("No more events today")
                        .size(12.0)
                        .weight(Weight::Semibold)
                        .fill_w(Align::Center)
                        .pad_edges(3.0, 0.0, 0.0, 0.0)
                        .width(255.0)
                        .pad_edges(20.0, 0.0, 0.0, 0.0),
                );
            }
            children.push(event_list(d).width(255.0).pad_edges(20.0, 0.0, 0.0, 0.0));
            vstack(0.0, children).pad_edges(30.0, 20.0, 30.0, 20.0)
        }
        Variant::Horizontal => {
            let mut children = vec![vstack(0.0, month_view(&d.month)).align(Align::Start)];
            // Swift applies the Group's frame to each child, so both sit side by side.
            if empty {
                children.push(
                    text("No more events today")
                        .size(12.0)
                        .weight(Weight::Semibold)
                        .fill_w(Align::Start)
                        .width(255.0)
                        .pad_edges(0.0, 30.0, 0.0, 0.0),
                );
            }
            children.push(event_list(d).width(255.0).pad_edges(0.0, 30.0, 0.0, 0.0));
            hstack(0.0, children).align(Align::Start).pad(30.0)
        }
        Variant::Settings => Node::Empty,
    };
    node.color(Color::WHITE)
}

fn month_view(m: &MonthInfo) -> Vec<Node> {
    vec![
        text(&m.title).size(17.0).weight(Weight::Semibold).pad_edges(0.0, 0.0, 25.0, 0.0),
        weekday_header(m),
        days_grid(m),
    ]
}

fn weekday_header(m: &MonthInfo) -> Node {
    let cells = m
        .header_order()
        .iter()
        .map(|&i| {
            let label = m.short_symbols.get(i).cloned().unwrap_or_default();
            let color = if m.weekend[i] { Color::GRAY } else { Color::WHITE };
            text(label).weight(Weight::Semibold).color(color).width(30.0)
        })
        .collect();
    hstack(8.0, cells).pad_edges(0.0, 0.0, 10.0, 0.0)
}

fn days_grid(m: &MonthInfo) -> Node {
    let rows = m
        .weeks()
        .into_iter()
        .map(|week| {
            let cells = week
                .iter()
                .map(|day| match day {
                    Some(d) => {
                        let today = *d == m.today;
                        let color = if today {
                            Color::BLACK
                        } else if m.is_weekend_day(*d) {
                            Color::GRAY
                        } else {
                            Color::WHITE
                        };
                        let label = text(d.to_string()).weight(Weight::Semibold).color(color).frame(30.0, 30.0);
                        if today {
                            zstack(vec![circle(30.0, Color::WHITE), label])
                        } else {
                            label
                        }
                    }
                    None => Node::Spacer(0.0).frame(30.0, 30.0),
                })
                .collect();
            hstack(8.0, cells)
        })
        .collect();
    vstack(10.0, rows)
}

fn event_list(d: &Data) -> Node {
    if d.today.is_empty() && d.tomorrow.is_empty() {
        return Node::Empty;
    }
    vstack(10.0, vec![event_section("TODAY", &d.today), event_section("TOMORROW", &d.tomorrow)])
}

fn event_section(title: &str, rows: &[Row]) -> Node {
    if rows.is_empty() {
        return Node::Empty;
    }
    let mut children = vec![text(title).size(11.0).weight(Weight::Semibold).color(Color::GRAY)];
    children.extend(rows.iter().map(event_row));
    vstack(8.0, children).align(Align::Start)
}

fn event_row(r: &Row) -> Node {
    hstack(
        4.0,
        vec![
            capsule(3.0, 30.0, r.color),
            vstack(0.0, vec![text(&r.title).weight(Weight::Semibold), text(&r.time).size(10.0)]).align(Align::Start),
            spacer(),
        ],
    )
    .pad(5.0)
    .pad_edges(0.0, 0.0, 0.0, 5.0)
    .color(r.color)
    .bg(r.color.opacity(0.2), Shape::Rounded(6.0))
    .fill_w(Align::Center)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::tests::FakeMeasure;
    use crate::ui::{render, Draw, ScrollOffsets, Size};

    fn texts(n: &Node) -> Vec<(String, Weight)> {
        render(n, &FakeMeasure, Size::new(INF, INF), &ScrollOffsets::new(), Color::WHITE)
            .draws
            .into_iter()
            .filter_map(|d| if let Draw::Text { text, font, .. } = d { Some((text, font.weight)) } else { None })
            .collect()
    }

    fn month() -> MonthInfo {
        MonthInfo {
            title: "November 2026".into(),
            days: 30,
            today: 30,
            first_of_month_weekday: 1,
            first_weekday: 2,
            short_symbols: ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"].map(String::from).to_vec(),
            weekend: [true, false, false, false, false, false, true],
        }
    }

    #[test]
    fn variant_keys_round_trip() {
        for v in [Variant::Box, Variant::Vertical, Variant::Horizontal, Variant::Settings] {
            assert_eq!(Variant::parse(v.key()), Some(v));
        }
        assert_eq!(Variant::parse("grid"), None);
    }

    #[test]
    fn reconfigure_applies_variant_in_place_and_rebuilds_for_other_settings() {
        let mut w = build(&"[popup]\nview-variant = \"box\"".parse().unwrap());
        assert!(w.set_variant(Variant::Settings));
        assert!(!w.lists_visible.load(Ordering::Relaxed));
        assert!(w.reconfigure(&"[popup]\nview-variant = \"vertical\"".parse().unwrap()));
        assert_eq!(w.variant, Variant::Vertical);
        assert!(w.lists_visible.load(Ordering::Relaxed));
        assert!(!w.reconfigure(&"format = \"HH:mm\"\n[popup]\nview-variant = \"vertical\"".parse().unwrap()));
    }

    #[test]
    fn settings_defaults_match_swift() {
        let s = Settings::from(&Table::new());
        assert_eq!(s.format, "E d, J:mm");
        assert_eq!(s.calendar_format, "J:mm");
        assert!(s.show_events);
        assert_eq!(s.time_zone, None);
        let cfg: Table =
            "time-zone = \"UTC\"\n[calendar]\nshow-events = false\ndeny-list = [\"Work\"]".parse().unwrap();
        let s = Settings::from(&cfg);
        assert_eq!(s.time_zone.as_deref(), Some("UTC"));
        assert!(!s.show_events);
        assert_eq!(s.deny, vec!["Work".to_string()]);
    }

    #[test]
    fn box_popup_has_header_in_calendar_order_and_switcher() {
        let d = Data { month: month(), ..Default::default() };
        let n = variant::variant_view(popup_content(Variant::Box, &d), &SWITCHER, "box");
        let t = texts(&n);
        assert_eq!(t[0], ("November 2026".to_string(), Weight::Semibold));
        let header: Vec<&str> = t[1..8].iter().map(|(s, _)| s.as_str()).collect();
        assert_eq!(header, ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"]);
        assert_eq!(t[8].0, "1");
        let scene = render(&n, &FakeMeasure, Size::new(INF, INF), &ScrollOffsets::new(), Color::WHITE);
        let variants: Vec<String> = scene
            .hits
            .iter()
            .filter_map(|h| if let Action::Msg("variant", Arg::Str(s)) = &h.action { Some(s.clone()) } else { None })
            .collect();
        assert_eq!(variants, ["box", "vertical", "horizontal"]);
    }

    #[test]
    fn vertical_popup_lists_events_or_empty_message() {
        let mut d = Data { month: month(), ..Default::default() };
        let t = texts(&popup_content(Variant::Vertical, &d));
        assert!(t.iter().any(|(s, _)| s == "No more events today"));
        d.tomorrow =
            vec![Row { id: "1".into(), title: "Standup".into(), time: "9 — 9:15".into(), color: Color::GREEN }];
        let t = texts(&popup_content(Variant::Vertical, &d));
        assert!(!t.iter().any(|(s, _)| s == "No more events today"));
        assert!(!t.iter().any(|(s, _)| s == "TODAY"));
        let tail: Vec<_> = t.iter().rev().take(3).rev().cloned().collect();
        assert_eq!(
            tail,
            vec![
                ("TOMORROW".to_string(), Weight::Semibold),
                ("Standup".to_string(), Weight::Semibold),
                ("9 — 9:15".to_string(), Weight::Regular),
            ]
        );
    }

    #[test]
    fn bar_shows_event_line_only_when_present() {
        assert_eq!(texts(&bar_content("Mon 30, 9:41", None, Color::WHITE)).len(), 1);
        let t = texts(&bar_content("Mon 30, 9:41", Some("Standup (10:00)"), Color::WHITE));
        assert_eq!(t[1], ("Standup (10:00)".to_string(), Weight::Regular));
    }
}
